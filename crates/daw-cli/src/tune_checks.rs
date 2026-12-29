//! P4.3 headless checks of the strobe tuner.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{SampleRate, Tuner, TunerReading};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

fn note_hz(number: i32) -> f64 {
    440.0 * (f64::from(number - 69) / 12.0).exp2()
}

/// A tone with these partials.
fn string(hz: f64, heights: &[f64], secs: f64, rate: SampleRate) -> Vec<f32> {
    (0..(secs * rate.as_f64()) as usize)
        .map(|i| {
            let turn = TAU * hz * i as f64 / rate.as_f64();
            let partials = heights.iter().zip(1..);
            let sum: f64 = partials.map(|(h, n)| h * (turn * f64::from(n)).sin()).sum();
            (0.2 * sum) as f32
        })
        .collect()
}

/// The readings, but for the first few.
fn listen(audio: &[f32], rate: SampleRate, block: usize) -> Vec<Option<TunerReading>> {
    let mut tuner = Tuner::new(rate);
    let mut all = Vec::new();
    for block in audio.chunks(block) {
        if tuner.process(block) {
            all.push(tuner.reading());
        }
    }
    all.drain(..8);
    all
}

fn check_notes(_: &Path) -> Outcome {
    let (mut worst, mut worst_weak) = (0.0_f64, 0.0_f64);
    for rate in SampleRate::ALL {
        for number in (23..=88).step_by(5) {
            let strong = [1.0, 0.5, 0.3, 0.2];
            // The tuner does not hear enough partials of a higher note to do
            // without its fundamental.
            let weak = [0.05, 1.0, 0.6, 0.4];
            for heights in [strong, weak] {
                if heights == weak && number > 73 {
                    continue;
                }
                let off = f64::from(number * 37 % 81 - 40);
                let hz = note_hz(number) * (off / 1200.0).exp2();
                for reading in listen(&string(hz, &heights, 0.3, rate), rate, 256) {
                    let what = format!("{hz:.2} Hz at {rate:?} reads {reading:?}");
                    let found = reading.filter(|r| r.note.number == number).ok_or(what)?;
                    let error = (found.cents - off).abs();
                    if heights == weak {
                        worst_weak = worst_weak.max(error);
                    } else {
                        worst = worst.max(error);
                    }
                }
            }
        }
    }
    // The octave of a low B leaks a little into a fundamental 26 dB below it.
    ensure(
        worst < 0.1 && worst_weak < 0.2,
        &format!("off by {worst:.3} cents, {worst_weak:.3} with a weak fundamental"),
    )?;
    Ok(format!(
        "notes from B0 to E6 at every rate: within {worst:.3} cents; up to C#5 with a weak fundamental: {worst_weak:.3}"
    ))
}

fn check_strobe(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let mut worst = 0.0_f64;
    for off in [0.0, 0.1, -2.0, 15.0] {
        let hz = note_hz(40) * (off / 1200.0_f64).exp2();
        let all = listen(&string(hz, &[1.0, 0.5], 4.0, rate), rate, 256);
        let stands: Option<Vec<f64>> = all.iter().map(|r| r.map(|r| r.strobe)).collect();
        let stands = stands.ok_or("lost the note")?;
        let turns = |w: &[f64]| (w[1] - w[0] + 0.5).rem_euclid(1.0) - 0.5;
        let turned: f64 = stands.windows(2).map(turns).sum();
        let want = (hz - note_hz(40)) * (stands.len() - 1) as f64 / 40.0;
        worst = worst.max((turned - want).abs());
    }
    ensure(worst < 0.005, &format!("off by {worst:.4} turns"))?;
    Ok(format!(
        "still in tune, and turning with the string from 0.1 to 15 cents off: within {worst:.4} turns in 4 s"
    ))
}

fn check_silence_and_blocks(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let mut chord = string(110.0, &[1.0, 0.5], 0.5, rate);
    for hz in [164.81, 261.63] {
        for (sum, x) in chord.iter_mut().zip(string(hz, &[1.0, 0.5], 0.5, rate)) {
            *sum += x;
        }
    }
    for (name, audio) in [("silence", vec![0.0; 24_000]), ("a chord", chord)] {
        let quiet = listen(&audio, rate, 256).iter().all(Option::is_none);
        ensure(quiet, &format!("{name} reads as a note"))?;
    }
    let mut audio = string(98.3, &[1.0, 0.5], 0.5, rate);
    audio.extend(string(147.0, &[1.0, 0.5], 0.5, rate));
    let whole = listen(&audio, rate, 1024);
    for block in [1, 64, 441] {
        let same = listen(&audio, rate, block) == whole;
        ensure(same, &format!("depends on blocks of {block}"))?;
    }
    Ok("silence and a chord show no note, and blocks of any size read the same".to_string())
}

pub fn run_tune_checks() -> Vec<GraphCheck> {
    vec![
        run("tuner_notes", check_notes),
        run("tuner_strobe", check_strobe),
        run("tuner_silence_and_blocks", check_silence_and_blocks),
    ]
}
