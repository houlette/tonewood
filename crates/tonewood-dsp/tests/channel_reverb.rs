//! The channel reverb as its users hear it.

use std::f64::consts::TAU;

use tonewood_dsp::{
    Band, BandKind, ChannelReverb, LoudnessMeter, ParametricEq, ReverbKind, ReverbSettings,
    SampleRate, REVERB_BLEND, REVERB_DECAY_SECS,
};

const RATE: SampleRate = SampleRate::Hz48000;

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

fn tone(hz: f64, db: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (level(db) * (TAU * hz * i as f64 / RATE.as_f64()).sin()) as f32)
        .collect()
}

fn impulse(frames: usize) -> Vec<f32> {
    let mut x = vec![0.0; frames];
    x[0] = 1.0;
    x
}

fn run(verb: &mut ChannelReverb, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    verb.process(&mut l, &mut r);
    [l, r]
}

/// Only the reverb, without a predelay.
fn wet(kind: ReverbKind) -> ReverbSettings {
    ReverbSettings {
        predelay_ms: 0.0,
        blend: 1.0,
        ..kind.starting_point()
    }
}

fn response(rate: SampleRate, settings: ReverbSettings, secs: f64) -> [Vec<f32>; 2] {
    let x = impulse((secs * rate.as_f64()) as usize);
    run(&mut ChannelReverb::new(rate, settings), &x, &x)
}

/// What is between two frequencies.
fn band(x: &[f32], low: f64, high: f64, rate: SampleRate) -> Vec<f32> {
    let mut eq = ParametricEq::new(rate);
    let cuts = [
        (BandKind::LowCut { slope: 48 }, low),
        (BandKind::HighCut { slope: 48 }, high),
    ];
    for (i, (kind, hz)) in cuts.into_iter().enumerate() {
        eq.set_band(i, Band::new(kind, hz, 0.0, 0.707));
    }
    eq.reset();
    let (mut x, mut other) = (x.to_vec(), x.to_vec());
    eq.process(&mut x, &mut other);
    x
}

fn power(x: &[f32]) -> f64 {
    x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / x.len() as f64
}

fn rms_db(x: &[f32]) -> f64 {
    10.0 * power(x).log10()
}

/// Seconds to fall by 60 dB, from how it falls between -5 and -35 dB.
fn decay_secs(x: &[f32], rate: SampleRate) -> f64 {
    let mut left = vec![0.0; x.len()];
    let mut sum = 0.0;
    for (left, &x) in left.iter_mut().zip(x).rev() {
        sum += f64::from(x).powi(2);
        *left = sum;
    }
    let below = |db: f64| {
        let limit = sum * level(db).powi(2);
        left.iter().position(|&x| x < limit).unwrap() as f64
    };
    2.0 * (below(-35.0) - below(-5.0)) / rate.as_f64()
}

fn each_kind(check: impl Fn(ReverbKind) + Sync) {
    let check = &check;
    std::thread::scope(|threads| {
        for kind in ReverbKind::ALL {
            threads.spawn(move || check(kind));
        }
    });
}

#[test]
fn it_rings_as_long_as_it_is_set_to() {
    each_kind(|kind| {
        // The echoes of a hall are too far apart for much less than a second.
        let short = if kind == ReverbKind::Hall { 1.0 } else { 0.5 };
        let cases = SampleRate::ALL
            .map(|rate| (rate, 1.5))
            .into_iter()
            .chain([(RATE, short), (RATE, 5.0)]);
        for (rate, secs) in cases {
            let settings = ReverbSettings {
                decay_secs: secs,
                damping_hz: 2500.0,
                ..wet(kind)
            };
            let [l, _] = response(rate, settings, secs + 0.3);
            let low = decay_secs(&band(&l, 250.0, 500.0, rate), rate) / secs;
            let damped = decay_secs(&band(&l, 2300.0, 2700.0, rate), rate) / secs;
            println!("{kind:?} {rate:?} {secs} s: {low:.3}, and {damped:.3} at the damping");
            assert!((low - 1.0).abs() < 0.12, "{kind:?} {rate:?}: {low}");
            assert!((damped - 0.5).abs() < 0.1, "{kind:?} {rate:?}: {damped}");
        }
    });
}

