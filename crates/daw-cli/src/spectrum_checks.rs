//! P4.3 headless checks of the spectrum analyzer and the masking overlay.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{
    spectrum_hz, Averaging, Band, BandKind, ParametricEq, SampleRate, Spectrum, SpectrumAnalyzer,
    SPECTRUM_POINTS,
};
use tonewood_kernel::spectrum_tap;

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

fn tone(hz: f64, level: f64, rate: SampleRate) -> Vec<f32> {
    (0..rate.as_hz() as usize / 2)
        .map(|i| (level * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

fn noise(frames: usize) -> Vec<f32> {
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    (0..frames)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 11) as f64 / (1_u64 << 53) as f64 - 0.5) as f32
        })
        .collect()
}

fn average(audio: &[f32], rate: SampleRate) -> Spectrum {
    let mut analyzer = SpectrumAnalyzer::new(rate);
    analyzer.set_averaging(Averaging::Everything);
    analyzer.process(audio, audio);
    analyzer.spectrum().clone()
}

fn check_level(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for i in (4..SPECTRUM_POINTS).step_by(11) {
            let hz = spectrum_hz(i);
            let got = average(&tone(hz, 0.1, rate), rate).db(i);
            let error = (got + 20.0).abs();
            let what = format!("-20 dBFS at {hz:.0} Hz reads {got:.2} dB at {rate:?}");
            ensure(error < 0.1, &what)?;
            worst = worst.max(error);
        }
    }
    Ok(format!(
        "tones from 22 Hz to 19 kHz read within {worst:.3} dB of their level at every rate"
    ))
}

fn check_eq_traces(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    let band = Band::new(BandKind::Bell, 1000.0, -9.0, 1.0);
    for rate in SampleRate::ALL {
        let before = noise(4 * rate.as_hz() as usize);
        let mut eq = ParametricEq::new(rate);
        eq.set_band(0, band);
        eq.reset();
        let (mut left, mut right) = (before.clone(), before.clone());
        eq.process(&mut left, &mut right);
        let (before, after) = (average(&before, rate), average(&left, rate));
        for i in (56..SPECTRUM_POINTS).step_by(4) {
            let hz = spectrum_hz(i);
            let (got, want) = (after.db(i) - before.db(i), band.response_db(hz, 0.0, rate));
            let error = (got - want).abs();
            let what = format!("{got:.2} dB between the traces at {hz:.0} Hz, not {want:.2}");
            ensure(error < 0.4, &what)?;
            worst = worst.max(error);
        }
    }
    Ok(format!(
        "traces before and after a 9 dB dip differ by its curve within {worst:.2} dB, from 100 Hz"
    ))
}

fn check_masking(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let at = 136;
    let hz = spectrum_hz(at);
    let quiet = average(&tone(hz, 0.02, rate), rate);
    for (ratio, level, want) in [
        (1.0, 0.2, Some(14.0)),
        (1.0, 0.02, Some(0.0)),
        (0.85, 0.2, None),
        (5.0, 0.2, Some(0.0)),
        (0.2, 0.2, Some(0.0)),
    ] {
        let other = average(&tone(hz * ratio, level, rate), rate);
        let got = quiet.hidden_by(&other)[at];
        let ok = want.map_or((0.1..13.9).contains(&got), |w: f64| (got - w).abs() < 0.1);
        let what = format!("{level} at {ratio} times the frequency hides by {got:.1} dB");
        ensure(ok, &what)?;
    }
    Ok(
        "a tone 20 dB up hides one by 14 dB, less from just below it, and not from far away"
            .to_string(),
    )
}

fn check_tap(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let audio = noise(96_000);
    let mut direct = SpectrumAnalyzer::new(rate);
    direct.process(&audio, &audio);
    for block in [1, 64, 1000] {
        let (mut tap, mut reader) = spectrum_tap(rate);
        for (i, part) in audio.chunks(block).enumerate() {
            tap.push(part, part);
            if i % 3 == 0 {
                reader.poll();
            }
        }
        reader.poll();
        let what = format!("blocks of {block} change the spectrum");
        ensure(reader.spectrum() == direct.spectrum(), &what)?;
    }
    Ok("through the lock-free tap, bit-identical at any block size".to_string())
}

pub fn run_spectrum_checks() -> Vec<GraphCheck> {
    vec![
        run("spectrum_level", check_level),
        run("spectrum_eq_traces", check_eq_traces),
        run("spectrum_masking", check_masking),
        run("spectrum_tap", check_tap),
    ]
}
