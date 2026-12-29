//! The de-esser as its users hear it.

use std::f64::consts::{PI, TAU};

use tonewood_dsp::{
    Band, BandKind, DeEsser, DeEssing, ParametricEq, SampleRate, DE_ESS_HZ, DE_ESS_MOST_DB,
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

/// A sung "ah": harmonics that fall by 12 dB per octave, and that take 10 ms
/// to start, as no voice is there from one sample to the next.
fn vowel(frames: usize, db: f64, rate: SampleRate) -> Vec<f32> {
    let mut sum = vec![0.0; frames];
    for n in 1..=40 {
        let hz = 220.0 * f64::from(n);
        let part = tone(hz, db - 40.0 * f64::from(n).log10(), frames, rate);
        sum.iter_mut().zip(part).for_each(|(sum, x)| *sum += x);
    }
    let start = rate.as_hz() as usize / 100;
    for (i, x) in sum.iter_mut().take(start).enumerate() {
        *x *= (0.5 - 0.5 * (PI * i as f64 / start as f64).cos()) as f32;
    }
    sum
}

fn high_passed(mut x: Vec<f32>, hz: f64, slope: u8) -> Vec<f32> {
    let mut eq = ParametricEq::new(RATE);
    eq.set_band(0, Band::new(BandKind::LowCut { slope }, hz, 0.0, 0.707));
    eq.reset();
    let mut other = x.clone();
    eq.process(&mut x, &mut other);
    x
}

/// An "s": noise from 5.5 kHz up.
fn ess(frames: usize, db: f64) -> Vec<f32> {
    let mut state = 99_u64;
    let noise = (0..frames)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (level(db) * ((state >> 11) as f64 / (1_u64 << 52) as f64 - 1.0)) as f32
        })
        .collect();
    high_passed(noise, 5500.0, 48)
}

fn add(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b).map(|(a, b)| a + b).collect()
}

fn scaled(x: &[f32], by: f32) -> Vec<f32> {
    x.iter().map(|x| x * by).collect()
}

fn run(de: &mut DeEsser, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    de.process(&mut l, &mut r);
    [l, r]
}

fn rms_db(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&x| f64::from(x).powi(2)).sum();
    10.0 * (sum / x.len() as f64).log10()
}

/// The height of a tone that fits a whole number of times.
fn height(x: &[f32], hz: f64, rate: SampleRate) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &x) in x.iter().enumerate() {
        let (sin, cos) = (TAU * hz * i as f64 / rate.as_f64()).sin_cos();
        re += f64::from(x) * cos;
        im += f64::from(x) * sin;
    }
    2.0 * re.hypot(im) / x.len() as f64
}

/// The square of how much of a tone passes the split, for the highs alone
/// (gain 0 below) and for the sound once its highs are at `gain`.
fn split(hz: f64, corner: f64, rate: SampleRate, gain: f64) -> [f64; 2] {
    let w = |hz: f64| (PI * hz / rate.as_f64()).tan();
    let w4 = (w(hz) / w(corner)).powi(4);
    [w4 / (1.0 + w4), (1.0 + gain * gain * w4) / (1.0 + w4)]
}

#[test]
fn steady_highs_follow_the_curve_and_the_lows_stay() {
    let mut worst = [0.0_f64; 2];
    for rate in SampleRate::ALL {
        let frames = rate.as_hz() as usize;
        for hz in [4000.0, 6000.0] {
            for high_db in [-30.0, -20.0, -14.0, -10.0, -4.0, 0.0, 10.0] {
                let settings = DeEssing {
                    hz,
                    most_db: 10.0,
                    ..DeEssing::default()
                };
                let x = add(
                    &tone(500.0, -20.0, frames, rate),
                    &tone(10_000.0, -20.0 + high_db, frames, rate),
                );
                let [y, _] = run(&mut DeEsser::new(rate, settings), &x, &x);
                // What it hears of the two tones, above its corner and in all.
                let heard = level(high_db).powi(2) * split(10_000.0, hz, rate, 0.0)[0]
                    + split(500.0, hz, rate, 0.0)[0];
                let whole = 1.0 + level(high_db).powi(2);
                let down = settings.reduction_db(10.0 * (heard / whole).log10());
                let gain = level(-down);
                let half = frames / 2;
                for (i, tone_hz) in [500.0, 10_000.0].into_iter().enumerate() {
                    let got = height(&y[half..], tone_hz, rate) / height(&x[half..], tone_hz, rate);
                    let want = split(tone_hz, hz, rate, gain)[1].sqrt();
                    let error = (20.0 * (got / want).log10()).abs();
                    worst[i] = worst[i].max(error);
                    assert!(
                        error < 0.1,
                        "{rate:?}, {tone_hz} Hz, highs {high_db} dB: off by {error} dB"
                    );
                }
            }
        }
    }
    println!("lows and highs within {worst:.4?} dB");
}

