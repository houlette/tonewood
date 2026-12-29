//! P6.2: the mono-maker, imager, multiband dynamics, correlation meter and
//! the master chain, against answers worked out another way.

use std::f64::consts::{PI, TAU};

use tonewood_dsp::{
    Band, BandKind, Character, Compression, CorrelationMeter, LoudnessMeter, MasterChain,
    MasterSettings, MonoMaker, MonoMaking, Multiband, MultibandBand, MultibandSettings, SampleRate,
    StereoImager,
};

/// Noise between -`gain` and `gain`.
fn noise(frames: usize, gain: f64, seed: u64) -> Vec<f32> {
    let mut state = seed;
    (0..frames)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let x = (state >> 11) as f64 / (1_u64 << 53) as f64;
            (gain * (2.0 * x - 1.0)) as f32
        })
        .collect()
}

fn sine(frames: usize, rate: SampleRate, hz: f64, gain: f64, phase: f64) -> Vec<f32> {
    (0..frames)
        .map(|i| (gain * (TAU * hz * i as f64 / rate.as_f64() + phase).sin()) as f32)
        .collect()
}

fn db(x: f64) -> f64 {
    10.0_f64.powf(x / 20.0)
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

/// The loudest difference, in dBFS.
fn null_db(a: &[f32], b: &[f32]) -> f64 {
    let most = a
        .iter()
        .zip(b)
        .fold(0.0_f64, |p, (a, b)| p.max(f64::from((a - b).abs())));
    20.0 * most.log10()
}

/// The largest bend from one sample to the next, which a click makes large.
fn bend(x: &[f32]) -> f32 {
    x.windows(3)
        .fold(0.0, |p, w| p.max((w[2] - 2.0 * w[1] + w[0]).abs()))
}

fn run(
    mut process: impl FnMut(&mut [f32], &mut [f32]),
    left: &[f32],
    right: &[f32],
) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    process(&mut l, &mut r);
    [l, r]
}

// Mono-maker.

#[test]
fn mono_and_off_pass_the_mono_maker_bit_for_bit() {
    for rate in SampleRate::ALL {
        let (mut x, other) = (noise(20_000, 0.9, 3), noise(20_000, 0.9, 4));
        x[5] = -0.0;
        let mut mono = MonoMaker::new(rate, MonoMaking::default());
        let [l, r] = run(|l, r| mono.process(l, r), &x, &x);
        for out in [l, r] {
            assert!(out.iter().zip(&x).all(|(a, b)| a.to_bits() == b.to_bits()));
        }
        let off = MonoMaking {
            on: false,
            hz: 200.0,
        };
        let mut mono = MonoMaker::new(rate, off);
        assert!(run(|l, r| mono.process(l, r), &x, &other) == [x.clone(), other.clone()]);
    }
}

#[test]
fn the_side_falls_at_12_db_per_octave_and_the_middle_stays() {
    for rate in SampleRate::ALL {
        let frames = rate.as_hz() as usize * 2;
        let settings = MonoMaking {
            on: true,
            hz: 150.0,
        };
        // The bilinear transform of a second-order Butterworth high-pass.
        let warp = |hz: f64| (PI * hz / rate.as_f64()).tan();
        for hz in [37.5, 75.0, 150.0, 300.0, 1500.0, 10_000.0] {
            let x = sine(frames, rate, hz, 0.5, 0.0);
            let inverted: Vec<f32> = x.iter().map(|x| -x).collect();
            let mut mono = MonoMaker::new(rate, settings);
            let [l, r] = run(|l, r| mono.process(l, r), &x, &inverted);
            let sum: Vec<f32> = l.iter().zip(&r).map(|(l, r)| l + r).collect();
            assert!(null_db(&sum, &vec![0.0; frames]) < -130.0);
            let w2 = (warp(hz) / warp(settings.hz)).powi(2);
            let want = w2 / (1.0 + w2 * w2).sqrt();
            let half = frames / 2;
            let got = height(&l[half..], hz, rate) / height(&x[half..], hz, rate);
            let off_db = 20.0 * (got / want).log10();
            assert!(off_db.abs() < 0.01, "{hz} Hz at {rate:?}: {off_db} dB");
        }
    }
}

