//! The chorus, phaser and tremolo as their users hear them.

use std::f64::consts::{PI, TAU};

use tonewood_dsp::{
    ModKind, ModRate, Modulation, ModulationSettings, NoteFeel, NoteLength, SampleRate, MOD_BLEND,
    MOD_DEPTH, MOD_FEEDBACK, MOD_HZ,
};

const RATE: SampleRate = SampleRate::Hz48000;
const KINDS: [ModKind; 3] = [ModKind::Chorus, ModKind::Phaser, ModKind::Tremolo];
const EIGHTH: ModRate = ModRate::Note(NoteLength::Eighth, NoteFeel::Straight);

fn noise(frames: usize, peak: f64, mut state: u64) -> Vec<f32> {
    let next = |_| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (peak * ((state >> 11) as f64 / (1_u64 << 52) as f64 - 1.0)) as f32
    };
    (0..frames).map(next).collect()
}

/// Starts without a click.
fn tone(hz: f64, peak: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    (0..frames)
        .map(|i| {
            let start = 0.5 - 0.5 * (PI * (i as f64 / 2400.0).min(1.0)).cos();
            (peak * start * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32
        })
        .collect()
}

fn run(effect: &mut Modulation, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    effect.process(&mut l, &mut r);
    [l, r]
}

fn tremolo(rate: ModRate, depth: f64) -> ModulationSettings {
    ModulationSettings {
        rate,
        depth,
        ..ModulationSettings::of(ModKind::Tremolo)
    }
}

fn rms_db(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&x| f64::from(x).powi(2)).sum();
    10.0 * (sum / x.len() as f64).log10()
}

fn peak(x: &[f32]) -> f64 {
    f64::from(x.iter().fold(0.0_f32, |p, x| p.max(x.abs())))
}

/// Size and phase of one frequency.
fn at_hz(x: &[f32], hz: f64, rate: SampleRate) -> (f64, f64) {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &x) in x.iter().enumerate() {
        let phase = TAU * hz * i as f64 / rate.as_f64();
        re += f64::from(x) * phase.cos();
        im -= f64::from(x) * phase.sin();
    }
    (2.0 * re.hypot(im) / x.len() as f64, im.atan2(re))
}

#[test]
fn the_tremolo_goes_as_far_down_as_its_depth() {
    let ones = vec![1.0; 48_000];
    for depth in [0.0, 0.3, 1.0] {
        for shape in [0.0, 0.5, 1.0] {
            let settings = ModulationSettings {
                shape,
                ..tremolo(ModRate::Hz(4.0), depth)
            };
            let [y, r] = run(&mut Modulation::new(RATE, settings, 120.0), &ones, &ones);
            assert_eq!(y, r);
            // Tops at the start and every quarter of a second, bottoms between.
            for wave in 0..4 {
                let (top, bottom) = (y[12_000 * wave], y[12_000 * wave + 6000]);
                assert!((top - 1.0).abs() < 1.0e-6, "{depth} {shape}: {top}");
                let want = 1.0 - depth;
                assert!((f64::from(bottom) - want).abs() < 1.0e-6, "{bottom}");
            }
            // Never louder.
            assert!(y.iter().all(|&y| y <= 1.0));
        }
    }
}

#[test]
fn a_sharper_tremolo_is_nearly_on_and_off() {
    let ones = vec![1.0; 48_000];
    let between = [0.0, 1.0].map(|shape| {
        let settings = ModulationSettings {
            shape,
            ..tremolo(ModRate::Hz(4.0), 1.0)
        };
        let [y, _] = run(&mut Modulation::new(RATE, settings, 120.0), &ones, &ones);
        y.iter().filter(|&&y| (0.1..0.9).contains(&y)).count() as f64 / 48_000.0
    });
    println!("on its way {between:.2?} of the time");
    assert!(between[0] > 0.55 && between[1] < 0.12);
}

