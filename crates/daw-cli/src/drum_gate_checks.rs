//! P4.3 headless checks of the drum gate and expander.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{DrumGate, Gating, SampleRate};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

fn tone(hz: f64, db: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    let height = 10.0_f64.powf(db / 20.0);
    (0..frames)
        .map(|i| (height * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

fn through(gate: &mut DrumGate, audio: &[f32]) -> Vec<f32> {
    let (mut l, mut r) = (audio.to_vec(), audio.to_vec());
    gate.process(&mut l, &mut r);
    l
}

fn rms_db(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&x| f64::from(x).powi(2)).sum();
    10.0 * (sum / x.len() as f64).log10()
}

fn check_curve(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for ratio in [2.0, 100.0] {
            for db in [-70.0, -45.0, -36.0, -29.0, 0.0] {
                let settings = Gating {
                    ratio,
                    ..Gating::default()
                };
                let x = tone(200.0, db, 2 * rate.as_hz() as usize, rate);
                let y = through(&mut DrumGate::new(rate, settings), &x);
                let half = x.len() / 2;
                let got = rms_db(&x[half..]) - rms_db(&y[half..]);
                let want = settings.reduction_db(db);
                let what = format!("{ratio}:1 at {db} dB: {got:.2} not {want:.2} dB");
                ensure((got - want).abs() < 0.1, &what)?;
                worst = worst.max((got - want).abs());
            }
        }
    }
    Ok(format!(
        "2:1 and 100:1 within {worst:.3} dB of the curve at every rate"
    ))
}

fn check_null(_: &Path) -> Outcome {
    for rate in SampleRate::ALL {
        let loud = tone(100.0, -10.0, 48_000, rate);
        let out = through(&mut DrumGate::new(rate, Gating::default()), &loud);
        ensure(out[1000..] == loud[1000..], "open, it changed the sound")?;
        let quiet = tone(100.0, -60.0, 48_000, rate);
        let off = Gating {
            on: false,
            ..Gating::default()
        };
        let out = through(&mut DrumGate::new(rate, off), &quiet);
        ensure(out == quiet, "switched off, it changed the sound")?;
    }
    Ok("open and switched off: bit-identical".to_string())
}

fn check_timing(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let settings = Gating::default();
    let mut gate = DrumGate::new(rate, settings);
    through(&mut gate, &[0.0; 4800]);
    // Four hits a second that ring at 60 Hz, each starting at its very top.
    let hits: Vec<f32> = (0..96_000)
        .map(|i| {
            let secs = f64::from(i % 12_000) / rate.as_f64();
            (0.5 * (-secs / 0.03).exp() * (TAU * 60.0 * secs).cos()) as f32
        })
        .collect();
    let mut out = Vec::new();
    let (mut opened, mut was) = (0, false);
    let mut late = 0;
    for (i, &x) in hits.iter().enumerate() {
        out.extend(through(&mut gate, &[x]));
        opened += usize::from(gate.is_open() && !was);
        was = gate.is_open();
        if gate.reduction_db() < -3.0 && i % 12_000 < 1000 {
            late = late.max(i % 12_000 + 1);
        }
    }
    ensure(opened == 8, &format!("8 hits opened it {opened} times"))?;
    let top = |x: &[f32]| x.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    let lost = 20.0 * f64::from(top(&hits) / top(&out)).log10();
    ensure(lost < 0.7, &format!("a hit lost {lost:.2} dB"))?;
    ensure(late < 10, &format!("open only after {late} samples"))?;
    Ok(format!(
        "8 hits open it 8 times, to within 3 dB in {late} samples; the peak loses {lost:.2} dB"
    ))
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(300.0, -12.0, 48_000, rate);
    let render = |block: usize| {
        let mut gate = DrumGate::new(rate, Gating::default());
        let mut out = Vec::new();
        for (i, part) in x.chunks(1537).enumerate() {
            gate.set(Gating {
                on: i % 5 != 4,
                threshold_db: [-30.0, -5.0][i % 2],
                hysteresis_db: [0.0, 12.0, 3.0][i % 3],
                ratio: [2.0, 100.0, 1.0, 5.0][i % 4],
                most_db: [90.0, 6.0, 20.0][i / 2 % 3],
                attack_ms: [10.0, 30.0][i / 3 % 2],
                hold_ms: [0.0, 10.0][i / 2 % 2],
                release_ms: [30.0, 300.0][i / 4 % 2],
                key_low_cut_hz: [10.0, 1000.0, 60.0][i / 2 % 3],
                key_high_cut_hz: [20_000.0, 200.0][i / 3 % 2],
                listen: i % 7 == 6,
            });
            for part in part.chunks(block) {
                out.extend(through(&mut gate, part));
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

pub fn run_drum_gate_checks() -> Vec<GraphCheck> {
    vec![
        run("drum_gate_curve", check_curve),
        run("drum_gate_null", check_null),
        run("drum_gate_timing", check_timing),
        run("drum_gate_automation", check_moving),
    ]
}
