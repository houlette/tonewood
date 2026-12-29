//! The transient shaper as its users hear it.

use std::f64::consts::TAU;

use tonewood_dsp::{
    Band, BandKind, ParametricEq, SampleRate, Shaping, TransientShaper, SHAPER_ATTACK_DB,
    SHAPER_SUSTAIN_MS,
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

/// A drum: a tone that starts at its top and falls to 37% every `ring` seconds.
fn drum(hz: f64, db: f64, ring: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| {
            let secs = i as f64 / RATE.as_f64();
            (level(db) * (-secs / ring).exp() * (TAU * hz * secs).cos()) as f32
        })
        .collect()
}

fn scaled(x: &[f32], gain: f32) -> Vec<f32> {
    x.iter().map(|x| x * gain).collect()
}

fn run(shaper: &mut TransientShaper, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    shaper.process(&mut l, &mut r);
    [l, r]
}

/// The gain in dB after each frame.
fn gains(shaper: &mut TransientShaper, x: &[f32]) -> Vec<f64> {
    x.iter()
        .map(|&x| {
            shaper.process(&mut [x], &mut [x]);
            shaper.gain_db()
        })
        .collect()
}

fn rms_db(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&x| f64::from(x).powi(2)).sum();
    10.0 * (sum / x.len() as f64).log10()
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |p, x| p.max(x.abs()))
}

const HARD: Shaping = Shaping {
    on: true,
    attack_db: 9.0,
    sustain_db: -12.0,
    attack_ms: 20.0,
    sustain_ms: 300.0,
    output_db: 0.0,
};

#[test]
fn a_front_fades_as_fast_as_it_says() {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for attack_db in [-24.0, -6.0, 12.0, 24.0] {
            for attack_ms in [1.0, 20.0, 200.0] {
                let settings = Shaping {
                    attack_db,
                    attack_ms,
                    ..Shaping::default()
                };
                // A level that jumps up from silence and stays.
                let x = vec![0.5; rate.as_hz() as usize];
                let got = gains(&mut TransientShaper::new(rate, settings), &x);
                for (i, got) in got.iter().enumerate() {
                    let ms = i as f64 * 1000.0 / rate.as_f64();
                    let want = attack_db * (-ms / attack_ms).exp();
                    worst = worst.max((got - want).abs());
                }
                assert!(got[got.len() - 1].abs() < 0.2, "{rate:?}, {attack_ms} ms");
            }
        }
    }
    println!("fronts within {worst:.3} dB");
    // The frame of the jump itself has already faded by one frame.
    assert!(worst < 0.55, "{worst} dB");
}

#[test]
fn a_tail_follows_the_curve() {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for sustain_db in [-24.0, 12.0] {
            for (down_db, sustain_ms) in [(6.0, 300.0), (20.0, 300.0), (20.0, 3000.0)] {
                let settings = Shaping {
                    sustain_db,
                    sustain_ms,
                    ..Shaping::default()
                };
                let mut shaper = TransientShaper::new(rate, settings);
                let second = rate.as_hz() as usize;
                gains(&mut shaper, &vec![0.5; second]);
                // The level drops, and what it is compared with falls to it.
                let low = (0.5 * level(-down_db)) as f32;
                let got = gains(&mut shaper, &vec![low; second]);
                // It hears the drop only once the peaks from before it are more
                // than 11 to 13 ms old, and then takes some 3 ms to settle.
                for (i, got) in got.iter().enumerate().skip(second / 20) {
                    let after = |late: f64| {
                        let secs = i as f64 / rate.as_f64() - late;
                        let ratio = level(-down_db) * (secs * 1000.0 / sustain_ms).exp();
                        sustain_db * (1.0 - ratio.min(1.0))
                    };
                    let (a, b) = (after(0.0105), after(0.0145));
                    let off = (a.min(b) - got).max(got - a.max(b));
                    worst = worst.max(off);
                }
            }
        }
    }
    println!("tails within {worst:.4} dB");
    assert!(worst < 0.01, "{worst} dB");
}

