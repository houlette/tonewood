//! P4.3 headless checks of the gain, trim and polarity utility.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{compute_peak_dbfs, compute_rms_dbfs, Gain, GainSettings, SampleRate};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

fn tone(hz: f64, height: f64, rate: SampleRate) -> Vec<f32> {
    (0..rate.as_hz())
        .map(|i| (height * (TAU * hz * f64::from(i) / rate.as_f64()).sin()) as f32)
        .collect()
}

fn through(gain: &mut Gain, audio: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (audio.to_vec(), audio.to_vec());
    gain.process(&mut l, &mut r);
    [l, r]
}

fn check_levels(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        let x = tone(997.0, 0.01, rate);
        for gain_db in [-60.0, -6.0, 0.0, 24.0] {
            let trim_db = [-12.0, 7.5];
            let settings = GainSettings {
                gain_db,
                trim_db,
                ..GainSettings::default()
            };
            let sides = through(&mut Gain::new(rate, settings), &x);
            for (y, trim) in sides.iter().zip(trim_db) {
                let got = compute_rms_dbfs(y) - compute_rms_dbfs(&x);
                worst = worst.max((got - gain_db - trim).abs());
            }
        }
    }
    ensure(worst < 1.0e-4, &format!("off by {worst:.6} dB"))?;
    Ok("gain plus trim, from -72 to +31.5 dB: within 0.0001 dB at every rate".to_string())
}

fn check_null(_: &Path) -> Outcome {
    let mut rest = f64::NEG_INFINITY;
    for rate in SampleRate::ALL {
        let x = tone(997.0, 0.5, rate);
        let plain = GainSettings::default();
        let off = GainSettings {
            on: false,
            gain_db: 12.0,
            trim_db: [3.0, -3.0],
            invert: [true, true],
        };
        for settings in [plain, off] {
            let [l, r] = through(&mut Gain::new(rate, settings), &x);
            ensure(l == x && r == x, "at 0 dB or off, it changed the sound")?;
        }
        let flipped = GainSettings {
            invert: [true, false],
            ..plain
        };
        let [l, r] = through(&mut Gain::new(rate, flipped), &x);
        ensure(
            l.iter().zip(&r).all(|(l, r)| l + r == 0.0),
            "a flipped side does not cancel the other",
        )?;
        // Up and down again by the same amount.
        let set = |gain_db| Gain::new(rate, GainSettings { gain_db, ..plain });
        let [up, _] = through(&mut set(7.3), &x);
        let [back, _] = through(&mut set(-7.3), &up);
        let left: Vec<f32> = back.iter().zip(&x).map(|(a, b)| a - b).collect();
        rest = rest.max(compute_peak_dbfs(&left));
    }
    ensure(rest < -130.0, &format!("up and down leaves {rest:.0} dBFS"))?;
    Ok(format!(
        "at 0 dB and off: bit-identical; a flipped side cancels to exactly 0; up and down again nulls to {rest:.0} dBFS"
    ))
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(100.0, 0.25, rate);
    let render = |block: usize| {
        let mut gain = Gain::new(rate, GainSettings::default());
        let mut out = [Vec::new(), Vec::new()];
        for (i, part) in x.chunks(1537).enumerate() {
            gain.set(GainSettings {
                on: i % 5 != 4,
                gain_db: [0.0, -60.0, 6.0, -6.0][i % 4],
                trim_db: [[-6.0, 6.0], [0.0, -12.0], [3.0, 0.0]][i % 3],
                invert: [i % 2 == 1, i % 3 == 1],
            });
            for part in part.chunks(block) {
                for (out, side) in out.iter_mut().zip(through(&mut gain, part)) {
                    out.extend(side);
                }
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
    // Taking differences four times leaves little of a low tone, but a click.
    let click = |x: &[f32]| {
        let mut rest: Vec<f64> = x.iter().map(|&x| f64::from(x)).collect();
        for _ in 0..4 {
            rest = rest.windows(2).map(|w| (w[1] - w[0]) / 2.0).collect();
        }
        20.0 * rest.iter().fold(0.0_f64, |p, x| p.max(x.abs())).log10()
    };
    let click = click(&whole[0]).max(click(&whole[1]));
    ensure(click < -80.0, &format!("a click of {click:.0} dBFS"))?;
    Ok(format!(
        "31 jumps of every setting: clicks below {click:.0} dBFS, and the same at any block size"
    ))
}

pub fn run_gain_checks() -> Vec<GraphCheck> {
    vec![
        run("gain_levels", check_levels),
        run("gain_null", check_null),
        run("gain_automation", check_moving),
    ]
}
