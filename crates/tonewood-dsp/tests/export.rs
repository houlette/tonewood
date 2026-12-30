//! Export: dither, sample-rate conversion and the file formats.

use std::f64::consts::TAU;
use std::path::PathBuf;

use tonewood_dsp::{
    Dither, ExportResampler, FlacWriter, PcmContainer, PcmWriter, Quantizer, SampleRate,
};

const R44: SampleRate = SampleRate::Hz44100;
const R48: SampleRate = SampleRate::Hz48000;
const R96: SampleRate = SampleRate::Hz96000;

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("tw-export-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sine(hz: f64, rate: SampleRate, amplitude: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (amplitude * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

fn quantize(x: &[f32], dither: Dither, seed: u64, block: usize) -> Vec<i32> {
    let mut q = Quantizer::new(16, 1, R44, dither, seed).unwrap();
    let mut out = Vec::new();
    x.chunks(block).for_each(|x| q.process(x, &mut out));
    out
}

/// The error of rounding, in LSB.
fn error(x: &[f32], y: &[i32]) -> Vec<f64> {
    let pairs = x.iter().zip(y);
    pairs
        .map(|(&x, &y)| f64::from(y) - f64::from(x) * 32_768.0)
        .collect()
}

/// Mean power at each of `bins` frequencies `k / 1024` of the rate, over
/// Hann-windowed pieces; 1 is the power of white noise of variance 1.
fn spectrum(x: &[f64]) -> Vec<f64> {
    const N: usize = 1024;
    let window: Vec<f64> = (0..N)
        .map(|i| 0.5 - 0.5 * (TAU * i as f64 / N as f64).cos())
        .collect();
    let weight: f64 = window.iter().map(|w| w * w).sum();
    let pieces = x.len() / N;
    let mut power = vec![0.0; N / 2];
    let turns: Vec<(f64, f64)> = (0..N)
        .map(|i| (TAU * i as f64 / N as f64).sin_cos())
        .collect();
    for piece in x.chunks_exact(N) {
        for (k, power) in power.iter_mut().enumerate() {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, (&x, w)) in piece.iter().zip(&window).enumerate() {
                let (sin, cos) = turns[k * i % N];
                re += x * w * cos;
                im += x * w * sin;
            }
            *power += (re * re + im * im) / weight / pieces as f64;
        }
    }
    power
}

/// The mean of `power` from `low` to `high` Hz, at 44.1 kHz, in dB.
fn band(power: &[f64], low: f64, high: f64) -> f64 {
    let bin = |hz: f64| (hz / 44_100.0 * 1024.0).round() as usize;
    let part = &power[bin(low)..bin(high)];
    10.0 * (part.iter().sum::<f64>() / part.len() as f64).log10()
}

#[test]
fn tpdf_dither_is_white_and_of_the_right_level() {
    let x = sine(1234.5, R44, 0.25, 1 << 17);
    let e = error(&x, &quantize(&x, Dither::Tpdf, 1, 4096));
    let mean = e.iter().sum::<f64>() / e.len() as f64;
    let variance = e.iter().map(|e| e * e).sum::<f64>() / e.len() as f64;
    // 1/12 of rounding and 1/6 of the noise added before it.
    assert!(mean.abs() < 0.01, "{mean}");
    assert!((variance - 0.25).abs() < 0.005, "{variance}");
    assert!(e.iter().all(|e| e.abs() <= 1.5));
    let power = spectrum(&e);
    let level = 10.0 * variance.log10();
    for low in [100.0, 2000.0, 5000.0, 10_000.0, 15_000.0, 19_000.0] {
        let got = band(&power, low, low + 3000.0);
        assert!((got - level).abs() < 0.5, "{low} Hz: {got} {level}");
    }
}