#[test]
fn the_tail_is_over_when_it_says() {
    each_kind(|kind| {
        for decay_secs in [0.2, 1.0, 3.0] {
            let settings = ReverbSettings {
                decay_secs,
                predelay_ms: 80.0,
                damping_hz: 16_000.0,
                ..wet(kind)
            };
            let tail = settings.tail_secs();
            let [l, _] = response(RATE, settings, tail + 0.05);
            let loudest = l.chunks(2400).map(rms_db).fold(f64::MIN, f64::max);
            let left = rms_db(&l[l.len() - 2400..]) - loudest;
            println!("{kind:?} {decay_secs} s: {left:.0} dB after {tail:.1} s");
            assert!(left < -70.0, "{kind:?} {decay_secs}: {left}");
        }
    });
}

/// The share of samples further out than one standard deviation, compared with
/// that of noise: 0 for single echoes and 1 for a smooth tail.
fn density(x: &[f32]) -> f64 {
    let sigma = power(x).sqrt();
    let out = x.iter().filter(|x| f64::from(x.abs()) > sigma).count();
    out as f64 / x.len() as f64 / 0.3173
}

/// How alike a sound is to itself a little later, at worst.
fn flutter(x: &[f32]) -> (f64, usize) {
    let whole = power(x);
    let later = |lag: usize| {
        let sum: f64 = x.iter().zip(&x[lag..]).map(|(a, b)| f64::from(a * b)).sum();
        (sum / (x.len() - lag) as f64 / whole).abs()
    };
    (240..4800)
        .map(|lag| (later(lag), lag))
        .fold((0.0, 0), |p, x| if x.0 > p.0 { x } else { p })
}

#[test]
fn tails_are_smooth() {
    for (kind, ms) in [
        (ReverbKind::Room, 50),
        (ReverbKind::Plate, 50),
        (ReverbKind::Hall, 200),
    ] {
        let settings = ReverbSettings {
            decay_secs: 2.0,
            damping_hz: 16_000.0,
            ..wet(kind)
        };
        for (side, x) in response(RATE, settings, 1.0).iter().enumerate() {
            let at = |ms: usize| density(&x[48 * ms..48 * (ms + 25)]);
            let (alike, lag) = flutter(&x[24_000..38_400]);
            println!(
                "{kind:?} {side}: density {:.2} at 25 ms, {:.2} at {ms} ms, {:.2} at 500 ms; {alike:.2} alike after {:.1} ms",
                at(25), at(ms), at(500), lag as f64 / 48.0
            );
            assert!(at(ms) > 0.85 && at(500) > 0.85, "{kind:?}");
            assert!(alike < 0.3, "{kind:?}");
        }
    }
}

#[test]
fn springs_bend_every_echo() {
    for rate in SampleRate::ALL {
        let [l, _] = response(rate, wet(ReverbKind::Spring), 0.5);
        // The middle of the first echo of a note, in ms.
        let arrives = |x: &[f32], hz: f64| {
            let x = band(x, hz * 0.9, hz * 1.1, rate);
            let ms = rate.as_hz() as usize / 1000;
            let first = &x[..ms * 60];
            let late = |(i, &x): (usize, &f32)| i as f64 * f64::from(x).powi(2);
            let sum: f64 = first.iter().enumerate().map(late).sum();
            sum / first.len() as f64 / power(first) / ms as f64
        };
        // The band filter itself is late, too.
        let click = impulse(l.len());
        let [low, high] = [500.0, 3500.0].map(|hz| arrives(&l, hz) - arrives(&click, hz));
        let above = rms_db(&band(&l, 8000.0, 20_000.0, rate)) - rms_db(&l);
        println!(
            "{rate:?}: 500 Hz after {low:.1} ms, 3.5 kHz after {high:.1} ms, {above:.0} dB above 8 kHz"
        );
        assert!((20.0..40.0).contains(&low) && high > low + 6.0);
        assert!(above < -30.0);
    }
}

