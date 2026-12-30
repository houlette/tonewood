//! The gain, trim and polarity utility as its users hear it.

use std::f64::consts::TAU;

use tonewood_dsp::{Gain, GainSettings, SampleRate, GAIN_DB, GAIN_TRIM_DB};

const RATE: SampleRate = SampleRate::Hz48000;
const PLAIN: GainSettings = GainSettings {
    on: true,
    gain_db: 0.0,
    trim_db: [0.0; 2],
    invert: [false; 2],
};

fn tone(hz: f64, height: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (height * (TAU * hz * i as f64 / RATE.as_f64()).sin()) as f32)
        .collect()
}

fn run(gain: &mut Gain, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    gain.process(&mut l, &mut r);
    [l, r]
}

fn bits(x: &[f32]) -> Vec<u32> {
    x.iter().map(|x| x.to_bits()).collect()
}

fn negative(x: &[f32]) -> Vec<f32> {
    x.iter().map(|x| -x).collect()
}

/// The highest peak of the fourth difference: little of a low tone, but a click.
fn click_db(x: &[f32]) -> f64 {
    let mut rest: Vec<f64> = x.iter().map(|&x| f64::from(x)).collect();
    for _ in 0..4 {
        rest = rest.windows(2).map(|w| (w[1] - w[0]) / 2.0).collect();
    }
    20.0 * rest.iter().fold(0.0_f64, |p, x| p.max(x.abs())).log10()
}

#[test]
fn the_default_and_off_change_no_bit() {
    let mut x = tone(997.0, 0.7, 4800);
    x.extend([0.0, -0.0, f32::MAX, f32::MIN, 1.0e-40]);
    let off = GainSettings {
        on: false,
        gain_db: 12.0,
        trim_db: [3.0, -3.0],
        invert: [true, false],
    };
    assert_eq!(GainSettings::default(), PLAIN);
    for settings in [PLAIN, off] {
        let [l, r] = run(&mut Gain::new(RATE, settings), &x, &negative(&x));
        assert_eq!(bits(&l), bits(&x));
        assert_eq!(bits(&r), bits(&negative(&x)));
    }
}

#[test]
fn gain_and_trims_add_up_on_each_side() {
    let x = tone(997.0, 0.1, 4800);
    let settings = GainSettings {
        gain_db: 6.0,
        trim_db: [1.5, -4.0],
        ..PLAIN
    };
    let sides = run(&mut Gain::new(RATE, settings), &x, &x);
    for (y, db) in sides.iter().zip([7.5, 2.0]) {
        let want = 10.0_f64.powf(db / 20.0);
        for (x, y) in x.iter().zip(y) {
            assert!((f64::from(*y) - f64::from(*x) * want).abs() < 1.0e-7);
        }
    }
}

#[test]
fn a_flipped_side_is_the_exact_negative() {
    let x = tone(997.0, 0.7, 4800);
    for invert in [[true, false], [false, true], [true, true]] {
        let sides = run(
            &mut Gain::new(RATE, GainSettings { invert, ..PLAIN }),
            &x,
            &x,
        );
        for (y, flipped) in sides.iter().zip(invert) {
            assert!(*y == if flipped { negative(&x) } else { x.clone() });
        }
    }
}

#[test]
fn a_change_arrives_exactly() {
    let x = tone(997.0, 0.7, 9600);
    let mut gain = Gain::new(RATE, PLAIN);
    let loud = GainSettings {
        gain_db: 24.0,
        trim_db: [12.0, -12.0],
        invert: [true, false],
        ..PLAIN
    };
    gain.set(loud);
    let gliding = run(&mut gain, &x, &x);
    let there = run(&mut Gain::new(RATE, loud), &x, &x);
    // Not at once, but within 100 ms.
    assert!(gliding[0][..480] != there[0][..480]);
    assert!(gliding[0][4800..] == there[0][4800..]);
    assert!(gliding[1][4800..] == there[1][4800..]);
    gain.set(PLAIN);
    run(&mut gain, &x, &x);
    let [l, r] = run(&mut gain, &x, &x);
    assert!(l == x && r == x);
}

/// Changes everything there is to change, every 1537 frames.
fn automated(x: &[f32], block: usize) -> [Vec<f32>; 2] {
    let mut gain = Gain::new(RATE, PLAIN);
    let mut out = [Vec::new(), Vec::new()];
    for (i, part) in x.chunks(1537).enumerate() {
        gain.set(GainSettings {
            on: i % 5 != 4,
            gain_db: [0.0, -60.0, 6.0, -6.0][i % 4],
            trim_db: [[-6.0, 6.0], [0.0, -12.0], [3.0, 0.0]][i % 3],
            invert: [i % 2 == 1, i % 3 == 1],
        });
        for part in part.chunks(block) {
            let sides = run(&mut gain, part, part);
            for (out, side) in out.iter_mut().zip(sides) {
                out.extend(side);
            }
        }
    }
    out
}

#[test]
fn changes_do_not_depend_on_the_block_size_and_do_not_click() {
    let x = tone(100.0, 0.25, 96_000);
    let whole = automated(&x, 1537);
    for block in [1, 64, 500] {
        assert!(automated(&x, block) == whole, "blocks of {block}");
    }
    // The measure does find a click: the same flip without the glide.
    let mut hard = x.clone();
    hard[48_120..].iter_mut().for_each(|x| *x = -*x);
    let hard = click_db(&hard);
    for side in &whole {
        let click = click_db(side);
        println!("clicks: {click:.1} dBFS, and {hard:.1} dBFS without the glide");
        assert!(click < -80.0, "a click of {click:.1} dBFS");
        assert!(hard > click + 40.0);
    }
}

#[test]
fn reset_settles_at_once() {
    let x = tone(997.0, 0.7, 4800);
    let settings = GainSettings {
        gain_db: -9.0,
        invert: [true, false],
        ..PLAIN
    };
    let mut gain = Gain::new(RATE, PLAIN);
    gain.set(settings);
    gain.reset();
    assert!(run(&mut gain, &x, &x) == run(&mut Gain::new(RATE, settings), &x, &x));
}

#[test]
fn it_survives_anything() {
    let mut gain = Gain::new(
        RATE,
        GainSettings {
            gain_db: f64::INFINITY,
            trim_db: [f64::NAN, 1.0e9],
            ..PLAIN
        },
    );
    assert_eq!(gain.settings().gain_db, GAIN_DB[1]);
    assert_eq!(gain.settings().trim_db, [0.0, GAIN_TRIM_DB[1]]);
    let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
    let [l, r] = run(&mut gain, &bad, &bad);
    assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    assert_eq!(l[..2], [0.0, 0.0]);
    // Nothing of it stays behind, and sides of unequal length do no harm.
    let x = tone(997.0, 0.01, 480);
    let settings = gain.settings();
    let fresh = run(&mut Gain::new(RATE, settings), &x, &x);
    assert!(run(&mut gain, &x, &x) == fresh);
    let [_, r] = run(&mut gain, &x[..100], &x);
    assert!(r[100..] == x[100..]);
}

/// `cargo test --release -p tonewood-dsp --test gain -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    let x = tone(300.0, 0.5, 480_000);
    let mut audio = [x.clone(), x];
    let mut gain = Gain::new(
        RATE,
        GainSettings {
            gain_db: -3.0,
            ..PLAIN
        },
    );
    let start = std::time::Instant::now();
    let [l, r] = &mut audio;
    gain.process(l, r);
    let share = start.elapsed().as_secs_f64() * 10.0;
    println!("{share:.3}% of one core");
}