#[test]
fn the_mono_maker_is_minimum_phase_by_the_stated_amount() {
    // 90 degrees at the corner, which a linear-phase split would not turn.
    let rate = SampleRate::Hz48000;
    let x = sine(48_000, rate, 150.0, 0.5, 0.0);
    let inverted: Vec<f32> = x.iter().map(|x| -x).collect();
    let settings = MonoMaking {
        on: true,
        hz: 150.0,
    };
    let mut mono = MonoMaker::new(rate, settings);
    let [l, _] = run(|l, r| mono.process(l, r), &x, &inverted);
    let quarter = sine(48_000, rate, 150.0, 0.5 / 2.0_f64.sqrt(), PI / 2.0);
    assert!(null_db(&l[24_000..], &quarter[24_000..]) < -100.0);
}

// Imager.

#[test]
fn the_imager_scales_the_side_and_never_the_sum() {
    let rate = SampleRate::Hz48000;
    let (x, y) = (noise(30_000, 0.9, 5), noise(30_000, 0.9, 6));
    let mut same = StereoImager::new(rate, 1.0);
    assert!(run(|l, r| same.process(l, r), &x, &y) == [x.clone(), y.clone()]);
    for width in [0.0, 0.3, 1.5, 2.0] {
        let mut imager = StereoImager::new(rate, width);
        let [l, r] = run(|l, r| imager.process(l, r), &x, &y);
        for i in 0..x.len() {
            let (a, b) = (f64::from(x[i]), f64::from(y[i]));
            let (c, d) = (f64::from(l[i]), f64::from(r[i]));
            assert!((c + d - a - b).abs() < 3.0e-7, "sum at width {width}");
            assert!((c - d - width * (a - b)).abs() < 3.0e-7, "side at {width}");
        }
        if width == 0.0 {
            assert!(l == r);
        }
    }
}

// Multiband.

fn neutral(crossovers_hz: [f64; 3]) -> MultibandSettings {
    MultibandSettings {
        crossovers_hz,
        ..MultibandSettings::default()
    }
}

/// A second-order all-pass with a Butterworth's Q, from the Audio EQ Cookbook.
fn all_pass(x: &[f64], hz: f64, rate: SampleRate) -> Vec<f64> {
    let w = TAU * hz / rate.as_f64();
    let alpha = w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
    let a0 = 1.0 + alpha;
    let (b0, b1, a1, a2) = (
        (1.0 - alpha) / a0,
        -2.0 * w.cos() / a0,
        -2.0 * w.cos() / a0,
        (1.0 - alpha) / a0,
    );
    let mut s = [0.0; 2];
    x.iter()
        .map(|&x| {
            let y = b0 * x + s[0];
            s = [b1 * x - a1 * y + s[1], x - a2 * y];
            y
        })
        .collect()
}

#[test]
fn neutral_bands_sum_flat_at_every_rate() {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for (bands, crossovers) in [
            (3, [150.0, 2500.0, 0.0]),
            (4, [120.0, 1000.0, 6000.0]),
            (4, [30.0, 40.0, 16_000.0]),
            (4, [500.0, 625.0, 781.25]),
        ] {
            let mut impulse = vec![0.0; rate.as_hz() as usize];
            impulse[0] = 1.0;
            let mut multiband = Multiband::new(rate, bands, neutral(crossovers));
            let [l, _] = run(|l, r| multiband.process(l, r), &impulse, &impulse);
            // A sweep from 10 Hz to near half the rate.
            let top = 0.49 * rate.as_f64();
            for i in 0..=200 {
                let hz = 10.0 * (top / 10.0_f64).powf(f64::from(i) / 200.0);
                // The transform of the impulse response.
                let size = height(&l, hz, rate) * l.len() as f64 / 2.0;
                let off = 20.0 * size.log10();
                assert!(off.abs() < 0.001, "{hz} Hz, {bands} at {rate:?}: {off} dB");
                worst = worst.max(off.abs());
            }
        }
    }
    println!("sum flat within {worst:.6} dB");
}

#[test]
fn neutral_bands_null_against_the_all_passes_of_the_crossovers() {
    for rate in SampleRate::ALL {
        for bands in [3, 4] {
            let crossovers = [120.0, 1000.0, 6000.0];
            let x = noise(rate.as_hz() as usize, 0.5, 7);
            let mut multiband = Multiband::new(rate, bands, neutral(crossovers));
            let [l, _] = run(|l, r| multiband.process(l, r), &x, &x);
            let mut want: Vec<f64> = x.iter().map(|&x| f64::from(x)).collect();
            for &hz in &crossovers[..bands - 1] {
                want = all_pass(&want, hz, rate);
            }
            let want: Vec<f32> = want.iter().map(|&x| x as f32).collect();
            let residual = null_db(&l, &want);
            assert!(residual < -130.0, "{bands} at {rate:?}: {residual} dBFS");
        }
    }
}