#[test]
fn shaped_dither_moves_the_noise_up() {
    let x = sine(1234.5, R44, 0.25, 1 << 17);
    let flat = spectrum(&error(&x, &quantize(&x, Dither::Tpdf, 1, 4096)));
    let shaped = spectrum(&error(&x, &quantize(&x, Dither::Shaped, 1, 4096)));
    let change = |low, high| band(&shaped, low, high) - band(&flat, low, high);
    println!(
        "shaped against flat: {:.1} dB at 2-5 kHz, {:.1} below 2 kHz, {:.1} above 18 kHz",
        change(2000.0, 5000.0),
        change(100.0, 2000.0),
        change(18_000.0, 22_000.0)
    );
    assert!(change(2000.0, 5000.0) < -12.0);
    assert!(change(100.0, 2000.0) < -5.0);
    assert!(change(18_000.0, 22_000.0) > 10.0);
}

/// The level of one frequency against full scale, from a whole number of
/// cycles.
fn level_at(y: &[i32], hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &y) in y.iter().enumerate() {
        let (sin, cos) = (TAU * hz * i as f64 / 44_100.0).sin_cos();
        re += f64::from(y) / 32_768.0 * cos;
        im += f64::from(y) / 32_768.0 * sin;
    }
    20.0 * (2.0 * re.hypot(im) / y.len() as f64).log10()
}

#[test]
fn a_very_quiet_sine_is_not_distorted() {
    // One and a half steps high, one second.
    let x = sine(997.0, R44, 1.5 / 32_768.0, 44_100);
    let plain = quantize(&x, Dither::None, 1, 4096);
    assert!(level_at(&plain, 3.0 * 997.0) > -115.0);
    for dither in [Dither::Tpdf, Dither::Shaped] {
        let y = quantize(&x, dither, 1, 4096);
        // The tone is there, at its level.
        let tone = level_at(&y, 997.0) - 20.0 * (1.5_f64 / 32_768.0).log10();
        assert!(tone.abs() < 0.5, "{dither:?}: {tone}");
        for harmonic in [2.0, 3.0, 5.0, 7.0] {
            let got = level_at(&y, harmonic * 997.0);
            // What a single bin of the noise holds is about -137 dB.
            assert!(got < -126.0, "{dither:?} harmonic {harmonic}: {got} dB");
        }
    }
}

#[test]
fn dither_is_repeatable_and_leaves_silence_silent() {
    let mut x = vec![0.0_f32; 1000];
    x.extend(sine(300.0, R44, 0.001, 5000));
    x.extend(vec![0.0; 1000]);
    for dither in [Dither::None, Dither::Tpdf, Dither::Shaped] {
        let whole = quantize(&x, dither, 7, x.len());
        for block in [1, 17, 480] {
            assert_eq!(quantize(&x, dither, 7, block), whole);
        }
        // Silent from the start, and soon after the sound ends.
        assert!(whole[..1000].iter().all(|&y| y == 0));
        assert!(whole[6000 + 65..].iter().all(|&y| y == 0));
    }
    assert_ne!(
        quantize(&x, Dither::Tpdf, 7, 64),
        quantize(&x, Dither::Tpdf, 8, 64)
    );
}

#[test]
fn what_does_not_fit_is_held_and_counted() {
    let mut q = Quantizer::new(16, 2, R44, Dither::None, 0).unwrap();
    let mut out = Vec::new();
    let x = [1.0, -1.0, 2.0, -2.0, 0.5, f32::NAN, f32::INFINITY, -0.25];
    q.process(&x, &mut out);
    assert_eq!(out, [32_767, -32_768, 32_767, -32_768, 16_384, 0, 0, -8192]);
    // 1.0 is one step past the top; -1.0 fits.
    assert_eq!(q.clipped(), 3);
    // Shaped dither stays finite and in range on hard clipping.
    let mut q = Quantizer::new(16, 1, R44, Dither::Shaped, 0).unwrap();
    let mut out = Vec::new();
    q.process(&sine(100.0, R44, 40.0, 44_100), &mut out);
    assert!(out.iter().all(|&y| (-32_768..=32_767).contains(&y)));
    let mut after = Vec::new();
    q.process(&vec![0.001; 1000], &mut after);
    assert!(after.iter().all(|&y| (y - 33).abs() < 20), "{after:?}");
    assert!(Quantizer::new(16, 1, R96, Dither::Shaped, 0).is_none());
    assert!(Quantizer::new(20, 1, R44, Dither::Tpdf, 0).is_none());
}