fn loudness([l, r]: &[Vec<f32>; 2], rate: SampleRate) -> f64 {
    let mut meter = LoudnessMeter::new(rate);
    meter.process(l, r);
    meter.finish().integrated
}

/// Noise that falls by 3 dB per octave, roughly as music does.
fn pink(frames: usize, seed: u64) -> Vec<f32> {
    let mut state = [0.0_f32; 3];
    let next = |x: f32| {
        state[0] = 0.99765 * state[0] + x * 0.099_046;
        state[1] = 0.963 * state[1] + x * 0.296_516_4;
        state[2] = 0.57 * state[2] + x * 1.052_691_3;
        state.iter().sum::<f32>() + x * 0.1848
    };
    noise(frames, -30.0, seed).into_iter().map(next).collect()
}

#[test]
fn every_kind_and_decay_is_about_as_loud_as_the_direct_sound() {
    each_kind(|kind| {
        for (rate, secs) in [
            (RATE, None),
            (SampleRate::Hz96000, None),
            (RATE, Some(0.4)),
            (RATE, Some(4.0)),
        ] {
            let mut settings = wet(kind);
            settings.decay_secs = secs.unwrap_or(settings.decay_secs);
            let frames = rate.as_hz() as usize;
            let x = [pink(frames * 9, 5), pink(frames * 9, 77)];
            let y = run(&mut ChannelReverb::new(rate, settings), &x[0], &x[1]);
            let from = |x: [Vec<f32>; 2]| x.map(|x| x[frames * 4..].to_vec());
            let change = loudness(&from(y), rate) - loudness(&from(x), rate);
            println!(
                "{kind:?} {rate:?} {:.1} s: {change:+.2} LU",
                settings.decay_secs
            );
            let most = if secs.is_none() { 0.7 } else { 2.5 };
            assert!(change.abs() < most, "{kind:?} {rate:?} {secs:?}: {change}");
        }
    });
}

#[test]
fn off_or_blended_out_it_changes_nothing() {
    let x = noise(20_000, 0.0, 3);
    let y = noise(20_000, -10.0, 4);
    for kind in ReverbKind::ALL {
        for (on, blend) in [(false, 1.0), (true, 0.0)] {
            let settings = ReverbSettings {
                on,
                blend,
                ..kind.starting_point()
            };
            let mut verb = ChannelReverb::new(RATE, settings);
            assert!(run(&mut verb, &x, &y) == [x.clone(), y.clone()]);
        }
    }
}

#[test]
fn the_direct_sound_stays_and_blends_exactly() {
    let x = noise(30_000, 0.0, 3);
    for kind in ReverbKind::ALL {
        let with = |blend: f64| {
            let settings = ReverbSettings {
                blend,
                ..kind.starting_point()
            };
            run(&mut ChannelReverb::new(RATE, settings), &x, &x)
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
                assert!(rms_db(&rest) < -140.0, "{kind:?}: {}", rms_db(&rest));
            }
        }
    }
}

#[test]
fn the_predelay_is_exact() {
    for kind in ReverbKind::ALL {
        let x = noise(12_000, 0.0, 3);
        let late = ReverbSettings {
            predelay_ms: 50.0,
            ..wet(kind)
        };
        let now = run(&mut ChannelReverb::new(RATE, wet(kind)), &x, &x);
        let late = run(&mut ChannelReverb::new(RATE, late), &x, &x);
        for (now, late) in now.iter().zip(&late) {
            assert!(late[..2400].iter().all(|&x| x == 0.0));
            assert!(late[2400..] == now[..now.len() - 2400], "{kind:?}");
        }
    }
}

