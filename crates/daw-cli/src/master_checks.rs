//! P6.2 headless checks of the master chain.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{
    CorrelationMeter, LoudnessMeter, MasterChain, MasterSettings, MonoMaker, MonoMaking, Multiband,
    MultibandBand, MultibandSettings, SampleRate, StereoImager,
};

use crate::graph_checks::GraphCheck;
use crate::master_cmd::master;
use crate::project_checks::{ensure, run, Outcome};

fn noise(frames: usize, gain: f64, seed: u32) -> Vec<f32> {
    let mut state = seed;
    (0..frames)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (gain * (f64::from(state) / f64::from(u32::MAX) * 2.0 - 1.0)) as f32
        })
        .collect()
}

fn tone(frames: usize, rate: SampleRate, hz: f64, gain: f64, phase: f64) -> Vec<f32> {
    (0..frames)
        .map(|i| (gain * (TAU * hz * i as f64 / rate.as_f64() + phase).sin()) as f32)
        .collect()
}

/// The size of one frequency in `x`, as the peak of a sine.
fn height(x: &[f32], hz: f64, rate: SampleRate) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &x) in x.iter().enumerate() {
        let (sin, cos) = (TAU * hz * i as f64 / rate.as_f64()).sin_cos();
        re += f64::from(x) * cos;
        im += f64::from(x) * sin;
    }
    2.0 * re.hypot(im) / x.len() as f64
}

fn check_flat(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for bands in [3, 4] {
            let mut impulse = vec![0.0; rate.as_hz() as usize];
            impulse[0] = 1.0;
            let mut right = impulse.clone();
            Multiband::new(rate, bands, MultibandSettings::default())
                .process(&mut impulse, &mut right);
            let top = 0.49 * rate.as_f64();
            for i in 0..=100 {
                let hz = 10.0 * (top / 10.0).powf(f64::from(i) / 100.0);
                let size = height(&impulse, hz, rate) * impulse.len() as f64 / 2.0;
                worst = worst.max((20.0 * size.log10()).abs());
            }
        }
    }
    ensure(worst < 0.001, &format!("off by {worst:.5} dB"))?;
    Ok(format!(
        "3 and 4 bands add up flat within {worst:.6} dB from 10 Hz up, at every rate"
    ))
}

fn check_curve(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let compressed = MultibandBand {
        threshold_db: -30.0,
        ratio: 4.0,
        attack_ms: 50.0,
        release_ms: 3000.0,
        gain_db: 0.0,
    };
    // The other bands are turned down, so that what reaches into them hardly
    // counts.
    let other = MultibandBand {
        gain_db: -24.0,
        ..MultibandBand::default()
    };
    let mut worst = 0.0_f64;
    // One tone well inside each band.
    for (band, hz) in [50.0, 500.0, 3500.0, 18_000.0].into_iter().enumerate() {
        for level in [-40.0_f64, -18.0, -6.0] {
            let gain = 10.0_f64.powf(level / 20.0);
            let x = tone(48_000, rate, hz, gain, 0.3);
            let (mut l, mut r) = (x.clone(), x);
            let mut settings = MultibandSettings {
                crossovers_hz: [200.0, 1500.0, 8000.0],
                bands: [other; 4],
                ..MultibandSettings::default()
            };
            settings.bands[band] = compressed;
            let mut multiband = Multiband::new(rate, 4, settings);
            multiband.process(&mut l, &mut r);
            let got = 20.0 * (height(&l[36_000..], hz, rate) / gain).log10();
            let want = compressed.output_db(level) - level;
            // The band's share of the tone is a little under all of it, and
            // low notes ripple in the detector.
            ensure(
                (got - want).abs() < 1.0,
                &format!("{hz} Hz at {level} dB: {got:.2} not {want:.2} dB"),
            )?;
            worst = worst.max((got - want).abs());
        }
    }
    Ok(format!(
        "each band within {worst:.2} dB of its 4:1 curve at three levels"
    ))
}

fn check_width(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let (x, y) = (noise(48_000, 0.9, 1), noise(48_000, 0.9, 2));
    let mut worst = 0.0_f64;
    for width in [0.0, 0.5, 1.0, 1.5, 2.0] {
        let (mut l, mut r) = (x.clone(), y.clone());
        StereoImager::new(rate, width).process(&mut l, &mut r);
        for i in 0..x.len() {
            let sum = f64::from(l[i]) + f64::from(r[i]);
            worst = worst.max((sum - f64::from(x[i]) - f64::from(y[i])).abs());
        }
        if width == 1.0 {
            ensure(l == x && r == y, "width 1 changed the sound")?;
        }
    }
    let db = 20.0 * worst.max(1.0e-20).log10();
    ensure(db < -130.0, &format!("L+R moved by {db:.1} dBFS"))?;
    Ok(format!(
        "width 1 bit-identical; L+R within {db:.1} dBFS from 0 to 2"
    ))
}