fn convert(x: &[f32], from: SampleRate, to: SampleRate, block: usize) -> Vec<f32> {
    let mut r = ExportResampler::new(from, to, 1);
    let mut out = [Vec::new()];
    x.chunks(block).for_each(|x| r.push(&[x], &mut out));
    r.finish(&mut out);
    let [out] = out;
    out
}

/// The amplitude of `hz` in the middle of `y` and how far, at most, the rest
/// is from zero, both against 1.
fn tone_and_rest(y: &[f32], hz: f64, rate: SampleRate) -> (f64, f64) {
    let middle = y.len() / 4..3 * y.len() / 4;
    let at = |i: usize| (TAU * hz * i as f64 / rate.as_f64()).sin_cos();
    // Least squares, for a sine that starts at frame 0.
    let (mut ss, mut cc, mut sc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for i in middle.clone() {
        let ((s, c), y) = (at(i), f64::from(y[i]));
        ss += s * s;
        cc += c * c;
        sc += s * c;
        ys += y * s;
        yc += y * c;
    }
    let det = ss * cc - sc * sc;
    let (a, b) = ((ys * cc - yc * sc) / det, (yc * ss - ys * sc) / det);
    let rest = middle.fold(0.0_f64, |m, i| {
        let (s, c) = at(i);
        m.max((f64::from(y[i]) - a * s - b * c).abs())
    });
    // `a` alone shows a shift in time as a loss.
    (a, rest.max(b.abs()))
}

#[test]
fn conversion_is_flat_in_time_and_leaves_no_images() {
    for (from, to) in [(R48, R44), (R44, R48), (R96, R44), (R44, R96), (R96, R48)] {
        let top = 0.907 * f64::from(from.as_hz().min(to.as_hz())) / 2.0;
        let (mut ripple, mut worst) = (0.0_f64, 0.0_f64);
        for hz in [
            20.0, 100.0, 1000.0, 5000.0, 10_000.0, 15_000.0, 19_000.0, top,
        ] {
            let x = sine(hz, from, 1.0, from.as_hz() as usize / 5);
            let y = convert(&x, from, to, 1000);
            assert_eq!(y.len(), to.as_hz() as usize / 5);
            let (tone, rest) = tone_and_rest(&y, hz, to);
            ripple = ripple.max((20.0 * tone.log10()).abs());
            worst = worst.max(rest);
        }
        let worst = 20.0 * worst.log10();
        println!("{from:?} to {to:?}: within {ripple:.6} dB, the rest below {worst:.1} dB");
        assert!(ripple < 0.001, "{ripple}");
        assert!(worst < -120.0, "{worst}");
    }
}

#[test]
fn conversion_folds_nothing_back() {
    for (from, to, tones) in [
        (R48, R44, &[22_100.0, 23_000.0, 23_900.0][..]),
        (
            R96,
            R44,
            &[22_100.0, 25_000.0, 30_000.0, 43_000.0, 47_000.0][..],
        ),
        (R96, R48, &[24_100.0, 30_000.0, 47_000.0][..]),
    ] {
        let mut most = 0.0_f32;
        for &hz in tones {
            let y = convert(&sine(hz, from, 1.0, 20_000), from, to, 4096);
            let middle = &y[y.len() / 4..3 * y.len() / 4];
            most = middle.iter().fold(most, |m, x| m.max(x.abs()));
        }
        let most = 20.0 * f64::from(most).log10();
        println!("{from:?} to {to:?}: what does not fit is below {most:.1} dB");
        assert!(most < -130.0, "{most}");
    }
}

#[test]
fn conversion_keeps_time_and_length_at_any_block_size() {
    let mut x = vec![0.0_f32; 9001];
    x[4800] = 1.0;
    let whole = convert(&x, R48, R44, x.len());
    assert_eq!(whole.len(), (9001_usize * 147).div_ceil(160));
    // A tenth of a second in is a tenth of a second in.
    let peak = (0..whole.len()).max_by(|&a, &b| whole[a].total_cmp(&whole[b]));
    assert_eq!(peak, Some(4410));
    for i in 1..200 {
        assert!((whole[4410 - i] - whole[4410 + i]).abs() < 1.0e-6, "{i}");
    }
    for block in [1, 63, 512] {
        assert_eq!(convert(&x, R48, R44, block), whole);
    }
    assert_eq!(convert(&x, R48, R48, 10), x);
    assert!(convert(&[], R48, R44, 1).is_empty());
    // Bad input does not spread.
    x[100] = f32::NAN;
    x[200] = f32::INFINITY;
    assert!(convert(&x, R48, R44, 100).iter().all(|x| x.is_finite()));
}

fn noise(frames: usize, bits: u16, seed: u64) -> Vec<i32> {
    let mut state = seed;
    (0..frames)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 32) as i32 >> (32 - bits)
        })
        .collect()
}

