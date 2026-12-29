//! The channel delay as its users hear it.

use std::f64::consts::TAU;

use tonewood_dsp::{
    ChannelDelay, DelaySettings, DelayTime, NoteFeel, NoteLength, SampleRate, DELAY_BLEND,
    DELAY_FEEDBACK, DELAY_MS,
};

const RATE: SampleRate = SampleRate::Hz48000;
const QUARTER: DelayTime = DelayTime::Note(NoteLength::Quarter, NoteFeel::Straight);

fn level(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}

fn noise(frames: usize, db: f64, mut state: u64) -> Vec<f32> {
    let next = |_| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (level(db) * ((state >> 11) as f64 / (1_u64 << 52) as f64 - 1.0)) as f32
    };
    (0..frames).map(next).collect()
}

/// Starts and ends without a click.
fn tone(hz: f64, db: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| {
            let edge = (i.min(frames - 1 - i) as f64 / 2400.0).min(1.0);
            let window = 0.5 - 0.5 * (TAU / 2.0 * edge).cos();
            (level(db) * window * (TAU * hz * i as f64 / RATE.as_f64()).sin()) as f32
        })
        .collect()
}

fn run(delay: &mut ChannelDelay, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    delay.process(&mut l, &mut r);
    [l, r]
}

/// Only the echoes, as open as possible and never turned down.
fn wet(time: DelayTime) -> DelaySettings {
    DelaySettings {
        time,
        feedback: 0.0,
        low_cut_hz: 20.0,
        high_cut_hz: 16_000.0,
        duck_db: 0.0,
        blend: 1.0,
        ..DelaySettings::default()
    }
}

fn rms_db(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&x| f64::from(x).powi(2)).sum();
    10.0 * (sum / x.len() as f64).log10()
}

fn peak_at(x: &[f32]) -> (usize, f64) {
    let (at, peak) =
        x.iter().enumerate().fold(
            (0, 0.0_f32),
            |p, (i, x)| if x.abs() > p.1 { (i, x.abs()) } else { p },
        );
    (at, f64::from(peak))
}

/// How loud one frequency is, as the peak of a sine.
fn at_hz(x: &[f32], hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &x) in x.iter().enumerate() {
        let phase = TAU * hz * i as f64 / RATE.as_f64();
        re += f64::from(x) * phase.cos();
        im += f64::from(x) * phase.sin();
    }
    20.0 * (2.0 * re.hypot(im) / x.len() as f64).log10()
}

#[test]
fn notes_last_as_long_as_in_the_song() {
    use NoteFeel::{Dotted, Straight, Triplet};
    use NoteLength::{Eighth, Half, Quarter, Sixteenth};
    for (length, feel, ms) in [
        (Half, Dotted, 1500.0),
        (Quarter, Straight, 500.0),
        (Eighth, Dotted, 375.0),
        (Eighth, Triplet, 500.0 / 3.0),
        (Sixteenth, Straight, 125.0),
    ] {
        let secs = DelayTime::Note(length, feel).secs(120.0);
        assert!((secs * 1000.0 - ms).abs() < 1.0e-9, "{length:?} {feel:?}");
    }
    assert_eq!(DelayTime::Ms(333.0).secs(77.0), 0.333);
}

#[test]
fn echoes_are_in_time_at_every_rate_and_tempo() {
    for rate in SampleRate::ALL {
        for bpm in [20.0, 97.3, 400.0] {
            for time in [
                QUARTER,
                DelayTime::Note(NoteLength::Half, NoteFeel::Dotted),
                DelayTime::Note(NoteLength::Sixteenth, NoteFeel::Triplet),
            ] {
                let settings = DelaySettings {
                    feedback: 0.7,
                    ..wet(time)
                };
                let every = time.secs(bpm) * rate.as_f64();
                let mut x = vec![0.0; (every * 3.5) as usize];
                x[0] = 1.0;
                let [y, _] = run(&mut ChannelDelay::new(rate, settings, bpm), &x, &x);
                assert_eq!(y[0], 0.0);
                for n in 1..=3 {
                    let from = (every * (n as f64 - 0.5)) as usize;
                    let (at, _) = peak_at(&y[from..(every * (n as f64 + 0.5)) as usize]);
                    let late = (from + at) as f64 - every * n as f64;
                    // The high cut takes a moment, too: a frame or so.
                    assert!(late.abs() < 5.0, "{rate:?} {bpm} {time:?} {n}: {late}");
                }
            }
        }
    }
}