#[test]
fn each_band_is_6_db_down_at_its_crossover() {
    // Both sides of a Linkwitz-Riley crossover are at half, and in step.
    for rate in SampleRate::ALL {
        let crossovers = [200.0, 1500.0, 8000.0];
        for (i, &hz) in crossovers.iter().enumerate() {
            let mut settings = neutral(crossovers);
            for band in &mut settings.bands[..=i] {
                band.gain_db = -24.0;
            }
            let x = sine(rate.as_hz() as usize * 2, rate, hz, 0.5, 0.0);
            let mut multiband = Multiband::new(rate, 4, settings);
            let [l, _] = run(|l, r| multiband.process(l, r), &x, &x);
            let half = x.len() / 2;
            let got = 20.0 * (height(&l[half..], hz, rate) / 0.5).log10();
            // Close to half: the bands below the crossover carry half of what
            // reaches them.
            let low: f64 = (0..=i)
                .map(|b| db(share_db(b, hz, &crossovers, rate)))
                .sum();
            assert!((low - 0.5).abs() < 0.01);
            let want = 20.0 * (low * db(-24.0) + 1.0 - low).log10();
            assert!((got - want).abs() < 0.001, "{hz} Hz: {got} not {want} dB");
        }
    }
}

/// How much of a tone one band gets, in dB: each side of a Linkwitz-Riley
/// crossover is a Butterworth's power response, taken as a size.
fn share_db(band: usize, hz: f64, crossovers: &[f64; 3], rate: SampleRate) -> f64 {
    let warp = |hz: f64| (PI * hz / rate.as_f64()).tan();
    let high = |c: f64| {
        let r = (warp(hz) / warp(c)).powi(4);
        r / (1.0 + r)
    };
    let mut share: f64 = crossovers[..band].iter().map(|&c| high(c)).product();
    if let Some(&above) = crossovers.get(band) {
        share *= 1.0 - high(above);
    }
    20.0 * share.log10()
}

#[test]
fn every_band_follows_its_transfer_curve() {
    let crossovers = [200.0, 1500.0, 8000.0];
    // Well inside each band.
    let centres = [50.0, 550.0, 3500.0, 18_000.0];
    let (threshold, ratio, gain) = (-30.0, 4.0, 5.0);
    for rate in SampleRate::ALL {
        for (which, &hz) in centres.iter().enumerate() {
            let mut settings = neutral(crossovers);
            for (i, band) in settings.bands.iter_mut().enumerate() {
                *band = MultibandBand {
                    threshold_db: threshold,
                    ratio: if i == which { ratio } else { 1.0 },
                    attack_ms: 50.0,
                    release_ms: 3000.0,
                    gain_db: if i == which { gain } else { -24.0 },
                };
            }
            // The detector averages the square over 10 ms and then holds the
            // top of what ripple is left of it.
            let ripple = 1.0 / (1.0 + (2.0 * TAU * hz * 0.01).powi(2)).sqrt();
            let high = 10.0 * (1.0 + ripple).log10();
            for level in [-40.0, -24.0, -12.0, 0.0] {
                let x = sine(rate.as_hz() as usize, rate, hz, db(level), 0.3);
                let mut multiband = Multiband::new(rate, 4, settings);
                let [l, _] = run(|l, r| multiband.process(l, r), &x, &x);
                let from = x.len() * 3 / 4;
                let got = 20.0 * (height(&l[from..], hz, rate) / db(level)).log10();
                // All bands are in step and their sizes add up to 1, so what
                // the other three carry of the tone simply adds.
                let share = share_db(which, hz, &crossovers, rate);
                // The band hears the tone as the crossovers leave it to it.
                let over = f64::max(level + share + high - threshold, 0.0);
                let down_db = over * (1.0 - 1.0 / ratio);
                let want =
                    20.0 * (db(share) * db(gain - down_db) + (1.0 - db(share)) * db(-24.0)).log10();
                assert!(
                    (got - want).abs() < 0.1,
                    "band {which} at {level} dB, {rate:?}: {got:.3} not {want:.3} dB"
                );
                let down = multiband.take_reduction_db(which);
                assert!((down + down_db).abs() < 0.1, "meter {down}");
                for other in (0..4).filter(|&b| b != which) {
                    assert_eq!(multiband.take_reduction_db(other), 0.0);
                }
            }
        }
    }
}