#[test]
fn flac_decodes_to_exactly_what_went_in() {
    let dir = Temp::new("flac");
    let path = dir.0.join("a.flac");
    let mut checked = 0;
    for bits in [16_u16, 24] {
        let top = (1_i32 << (bits - 1)) - 1;
        let tone: Vec<i32> = sine(440.0, R44, f64::from(top) * 0.7, 10_000)
            .iter()
            .map(|&x| x as i32)
            .collect();
        let extremes: Vec<i32> = (0..9000)
            .map(|i| if i % 2 == 0 { top } else { -top - 1 })
            .collect();
        // Long enough that block numbers take two bytes.
        let long: Vec<i32> = (0..600_000).map(|i| (i / 7) % 311 - 150).collect();
        let signals = [
            Vec::new(),
            vec![5],
            noise(15, bits, 1),
            noise(4096, bits, 2),
            noise(4097, bits, 3),
            tone,
            vec![0; 12_000],
            vec![-top; 5000],
            extremes,
            long,
        ];
        for (i, left) in signals.iter().enumerate() {
            for channels in [1_u16, 2] {
                // The other side is now alike, now not.
                let right: Vec<i32> = match i % 3 {
                    0 => left.iter().map(|&x| x / 2).collect(),
                    1 => noise(left.len(), bits, 9),
                    _ => left.iter().map(|&x| -x.max(-top)).collect(),
                };
                let samples: Vec<i32> = if channels == 1 {
                    left.clone()
                } else {
                    left.iter()
                        .zip(&right)
                        .flat_map(|(&l, &r)| [l, r])
                        .collect()
                };
                let mut writer = FlacWriter::create(&path, R44, channels, bits).unwrap();
                for piece in samples.chunks(1000) {
                    writer.write(piece).unwrap();
                }
                writer.finalize().unwrap();
                let mut reader = claxon::FlacReader::open(&path).unwrap();
                let info = reader.streaminfo();
                assert_eq!(info.sample_rate, 44_100);
                assert_eq!(info.channels, u32::from(channels));
                assert_eq!(info.bits_per_sample, u32::from(bits));
                assert_eq!(info.samples.unwrap_or(0), left.len() as u64);
                let got: Vec<i32> = reader.samples().map(|x| x.unwrap()).collect();
                assert!(got == samples, "{bits} bits, signal {i}, {channels} ch");
                checked += 1;
            }
        }
        // A tone takes well under its own size.
        let mut writer = FlacWriter::create(&path, R48, 1, bits).unwrap();
        writer.write(&signals[5]).unwrap();
        writer.finalize().unwrap();
        let bytes = std::fs::metadata(&path).unwrap().len() as usize;
        let plain = signals[5].len() * usize::from(bits / 8);
        assert!(bytes < plain * 3 / 4, "{bytes} of {plain}");
    }
    assert_eq!(checked, 40);
}