#[test]
fn each_echo_is_as_much_quieter_as_the_feedback_says() {
    let x = tone(1000.0, 0.0, 9600);
    for feedback in [0.0, 0.5, 0.95] {
        let settings = DelaySettings {
            feedback,
            ..wet(DelayTime::Ms(250.0))
        };
        let mut long = x.clone();
        long.resize(60_000, 0.0);
        let [y, _] = run(&mut ChannelDelay::new(RATE, settings, 120.0), &long, &long);
        let echo = |n: usize| at_hz(&y[12_000 * n..12_000 * n + 9600], 1000.0);
        assert!((echo(1) - at_hz(&x, 1000.0)).abs() < 0.05);
        for n in 2..5 {
            if feedback == 0.0 {
                assert!(rms_db(&y[12_000 * n..12_000 * n + 9600]) < -80.0);
            } else {
                let change = echo(n) - echo(n - 1);
                let want = 20.0 * f64::log10(feedback);
                assert!((change - want).abs() < 0.05, "{feedback} {n}: {change}");
            }
        }
    }
}

#[test]
fn echoes_get_darker_and_thinner() {
    for (hz, low_cut_hz, high_cut_hz) in [(4000.0, 20.0, 4000.0), (200.0, 200.0, 16_000.0)] {
        let settings = DelaySettings {
            feedback: 0.9,
            low_cut_hz,
            high_cut_hz,
            ..wet(DelayTime::Ms(250.0))
        };
        let mut x = tone(hz, 0.0, 9600);
        let direct = at_hz(&x, hz);
        x.resize(48_000, 0.0);
        let [y, _] = run(&mut ChannelDelay::new(RATE, settings, 120.0), &x, &x);
        for n in 1..=3 {
            let echo = at_hz(&y[12_000 * n..12_000 * n + 9600], hz) - direct;
            let want = -3.01 * n as f64 + 20.0 * 0.9_f64.log10() * (n - 1) as f64;
            assert!(
                (echo - want).abs() < 0.35,
                "{hz} Hz, {n}: {echo} not {want}"
            );
        }
    }
}

#[test]
fn ping_pong_goes_left_and_right() {
    let settings = DelaySettings {
        ping_pong: true,
        feedback: 0.8,
        ..wet(DelayTime::Ms(100.0))
    };
    let mut x = tone(700.0, -6.0, 4800);
    let direct = rms_db(&x);
    x.resize(24_000, 0.0);
    let silent = vec![0.0; x.len()];
    for (sides, down) in [([&x, &x], 0.0), ([&silent, &x], 6.02)] {
        let out = run(
            &mut ChannelDelay::new(RATE, settings, 120.0),
            sides[0],
            sides[1],
        );
        for n in 1..=4 {
            let part = 4800 * n..4800 * (n + 1);
            let [here, there] = [(n + 1) % 2, n % 2].map(|side| rms_db(&out[side][part.clone()]));
            let want = direct - down + 20.0 * 0.8_f64.log10() * (n - 1) as f64;
            assert!((here - want).abs() < 0.1, "echo {n}: {here}");
            assert!(there < here - 50.0, "echo {n}: {there} on the other side");
        }
    }
}

#[test]
fn without_ping_pong_the_sides_stay_apart() {
    let settings = DelaySettings {
        feedback: 0.8,
        ..wet(DelayTime::Ms(100.0))
    };
    let x = noise(24_000, -6.0, 3);
    let silent = vec![0.0; x.len()];
    let [l, r] = run(&mut ChannelDelay::new(RATE, settings, 120.0), &x, &silent);
    assert!(rms_db(&l) > -20.0 && r == silent);
}

