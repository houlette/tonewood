//! P6.2 headless calibration of the loudness and true-peak meter, with the
//! synthetic signals of EBU Tech 3341.

use std::f64::consts::PI;
use std::path::Path;

use tonewood_dsp::{LoudnessMeter, LoudnessReport, SampleRate};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

/// A tone on both sides, `(peak dBFS, seconds)` one after another.
fn measure(rate: SampleRate, hz: f64, phase: f64, steps: &[(f64, f64)]) -> LoudnessReport {
    let sr = rate.as_f64();
    let mut meter = LoudnessMeter::new(rate);
    let mut at = 0_usize;
    let mut block = Vec::new();
    for &(level, seconds) in steps {
        let gain = 10.0_f64.powf(level / 20.0);
        block.clear();
        block.extend((0..(seconds * sr).round() as usize).map(|i| {
            let angle = 2.0 * PI * hz * (at + i) as f64 / sr + phase.to_radians();
            (gain * angle.sin()) as f32
        }));
        at += block.len();
        meter.process(&block, &block);
    }
    meter.finish()
}

fn close(got: f64, want: f64, by: f64, what: &str) -> Result<f64, String> {
    let error = (got - want).abs();
    ensure(
        error <= by,
        &format!("{what}: {got:.3} instead of {want:.3}"),
    )?;
    Ok(error)
}

fn check_calibration(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for level in [-23.0, -33.0] {
            let report = measure(rate, 1000.0, 0.0, &[(level, 5.0)]);
            for got in [
                report.integrated,
                report.max_short_term,
                report.max_momentary,
            ] {
                let what = format!("{level} LUFS tone at {} Hz", rate.as_hz());
                worst = worst.max(close(got, level, 0.1, &what)?);
            }
        }
    }
    Ok(format!(
        "-23 and -33 LUFS tones within {worst:.3} LU at every rate, all three time scales"
    ))
}

fn check_gating(_: &Path) -> Outcome {
    let quiet_ends = [
        (-72.0, 10.0),
        (-36.0, 10.0),
        (-23.0, 60.0),
        (-36.0, 10.0),
        (-72.0, 10.0),
    ];
    let louder_middle = [(-26.0, 20.0), (-20.0, 20.1), (-26.0, 20.0)];
    let mut worst = 0.0_f64;
    for steps in [&quiet_ends[..], &louder_middle[..]] {
        let got = measure(SampleRate::Hz48000, 1000.0, 0.0, steps).integrated;
        worst = worst.max(close(got, -23.0, 0.1, "gated programme")?);
    }
    Ok(format!(
        "programmes with quiet and louder passages read -23 LUFS within {worst:.3} LU"
    ))
}

fn check_true_peak(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        // Every sample of this tone is 3 dB below its crest. The rounded
        // start keeps it from ringing.
        let report = measure(
            rate,
            rate.as_f64() / 4.0,
            45.0,
            &[(-60.0, 0.01), (-20.0, 0.01), (-6.0, 0.5), (-20.0, 0.01)],
        );
        worst = worst.max(close(report.true_peak, -6.0, 0.2, "true peak")?);
    }
    Ok(format!(
        "crest 3 dB above every sample found within {worst:.3} dB at every rate"
    ))
}

pub fn run_loudness_checks() -> Vec<GraphCheck> {
    vec![
        run("loudness_calibration", check_calibration),
        run("loudness_gating", check_gating),
        run("true_peak_between_samples", check_true_peak),
    ]
}