/// Reads the chunks of a RIFF or FORM file.
fn chunks(file: &[u8], big: bool) -> Vec<(String, Vec<u8>)> {
    let size = |b: &[u8]| {
        let b = [b[0], b[1], b[2], b[3]];
        if big {
            u32::from_be_bytes(b) as usize
        } else {
            u32::from_le_bytes(b) as usize
        }
    };
    assert_eq!(size(&file[4..]), file.len() - 8, "the whole size");
    let mut at = 12;
    let mut out = Vec::new();
    while at < file.len() {
        let n = size(&file[at + 4..]);
        let name = String::from_utf8(file[at..at + 4].to_vec()).unwrap();
        out.push((name, file[at + 8..at + 8 + n].to_vec()));
        at += 8 + n + n % 2;
    }
    out
}

#[test]
fn wav_and_aiff_headers_say_what_is_in_them() {
    let dir = Temp::new("pcm");
    let path = dir.0.join("a");
    let samples = [1, -2, 32_767, -32_768, 258, -259];
    let mut writer = PcmWriter::create(&path, PcmContainer::Wav, R44, 2, 16).unwrap();
    writer.write(&samples).unwrap();
    writer.finalize().unwrap();
    let file = std::fs::read(&path).unwrap();
    assert_eq!((&file[..4], &file[8..12]), (&b"RIFF"[..], &b"WAVE"[..]));
    let found = chunks(&file, false);
    assert_eq!(found[0].0, "fmt ");
    // PCM, 2 channels, 44100 Hz, 176400 bytes a second, 4 a frame, 16 bits.
    let fmt = [1, 0, 2, 0, 68, 172, 0, 0, 16, 177, 2, 0, 4, 0, 16, 0];
    assert_eq!(found[0].1, fmt);
    let data: Vec<i32> = found[1]
        .1
        .chunks(2)
        .map(|b| i32::from(i16::from_le_bytes([b[0], b[1]])))
        .collect();
    assert_eq!(data, samples);

    for (rate, rate_bytes) in [
        (R44, [0x40, 0x0E, 0xAC, 0x44]),
        (R48, [0x40, 0x0E, 0xBB, 0x80]),
        (R96, [0x40, 0x0F, 0xBB, 0x80]),
    ] {
        for bits in [16, 24] {
            let mut writer = PcmWriter::create(&path, PcmContainer::Aiff, rate, 1, bits).unwrap();
            // Three frames of 24 bits make an odd number of bytes.
            writer.write(&samples[..3]).unwrap();
            writer.finalize().unwrap();
            let file = std::fs::read(&path).unwrap();
            assert_eq!((&file[..4], &file[8..12]), (&b"FORM"[..], &b"AIFF"[..]));
            let found = chunks(&file, true);
            assert_eq!(found[0].0, "COMM");
            let comm = &found[0].1;
            assert_eq!(comm[..8], [0, 1, 0, 0, 0, 3, 0, bits as u8]);
            assert_eq!(comm[8..12], rate_bytes);
            assert_eq!(comm[12..], [0; 6]);
            assert_eq!(found[1].0, "SSND");
            assert_eq!(found[1].1[..8], [0; 8]);
            let wide = usize::from(bits / 8);
            let data: Vec<i32> = found[1].1[8..]
                .chunks(wide)
                .map(|b| {
                    let mut x = [0; 4];
                    x[..wide].copy_from_slice(b);
                    i32::from_be_bytes(x) >> (32 - bits)
                })
                .collect();
            assert_eq!(data, samples[..3]);
        }
    }
    assert!(PcmWriter::create(&path, PcmContainer::Wav, R44, 2, 24).is_err());
}