#[test]
fn echoes_step_back_while_the_part_plays() {
    let settings = DelaySettings {
        duck_db: 12.0,
        duck_threshold_db: -30.0,
        duck_release_ms: 200.0,
        feedback: 0.95,
        ..wet(DelayTime::Ms(100.0))
    };
    let never = DelaySettings {
        duck_db: 0.0,
        ..settings
    };
    // Loud enough for all of it, for some of it, and for none.
    for (db, want) in [(-6.0, 12.0), (-24.0, 6.0), (-40.0, 0.0)] {
        assert!((settings.ducking_db(db) - want).abs() < 1.0e-9);
        let mut x = tone(1000.0, db, 48_000);
        x.resize(96_000, 0.0);
        let mut delay = ChannelDelay::new(RATE, settings, 120.0);
        let [y, _] = run(&mut delay, &x, &x);
        let [full, _] = run(&mut ChannelDelay::new(RATE, never, 120.0), &x, &x);
        let down = |at: usize| rms_db(&full[at..at + 2400]) - rms_db(&y[at..at + 2400]);
        println!(
            "{db} dBFS: {:.2} dB down, {:.2} dB 0.2 s after, {:.2} dB in the end",
            down(40_000),
            down(57_600),
            down(93_000)
        );
        assert!((down(40_000) - want).abs() < 0.2, "{db}: {}", down(40_000));
        assert!(down(93_000) < 0.15);
        assert!(delay.ducking_db() > -0.15);
    }
    let off = DelaySettings {
        on: false,
        ..settings
    };
    assert_eq!(off.ducking_db(0.0), 0.0);
}

#[test]
fn ducking_does_not_touch_the_direct_sound() {
    let x = tone(500.0, 0.0, 9600);
    let settings = DelaySettings {
        duck_db: 24.0,
        blend: 0.5,
        ..wet(DelayTime::Ms(1000.0))
    };
    let [y, _] = run(&mut ChannelDelay::new(RATE, settings, 120.0), &x, &x);
    assert!(y.iter().zip(&x).all(|(y, x)| *y == x * 0.5));
}

#[test]
fn off_or_blended_out_it_changes_nothing() {
    let (x, y) = (noise(60_000, 0.0, 3), noise(60_000, -10.0, 4));
    for (on, blend) in [(false, 1.0), (true, 0.0)] {
        let settings = DelaySettings {
            on,
            blend,
            ..DelaySettings::default()
        };
        let mut delay = ChannelDelay::new(RATE, settings, 120.0);
        assert!(run(&mut delay, &x, &y) == [x.clone(), y.clone()]);
    }
}

#[test]
fn the_direct_sound_stays_and_blends_exactly() {
    let x = noise(60_000, 0.0, 3);
    let with = |blend: f64| {
        let settings = DelaySettings {
            blend,
            ..DelaySettings::default()
        };
        run(&mut ChannelDelay::new(RATE, settings, 120.0), &x, &x)
    };
    let only = with(1.0);
    for blend in [0.25, 0.7] {
        for (y, wet) in with(blend).iter().zip(&only) {
            let rest: Vec<f32> = (0..x.len())
                .map(|i| {
                    let want = f64::from(x[i]) * (1.0 - blend) + f64::from(wet[i]) * blend;
                    (f64::from(y[i]) - want) as f32
                })
                .collect();
            assert!(rms_db(&rest) < -140.0, "{}", rms_db(&rest));
        }
    }
}

/// Differences taken four times leave little of a low tone, but a click.
fn click_db(x: &[f32]) -> f64 {
    let mut rest: Vec<f64> = x.iter().map(|&x| f64::from(x)).collect();
    for _ in 0..4 {
        rest = rest.windows(2).map(|w| (w[1] - w[0]) / 2.0).collect();
    }
    20.0 * rest.iter().fold(0.0_f64, |p, x| p.max(x.abs())).log10()
}

