//! P4.3 headless checks of the transient shaper.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{SampleRate, Shaping, TransientShaper};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

fn through(shaper: &mut TransientShaper, audio: &[f32]) -> Vec<f32> {
    let (mut l, mut r) = (audio.to_vec(), audio.to_vec());
    shaper.process(&mut l, &mut r);
    l
}

/// Two hits a second that ring at 180 Hz, each starting at its very top.
fn hits(rate: SampleRate, height: f64) -> Vec<f32> {
    let sr = rate.as_f64();
    let half = rate.as_hz() / 2;
    (0..4 * half)
        .map(|i| {
            let secs = f64::from(i % half) / sr;
            (height * (-secs / 0.08).exp() * (TAU * 180.0 * secs).cos()) as f32
        })
        .collect()
}

/// A level that jumps up from silence, stays, and drops by 20 dB.
fn check_curves(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        let settings = Shaping {
            attack_db: 12.0,
            sustain_db: -12.0,
            ..Shaping::default()
        };
        let mut shaper = TransientShaper::new(rate, settings);
        let mut gain_after = |level: f32, secs: f64| {
            let frames = (secs * rate.as_f64()).round() as usize;
            through(&mut shaper, &vec![level; frames]);
            shaper.gain_db()
        };
        let front = [0.005, 0.015, 0.03].map(|secs| gain_after(0.5, secs));
        let want = [5.0, 20.0, 50.0].map(|ms: f64| 12.0 * (-ms / 20.0).exp());
        gain_after(0.5, 1.0);
        // It hears the drop some 12 ms late.
        let tail = [0.1, 0.2].map(|secs| gain_after(0.05, secs));
        let ratio = |ms: f64| 0.1 * ((ms - 12.0) / 300.0).exp();
        let want_tail = [100.0, 300.0].map(|ms| -12.0 * (1.0 - ratio(ms)));
        for (got, want) in front.iter().zip(&want).chain(tail.iter().zip(&want_tail)) {
            worst = worst.max((got - want).abs());
            let what = format!("{rate:?}: {got:.2} not {want:.2} dB");
            ensure((got - want).abs() < 0.05, &what)?;
        }
    }
    Ok(format!(
        "fronts and tails within {worst:.3} dB of the curve at every rate"
    ))
}

fn check_null(_: &Path) -> Outcome {
    for rate in SampleRate::ALL {
        let x = hits(rate, 0.5);
        let off = Shaping {
            on: false,
            attack_db: 12.0,
            sustain_db: -12.0,
            ..Shaping::default()
        };
        for settings in [Shaping::default(), off] {
            let out = through(&mut TransientShaper::new(rate, settings), &x);
            ensure(out == x, "at 0 dB or off, it changed the sound")?;
        }
    }
    Ok("at 0 dB and switched off: bit-identical".to_string())
}

fn check_hits(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    // The last hit's first 5 ms, and from 100 to 300 ms after it.
    let parts = [72_000..72_240, 76_800..86_400];
    let change = |height: f64, attack_db: f64, sustain_db: f64| {
        let x = hits(rate, height);
        let settings = Shaping {
            attack_db,
            sustain_db,
            ..Shaping::default()
        };
        let y = through(&mut TransientShaper::new(rate, settings), &x);
        let power = |x: &[f32]| x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
        parts
            .clone()
            .map(|part| 10.0 * (power(&y[part.clone()]) / power(&x[part])).log10())
    };
    let [front, tail] = change(0.25, 12.0, -12.0);
    ensure(front > 9.0, &format!("the front rose by {front:.1} dB"))?;
    ensure(tail < -7.0, &format!("the tail fell by {tail:.1} dB"))?;
    let quiet = change(0.0025, 12.0, -12.0);
    let off = (quiet[0] - front).abs().max((quiet[1] - tail).abs());
    ensure(off < 0.05, &format!("40 dB lower, it differs by {off} dB"))?;
    Ok(format!(
        "+12/-12 dB: front {front:+.1} dB, tail {tail:+.1} dB, the same for hits 40 dB lower"
    ))
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    // A steady tone, so that every movement comes from the settings.
    let x: Vec<f32> = (0..48_000)
        .map(|i| (0.1 * (TAU * 300.0 * f64::from(i) / rate.as_f64()).sin()) as f32)
        .collect();
    let render = |block: usize| {
        let mut shaper = TransientShaper::new(rate, Shaping::default());
        let mut out = Vec::new();
        for (i, part) in x.chunks(1537).enumerate() {
            shaper.set(Shaping {
                on: i % 5 != 4,
                attack_db: [24.0, -24.0, 0.0][i % 3],
                sustain_db: [-24.0, 24.0][i % 2],
                attack_ms: [10.0, 200.0, 20.0][i / 2 % 3],
                sustain_ms: [3000.0, 20.0][i / 3 % 2],
                output_db: [0.0, -12.0, -6.0][i / 2 % 3],
            });
            for part in part.chunks(block) {
                out.extend(through(&mut shaper, part));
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
    // Once the start is over, a jump would be steeper than the tone ever is.
    let most = |x: &[f32]| {
        x[9600..]
            .windows(2)
            .fold(0.0_f32, |p, w| p.max((w[1] - w[0]).abs()))
    };
    let ratio = most(&whole) / most(&x);
    ensure(ratio < 1.05, &format!("{ratio:.2} times as steep"))?;
    Ok("31 jumps of every setting: no steps, and the same at any block size".to_string())
}

pub fn run_transient_checks() -> Vec<GraphCheck> {
    vec![
        run("transient_curves", check_curves),
        run("transient_null", check_null),
        run("transient_hits", check_hits),
        run("transient_automation", check_moving),
    ]
}