fn check_mono(_: &Path) -> Outcome {
    for rate in SampleRate::ALL {
        let x = noise(48_000, 0.9, 3);
        let (mut l, mut r) = (x.clone(), x.clone());
        MonoMaker::new(rate, MonoMaking::default()).process(&mut l, &mut r);
        ensure(l == x && r == x, "a mono input changed")?;
        // Pure side, two octaves under the frequency and far above it.
        let mut kept = [0.0; 2];
        for (kept, hz) in kept.iter_mut().zip([30.0, 2000.0]) {
            let x = tone(rate.as_hz() as usize, rate, hz, 0.5, 0.0);
            let mut l = x.clone();
            let mut r: Vec<f32> = x.iter().map(|x| -x).collect();
            MonoMaker::new(rate, MonoMaking::default()).process(&mut l, &mut r);
            let half = x.len() / 2;
            *kept = 20.0 * (height(&l[half..], hz, rate) / 0.5).log10();
        }
        let [low, high] = kept;
        ensure(
            (low + 24.1).abs() < 0.1 && high.abs() < 0.01,
            &format!("side {low:.2} dB at 30 Hz, {high:.3} dB at 2 kHz"),
        )?;
    }
    Ok("mono bit-identical; below 120 Hz the side is 24.1 dB down at 30 Hz, at every rate".into())
}

fn check_correlation(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(96_000, rate, 1000.0, 0.5, 0.0);
    let inverted: Vec<f32> = x.iter().map(|x| -x).collect();
    let quarter = tone(96_000, rate, 1000.0, 0.5, TAU / 4.0);
    let (a, b) = (noise(96_000, 0.5, 4), noise(96_000, 0.5, 5));
    let silent = vec![0.0; 96_000];
    for (what, l, r, want, by) in [
        ("identical", &x, &x, 1.0, 1.0e-9),
        ("inverted", &x, &inverted, -1.0, 1.0e-9),
        ("quadrature", &x, &quarter, 0.0, 0.002),
        ("noise", &a, &b, 0.0, 0.03),
        ("silence", &silent, &silent, 0.0, 0.0),
    ] {
        let mut meter = CorrelationMeter::new(rate);
        meter.process(l, r);
        let got = meter.value();
        ensure((got - want).abs() <= by, &format!("{what}: {got}"))?;
    }
    Ok("identical +1, inverted -1, quadrature and unrelated 0, silence 0".into())
}

/// Every stage at work, with the settings of turn `turn`.
fn busy(turn: usize) -> MasterSettings {
    let mut settings = MasterSettings::default();
    settings.mono.on = turn % 3 != 2;
    settings.mono.hz = [80.0, 300.0][turn % 2];
    settings.multiband.on = turn % 5 != 4;
    settings.multiband.crossovers_hz = [[80.0, 500.0, 4000.0], [250.0, 2000.0, 9000.0]][turn % 2];
    for band in &mut settings.multiband.bands {
        band.ratio = 4.0;
        band.gain_db = [12.0, -6.0, 3.0][turn % 3];
    }
    settings.glue.on = turn % 4 != 3;
    settings.width = [2.0, 0.0, 1.0][turn % 3];
    settings
}

fn check_ceiling(_: &Path) -> Outcome {
    let mut highest = f64::MIN;
    for rate in SampleRate::ALL {
        let mut chain = MasterChain::new(rate, busy(0), 4, Some(-1.0));
        let mut audio = [noise(48_000, 1.0, 6), noise(48_000, 1.0, 7)];
        // As `daw-cli master` does it.
        master(&mut chain, &mut audio, rate, Some(-1.0));
        let [l, r] = &audio;
        let mut meter = LoudnessMeter::new(rate);
        meter.process(l, r);
        highest = highest.max(meter.finish().true_peak);
        ensure(
            chain.take_reductions_db().2 < -1.0,
            "the limiter was not reached",
        )?;
    }
    ensure(highest <= -1.0, &format!("{highest:.3} dBTP"))?;
    Ok(format!(
        "widened and boosted full-scale noise peaks at {highest:.2} dBTP at most, at every rate"
    ))
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(96_000, rate, 220.0, 0.2, 0.0);
    let y = tone(96_000, rate, 220.0, 0.1, 1.0);
    let render = |block: usize| {
        let mut chain = MasterChain::new(rate, busy(0), 4, None);
        let (mut l, mut r) = (x.clone(), y.clone());
        for (turn, (l, r)) in l.chunks_mut(1537).zip(r.chunks_mut(1537)).enumerate() {
            chain.set(busy(turn));
            for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
                chain.process(l, r);
            }
        }
        [l, r]
    };
    let whole = render(1537);
    for block in [1, 64, 500] {
        ensure(
            render(block) == whole,
            &format!("depends on blocks of {block}"),
        )?;
    }
    // Past the start, where the sines begin with a corner of their own.
    let bend = whole.iter().fold(0.0_f32, |p, side| {
        side[4800..]
            .windows(3)
            .fold(p, |p, w| p.max((w[2] - 2.0 * w[1] + w[0]).abs()))
    });
    // A step of -60 dBFS would be 0.001.
    ensure(bend < 0.001, &format!("a step of {bend}"))?;
    Ok("62 jumps of every setting: no clicks, and the same at any block size".into())
}

pub fn run_master_checks() -> Vec<GraphCheck> {
    vec![
        run("master_multiband_flat", check_flat),
        run("master_multiband_curve", check_curve),
        run("master_imager_mono_sum", check_width),
        run("master_mono_maker", check_mono),
        run("master_correlation", check_correlation),
        run("master_ceiling", check_ceiling),
        run("master_automation", check_moving),
    ]
}
