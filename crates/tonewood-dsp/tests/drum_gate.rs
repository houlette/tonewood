//! The drum gate and expander as its users hear it.

use std::f64::consts::TAU;

use tonewood_dsp::{
    Band, BandKind, DrumGate, Gating, ParametricEq, SampleRate, GATE_MOST_DB, GATE_RATIO,
};

const RATE: SampleRate = SampleRate::Hz48000;

fn level(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}

fn tone(hz: f64, db: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    (0..frames)
        .map(|i| (level(db) * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

/// A drum that rings: a tone that starts at its top and falls by 60 dB in
/// `ring` seconds.
fn drum(hz: f64, db: f64, ring: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| {
            let secs = i as f64 / RATE.as_f64();
            (level(db - 60.0 * secs / ring) * (TAU * hz * secs).cos()) as f32
        })
        .collect()
}

fn add(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b).map(|(a, b)| a + b).collect()
}

fn run(gate: &mut DrumGate, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    gate.process(&mut l, &mut r);
    [l, r]
}

fn rms_db(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&x| f64::from(x).powi(2)).sum();
    10.0 * (sum / x.len() as f64).log10()
}

/// How often it closes while this plays.
fn closings(gate: &mut DrumGate, x: &[f32]) -> usize {
    let mut was = gate.is_open();
    x.iter()
        .filter(|&&x| {
            gate.process(&mut [x], &mut [x]);
            let closed = was && !gate.is_open();
            was = gate.is_open();
            closed
        })
        .count()
}

#[test]
fn steady_levels_follow_the_curve() {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for ratio in [1.0, 1.5, 3.0, 100.0] {
            for hz in [50.0, 1000.0] {
                for db in [-70.0, -45.0, -36.0, -31.0, -29.0, -10.0, 0.0] {
                    let settings = Gating {
                        ratio,
                        most_db: 30.0,
                        ..Gating::default()
                    };
                    let x = tone(hz, db, 2 * rate.as_hz() as usize, rate);
                    let [y, _] = run(&mut DrumGate::new(rate, settings), &x, &x);
                    let half = x.len() / 2;
                    let got = rms_db(&x[half..]) - rms_db(&y[half..]);
                    // Per dB of level: a steep ratio multiplies what the cuts
                    // of the key take off it.
                    let error = (got - settings.reduction_db(db)).abs() / (ratio - 1.0).max(1.0);
                    worst = worst.max(error);
                    assert!(
                        error < 0.1,
                        "{rate:?}, {ratio}:1, {hz} Hz at {db} dB: {got} dB down"
                    );
                }
            }
        }
    }
    println!("levels within {worst:.4} dB");
}

#[test]
fn the_curve_starts_at_the_threshold_and_stops_at_the_most() {
    let c = Gating {
        ratio: 3.0,
        ..Gating::default()
    };
    assert_eq!(c.reduction_db(c.threshold_db), 0.0);
    assert!((c.reduction_db(c.threshold_db - 5.0) - 10.0).abs() < 1.0e-12);
    assert_eq!(c.reduction_db(-200.0), c.most_db);
    assert_eq!(Gating { on: false, ..c }.reduction_db(-200.0), 0.0);
}

#[test]
fn open_or_off_it_changes_nothing() {
    for rate in SampleRate::ALL {
        let loud = tone(100.0, -10.0, 48_000, rate);
        let mut gate = DrumGate::new(rate, Gating::default());
        let [y, _] = run(&mut gate, &loud, &loud);
        // Opening takes a moment, as it starts out closed.
        assert!(y[1000..] == loud[1000..], "{rate:?}");
        let quiet = tone(100.0, -60.0, 48_000, rate);
        for listen in [false, true] {
            let off = Gating {
                on: false,
                listen,
                ..Gating::default()
            };
            let mut gate = DrumGate::new(rate, off);
            assert!(gate.is_open());
            assert!(run(&mut gate, &quiet, &quiet) == [quiet.clone(), quiet.clone()]);
        }
    }
}

#[test]
fn hits_pass_and_the_bleed_between_them_does_not() {
    let bleed = tone(3000.0, -45.0, 24_000, RATE);
    let hit = add(&drum(180.0, -6.0, 0.3, 24_000), &bleed);
    let x = [bleed, hit.clone(), hit].concat();
    let [y, _] = run(&mut DrumGate::new(RATE, Gating::default()), &x, &x);
    // Before the first hit it is closed, during a hit it is open, and before
    // the next it is closed again but for the last of the release.
    let change = |range: std::ops::Range<usize>| rms_db(&y[range.clone()]) - rms_db(&x[range]);
    let [before, during, after] = [0..24_000, 24_000..28_000, 47_000..48_000].map(change);
    println!("before {before:.1} dB, during {during:.3} dB, after {after:.1} dB");
    assert!((before + 40.0).abs() < 0.1);
    assert!(during.abs() < 0.1);
    assert!(after < -30.0);
}