/// Changes everything there is to change, every 1537 frames.
fn automated(x: &[f32], block: usize) -> Vec<f32> {
    let mut delay = ChannelDelay::new(RATE, DelaySettings::default(), 120.0);
    let mut out = Vec::new();
    for (i, part) in x.chunks(1537).enumerate() {
        delay.set(DelaySettings {
            on: i % 9 != 8,
            time: [
                DelayTime::Ms(80.0),
                DelayTime::Ms(83.0),
                DelayTime::Note(NoteLength::Sixteenth, NoteFeel::Straight),
                DelayTime::Ms(5.0),
            ][i % 4],
            feedback: [0.95, 0.0, 0.5][i % 3],
            low_cut_hz: [20.0, 1000.0, 200.0][i % 3],
            high_cut_hz: [1000.0, 16_000.0][i % 2],
            ping_pong: i % 5 < 2,
            duck_db: [0.0, 24.0, 6.0][i % 3],
            duck_threshold_db: [-60.0, -20.0][i % 2],
            duck_release_ms: [20.0, 400.0][i % 2],
            blend: [1.0, 0.1, 0.6, 0.0, 0.8][i % 5],
        });
        delay.set_bpm(100.0 + 3.0 * i as f64);
        for part in part.chunks(block) {
            out.extend(run(&mut delay, part, part)[0].iter());
        }
    }
    out
}

#[test]
fn changes_do_not_depend_on_the_block_size_and_do_not_click() {
    let x = tone(300.0, -12.0, 192_000);
    let whole = automated(&x, 1537);
    for block in [1, 64, 500] {
        assert!(automated(&x, block) == whole, "blocks of {block}");
    }
    assert!(whole != x);
    let click = click_db(&whole);
    println!("{click:.1} dBFS, {:.1} before", click_db(&x));
    assert!(click < -75.0, "{click} dBFS");
}

/// The echo of a tone while the tempo goes from 100 to 110 in 8 s, updated
/// every 512 frames.
#[test]
fn echoes_slide_along_with_a_drifting_tempo() {
    let settings = wet(QUARTER);
    let mut delay = ChannelDelay::new(RATE, settings, 100.0);
    let x = tone(1000.0, 0.0, 480_000);
    let bpm = |at: usize| 100.0 + 10.0 * (at as f64 / 384_000.0).min(1.0);
    let mut y = Vec::new();
    for (i, part) in x.chunks(512).enumerate() {
        delay.set_bpm(bpm(i * 512));
        y.extend(run(&mut delay, part, part)[0].iter());
    }
    // Always as loud: no two echoes are mixed.
    let levels: Vec<f64> = y[48_000..470_000].chunks(480).map(rms_db).collect();
    let (low, high) = levels
        .iter()
        .fold((f64::MAX, f64::MIN), |p, &x| (p.0.min(x), p.1.max(x)));
    println!("level from {low:.2} to {high:.2} dBFS");
    assert!(high - low < 0.15);
    // In the end it has arrived: one beat of the new tempo late, exactly.
    let mut fixed = ChannelDelay::new(RATE, settings, 110.0);
    let [want, _] = run(&mut fixed, &x, &x);
    let off = (460_000..470_000).map(|i| (y[i] - want[i]).abs());
    assert!(off.fold(0.0, f32::max) < 1.0e-5);
}

#[test]
fn it_falls_silent_and_off_forgets() {
    let x = noise(9600, 0.0, 3);
    let settings = DelaySettings {
        feedback: 0.5,
        ..wet(DelayTime::Ms(50.0))
    };
    let mut delay = ChannelDelay::new(RATE, settings, 120.0);
    run(&mut delay, &x, &x);
    let silent = vec![0.0; 144_000];
    let [l, r] = run(&mut delay, &silent, &silent);
    assert!(l[120_000..].iter().chain(&r[120_000..]).all(|&x| x == 0.0));

    let long = DelaySettings {
        feedback: 0.95,
        ..wet(DelayTime::Ms(300.0))
    };
    delay.set(long);
    run(&mut delay, &x, &x);
    delay.set(DelaySettings { on: false, ..long });
    let [l, _] = run(&mut delay, &silent[..9600], &silent[..9600]);
    assert!(l[7200..].iter().all(|&x| x == 0.0));
    delay.set(long);
    let [l, r] = run(&mut delay, &silent, &silent);
    assert!(l.iter().chain(&r).all(|&x| x == 0.0));
}