fn working() -> MultibandSettings {
    MultibandSettings {
        bands: [MultibandBand {
            threshold_db: -30.0,
            ratio: 4.0,
            attack_ms: 5.0,
            release_ms: 100.0,
            gain_db: 3.0,
        }; 4],
        ..MultibandSettings::default()
    }
}

#[test]
fn multiband_off_is_bit_for_bit_and_on_links_the_sides() {
    let rate = SampleRate::Hz48000;
    let (x, y) = (noise(30_000, 0.9, 8), noise(30_000, 0.9, 9));
    let off = MultibandSettings {
        on: false,
        ..working()
    };
    let mut multiband = Multiband::new(rate, 4, off);
    assert!(run(|l, r| multiband.process(l, r), &x, &y) == [x.clone(), y]);
    assert_eq!(multiband.take_reduction_db(0), 0.0);

    let quiet: Vec<f32> = x.iter().map(|x| x * 0.25).collect();
    let mut multiband = Multiband::new(rate, 4, working());
    let [l, r] = run(|l, r| multiband.process(l, r), &x, &quiet);
    assert!(multiband.take_reduction_db(1) < -6.0);
    for (l, r) in l.iter().zip(&r) {
        assert!((l * 0.25 - r).abs() < 3.0e-7);
    }
}

// Correlation.

fn correlation(left: &[f32], right: &[f32]) -> (f64, f64) {
    let mut meter = CorrelationMeter::new(SampleRate::Hz48000);
    meter.process(left, right);
    (meter.value(), meter.overall())
}

#[test]
fn correlation_of_known_signals() {
    let rate = SampleRate::Hz48000;
    let tone = |phase: f64| sine(96_000, rate, 1000.0, 0.5, phase);
    let x = noise(96_000, 0.5, 10);
    let inverted: Vec<f32> = x.iter().map(|x| -x).collect();
    let soft: Vec<f32> = x.iter().map(|x| x * 0.1).collect();
    for (what, l, r, want, by) in [
        ("identical", &x, &x, 1.0, 1e-9),
        ("inverted", &x, &inverted, -1.0, 1e-9),
        ("louder on one side", &x, &soft, 1.0, 1e-6),
        ("quadrature", &tone(0.0), &tone(PI / 2.0), 0.0, 0.002),
        ("60 degrees", &tone(0.0), &tone(PI / 3.0), 0.5, 0.002),
        ("unrelated", &x, &noise(96_000, 0.5, 11), 0.0, 0.03),
    ] {
        let (now, overall) = correlation(l, r);
        assert!((now - want).abs() < by, "{what}: {now}");
        assert!((overall - want).abs() < by, "{what}: {overall} overall");
    }
}

#[test]
fn correlation_is_zero_on_silence() {
    let silent = vec![0.0; 1000];
    let tone = noise(1000, 0.5, 1);
    assert_eq!(correlation(&silent, &silent), (0.0, 0.0));
    assert_eq!(correlation(&tone, &silent), (0.0, 0.0));
    assert_eq!(correlation(&[], &[]), (0.0, 0.0));
    let mut meter = CorrelationMeter::new(SampleRate::Hz48000);
    meter.process(&tone, &tone);
    assert_eq!(meter.lowest(), 0.0, "less than a window was heard");
    // A minute of silence later, what was heard has faded out.
    meter.process(&vec![0.0; 2_880_000], &vec![0.0; 2_880_000]);
    assert_eq!(meter.value(), 0.0);
}

#[test]
fn correlation_follows_with_a_time_constant_of_300_ms() {
    let x = noise(48_000, 0.5, 12);
    let inverted: Vec<f32> = x.iter().map(|x| -x).collect();
    let mut meter = CorrelationMeter::new(SampleRate::Hz48000);
    meter.process(&x, &x);
    // Half the weight is new after 300 ms times ln 2.
    let half = (0.3 * 2.0_f64.ln() * 48_000.0).round() as usize;
    meter.process(&x[..half], &inverted[..half]);
    // What came first had not filled the window quite.
    let old = 1.0 - (-1.0_f64 / 0.3).exp();
    let want = (0.5 * old - 0.5) / (0.5 * old + 0.5);
    assert!((meter.value() - want).abs() < 0.02, "{}", meter.value());
    assert!(meter.lowest() <= meter.value());
}

