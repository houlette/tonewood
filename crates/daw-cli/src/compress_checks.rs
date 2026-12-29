//! P4.3 headless checks of the channel compressor.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{Character, Compression, Compressor, SampleRate};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

fn tone(hz: f64, db: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    let level = 10.0_f64.powf(db / 20.0);
    (0..frames)
        .map(|i| (level * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

/// `audio` on both sides through the compressor.
fn through(comp: &mut Compressor, audio: &[f32]) -> Vec<f32> {
    let (mut l, mut r) = (audio.to_vec(), audio.to_vec());
    comp.process(&mut l, &mut r);
    l
}

fn check_curve(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for character in Character::ALL {
            for ratio in [2.0, 4.0, 20.0] {
                let settings = Compression {
                    ratio,
                    release_ms: 200.0,
                    makeup_db: 2.0,
                    ..character.starting_point()
                };
                for db in [-40.0, -21.0, -18.0, -10.0, 0.0] {
                    let x = tone(997.0, db, rate.as_hz() as usize * 3 / 2, rate);
                    let y = through(&mut Compressor::new(rate, settings), &x);
                    let tail = x.len() * 3 / 4;
                    let power = |x: &[f32]| x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
                    let got = db + 10.0 * (power(&y[tail..]) / power(&x[tail..])).log10();
                    let want = settings.output_db(db);
                    let error = (got - want).abs();
                    let what = format!(
                        "{character:?} {ratio}:1, {db} dB came out at {got:.2} not {want:.2}"
                    );
                    ensure(error < 0.15, &what)?;
                    worst = worst.max(error);
                }
            }
        }
    }
    Ok(format!(
        "all four characters at 2:1, 4:1 and 20:1 within {worst:.3} dB of the drawn curve, at every rate"
    ))
}

fn check_null(_: &Path) -> Outcome {
    for rate in SampleRate::ALL {
        for character in Character::ALL {
            let start = character.starting_point();
            let quiet = tone(440.0, -30.0, 48_000, rate);
            let out = through(&mut Compressor::new(rate, start), &quiet);
            ensure(out == quiet, "a sound below the threshold changed")?;
            let loud = tone(440.0, 0.0, 48_000, rate);
            let off = Compression { on: false, ..start };
            let out = through(&mut Compressor::new(rate, off), &loud);
            ensure(out == loud, "switched off, it changed the sound")?;
        }
    }
    Ok("below the threshold and switched off: bit-identical".to_string())
}

fn check_timing(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    // How long until three quarters of the reduction are gone.
    let back_ms = |character: Character, loud_ms: usize| {
        let settings = Compression {
            attack_ms: 1.0,
            release_ms: 100.0,
            ..character.starting_point()
        };
        let mut comp = Compressor::new(rate, settings);
        through(&mut comp, &tone(997.0, 0.0, loud_ms * 48, rate));
        let left = comp.reduction_db() / 4.0;
        let mut frames = 0;
        while comp.reduction_db() < left && frames < 960_000 {
            through(&mut comp, &[0.0]);
            frames += 1;
        }
        frames as f64 / 48.0
    };
    let times = Character::ALL.map(|c| [back_ms(c, 60), back_ms(c, 4000)]);
    let [vca, fet, opto, glue] = times;
    let want = 100.0 * 4.0_f64.ln();
    ensure(
        (fet[1] / want - 1.0).abs() < 0.05,
        &format!("a release of 100 ms took {:.0} not {want:.0} ms", fet[1]),
    )?;
    ensure((vca[1] / vca[0] - 1.0).abs() < 0.1, "VCA is not even")?;
    ensure(opto[1] > 2.0 * opto[0], "Opto does not remember")?;
    ensure(glue[1] > 4.0 * glue[0], "Bus Glue lets go of all alike")?;
    let list = times.map(|[a, b]| format!("{a:.0}/{b:.0}")).join(", ");
    Ok(format!(
        "three quarters back after a short/long sound, in ms: {list} (VCA, FET, Opto, Bus Glue)"
    ))
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(200.0, -6.0, 48_000, rate);
    let render = |block: usize| {
        let mut comp = Compressor::new(rate, Character::Vca.starting_point());
        let mut out = Vec::new();
        for (i, part) in x.chunks(1537).enumerate() {
            comp.set(Compression {
                on: i % 5 != 4,
                character: Character::ALL[i % 4],
                threshold_db: [-30.0, -10.0, -20.0][i % 3],
                ratio: [2.0, 20.0][i % 2],
                attack_ms: 10.0,
                release_ms: 200.0,
                makeup_db: [0.0, 12.0, -6.0][i % 3],
                key_low_cut_hz: [10.0, 150.0][i / 2 % 2],
            });
            for part in part.chunks(block) {
                out.extend(through(&mut comp, part));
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
    // Neighbouring samples of the tone differ by 2.6% of its height at most.
    let most = |x: &[f32]| {
        x.windows(2)
            .fold(0.0_f32, |p, w| p.max((w[1] - w[0]).abs()))
    };
    let peak = whole.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    let step = most(&whole) / peak;
    ensure(step < 0.03, &format!("a jump of {step:.3} of the peak"))?;
    Ok("31 jumps of every setting: no steps, and the same at any block size".to_string())
}

pub fn run_compress_checks() -> Vec<GraphCheck> {
    vec![
        run("compressor_curve", check_curve),
        run("compressor_null", check_null),
        run("compressor_release", check_timing),
        run("compressor_automation", check_moving),
    ]
}