#[test]
fn the_curve_is_even_and_stops_at_the_most() {
    let c = DeEssing::default();
    assert_eq!(c.reduction_db(c.threshold_db - 3.0), 0.0);
    assert!((c.reduction_db(c.threshold_db + 5.0) - 5.0).abs() < 1.0e-12);
    assert_eq!(c.reduction_db(20.0), c.most_db);
    assert_eq!(DeEssing { on: false, ..c }.reduction_db(0.0), 0.0);
}

#[test]
fn vowels_hiss_and_silence_are_left_alone() {
    for rate in SampleRate::ALL {
        for db in [-50.0, -20.0, -6.0] {
            let ah = vowel(30_000, db, rate);
            let mut de = DeEsser::new(rate, DeEssing::default());
            assert!(run(&mut de, &ah, &ah) == [ah.clone(), ah], "{rate:?} {db}");
        }
    }
    let hiss = ess(48_000, -70.0);
    let mut de = DeEsser::new(RATE, DeEssing::default());
    assert!(run(&mut de, &hiss, &hiss) == [hiss.clone(), hiss]);
    // And switched off, nothing changes whatever comes.
    let loud = ess(48_000, 0.0);
    for listen in [false, true] {
        let off = DeEssing {
            on: false,
            listen,
            ..DeEssing::default()
        };
        assert!(run(&mut DeEsser::new(RATE, off), &loud, &loud) == [loud.clone(), loud.clone()]);
    }
}

#[test]
fn an_ess_is_turned_down_alike_in_quiet_and_loud_singing() {
    let word = [
        vowel(24_000, -12.0, RATE),
        ess(7200, -6.0),
        vowel(24_000, -12.0, RATE),
    ]
    .concat();
    let changes = [1.0, 0.1, 0.03].map(|by| {
        let x = scaled(&word, by);
        let [y, _] = run(&mut DeEsser::new(RATE, DeEssing::default()), &x, &x);
        let during = 24_480..31_200;
        // The first vowel, and the second once the last 0.0001 dB are back.
        assert!(y[..24_000] == x[..24_000]);
        assert!(y[54_000..] == x[54_000..]);
        rms_db(&y[during.clone()]) - rms_db(&x[during])
    });
    println!("{changes:.2?} dB");
    for change in changes {
        assert!((-8.0..-6.5).contains(&change), "{change} dB");
        assert!((change - changes[0]).abs() < 0.1);
    }
}

#[test]
fn it_acts_within_milliseconds() {
    let mut de = DeEsser::new(RATE, DeEssing::default());
    let ah = vowel(24_000, -12.0, RATE);
    run(&mut de, &ah, &ah);
    let s = ess(4800, -6.0);
    let first = (0..s.len()).find(|&i| {
        de.process(&mut [s[i]], &mut [s[i]]);
        de.reduction_db() < -4.0
    });
    let ms = first.expect("never acted") as f64 / 48.0;
    run(&mut de, &s, &s);
    let mut back = 0;
    while de.reduction_db() < -4.0 {
        let i = back % ah.len();
        de.process(&mut [ah[i]], &mut [ah[i]]);
        back += 1;
    }
    let back_ms = f64::from(back as u32) / 48.0;
    println!("half way down after {ms:.1} ms, half way back after {back_ms:.1} ms");
    assert!(ms < 10.0 && back_ms < 60.0);
}

#[test]
fn rumble_and_the_other_side_do_not_hide_an_ess() {
    let s = ess(24_000, -20.0);
    let rumble = tone(30.0, -10.0, 24_000, RATE);
    let mut de = DeEsser::new(RATE, DeEssing::default());
    let both = add(&s, &rumble);
    run(&mut de, &both, &both);
    assert!(de.reduction_db() < -6.0, "{}", de.reduction_db());

    let mut de = DeEsser::new(RATE, DeEssing::default());
    run(&mut de, &s, &vowel(24_000, -6.0, RATE));
    assert!(de.reduction_db() < -6.0, "{}", de.reduction_db());
}