#[test]
fn correlation_ignores_blocks_and_recovers_from_bad_input() {
    let (mut x, y) = (noise(50_000, 0.5, 13), noise(50_000, 0.5, 14));
    for (i, bad) in [f32::NAN, f32::INFINITY, f32::MAX].into_iter().enumerate() {
        x[100 + i] = bad;
    }
    let mut whole = CorrelationMeter::new(SampleRate::Hz48000);
    whole.process(&x, &y);
    let mut parts = CorrelationMeter::new(SampleRate::Hz48000);
    for (x, y) in x.chunks(37).zip(y.chunks(37)) {
        parts.process(x, y);
    }
    assert_eq!(whole.value().to_bits(), parts.value().to_bits());
    assert_eq!(whole.lowest().to_bits(), parts.lowest().to_bits());
    let clean = noise(480_000, 0.5, 15);
    whole.process(&clean, &clean);
    assert!((whole.value() - 1.0).abs() < 1e-6, "{}", whole.value());
}

// Jumps, blocks and bad input of the whole chain.

fn everything(turn: usize) -> MasterSettings {
    let mut multiband = working();
    multiband.on = turn % 5 != 4;
    multiband.crossovers_hz = [
        [80.0, 500.0, 4000.0],
        [250.0, 2000.0, 9000.0],
        [120.0, 1000.0, 6000.0],
    ][turn % 3];
    for band in &mut multiband.bands {
        band.threshold_db = [-40.0, -12.0][turn % 2];
        band.gain_db = [-9.0, 6.0, 0.0][turn / 2 % 3];
    }
    MasterSettings {
        mono: MonoMaking {
            on: turn % 3 != 2,
            hz: [60.0, 400.0][turn % 2],
        },
        multiband,
        glue: Compression {
            on: turn % 4 != 3,
            threshold_db: [-30.0, -10.0][turn % 2],
            ..Character::BusGlue.starting_point()
        },
        width: [0.0, 2.0, 1.0, 0.6][turn % 4],
    }
}

fn jumping(x: &[f32], y: &[f32], block: usize, limit: Option<f64>) -> [Vec<f32>; 2] {
    let mut chain = MasterChain::new(SampleRate::Hz48000, everything(2), 4, limit);
    let (mut l, mut r) = (x.to_vec(), y.to_vec());
    for (turn, (l, r)) in l.chunks_mut(1537).zip(r.chunks_mut(1537)).enumerate() {
        chain.set(everything(turn));
        for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
            chain.process(l, r);
        }
    }
    [l, r]
}

#[test]
fn the_chain_does_not_depend_on_the_block_size() {
    let (x, y) = (noise(48_000, 0.9, 16), noise(48_000, 0.9, 17));
    let whole = jumping(&x, &y, 1537, Some(-1.0));
    for block in [1, 64, 500] {
        assert!(jumping(&x, &y, block, Some(-1.0)) == whole, "{block}");
    }
}

#[test]
fn jumps_of_every_setting_do_not_click() {
    let rate = SampleRate::Hz48000;
    let x = sine(96_000, rate, 220.0, 0.2, 0.0);
    let y = sine(96_000, rate, 220.0, 0.1, 1.0);
    let [l, r] = jumping(&x, &y, 256, None);
    // Past the start, where the sines themselves begin with a corner.
    let [l, r] = [&l[4800..], &r[4800..]];
    // A sine at 0.2 bends by 0.00017. A click of even -60 dBFS would be 0.001.
    let most = bend(l).max(bend(r));
    println!("sharpest bend {most}, of the input {}", bend(&x));
    assert!(most < 0.001, "{most}");
}

#[test]
fn everything_off_is_bit_for_bit_and_not_late() {
    for rate in SampleRate::ALL {
        let (x, y) = (noise(20_000, 1.5, 18), noise(20_000, 1.5, 19));
        let mut chain = MasterChain::new(rate, MasterSettings::default(), 4, None);
        assert_eq!(chain.latency_frames(), 0);
        assert!(run(|l, r| chain.process(l, r), &x, &y) == [x, y]);
    }
}