#[test]
fn the_tremolo_is_loudest_on_the_beat() {
    let ones = vec![1.0; 200_000];
    for rate in SampleRate::ALL {
        for (feel, quarters) in [
            (NoteFeel::Straight, 0.5),
            (NoteFeel::Dotted, 0.75),
            (NoteFeel::Triplet, 1.0 / 3.0),
        ] {
            let settings = tremolo(ModRate::Note(NoteLength::Eighth, feel), 1.0);
            // From the middle of the song: 0.1 of a quarter after a beat.
            let mut effect = Modulation::new(rate, settings, 97.3);
            effect.set_beat(12.1);
            let skip = 4800;
            let [y, _] = run(&mut effect, &ones, &ones);
            let frames = 60.0 / 97.3 * rate.as_f64();
            for wave in 0.. {
                let beat = (12.0 / quarters + f64::from(wave)) * quarters;
                let at = (beat - 12.1) * frames;
                if at < skip as f64 {
                    continue;
                }
                let (top, bottom) = (at.round(), (at + 0.5 * quarters * frames).round());
                if bottom as usize >= y.len() {
                    break;
                }
                assert!(y[top as usize] > 0.999_99, "{rate:?} {feel:?} beat {beat}");
                assert!(y[bottom as usize] < 0.000_01);
            }
        }
    }
}

/// The tempo goes from 90 to 150 while it plays; the wave stays on the beat.
#[test]
fn the_beat_is_kept_through_tempo_changes() {
    let mut effect = Modulation::new(RATE, tremolo(EIGHTH, 1.0), 90.0);
    let (mut beat, mut wrong) = (0.0_f64, 0.0_f64);
    for block in 0..2000 {
        let bpm = 90.0 + 0.03 * f64::from(block);
        effect.set_bpm(bpm);
        let [y, _] = run(&mut effect, &[1.0; 128], &[1.0; 128]);
        for y in y {
            let want = 0.5 + 0.5 * (TAU * beat / 0.5).cos();
            wrong = wrong.max((f64::from(y) - want).abs());
            beat += bpm / 60.0 / 48_000.0;
        }
    }
    // It glides after every new tempo.
    assert!(wrong < 1.0e-4, "{wrong}");
}

#[test]
fn width_sets_the_sides_apart() {
    let ones = vec![1.0; 24_000];
    let settings = ModulationSettings {
        width: 1.0,
        ..tremolo(ModRate::Hz(2.0), 1.0)
    };
    let [l, r] = run(&mut Modulation::new(RATE, settings, 120.0), &ones, &ones);
    // One is up as far as the other is down.
    assert!(l.iter().zip(&r).all(|(l, r)| (l + r - 1.0).abs() < 1.0e-6));
    assert!(l[0] > 0.999 && r[0] < 0.001);
}

/// Without depth the phaser stands still, and its notches are where four
/// stages at 800 Hz put them, at every rate.
#[test]
fn the_phaser_has_two_full_notches_and_never_gets_louder() {
    for rate in SampleRate::ALL {
        let sr = rate.as_f64();
        let corner = (PI * 800.0 / sr).tan();
        for feedback in [0.0, 0.6, 0.9] {
            let settings = ModulationSettings {
                depth: 0.0,
                feedback,
                ..ModulationSettings::of(ModKind::Phaser)
            };
            let mut x = vec![0.0_f32; 65_536];
            x[0] = 1.0;
            let [y, _] = run(&mut Modulation::new(rate, settings, 120.0), &x, &x);
            let gain = |hz: f64| 0.5 * y.len() as f64 * at_hz(&y, hz, rate).0;
            for eighth in [1.0, 3.0] {
                let hz = ((eighth * PI / 8.0).tan() * corner).atan() * sr / PI;
                assert!(gain(hz) < 1.0e-4, "{rate:?} {feedback}: {}", gain(hz));
            }
            // In the middle, at the bottom and at the top all is let through.
            for hz in [800.0, 1.0, sr / 2.0 - 10.0] {
                assert!((gain(hz) - 1.0).abs() < 0.01, "{hz} Hz: {}", gain(hz));
            }
            for step in 0..200 {
                let gain = gain(20.0 * 1.034_f64.powi(step));
                assert!(gain < 1.000_01, "{gain}");
            }
        }
    }
}

/// The most a tone's pitch is bent, in cents, from how its phase moves.
fn most_bent(x: &[f32], hz: f64) -> f64 {
    let phases: Vec<f64> = x
        .chunks_exact(480)
        .map(|part| at_hz(part, hz, RATE).1)
        .collect();
    let cents = phases.windows(2).map(|w| {
        let turned = w[1] - w[0];
        let turned = turned - TAU * (turned / TAU).round();
        1200.0 * (1.0 + turned / (TAU * hz * 0.01)).log2().abs()
    });
    cents.fold(0.0, f64::max)
}