#[test]
fn the_low_cut_keeps_lows_out() {
    let settings = ReverbSettings {
        low_cut_hz: 400.0,
        ..wet(ReverbKind::Hall)
    };
    let x = tone(50.0, 0.0, 96_000);
    let [y, _] = run(&mut ChannelReverb::new(RATE, settings), &x, &x);
    assert!(rms_db(&y[48_000..]) < rms_db(&x) - 25.0);
}

#[test]
fn it_is_wide_and_keeps_left_on_the_left() {
    for kind in ReverbKind::ALL {
        let x = noise(96_000, -6.0, 3);
        let [l, r] = run(&mut ChannelReverb::new(RATE, wet(kind)), &x, &x);
        let product: f64 = l.iter().zip(&r).map(|(l, r)| f64::from(l * r)).sum();
        let alike = product / l.len() as f64 / (power(&l) * power(&r)).sqrt();
        let sides = rms_db(&l) - rms_db(&r);
        let silent = vec![0.0; x.len()];
        let [l, r] = run(&mut ChannelReverb::new(RATE, wet(kind)), &x, &silent);
        let lean = rms_db(&l) - rms_db(&r);
        println!("{kind:?}: {alike:.2} alike, sides {sides:+.2} dB; from the left {lean:+.1} dB");
        assert!(alike.abs() < 0.3 && sides.abs() < 1.0, "{kind:?}");
        assert!((0.0..12.0).contains(&lean), "{kind:?}: {lean}");
    }
}

/// Changes everything there is to change, every 1537 frames.
fn automated(x: &[f32], block: usize) -> Vec<f32> {
    let mut verb = ChannelReverb::new(RATE, ReverbSettings::default());
    let mut out = Vec::new();
    for (i, part) in x.chunks(1537).enumerate() {
        verb.set(ReverbSettings {
            on: i % 9 != 8,
            kind: ReverbKind::ALL[i / 2 % 4],
            decay_secs: [0.3, 8.0, 1.0][i % 3],
            predelay_ms: [0.0, 35.0, 120.0, 7.0][i % 4],
            damping_hz: [1000.0, 16_000.0][i % 2],
            low_cut_hz: [20.0, 1000.0, 200.0][i % 3],
            blend: [1.0, 0.1, 0.6, 0.0, 0.8][i % 5],
        });
        for part in part.chunks(block) {
            out.extend(run(&mut verb, part, part)[0].iter());
        }
    }
    out
}

#[test]
fn changes_do_not_depend_on_the_block_size_and_do_not_click() {
    let mut x = tone(300.0, -12.0, 96_000);
    for (i, x) in x.iter_mut().take(2400).enumerate() {
        *x *= (0.5 - 0.5 * (TAU * i as f64 / 4800.0).cos()) as f32;
    }
    let whole = automated(&x, 1537);
    for block in [1, 64, 500] {
        assert!(automated(&x, block) == whole, "blocks of {block}");
    }
    assert!(whole != x);
    let high = band(&whole, 6000.0, 20_000.0, RATE);
    let click = high.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    let click = 20.0 * click.log10();
    println!("{click:.1} dBFS above 6 kHz");
    assert!(click < -65.0, "{click} dBFS");
}

#[test]
fn another_kind_takes_over_while_the_last_rings_out() {
    let mut verb = ChannelReverb::new(RATE, wet(ReverbKind::Hall));
    let x = noise(48_000, -6.0, 3);
    run(&mut verb, &x, &x);
    verb.set(wet(ReverbKind::Room));
    let silent = vec![0.0; 24_000];
    let [y, _] = run(&mut verb, &silent, &silent);
    assert!(rms_db(&y[9600..14_400]) > -40.0);
}

