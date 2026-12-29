//! P4.3 headless checks of the de-esser.

use std::f64::consts::{PI, TAU};
use std::path::Path;

use tonewood_dsp::{DeEsser, DeEssing, SampleRate};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

/// A low tone and a high one, each with its level in dB.
fn tones(low_db: f64, high_db: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    let part = |i: usize, hz: f64, db: f64| {
        10.0_f64.powf(db / 20.0) * (TAU * hz * i as f64 / rate.as_f64()).sin()
    };
    (0..frames)
        .map(|i| (part(i, 500.0, low_db) + part(i, 10_000.0, high_db)) as f32)
        .collect()
}

fn through(de: &mut DeEsser, audio: &[f32]) -> Vec<f32> {
    let (mut l, mut r) = (audio.to_vec(), audio.to_vec());
    de.process(&mut l, &mut r);
    l
}

/// How much a tone changed over the second half, in dB.
fn change_db(x: &[f32], y: &[f32], hz: f64, rate: SampleRate) -> f64 {
    let height = |x: &[f32]| {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &x) in x[x.len() / 2..].iter().enumerate() {
            let (sin, cos) = (TAU * hz * i as f64 / rate.as_f64()).sin_cos();
            re += f64::from(x) * cos;
            im += f64::from(x) * sin;
        }
        re.hypot(im)
    };
    20.0 * (height(y) / height(x)).log10()
}

fn check_curve(_: &Path) -> Outcome {
    let settings = DeEssing::default();
    let mut worst = 0.0_f64;
    let mut lows = 0.0_f64;
    for rate in SampleRate::ALL {
        let w = |hz: f64| (PI * hz / rate.as_f64()).tan();
        let passes = |hz: f64| {
            let w4 = (w(hz) / w(settings.hz)).powi(4);
            (w4, w4 / (1.0 + w4))
        };
        for high_db in [-30.0, -14.0, -10.0, -4.0, 0.0, 10.0] {
            let x = tones(-20.0, -20.0 + high_db, rate.as_hz() as usize, rate);
            let y = through(&mut DeEsser::new(rate, settings), &x);
            let power = 10.0_f64.powf(high_db / 10.0);
            let (w4, high) = passes(10_000.0);
            let heard = (power * high + passes(500.0).1) / (1.0 + power);
            let down = settings.reduction_db(10.0 * heard.log10());
            let gain = 10.0_f64.powf(-down / 10.0);
            let want = 10.0 * ((1.0 + gain * w4) / (1.0 + w4)).log10();
            let got = change_db(&x, &y, 10_000.0, rate);
            let what = format!("highs at {high_db} dB: {got:.2} not {want:.2} dB");
            ensure((got - want).abs() < 0.15, &what)?;
            worst = worst.max((got - want).abs());
            lows = lows.max(change_db(&x, &y, 500.0, rate).abs());
        }
    }
    ensure(lows < 0.01, &format!("500 Hz changed by {lows:.3} dB"))?;
    Ok(format!(
        "10 kHz within {worst:.3} dB of the curve and 500 Hz within {lows:.4} dB of untouched, at every rate"
    ))
}

fn check_null(_: &Path) -> Outcome {
    for rate in SampleRate::ALL {
        let mut mellow = tones(-6.0, -30.0, 48_000, rate);
        // No voice is there from one sample to the next.
        for (i, x) in mellow.iter_mut().take(480).enumerate() {
            *x *= (0.5 - 0.5 * (PI * i as f64 / 480.0).cos()) as f32;
        }
        let out = through(&mut DeEsser::new(rate, DeEssing::default()), &mellow);
        ensure(out == mellow, "a sound with few highs changed")?;
        let sharp = tones(-30.0, -6.0, 48_000, rate);
        let off = DeEssing {
            on: false,
            ..DeEssing::default()
        };
        let out = through(&mut DeEsser::new(rate, off), &sharp);
        ensure(out == sharp, "switched off, it changed the sound")?;
    }
    Ok("few highs and switched off: bit-identical".to_string())
}

fn check_level(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let downs = [0.0, -20.0, -30.0].map(|db| {
        let mut de = DeEsser::new(rate, DeEssing::default());
        through(&mut de, &tones(db - 20.0, db - 12.0, 48_000, rate));
        de.reduction_db()
    });
    let apart = downs
        .iter()
        .fold(0.0_f64, |p, x| p.max((x - downs[0]).abs()));
    ensure(downs[0] < -5.0, "it did not act")?;
    ensure(apart < 0.01, &format!("{downs:?} dB"))?;
    let mut de = DeEsser::new(rate, DeEssing::default());
    let hiss = tones(-100.0, -70.0, 48_000, rate);
    ensure(through(&mut de, &hiss) == hiss, "it turned down hiss")?;
    Ok(format!(
        "{:.1} dB for the same sound at three levels spread over 30 dB; hiss at -70 dBFS untouched",
        downs[0]
    ))
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tones(-12.0, -20.0, 48_000, rate);
    let render = |block: usize| {
        let mut de = DeEsser::new(rate, DeEssing::default());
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
                out.extend(through(&mut de, part));
            }
        }
        out
    };
    let whole = render(1537);
    for block in [1, 64, 500] {
        ensure(
            render(block) == whole,
            &format!("depends on blocks of {block}"),
        )?;
    }
    // A jump would be steeper than the two tones ever are together.
    let most = |x: &[f32]| {
        x.windows(2)
            .fold(0.0_f32, |p, w| p.max((w[1] - w[0]).abs()))
    };
    let ratio = most(&whole) / most(&x);
    ensure(ratio < 1.05, &format!("{ratio:.2} times as steep"))?;
    Ok("31 jumps of every setting: no steps, and the same at any block size".to_string())
}

pub fn run_de_ess_checks() -> Vec<GraphCheck> {
    vec![
        run("de_esser_curve", check_curve),
        run("de_esser_null", check_null),
        run("de_esser_level", check_level),
        run("de_esser_automation", check_moving),
    ]
}