#[test]
fn a_steady_sound_stays_as_it_is() {
    for rate in SampleRate::ALL {
        for hz in [40.0, 50.0, 1000.0, 12_000.0] {
            for sign in [1.0, -1.0] {
                let settings = Shaping {
                    attack_db: 12.0 * sign,
                    sustain_db: 12.0 * sign,
                    ..Shaping::default()
                };
                let second = rate.as_hz() as usize;
                let x = tone(hz, -10.0, 2 * second, rate);
                let mut shaper = TransientShaper::new(rate, settings);
                run(&mut shaper, &x[..second], &x[..second]);
                let most = gains(&mut shaper, &x[second..])
                    .iter()
                    .fold(0.0_f64, |p, x| p.max(x.abs()));
                assert!(most < 0.05, "{rate:?}, {hz} Hz: moves by {most} dB");
            }
        }
        // One whose peaks are all alike stays bit for bit.
        let flat: Vec<f32> = (0..96_000).map(|i| [0.3, -0.3][i / 100 % 2]).collect();
        let mut shaper = TransientShaper::new(rate, HARD);
        // The front has to fade to nothing first.
        run(&mut shaper, &flat, &flat);
        assert!(run(&mut shaper, &flat, &flat)[0] == flat, "{rate:?}");
    }
}

#[test]
fn off_or_at_zero_it_changes_nothing() {
    let x = drum(180.0, -6.0, 0.05, 24_000).repeat(2);
    for rate in SampleRate::ALL {
        for settings in [Shaping::default(), Shaping { on: false, ..HARD }] {
            let mut shaper = TransientShaper::new(rate, settings);
            assert!(run(&mut shaper, &x, &x) == [x.clone(), x.clone()]);
        }
    }
}

#[test]
fn hits_get_harder_or_softer_and_tails_longer_or_shorter() {
    let x = drum(180.0, -12.0, 0.08, 24_000).repeat(4);
    let last = 72_000;
    // The first 5 ms of the last hit, and 100 to 300 ms after it.
    let parts = [last..last + 240, last + 4800..last + 14_400];
    let change = |attack_db, sustain_db| {
        let settings = Shaping {
            attack_db,
            sustain_db,
            ..Shaping::default()
        };
        let [y, _] = run(&mut TransientShaper::new(RATE, settings), &x, &x);
        parts
            .clone()
            .map(|part| rms_db(&y[part.clone()]) - rms_db(&x[part]))
    };
    for db in [-12.0, 12.0] {
        let [front, tail] = change(db, 0.0);
        println!("attack {db}: front {front:.1} dB, tail {tail:.2} dB");
        assert!(front / db > 0.8 && tail.abs() < 0.1);
        let [front, tail] = change(0.0, db);
        println!("sustain {db}: front {front:.2} dB, tail {tail:.1} dB");
        assert!(front.abs() < 0.1 && tail / db > 0.6);
    }
}

#[test]
fn quiet_hits_are_shaped_like_loud_ones() {
    let loud = drum(180.0, 0.0, 0.05, 24_000).repeat(3);
    let whole = gains(&mut TransientShaper::new(RATE, HARD), &loud);
    let quiet = gains(&mut TransientShaper::new(RATE, HARD), &scaled(&loud, 0.01));
    // Compare while the quiet ones are well above silence.
    for (i, (a, b)) in whole.iter().zip(&quiet).enumerate() {
        assert!(i % 24_000 > 9600 || (a - b).abs() < 0.05, "{i}: {a}, {b}");
    }
}

#[test]
fn the_first_sample_of_a_hit_is_shaped() {
    let mut shaper = TransientShaper::new(RATE, HARD);
    run(&mut shaper, &[0.0; 4800], &[0.0; 4800]);
    let x = drum(180.0, -12.0, 0.05, 4800);
    let [y, _] = run(&mut shaper, &x, &x);
    let first = 20.0 * f64::from(y[0] / x[0]).log10();
    assert!((first - HARD.attack_db).abs() < 0.02, "{first} dB");
}

#[test]
fn both_sides_share_one_gain() {
    let loud = drum(180.0, -12.0, 0.05, 48_000);
    let soft = scaled(&loud, 0.01);
    let [l, r] = run(&mut TransientShaper::new(RATE, HARD), &soft, &loud);
    assert!(r != loud);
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
    let mut shaper = TransientShaper::new(RATE, Shaping::default());
    let mut out = Vec::new();
    for (i, part) in x.chunks(1537).enumerate() {
        shaper.set(Shaping {
            on: i % 5 != 4,
            attack_db: [24.0, -24.0, 0.0][i % 3],
            sustain_db: [-24.0, 24.0][i % 2],
            // Slow enough for a front itself not to be the click.
            attack_ms: [10.0, 200.0, 20.0][i / 2 % 3],
            sustain_ms: [3000.0, 20.0][i / 3 % 2],
            output_db: [0.0, -12.0, 6.0][i / 2 % 3],
        });
        for part in part.chunks(block) {
            out.extend(run(&mut shaper, part, part)[0].iter());
        }
    }
    out
}