/// The hardest case: the hit starts at its very top.
#[test]
fn the_front_of_a_hit_loses_little() {
    for (attack_ms, at_most) in [(0.02, 0.2), (0.1, 0.7), (1.0, 6.0)] {
        let settings = Gating {
            attack_ms,
            ..Gating::default()
        };
        let mut gate = DrumGate::new(RATE, settings);
        run(&mut gate, &[0.0; 4800], &[0.0; 4800]);
        let x = drum(180.0, -6.0, 0.3, 4800);
        let [y, _] = run(&mut gate, &x, &x);
        let peak = |x: &[f32]| x.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
        let lost = 20.0 * f64::from(peak(&x) / peak(&y)).log10();
        let open = x.iter().zip(&y).position(|(x, y)| y / x > 0.708);
        println!("attack {attack_ms} ms: peak {lost:.2} dB lower, within 3 dB after {open:?}");
        assert!((0.0..at_most).contains(&lost), "{lost} dB");
    }
}

#[test]
fn a_ringing_drum_closes_it_once() {
    for hz in [40.0, 55.0, 180.0, 1000.0] {
        for hold_ms in [0.0, 50.0] {
            let settings = Gating {
                hold_ms,
                hysteresis_db: 0.0,
                ..Gating::default()
            };
            // Slow enough to spend a long time around the threshold.
            let ring = drum(hz, -10.0, 2.0, 96_000);
            let mut gate = DrumGate::new(RATE, settings);
            assert_eq!(closings(&mut gate, &ring), 1, "{hz} Hz, hold {hold_ms}");
        }
    }
    // One that swells and fades around the threshold needs the hysteresis.
    let swell: Vec<f32> = tone(200.0, -31.0, 96_000, RATE)
        .iter()
        .enumerate()
        .map(|(i, x)| x * level(3.0 * (TAU * 4.0 * i as f64 / 48_000.0).sin()) as f32)
        .collect();
    let count = |hysteresis_db| {
        let settings = Gating {
            hysteresis_db,
            hold_ms: 0.0,
            ..Gating::default()
        };
        closings(&mut DrumGate::new(RATE, settings), &swell)
    };
    assert_eq!(count(0.0), 8);
    assert_eq!(count(6.0), 0);
}

#[test]
fn hold_and_release_take_as_long_as_they_say() {
    for rate in SampleRate::ALL {
        for (hold_ms, release_ms) in [(0.0, 20.0), (50.0, 100.0), (400.0, 1000.0)] {
            let settings = Gating {
                hold_ms,
                release_ms,
                ..Gating::default()
            };
            let mut gate = DrumGate::new(rate, settings);
            let x = tone(1000.0, 0.0, 9600, rate);
            run(&mut gate, &x, &x);
            let mut until = |down: f64| {
                let mut frames = 0;
                while gate.reduction_db() > -down {
                    gate.process(&mut [0.0], &mut [0.0]);
                    frames += 1;
                }
                f64::from(frames) * 1000.0 / rate.as_f64()
            };
            let held = until(1.0e-9);
            assert!(
                (hold_ms + 12.0..hold_ms + 15.0).contains(&held),
                "{rate:?}: held {held} ms"
            );
            let fell = until(settings.most_db * (1.0 - (-1.0_f64).exp()));
            assert!((fell - release_ms).abs() < 0.2, "{rate:?}: {fell} ms");
        }
    }
}

#[test]
fn it_listens_only_between_the_two_cuts() {
    let settings = Gating {
        key_low_cut_hz: 100.0,
        key_high_cut_hz: 800.0,
        ..Gating::default()
    };
    // As loud as each other, but only the snare may open it.
    for (hz, opens) in [(25.0, false), (250.0, true), (8000.0, false)] {
        let mut gate = DrumGate::new(RATE, settings);
        let mut x = tone(hz, -14.0, 48_000, RATE);
        // Let it swell, as a sudden start has a bit of everything.
        for (i, x) in x.iter_mut().take(4800).enumerate() {
            *x *= i as f32 / 4800.0;
        }
        let [y, _] = run(&mut gate, &x, &x);
        assert_eq!(gate.is_open(), opens, "{hz} Hz");
        // What comes through is never filtered.
        assert!(!opens || y[24_000..] == x[24_000..]);
    }
    // And `listen` plays just that, whether open or not.
    for db in [-60.0, -6.0] {
        let listen = Gating {
            listen: true,
            ..settings
        };
        let heard = [283.0, 8000.0].map(|hz| {
            let x = tone(hz, db, 48_000, RATE);
            let [y, _] = run(&mut DrumGate::new(RATE, listen), &x, &x);
            rms_db(&y[24_000..]) - rms_db(&x[24_000..])
        });
        assert!(heard[0].abs() < 0.3 && heard[1] < -38.0, "{heard:?}");
    }
}