#[test]
fn it_falls_silent_and_off_forgets() {
    let x = noise(9600, 0.0, 3);
    for kind in ReverbKind::ALL {
        let short = ReverbSettings {
            decay_secs: 0.3,
            ..wet(kind)
        };
        let mut verb = ChannelReverb::new(RATE, short);
        run(&mut verb, &x, &x);
        let silent = vec![0.0; 48_000 * 3];
        let [l, r] = run(&mut verb, &silent, &silent);
        let end = 48_000 * 2;
        assert!(
            l[end..].iter().chain(&r[end..]).all(|&x| x == 0.0),
            "{kind:?}"
        );

        let long = ReverbSettings {
            decay_secs: 9.0,
            ..wet(kind)
        };
        verb.set(long);
        run(&mut verb, &x, &x);
        verb.set(ReverbSettings { on: false, ..long });
        let [l, _] = run(&mut verb, &silent[..9600], &silent[..9600]);
        assert!(l[7200..].iter().all(|&x| x == 0.0));
        verb.set(long);
        let [l, r] = run(&mut verb, &silent[..9600], &silent[..9600]);
        assert!(l.iter().chain(&r).all(|&x| x == 0.0), "{kind:?}");
    }
}

#[test]
fn reset_starts_afresh() {
    let x = noise(9600, 0.0, 3);
    for kind in ReverbKind::ALL {
        let mut verb = ChannelReverb::new(RATE, wet(ReverbKind::Room));
        run(&mut verb, &x, &x);
        let settings = kind.starting_point();
        verb.set(settings);
        run(&mut verb, &x[..500], &x[..500]);
        verb.reset();
        let again = run(&mut verb, &x, &x);
        assert!(
            again == run(&mut ChannelReverb::new(RATE, settings), &x, &x),
            "{kind:?}"
        );
    }
}

#[test]
fn it_survives_anything() {
    let bad = ReverbSettings {
        decay_secs: f64::INFINITY,
        predelay_ms: f64::NAN,
        damping_hz: f64::NEG_INFINITY,
        low_cut_hz: f64::NAN,
        blend: f64::INFINITY,
        ..ReverbSettings::default()
    };
    let sane = ChannelReverb::new(RATE, bad).settings();
    assert_eq!(sane.decay_secs, REVERB_DECAY_SECS[1]);
    assert_eq!(sane.blend, REVERB_BLEND[1]);
    each_kind(|kind| {
        for rate in SampleRate::ALL {
            // The longest and brightest there is, driven as hard as possible.
            let settings = ReverbSettings {
                decay_secs: 10.0,
                damping_hz: 16_000.0,
                low_cut_hz: 20.0,
                ..wet(kind)
            };
            let mut verb = ChannelReverb::new(rate, settings);
            let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
            let [l, r] = run(&mut verb, &bad, &bad);
            assert!(l.iter().chain(&r).all(|x| x.is_finite()));
            verb.reset();
            let loud = noise(48_000, 0.0, 9);
            let [l, r] = run(&mut verb, &loud, &loud);
            let peak = l.iter().chain(&r).fold(0.0_f32, |p, x| p.max(x.abs()));
            assert!(peak < 8.0, "{kind:?} {rate:?}: {peak}");
        }
    });
}

/// `cargo test --release -p tonewood-dsp --test channel_reverb -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    for rate in [RATE, SampleRate::Hz96000] {
        for (kind, on) in ReverbKind::ALL
            .map(|kind| (kind, true))
            .into_iter()
            .chain([(ReverbKind::Hall, false)])
        {
            let settings = ReverbSettings {
                on,
                ..kind.starting_point()
            };
            let mut verb = ChannelReverb::new(rate, settings);
            let frames = rate.as_hz() as usize * 10;
            let mut audio = [noise(frames, 0.0, 3), noise(frames, 0.0, 4)];
            let start = std::time::Instant::now();
            let [l, r] = &mut audio;
            verb.process(l, r);
            let share = start.elapsed().as_secs_f64() * 10.0;
            println!("{rate:?} {kind:?} on: {on}: {share:.2}% of one core");
        }
    }
}
