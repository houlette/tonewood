//! P4.3 headless checks of the channel EQ.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{
    compute_null_report, Band, BandKind, Dynamics, ParametricEq, Placement, SampleRate,
    DEFAULT_NULL_GATE_DBFS, MAX_EQ_BANDS,
};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

fn tone(hz: f64, level: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    (0..frames)
        .map(|i| (level * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

/// Many tones at once, from 40 Hz to 18 kHz.
fn chord(rate: SampleRate) -> Vec<f32> {
    let mut sum = vec![0.0; rate.as_hz() as usize / 4];
    for i in 0..24 {
        let tone = tone(40.0 * 1.304_f64.powi(i), 0.03, sum.len(), rate);
        sum.iter_mut().zip(tone).for_each(|(s, t)| *s += t);
    }
    sum
}

fn settled(bands: &[Band], rate: SampleRate) -> ParametricEq {
    let mut eq = ParametricEq::new(rate);
    for (i, band) in bands.iter().enumerate() {
        eq.set_band(i, *band);
    }
    eq.reset();
    eq
}

/// `audio` on both sides through the EQ.
fn through(eq: &mut ParametricEq, audio: &[f32]) -> Vec<f32> {
    let (mut l, mut r) = (audio.to_vec(), audio.to_vec());
    eq.process(&mut l, &mut r);
    l
}

/// The change in level of a tone at `hz` once the EQ has settled.
fn gain_at(eq: &mut ParametricEq, hz: f64, level: f64, rate: SampleRate) -> f64 {
    let x = tone(hz, level, rate.as_hz() as usize / 2, rate);
    let y = through(eq, &x);
    let half = x.len() / 2;
    let rms = |x: &[f32]| x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
    10.0 * (rms(&y[half..]) / rms(&x[half..])).log10()
}

fn check_sweep(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    let cut = BandKind::LowCut { slope: 48 };
    for rate in SampleRate::ALL {
        for (kind, hz) in [
            (BandKind::Bell, 900.0),
            (BandKind::Bell, 12_000.0),
            (BandKind::LowShelf, 200.0),
            (BandKind::HighShelf, 6000.0),
            (BandKind::Tilt, 800.0),
            (BandKind::Notch, 1500.0),
            (cut, 300.0),
            (BandKind::HighCut { slope: 24 }, 7000.0),
        ] {
            let band = Band::new(kind, hz, 9.0, 1.0);
            for i in 0..14 {
                // 60 Hz to 18 kHz.
                let at = 60.0 * 300.0_f64.powf(f64::from(i) / 13.0);
                let want = band.response_db(at, 0.0, rate);
                if want < -60.0 {
                    continue;
                }
                let got = gain_at(&mut settled(&[band], rate), at, 0.25, rate);
                let error = (got - want).abs();
                let what = format!("{kind:?} at {at:.0} Hz: {got:.3} not {want:.3} dB");
                ensure(error < 0.05, &what)?;
                worst = worst.max(error);
            }
        }
    }
    Ok(format!(
        "every kind of band within {worst:.4} dB of its drawn curve, 60 Hz to 18 kHz at every rate"
    ))
}

fn check_null(_: &Path) -> Outcome {
    let mut worst = f64::NEG_INFINITY;
    for rate in SampleRate::ALL {
        let audio = chord(rate);
        for kind in [
            BandKind::Bell,
            BandKind::LowShelf,
            BandKind::HighShelf,
            BandKind::Tilt,
        ] {
            for placement in [Placement::Stereo, Placement::Mid] {
                let band = |db| Band {
                    placement,
                    ..Band::new(kind, 2000.0, db, 1.0)
                };
                let out = through(&mut settled(&[band(12.0), band(-12.0)], rate), &audio);
                let null = compute_null_report(&out, &audio);
                let what = format!("{kind:?}: {:.1} dBFS", null.peak_residual_dbfs);
                ensure(null.passes_gate(DEFAULT_NULL_GATE_DBFS), &what)?;
                worst = worst.max(null.peak_residual_dbfs);
            }
        }
        let idle = [Band::new(BandKind::Bell, 500.0, 0.0, 1.0); MAX_EQ_BANDS];
        let out = through(&mut settled(&idle, rate), &audio);
        ensure(out == audio, "bands at 0 dB changed the sound")?;
    }
    Ok(format!(
        "12 dB up and down again leaves {worst:.1} dBFS; 12 bands at 0 dB are bit-identical"
    ))
}

fn check_dynamics(_: &Path) -> Outcome {
    let band = Band {
        dynamics: Some(Dynamics {
            threshold_db: -30.0,
            ratio: 4.0,
            range_db: -9.0,
            attack_ms: 5.0,
            release_ms: 50.0,
        }),
        ..Band::new(BandKind::Bell, 1000.0, 0.0, 1.0)
    };
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for (level, want) in [
            (-50.0, 0.0),
            (-34.0, 0.0),
            (-26.0, -3.0),
            (-22.0, -6.0),
            (-10.0, -9.0),
        ] {
            let amplitude = 10.0_f64.powf(level / 20.0);
            let got = gain_at(&mut settled(&[band], rate), 1000.0, amplitude, rate);
            let error = (got - want).abs();
            let what = format!("{level} dBFS moved by {got:.2} instead of {want} dB");
            ensure(error < 0.15, &what)?;
            worst = worst.max(error);
        }
    }
    Ok(format!(
        "4:1 above -30 dBFS, 9 dB at most, within {worst:.3} dB of the curve"
    ))
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(200.0, 0.5, 48_000, rate);
    let render = |block: usize| {
        let mut eq = ParametricEq::new(rate);
        let mut out = Vec::new();
        for (i, part) in x.chunks(1537).enumerate() {
            let hz = [150.0, 300.0][i % 2];
            let gain = [-12.0, 6.0, 0.0][i % 3];
            let mut band = Band::new(BandKind::Bell, hz, gain, 1.0);
            band.on = i % 5 != 4;
            eq.set_band(0, band);
            for part in part.chunks(block) {
                out.extend(through(&mut eq, part));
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
    // Nothing the tone or its changes in level have belongs up there.
    let cut = Band::new(BandKind::LowCut { slope: 96 }, 5000.0, 0.0, 0.707);
    let high = through(&mut settled(&[cut], rate), &whole);
    let click = high[2400..].iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    let click = 20.0 * f64::from(click).log10();
    ensure(click < -65.0, &format!("clicks of {click:.1} dBFS"))?;
    Ok(format!(
        "31 jumps of gain, frequency and on/off leave {click:.1} dBFS above 5 kHz, the same at any block size"
    ))
}

pub fn run_eq_checks() -> Vec<GraphCheck> {
    vec![
        run("eq_sweep", check_sweep),
        run("eq_null", check_null),
        run("eq_dynamics_curve", check_dynamics),
        run("eq_automation", check_moving),
    ]
}