#[test]
fn the_chorus_bends_the_pitch_by_no_more_than_it_says() {
    let hz = 1000.0;
    let x = tone(hz, 0.5, 480_000, RATE);
    for (rate, depth) in [(0.6, 1.0), (0.6, 0.5), (5.0, 1.0), (0.1, 1.0)] {
        let settings = ModulationSettings {
            rate: ModRate::Hz(rate),
            depth,
            blend: 1.0,
            ..ModulationSettings::of(ModKind::Chorus)
        };
        let [y, _] = run(&mut Modulation::new(RATE, settings, 120.0), &x, &x);
        let bend = most_bent(&y[4800..], hz);
        println!("{rate} Hz, depth {depth}: {bend:.1} cents");
        let quick = rate / 0.579;
        let want = depth * 25.0 * quick / f64::hypot(1.0, quick);
        assert!((bend - want).abs() < 0.06 * want + 0.1, "{bend} not {want}");
        // The voice itself stays as loud.
        assert!((rms_db(&y[4800..]) - rms_db(&x[4800..])).abs() < 0.05);
    }
}

/// Sudden changes make the voice hurry a little, but not warble.
#[test]
fn a_chorus_does_not_warble_when_it_changes() {
    let x = tone(1000.0, 0.5, 192_000, RATE);
    let slow = ModulationSettings {
        rate: ModRate::Hz(0.3),
        depth: 1.0,
        width: 0.0,
        blend: 1.0,
        ..ModulationSettings::of(ModKind::Chorus)
    };
    let quick = ModulationSettings {
        rate: ModRate::Hz(12.0),
        ..slow
    };
    let on_the_beat = ModulationSettings {
        rate: EIGHTH,
        ..slow
    };
    let flat = ModulationSettings { depth: 0.0, ..slow };
    let wide = ModulationSettings { width: 1.0, ..slow };
    for (name, from, to) in [
        ("quicker", slow, quick),
        ("slower", quick, slow),
        ("onto the beat", slow, on_the_beat),
        ("no depth", slow, flat),
        ("full width", slow, wide),
    ] {
        let mut worst = 0.0_f64;
        // At different places in the wave.
        for at in [48_000, 67_200, 86_400, 110_400] {
            let mut effect = Modulation::new(RATE, from, 120.0);
            let mut sides = run(&mut effect, &x[..at], &x[..at]);
            effect.set(to);
            for (side, more) in sides.iter_mut().zip(run(&mut effect, &x[at..], &x[at..])) {
                side.extend(more);
                worst = worst.max(most_bent(&side[4800..], 1000.0));
            }
        }
        println!("{name}: {worst:.0} cents");
        assert!(worst < 100.0, "{name}: {worst} cents");
    }
}

#[test]
fn off_or_blended_out_it_changes_nothing() {
    let (x, y) = (noise(60_000, 1.0, 3), noise(60_000, 0.3, 4));
    for kind in KINDS {
        for (on, blend) in [(false, 1.0), (true, 0.0)] {
            let settings = ModulationSettings {
                on,
                blend,
                depth: 1.0,
                ..ModulationSettings::of(kind)
            };
            let mut effect = Modulation::new(RATE, settings, 120.0);
            assert!(run(&mut effect, &x, &y) == [x.clone(), y.clone()]);
        }
    }
    // Nor does a tremolo without depth.
    let mut effect = Modulation::new(RATE, tremolo(EIGHTH, 0.0), 120.0);
    assert!(run(&mut effect, &x, &y) == [x, y]);
}