#[test]
fn both_sides_open_and_close_together() {
    let loud = drum(180.0, -6.0, 0.3, 48_000);
    let soft: Vec<f32> = loud.iter().map(|x| x * 0.01).collect();
    let mut gate = DrumGate::new(RATE, Gating::default());
    let [l, r] = run(&mut gate, &soft, &loud);
    assert!(gate.reduction_db() < -39.0);
    for (l, r) in l.iter().zip(&r) {
        assert!((l - r * 0.01).abs() < 1.0e-8);
    }
}

fn high_passed(mut x: Vec<f32>, hz: f64) -> Vec<f32> {
    let mut eq = ParametricEq::new(RATE);
    eq.set_band(0, Band::new(BandKind::LowCut { slope: 96 }, hz, 0.0, 0.707));
    eq.reset();
    let mut other = x.clone();
    eq.process(&mut x, &mut other);
    x
}

/// Changes everything there is to change, every 1537 frames.
fn automated(x: &[f32], block: usize) -> Vec<f32> {
    let mut gate = DrumGate::new(RATE, Gating::default());
    let mut out = Vec::new();
    for (i, part) in x.chunks(1537).enumerate() {
        gate.set(Gating {
            on: i % 5 != 4,
            threshold_db: [-30.0, -5.0][i % 2],
            hysteresis_db: [0.0, 12.0, 3.0][i % 3],
            ratio: [2.0, 100.0, 1.0, 5.0][i % 4],
            most_db: [90.0, 6.0, 20.0][i / 2 % 3],
            // Slow enough for its own movement not to be the click.
            attack_ms: [10.0, 30.0][i / 3 % 2],
            hold_ms: [0.0, 10.0][i / 2 % 2],
            release_ms: [30.0, 300.0][i / 4 % 2],
            key_low_cut_hz: [10.0, 1000.0, 60.0][i / 2 % 3],
            key_high_cut_hz: [20_000.0, 200.0][i / 3 % 2],
            listen: i % 7 == 6,
        });
        for part in part.chunks(block) {
            out.extend(run(&mut gate, part, part)[0].iter());
        }
    }
    out
}

#[test]
fn changes_do_not_depend_on_the_block_size_and_do_not_click() {
    let x = tone(300.0, -12.0, 96_000, RATE);
    let whole = automated(&x, 1537);
    for block in [1, 64, 500] {
        assert!(automated(&x, block) == whole, "blocks of {block}");
    }
    assert!(whole != x);
    let high = high_passed(whole, 8000.0);
    let click = high[2400..].iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    let click = 20.0 * click.log10();
    println!("{click:.1} dBFS above 8 kHz");
    assert!(click < -65.0, "{click} dBFS");
}

#[test]
fn reset_starts_afresh() {
    let x = drum(180.0, -6.0, 0.3, 20_000);
    let settings = Gating {
        threshold_db: -20.0,
        key_high_cut_hz: 1000.0,
        ..Gating::default()
    };
    let mut gate = DrumGate::new(RATE, Gating::default());
    run(&mut gate, &x, &x);
    gate.set(settings);
    gate.reset();
    let again = run(&mut gate, &x, &x);
    assert!(again == run(&mut DrumGate::new(RATE, settings), &x, &x));
}

#[test]
fn it_survives_anything() {
    let mut gate = DrumGate::new(
        RATE,
        Gating {
            threshold_db: f64::NAN,
            ratio: f64::INFINITY,
            most_db: f64::INFINITY,
            attack_ms: f64::NEG_INFINITY,
            hold_ms: f64::NAN,
            release_ms: f64::NAN,
            key_low_cut_hz: f64::INFINITY,
            key_high_cut_hz: 0.0,
            ..Gating::default()
        },
    );
    assert_eq!(gate.settings().most_db, GATE_MOST_DB[1]);
    assert_eq!(gate.settings().ratio, GATE_RATIO[1]);
    let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
    let [l, r] = run(&mut gate, &bad, &bad);
    assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    // And works on as if nothing had happened.
    gate.set(Gating::default());
    run(&mut gate, &[0.0; 96_000], &[0.0; 96_000]);
    assert!(!gate.is_open());
    let x = tone(100.0, -10.0, 48_000, RATE);
    assert!(run(&mut gate, &x, &x)[0][1000..] == x[1000..]);
}

/// `cargo test --release -p tonewood-dsp --test drum_gate -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    let hits = drum(180.0, -6.0, 0.3, 24_000).repeat(20);
    for on in [true, false] {
        let mut gate = DrumGate::new(
            RATE,
            Gating {
                on,
                ..Gating::default()
            },
        );
        let mut audio = [hits.clone(), hits.clone()];
        let start = std::time::Instant::now();
        let [l, r] = &mut audio;
        gate.process(l, r);
        let share = start.elapsed().as_secs_f64() * 10.0;
        println!("on: {on}: {share:.2}% of one core");
    }
}