#[test]
fn both_sides_are_turned_down_alike() {
    let s = ess(24_000, -6.0);
    let soft = scaled(&s, 0.25);
    let mut de = DeEsser::new(RATE, DeEssing::default());
    let [l, r] = run(&mut de, &soft, &s);
    assert!(de.take_reduction_db() < -7.0);
    assert_eq!(de.take_reduction_db(), 0.0);
    for (l, r) in l.iter().zip(&r) {
        assert!((l - r * 0.25).abs() < 1.0e-7);
    }
}

#[test]
fn listening_plays_what_is_taken_out() {
    let x = add(&vowel(48_000, -12.0, RATE), &ess(48_000, -6.0));
    let settings = DeEssing::default();
    let [kept, _] = run(&mut DeEsser::new(RATE, settings), &x, &x);
    let listen = DeEssing {
        listen: true,
        ..settings
    };
    let [taken, _] = run(&mut DeEsser::new(RATE, listen), &x, &x);
    assert!(rms_db(&taken) > -40.0);
    for ((kept, taken), x) in kept.iter().zip(&taken).zip(&x) {
        assert!((kept + taken - x).abs() < 1.0e-6);
    }
}

/// Changes everything there is to change, every 1537 frames.
fn automated(x: &[f32], block: usize) -> Vec<f32> {
    let mut de = DeEsser::new(RATE, DeEssing::default());
    let mut out = Vec::new();
    for (i, part) in x.chunks(1537).enumerate() {
        de.set(DeEssing {
            on: i % 5 != 4,
            hz: [3000.0, 9000.0, 5000.0][i % 3],
            threshold_db: [-30.0, -5.0][i % 2],
            most_db: [24.0, 3.0, 12.0][i / 2 % 3],
            listen: i % 7 == 6,
        });
        for part in part.chunks(block) {
            out.extend(run(&mut de, part, part)[0].iter());
        }
    }
    out
}

#[test]
fn changes_do_not_depend_on_the_block_size_and_do_not_click() {
    // Low enough for a click to stand out, high enough to be turned down.
    let x = add(
        &tone(300.0, -12.0, 96_000, RATE),
        &tone(3000.0, -12.0, 96_000, RATE),
    );
    let whole = automated(&x, 1537);
    for block in [1, 64, 500] {
        assert!(automated(&x, block) == whole, "blocks of {block}");
    }
    assert!(whole != x);
    let high = high_passed(whole, 8000.0, 96);
    let click = high[2400..].iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    let click = 20.0 * click.log10();
    println!("{click:.1} dBFS above 8 kHz");
    assert!(click < -65.0, "{click} dBFS");
}

#[test]
fn reset_starts_afresh() {
    let s = ess(20_000, 0.0);
    let settings = DeEssing {
        hz: 7000.0,
        ..DeEssing::default()
    };
    let mut de = DeEsser::new(RATE, DeEssing::default());
    run(&mut de, &s, &s);
    de.set(settings);
    de.reset();
    let again = run(&mut de, &s, &s);
    assert!(again == run(&mut DeEsser::new(RATE, settings), &s, &s));
}

#[test]
fn it_survives_anything() {
    let mut de = DeEsser::new(
        RATE,
        DeEssing {
            hz: f64::NAN,
            threshold_db: f64::NEG_INFINITY,
            most_db: f64::INFINITY,
            ..DeEssing::default()
        },
    );
    assert_eq!(de.settings().most_db, DE_ESS_MOST_DB[1]);
    assert!((DE_ESS_HZ[0]..=DE_ESS_HZ[1]).contains(&de.settings().hz));
    let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
    let [l, r] = run(&mut de, &bad, &bad);
    assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    // And works on as if nothing had happened.
    de.set(DeEssing::default());
    let ah = vowel(48_000 * 5, -12.0, RATE);
    let [out, _] = run(&mut de, &ah, &ah);
    assert!(out[48_000 * 4..] == ah[48_000 * 4..]);
}

/// `cargo test --release -p tonewood-dsp --test de_esser -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    for on in [true, false] {
        let settings = DeEssing {
            on,
            ..DeEssing::default()
        };
        let mut de = DeEsser::new(RATE, settings);
        let mut audio = [ess(480_000, 0.0), ess(480_000, 0.0)];
        let start = std::time::Instant::now();
        let [l, r] = &mut audio;
        de.process(l, r);
        let share = start.elapsed().as_secs_f64() * 10.0;
        println!("on: {on}: {share:.2}% of one core");
    }
}