#[test]
fn the_direct_sound_stays_and_blends_exactly() {
    let x = noise(60_000, 1.0, 3);
    for kind in KINDS {
        let with = |blend: f64| {
            let settings = ModulationSettings {
                blend,
                ..ModulationSettings::of(kind)
            };
            run(&mut Modulation::new(RATE, settings, 120.0), &x, &x)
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

/// Differences taken four times leave little of a low tone, but a click.
fn click_db(x: &[f32]) -> f64 {
    let mut rest: Vec<f64> = x.iter().map(|&x| f64::from(x)).collect();
    for _ in 0..4 {
        rest = rest.windows(2).map(|w| (w[1] - w[0]) / 2.0).collect();
    }
    20.0 * rest.iter().fold(0.0_f64, |p, x| p.max(x.abs())).log10()
}

type KindAt = fn(usize) -> ModKind;

/// Changes everything there is to change, every 1537 frames.
fn automated(x: &[f32], block: usize, kind: KindAt) -> Vec<f32> {
    let mut effect = Modulation::new(RATE, ModulationSettings::of(kind(0)), 120.0);
    let mut out = Vec::new();
    for (i, part) in x.chunks(1537).enumerate() {
        effect.set(ModulationSettings {
            on: i % 11 != 10,
            kind: kind(i),
            rate: [ModRate::Hz(0.3), EIGHTH, ModRate::Hz(12.0)][i % 3],
            depth: [1.0, 0.0, 0.4, 0.9][i % 4],
            width: [0.0, 1.0, 0.3][i % 3],
            feedback: [0.0, 0.9][i % 2],
            shape: [0.0, 1.0, 0.5, 0.0, 0.8][i % 5],
            blend: [1.0, 0.1, 1.0, 0.6, 0.0, 0.8, 1.0][i % 7],
        });
        effect.set_bpm(100.0 + i as f64);
        if i % 6 == 5 {
            effect.set_beat(1.37 * i as f64);
        }
        for part in part.chunks(block) {
            let [l, r] = run(&mut effect, part, part);
            out.extend(l.iter().zip(&r).map(|(l, r)| 0.5 * l + 0.5 * r));
        }
    }
    out
}

#[test]
fn changes_do_not_depend_on_the_block_size_and_do_not_click() {
    let x = tone(300.0, 0.25, 192_000, RATE);
    let some: [(&str, KindAt); 4] = [
        ("chorus", |_| ModKind::Chorus),
        ("phaser", |_| ModKind::Phaser),
        ("tremolo", |_| ModKind::Tremolo),
        ("all", |i| KINDS[i / 5 % 3]),
    ];
    for (name, kind) in some {
        let whole = automated(&x, 1537, kind);
        for block in [1, 64, 500] {
            assert!(automated(&x, block, kind) == whole, "{name}: {block}");
        }
        assert!(whole != x);
        let click = click_db(&whole);
        println!("{name}: {click:.1} dBFS, {:.1} before", click_db(&x));
        assert!(click < -95.0, "{name}: {click} dBFS");
    }
}

/// Sudden changes of the depth, and one drawn as a curve.
#[test]
fn a_tremolos_depth_can_be_automated() {
    let x = tone(300.0, 0.25, 96_000, RATE);
    let mut jumping = Modulation::new(RATE, tremolo(EIGHTH, 0.0), 120.0);
    let mut y = Vec::new();
    for (i, part) in x.chunks(4801).enumerate() {
        jumping.set(tremolo(EIGHTH, [0.0, 1.0][i % 2]));
        y.extend(run(&mut jumping, part, part)[0].iter());
    }
    println!("{:.1} dBFS, {:.1} before", click_db(&y), click_db(&x));
    assert!(click_db(&y) < -75.0);

    // From 0 to 1 over the whole: the bottoms follow it.
    let mut rising = Modulation::new(RATE, tremolo(EIGHTH, 0.0), 120.0);
    let mut gains: Vec<f32> = Vec::new();
    for i in 0..96_000 {
        rising.set(tremolo(EIGHTH, i as f64 / 96_000.0));
        gains.extend(run(&mut rising, &[1.0], &[1.0])[0].iter());
    }
    for bottom in (6000..96_000).step_by(12_000) {
        let want = 1.0 - bottom as f64 / 96_000.0;
        let got = f64::from(gains[bottom]);
        // It is two time constants of 3 ms behind.
        assert!((got - want).abs() < 0.004, "{got} not {want}");
    }
}

#[test]
fn it_goes_quiet_and_off_forgets() {
    let x = noise(9600, 1.0, 3);
    let silent = vec![0.0; 96_000];
    for kind in KINDS {
        let settings = ModulationSettings {
            feedback: 0.9,
            depth: 1.0,
            blend: 1.0,
            ..ModulationSettings::of(kind)
        };
        let mut effect = Modulation::new(RATE, settings, 120.0);
        run(&mut effect, &x, &x);
        let [l, r] = run(&mut effect, &silent, &silent);
        let tail = (settings.tail_secs() * 48_000.0) as usize;
        let left = peak(&l[tail..]).max(peak(&r[tail..]));
        println!("{kind:?}: {left:.1e} after {tail} frames");
        assert!(left < 2.0e-4);
        assert!(l[90_000..].iter().chain(&r[90_000..]).all(|&x| x == 0.0));

        run(&mut effect, &x, &x);
        effect.set(ModulationSettings {
            on: false,
            ..settings
        });
        let [l, _] = run(&mut effect, &silent[..9600], &silent[..9600]);
        assert!(l[7200..].iter().all(|&x| x == 0.0));
        effect.set(settings);
        let [l, r] = run(&mut effect, &silent, &silent);
        assert!(l.iter().chain(&r).all(|&x| x == 0.0));
    }
}

/// After the change it is what it would have been from the start.
#[test]
fn another_kind_takes_over() {
    let x = noise(96_000, 1.0, 3);
    for (from, to) in [(0, 1), (1, 2), (2, 0)] {
        let synced = |kind: usize| ModulationSettings {
            rate: EIGHTH,
            ..ModulationSettings::of(KINDS[kind])
        };
        let mut effect = Modulation::new(RATE, synced(from), 120.0);
        run(&mut effect, &x[..9600], &x[..9600]);
        effect.set(synced(to));
        let [y, _] = run(&mut effect, &x[9600..], &x[9600..]);
        let [want, _] = run(&mut Modulation::new(RATE, synced(to), 120.0), &x, &x);
        let rest: Vec<f32> = y[24_000..]
            .iter()
            .zip(&want[33_600..])
            .map(|(a, b)| a - b)
            .collect();
        assert!(rms_db(&rest) < -100.0, "to {to}: {}", rms_db(&rest));
    }
}

#[test]
fn reset_starts_afresh() {
    let x = noise(24_000, 1.0, 3);
    for (from, to) in [(0, 1), (1, 2), (2, 0), (0, 0)] {
        let mut effect = Modulation::new(RATE, ModulationSettings::of(KINDS[from]), 90.0);
        effect.set_beat(7.7);
        run(&mut effect, &x, &x);
        let settings = ModulationSettings {
            rate: EIGHTH,
            ..ModulationSettings::of(KINDS[to])
        };
        effect.set(settings);
        effect.set_bpm(133.0);
        run(&mut effect, &x[..500], &x[..500]);
        effect.reset();
        let again = run(&mut effect, &x, &x);
        assert!(again == run(&mut Modulation::new(RATE, settings, 133.0), &x, &x));
    }
}

#[test]
fn it_survives_anything() {
    for kind in KINDS {
        let bad = ModulationSettings {
            on: true,
            kind,
            rate: ModRate::Hz(f64::INFINITY),
            depth: f64::INFINITY,
            width: f64::NAN,
            feedback: f64::INFINITY,
            shape: f64::NAN,
            blend: f64::INFINITY,
        };
        for rate in SampleRate::ALL {
            let mut effect = Modulation::new(rate, bad, f64::NAN);
            let sane = effect.settings();
            assert_eq!(sane.rate, ModRate::Hz(MOD_HZ[1]));
            assert_eq!(sane.depth, MOD_DEPTH[1]);
            assert_eq!(sane.feedback, MOD_FEEDBACK[1]);
            assert_eq!(sane.blend, MOD_BLEND[1]);
            for x in [f64::NAN, f64::INFINITY, 0.0, -1.0e9] {
                effect.set_bpm(x);
                effect.set_beat(x);
                run(&mut effect, &[1.0; 64], &[1.0; 64]);
            }
            let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
            let [l, r] = run(&mut effect, &bad.repeat(99), &bad.repeat(99));
            assert!(l.iter().chain(&r).all(|x| x.is_finite()));
            effect.reset();
            let loud = noise(96_000, 1.0, 9);
            let [l, r] = run(&mut effect, &loud, &loud);
            let peak = peak(&l).max(peak(&r));
            assert!(peak < 3.0, "{kind:?} {rate:?}: {peak}");
        }
    }
}

/// `cargo test --release -p tonewood-dsp --test modulation -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    for rate in [RATE, SampleRate::Hz96000] {
        for kind in KINDS {
            for on in [true, false] {
                let settings = ModulationSettings {
                    on,
                    ..ModulationSettings::of(kind)
                };
                let mut effect = Modulation::new(rate, settings, 120.0);
                let frames = rate.as_hz() as usize * 10;
                let mut audio = [noise(frames, 1.0, 3), noise(frames, 1.0, 4)];
                let start = std::time::Instant::now();
                let [l, r] = &mut audio;
                effect.process(l, r);
                let share = start.elapsed().as_secs_f64() * 10.0;
                println!("{kind:?} {rate:?} on: {on}: {share:.2}% of one core");
            }
        }
    }
}