#[test]
fn the_tail_is_over_when_it_says() {
    for (feedback, ms) in [(0.0, 400.0), (0.3, 100.0), (0.95, 30.0)] {
        let settings = DelaySettings {
            feedback,
            ..wet(DelayTime::Ms(ms))
        };
        let tail = settings.tail_secs(120.0);
        let mut x = tone(700.0, 0.0, 9600);
        x.resize(9600 + (tail * 48_000.0) as usize + 4800, 0.0);
        let [y, _] = run(&mut ChannelDelay::new(RATE, settings, 120.0), &x, &x);
        let loudest = y.chunks(4800).map(rms_db).fold(f64::MIN, f64::max);
        let left = rms_db(&y[y.len() - 4800..]) - loudest;
        println!("{feedback}: {left:.0} dB after {tail:.1} s");
        assert!(left < -75.0);
    }
}

#[test]
fn reset_starts_afresh() {
    let x = noise(48_000, 0.0, 3);
    let mut delay = ChannelDelay::new(RATE, wet(DelayTime::Ms(70.0)), 90.0);
    run(&mut delay, &x, &x);
    let settings = DelaySettings::default();
    delay.set(settings);
    delay.set_bpm(133.0);
    run(&mut delay, &x[..500], &x[..500]);
    delay.reset();
    let again = run(&mut delay, &x, &x);
    assert!(again == run(&mut ChannelDelay::new(RATE, settings, 133.0), &x, &x));
}

#[test]
fn it_survives_anything() {
    let bad = DelaySettings {
        time: DelayTime::Ms(f64::INFINITY),
        feedback: f64::INFINITY,
        low_cut_hz: f64::NAN,
        high_cut_hz: f64::NEG_INFINITY,
        duck_db: f64::NAN,
        duck_threshold_db: f64::NAN,
        duck_release_ms: f64::NEG_INFINITY,
        blend: f64::INFINITY,
        ..DelaySettings::default()
    };
    let mut delay = ChannelDelay::new(RATE, bad, f64::NAN);
    let sane = delay.settings();
    assert_eq!(sane.time, DelayTime::Ms(DELAY_MS[1]));
    assert_eq!(sane.feedback, DELAY_FEEDBACK[1]);
    assert_eq!(sane.blend, DELAY_BLEND[1]);
    for bpm in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
        delay.set_bpm(bpm);
        run(&mut delay, &[1.0; 64], &[1.0; 64]);
    }
    for rate in SampleRate::ALL {
        for ping_pong in [false, true] {
            // As many echoes as there can be, driven as hard as possible.
            let settings = DelaySettings {
                feedback: 0.95,
                ping_pong,
                ..wet(DelayTime::Ms(1.0))
            };
            let mut delay = ChannelDelay::new(rate, settings, 120.0);
            let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
            let [l, r] = run(&mut delay, &bad.repeat(99), &bad.repeat(99));
            assert!(l.iter().chain(&r).all(|x| x.is_finite()));
            delay.reset();
            let loud = noise(48_000, 0.0, 9);
            let [l, r] = run(&mut delay, &loud, &loud);
            let peak = l.iter().chain(&r).fold(0.0_f32, |p, x| p.max(x.abs()));
            assert!(peak < 20.0, "{rate:?}: {peak}");
        }
    }
}

/// `cargo test --release -p tonewood-dsp --test channel_delay -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    for rate in [RATE, SampleRate::Hz96000] {
        for on in [true, false] {
            let settings = DelaySettings {
                on,
                ..DelaySettings::default()
            };
            let mut delay = ChannelDelay::new(rate, settings, 120.0);
            let frames = rate.as_hz() as usize * 10;
            let mut audio = [noise(frames, 0.0, 3), noise(frames, 0.0, 4)];
            let start = std::time::Instant::now();
            let [l, r] = &mut audio;
            delay.process(l, r);
            let share = start.elapsed().as_secs_f64() * 10.0;
            println!("{rate:?} on: {on}: {share:.2}% of one core");
        }
    }
}