#[test]
fn the_latency_reported_is_the_limiters_and_is_what_an_impulse_takes() {
    for rate in SampleRate::ALL {
        let mut chain = MasterChain::new(rate, MasterSettings::default(), 4, Some(-1.0));
        let late = chain.latency_frames();
        assert!(late > 0);
        let mut x = vec![0.0; 4000];
        x[10] = 0.5;
        let [l, _] = run(|l, r| chain.process(l, r), &x, &x);
        for (i, &out) in l.iter().enumerate() {
            assert_eq!(out, if i == 10 + late { 0.5 } else { 0.0 }, "{rate:?} {i}");
        }
    }
}

/// Hits over a bass note and a chord, with some air.
fn band_like(frames: usize, rate: SampleRate, seed: u64) -> Vec<f32> {
    let air = noise(frames, 0.3, seed);
    (0..frames)
        .map(|i| {
            let t = i as f64 / rate.as_f64();
            let hit = (t * 6.0).fract() / 6.0;
            let sine = |hz: f64| (TAU * hz * t).sin();
            let chord = sine(220.0) + sine(277.2) + sine(329.6) + 0.3 * sine(3520.0);
            let kick = (TAU * 60.0 * hit).sin() * (-hit * 20.0).exp();
            let snare = f64::from(air[i]) * (-hit * 40.0).exp();
            (0.3 * sine(55.0) + 0.1 * chord + 0.6 * kick + snare) as f32
        })
        .collect()
}

#[test]
fn the_chain_keeps_the_ceiling() {
    for rate in SampleRate::ALL {
        let mut settings = everything(1);
        settings.width = 2.0;
        for band in &mut settings.multiband.bands {
            band.gain_db = 18.0;
        }
        // Noise is the limiter's hardest case: energy up to half the rate,
        // where the meter can read a little over what the limiter aimed at.
        for (what, x, y, most) in [
            (
                "music",
                band_like(30_000, rate, 20),
                band_like(30_000, rate, 21),
                -1.0,
            ),
            (
                "noise",
                noise(30_000, 1.0, 20),
                noise(30_000, 1.0, 21),
                -0.5,
            ),
        ] {
            let mut chain = MasterChain::new(rate, settings, 4, Some(-1.0));
            chain
                .eq_mut()
                .set_band(0, Band::new(BandKind::HighShelf, 8000.0, 9.0, 0.7));
            let [l, r] = run(|l, r| chain.process(l, r), &x, &y);
            let mut meter = LoudnessMeter::new(rate);
            meter.process(&l, &r);
            let peak = meter.finish().true_peak;
            println!("{what} at {rate:?}: {peak:.3} dBTP");
            assert!(peak <= most, "{what}: {peak} dBTP at {rate:?}");
            assert!(chain.take_reductions_db().2 < -3.0, "the limiter was idle");
        }
    }
}

#[test]
fn the_chain_recovers_from_bad_input() {
    let rate = SampleRate::Hz48000;
    let mut chain = MasterChain::new(rate, everything(2), 4, Some(-1.0));
    chain
        .eq_mut()
        .set_band(0, Band::new(BandKind::Bell, 300.0, 6.0, 1.0));
    let mut bad = noise(2000, 0.9, 22);
    for (i, x) in [f32::NAN, f32::INFINITY, -f32::INFINITY, f32::MAX, f32::MIN]
        .into_iter()
        .enumerate()
    {
        bad[500 + i] = x;
    }
    let [l, r] = run(|l, r| chain.process(l, r), &bad, &bad);
    assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    // After 30 s it plays as a chain that never heard it.
    let silence = vec![0.0; 480_000];
    for _ in 0..3 {
        run(|l, r| chain.process(l, r), &silence, &silence);
    }
    let mut fresh = MasterChain::new(rate, everything(2), 4, Some(-1.0));
    fresh
        .eq_mut()
        .set_band(0, Band::new(BandKind::Bell, 300.0, 6.0, 1.0));
    for _ in 0..3 {
        run(|l, r| fresh.process(l, r), &silence, &silence);
    }
    let x = noise(96_000, 0.3, 23);
    let after = run(|l, r| chain.process(l, r), &x, &x);
    let never = run(|l, r| fresh.process(l, r), &x, &x);
    let apart = null_db(&after[0], &never[0]);
    assert!(apart < -130.0, "{apart} dBFS");
}
