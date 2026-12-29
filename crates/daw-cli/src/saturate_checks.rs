//! P4.3 headless checks of tape and tube saturation.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{SampleRate, Saturation, Saturator, Warmth};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};
use crate::saturate_cmd::saturated;

pub(crate) fn db(level: f64) -> f64 {
    20.0 * level.max(1.0e-12).log10()
}

pub(crate) fn tone(rate: SampleRate, hz: f64, height: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (height * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

fn mono(rate: SampleRate, settings: Saturation, x: &[f32]) -> Vec<f32> {
    let [left, _] = saturated(rate, settings, &[x.to_vec(), x.to_vec()]);
    left
}

/// A tenth of a second of a tone, after three to settle. It holds whole waves
/// of every multiple of 10 Hz.
fn steady(rate: SampleRate, settings: Saturation, hz: f64, height: f64) -> Vec<f32> {
    let tenth = rate.as_hz() as usize / 10;
    let mut y = mono(rate, settings, &tone(rate, hz, height, 5 * tenth));
    y.truncate(4 * tenth);
    y.split_off(3 * tenth)
}

/// How high the part at `hz` is.
pub(crate) fn height(x: &[f32], hz: f64, rate: SampleRate) -> f64 {
    let mut sums = [0.0; 2];
    for (i, &x) in x.iter().enumerate() {
        let (sin, cos) = (TAU * hz * i as f64 / rate.as_f64()).sin_cos();
        sums[0] += f64::from(x) * sin;
        sums[1] += f64::from(x) * cos;
    }
    2.0 * sums[0].hypot(sums[1]) / x.len() as f64
}

/// A low tone, which tape treats without favouring highs: its harmonics
/// against those of the curve itself.
fn check_harmonics(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for (character, bias) in [(Warmth::Tape, 0.0), (Warmth::Tube, 0.2)] {
            for level in [0.05, 0.5] {
                let settings = Saturation {
                    character,
                    drive_db: 12.0,
                    ..Saturation::default()
                };
                let drive = 10.0_f64.powf(0.6);
                let bent: Vec<f32> = (0..4800)
                    .map(|i| {
                        let t = (drive * level * (TAU * f64::from(i) / 4800.0).sin()).tanh();
                        (t / (1.0 + bias * t) / drive) as f32
                    })
                    .collect();
                let y = steady(rate, settings, 100.0, level);
                for n in 1..=5 {
                    let hz = f64::from(n) * 100.0;
                    // The curve was drawn once, as if at 10 Hz and 48 kHz.
                    let want = height(&bent, f64::from(n) * 10.0, SampleRate::Hz48000);
                    if db(want) < -90.0 {
                        continue;
                    }
                    let off = (db(height(&y, hz, rate)) - db(want)).abs();
                    worst = worst.max(off);
                    ensure(
                        off < 0.15,
                        &format!("{rate:?} {character:?}: harmonic {n} is {off:.2} dB off"),
                    )?;
                }
            }
        }
    }
    Ok(format!(
        "harmonics 1 to 5 within {worst:.3} dB of the curves at every rate"
    ))
}

fn check_null(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        let x = tone(rate, 220.0, 0.9, 20_000);
        for character in Warmth::ALL {
            let wet = Saturation {
                character,
                drive_db: 18.0,
                ..Saturation::default()
            };
            for settings in [
                Saturation { on: false, ..wet },
                Saturation { blend: 0.0, ..wet },
            ] {
                ensure(
                    mono(rate, settings, &x) == x,
                    "switched off or at a blend of 0, it changed the sound",
                )?;
            }
            let all = mono(rate, wet, &x);
            let some = mono(rate, Saturation { blend: 0.3, ..wet }, &x);
            for ((x, all), some) in x.iter().zip(&all).zip(&some) {
                let mix = 0.7 * f64::from(*x) + 0.3 * f64::from(*all);
                worst = worst.max((mix - f64::from(*some)).abs());
            }
        }
    }
    ensure(
        db(worst) < -130.0,
        &format!("a blend is {:.0} dBFS off", db(worst)),
    )?;
    Ok(format!(
        "off and at a blend of 0: bit-identical; a 30% blend is the mix to {:.0} dBFS",
        db(worst)
    ))
}

/// What is neither a loud, high tone nor one of its harmonics.
fn check_wrong_notes(_: &Path) -> Outcome {
    let hz = 4700.0;
    let mut most = f64::NEG_INFINITY;
    for rate in SampleRate::ALL {
        for character in Warmth::ALL {
            let settings = Saturation {
                character,
                drive_db: 12.0,
                ..Saturation::default()
            };
            let y = steady(rate, settings, hz, 0.5);
            let tone = height(&y, hz, rate);
            for f in (1..180).map(|k| f64::from(k) * 100.0) {
                if f % hz != 0.0 {
                    most = most.max(db(height(&y, f, rate)) - db(tone));
                }
            }
        }
    }
    ensure(most < -100.0, &format!("wrong notes at {most:.0} dB"))?;
    Ok(format!(
        "4.7 kHz at -6 dBFS, 12 dB of drive: wrong notes {most:.0} dB or less"
    ))
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(rate, 200.0, 0.25, 48_000);
    let render = |block: usize| {
        let mut sat = Saturator::new(rate, Saturation::default());
        let mut out = Vec::new();
        for (i, part) in x.chunks(1537).enumerate() {
            sat.set(Saturation {
                on: i % 5 != 4,
                character: Warmth::ALL[i / 2 % 2],
                drive_db: [24.0, 0.0, 12.0][i % 3],
                blend: [1.0, 0.3, 0.0, 0.8][i % 4],
                output_db: [0.0, -6.0, -12.0][i / 2 % 3],
            });
            for part in part.chunks(block) {
                let (mut l, mut r) = (part.to_vec(), part.to_vec());
                sat.process(&mut l, &mut r);
                out.extend(l);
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
    // A jump would be steeper than the tone ever is.
    let most = |x: &[f32]| {
        x.windows(2)
            .fold(0.0_f32, |p, w| p.max((w[1] - w[0]).abs()))
    };
    let ratio = most(&whole) / most(&x);
    ensure(ratio < 1.05, &format!("{ratio:.2} times as steep"))?;
    Ok("31 jumps of every setting: no steps, and the same at any block size".to_string())
}

pub fn run_saturate_checks() -> Vec<GraphCheck> {
    vec![
        run("saturation_harmonics", check_harmonics),
        run("saturation_null", check_null),
        run("saturation_wrong_notes", check_wrong_notes),
        run("saturation_automation", check_moving),
    ]
}
