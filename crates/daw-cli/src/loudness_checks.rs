//! P6.2 headless calibration of the loudness and true-peak meter, with the
//! synthetic signals of EBU Tech 3341, and checks of the true-peak limiter.

use std::f64::consts::PI;
use std::path::Path;

use tonewood_dsp::{LoudnessMeter, LoudnessReport, SampleRate, TruePeakLimiter};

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

/// A quarter of a second of a chord with hits. At a gain of 1 it peaks near -6 dBFS.
fn hits(rate: SampleRate, gain: f64) -> Vec<f32> {
    let sr = rate.as_f64();
    (0..rate.as_hz() as usize / 4)
        .map(|i| {
            let t = i as f64 / sr;
            let sine = |hz: f64| (2.0 * PI * hz * t).sin();
            let hit = (t * 8.0).fract() / 8.0;
            let chord = 0.05 * (sine(110.0) + sine(329.6) + sine(sr / 4.0) + sine(9_000.0));
            (gain * (chord + 0.3 * sine(1_500.0) * (-hit * 60.0).exp())) as f32
        })
        .collect()
}

/// The left side limited, as late as it comes, with its true peak.
fn limited(limiter: &mut TruePeakLimiter, rate: SampleRate, audio: &[f32]) -> (Vec<f32>, f64) {
    let mut left = [audio, &vec![0.0; limiter.latency_frames()][..]].concat();
    let mut right = left.clone();
    limiter.process(&mut left, &mut right);
    let mut meter = LoudnessMeter::new(rate);
    meter.process(&left, &right);
    (left, meter.finish().true_peak)
}

fn check_ceiling(_: &Path) -> Outcome {
    let mut highest = f64::MIN;
    for rate in SampleRate::ALL {
        for gain in [4.0, 16.0] {
            let mut limiter = TruePeakLimiter::new(rate, -1.0);
            let (_, peak) = limited(&mut limiter, rate, &hits(rate, gain));
            let what = format!("{peak:.3} dBTP at {} Hz", rate.as_hz());
            ensure(peak <= -1.0, &what)?;
            ensure(peak > -1.5, &format!("limited too far: {what}"))?;
            highest = highest.max(peak);
        }
    }
    Ok(format!(
        "up to 24 dB of gain into a -1 dBTP ceiling peaks at {highest:.3} dBTP at most"
    ))
}

fn check_limiter_idle(_: &Path) -> Outcome {
    for rate in SampleRate::ALL {
        let audio = hits(rate, 1.0);
        let mut limiter = TruePeakLimiter::new(rate, -1.0);
        let late = limiter.latency_frames();
        let (out, _) = limited(&mut limiter, rate, &audio);
        let what = format!("changed at {} Hz", rate.as_hz());
        ensure(out[late..] == audio[..], &what)?;
    }
    Ok("under the ceiling, bit-identical and exactly as late as reported".to_string())
}

pub fn run_loudness_checks() -> Vec<GraphCheck> {
    vec![
        run("loudness_calibration", check_calibration),
        run("loudness_gating", check_gating),
        run("true_peak_between_samples", check_true_peak),
        run("true_peak_limiter_ceiling", check_ceiling),
        run("true_peak_limiter_idle", check_limiter_idle),
    ]
}