#[test]
fn changes_do_not_depend_on_the_block_size_and_do_not_click() {
    // Swells and fades, so that there are fronts and tails all the time.
    let x: Vec<f32> = tone(300.0, -24.0, 96_000, RATE)
        .iter()
        .enumerate()
        .map(|(i, x)| x * level(9.0 * (TAU * 5.0 * i as f64 / 48_000.0).sin()) as f32)
        .collect();
    let whole = automated(&x, 1537);
    for block in [1, 64, 500] {
        assert!(automated(&x, block) == whole, "blocks of {block}");
    }
    assert!(whole != x);
    let above_8k = |y: Vec<f32>| 20.0 * peak(&high_passed(y, 8000.0)[2400..]).log10();
    // Following each swell so closely has overtones of its own, the most at
    // the highest attack. Changing the settings may not add to them.
    let still = [6.0, 24.0].map(|attack_db| {
        let settings = Shaping {
            attack_db,
            sustain_db: -24.0,
            attack_ms: 10.0,
            sustain_ms: 3000.0,
            ..HARD
        };
        above_8k(run(&mut TransientShaper::new(RATE, settings), &x, &x)[0].clone())
    });
    let changing = above_8k(whole);
    println!("above 8 kHz: {still:.1?} dBFS set to 6 and 24 dB, {changing:.1} dBFS changing");
    assert!(still[0] < -64.0 && still[1] < -58.0 && changing < still[1]);
}

/// The gain itself must not add a buzz while a low drum dies away.
#[test]
fn a_tail_does_not_buzz() {
    for hz in [45.0, 180.0] {
        let x = drum(hz, -12.0, 0.1, 48_000);
        let settings = Shaping {
            sustain_db: 12.0,
            ..Shaping::default()
        };
        let [y, _] = run(&mut TransientShaper::new(RATE, settings), &x, &x);
        // From 50 ms on, when the start itself is long over.
        let buzz = 20.0 * peak(&high_passed(y.clone(), 4000.0)[2400..]).log10();
        println!("{hz} Hz: {buzz:.1} dBFS above 4 kHz");
        assert!(buzz < -70.0, "{hz} Hz: {buzz} dBFS");
    }
}

#[test]
fn reset_starts_afresh() {
    let x = drum(180.0, -6.0, 0.05, 20_000);
    let mut shaper = TransientShaper::new(RATE, Shaping::default());
    run(&mut shaper, &x, &x);
    shaper.set(HARD);
    shaper.reset();
    let again = run(&mut shaper, &x, &x);
    assert!(again == run(&mut TransientShaper::new(RATE, HARD), &x, &x));
}

#[test]
fn it_survives_anything() {
    let mut shaper = TransientShaper::new(
        RATE,
        Shaping {
            on: true,
            attack_db: f64::INFINITY,
            sustain_db: f64::NAN,
            attack_ms: f64::NEG_INFINITY,
            sustain_ms: f64::INFINITY,
            output_db: 1.0e9,
        },
    );
    assert_eq!(shaper.settings().attack_db, SHAPER_ATTACK_DB[1]);
    assert_eq!(shaper.settings().sustain_db, 0.0);
    assert_eq!(shaper.settings().sustain_ms, SHAPER_SUSTAIN_MS[1]);
    let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
    let [l, r] = run(&mut shaper, &bad, &bad);
    assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    // And works on as if nothing had happened, once that is forgotten.
    shaper.set(HARD);
    // To a whole number of the pieces of time that it measures peaks in.
    let rest = [0.0; 86 * 5600 - 6];
    run(&mut shaper, &rest, &rest);
    let x = drum(180.0, -10.0, 0.05, 48_000);
    let fresh = run(&mut TransientShaper::new(RATE, HARD), &x, &x);
    assert!(run(&mut shaper, &x, &x) == fresh);
}

/// `cargo test --release -p tonewood-dsp --test transient -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    let hits = drum(180.0, -6.0, 0.05, 24_000).repeat(20);
    for on in [true, false] {
        let mut shaper = TransientShaper::new(RATE, Shaping { on, ..HARD });
        let mut audio = [hits.clone(), hits.clone()];
        let start = std::time::Instant::now();
        let [l, r] = &mut audio;
        shaper.process(l, r);
        let share = start.elapsed().as_secs_f64() * 10.0;
        println!("on: {on}: {share:.2}% of one core");
    }
}
