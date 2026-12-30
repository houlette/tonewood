//! P6.2 headless checks of the export: dither, sample-rate conversion, the way
//! to the file and Band Part stems.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{Dither, ExportResampler, Quantizer, SampleRate, StudioRoom};
use tonewood_playback::{Player, PlayerConfig};
use tonewood_project::{Id, Op, Position, Song};

use crate::export_cmd::{Chain, Depth, ExportOptions, FileKind};
use crate::graph_checks::GraphCheck;
use crate::playback_checks::{add_clip, new_song, noise, open, render, saved, take};
use crate::project_checks::{ensure, run, text, Outcome};

fn sine(hz: f64, rate: SampleRate, amplitude: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (amplitude * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

/// The amplitude of `hz` in `x`.
fn level(x: &[f32], hz: f64, rate: SampleRate) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &x) in x.iter().enumerate() {
        let (sin, cos) = (TAU * hz * i as f64 / rate.as_f64()).sin_cos();
        re += f64::from(x) * cos;
        im += f64::from(x) * sin;
    }
    2.0 * re.hypot(im) / x.len() as f64
}

fn db(x: f64) -> f64 {
    20.0 * x.log10()
}

fn check_dither(_: &Path) -> Outcome {
    let rate = SampleRate::Hz44100;
    // One and a half 16-bit steps high.
    let x = sine(997.0, rate, 1.5 / 32_768.0, 44_100);
    let mut found = Vec::new();
    for dither in [Dither::Tpdf, Dither::Shaped] {
        let mut q = Quantizer::new(16, 1, rate, dither, 1).ok_or("no quantizer")?;
        let mut y = Vec::new();
        q.process(&x, &mut y);
        let y: Vec<f32> = y.iter().map(|&y| y as f32 / 32_768.0).collect();
        let worst = [2.0, 3.0, 5.0, 7.0]
            .iter()
            .fold(0.0_f64, |m, h| m.max(level(&y, h * 997.0, rate)));
        ensure(
            db(worst) < -126.0,
            "a harmonic shows: the error follows the signal",
        )?;
        let error: f64 = x
            .iter()
            .zip(&y)
            .map(|(&x, &y)| (f64::from(y - x) * 32_768.0).powi(2))
            .sum::<f64>()
            / x.len() as f64;
        if dither == Dither::Tpdf {
            ensure((error - 0.25).abs() < 0.01, "TPDF noise is not 0.5 LSB")?;
        }
        found.push(format!("{dither:?} harmonics under {:.0} dB", db(worst)));
    }
    Ok(format!("quiet 16-bit sine: {}", found.join(", ")))
}

fn convert(x: &[f32], from: SampleRate, to: SampleRate) -> Vec<f32> {
    let mut resampler = ExportResampler::new(from, to, 1);
    let mut out = [Vec::new()];
    resampler.push(&[x], &mut out);
    resampler.finish(&mut out);
    let [out] = out;
    out
}

fn check_conversion(_: &Path) -> Outcome {
    let (from, to) = (SampleRate::Hz48000, SampleRate::Hz44100);
    let mut ripple = 0.0_f64;
    for hz in [50.0, 1000.0, 10_000.0, 20_000.0] {
        let y = convert(&sine(hz, from, 1.0, 9600), from, to);
        ensure(y.len() == 8820, "wrong length")?;
        // A whole number of cycles, away from the ends.
        ripple = ripple.max(db(level(&y[2205..6615], hz, to)).abs());
    }
    ensure(ripple < 0.001, "the passband is not flat")?;
    let y = convert(&sine(23_000.0, from, 1.0, 9600), from, to);
    let alias = y[2205..6615].iter().fold(0.0_f32, |m, x| m.max(x.abs()));
    let alias = db(alias.into());
    ensure(alias < -130.0, "23 kHz folds back")?;
    Ok(format!(
        "48 to 44.1 kHz: within {ripple:.6} dB to 20 kHz, 23 kHz down to {alias:.0} dB"
    ))
}

fn check_blocks(dir: &Path) -> Outcome {
    let (source, frames) = (SampleRate::Hz48000, 30_000);
    let (left, right) = (noise(1, frames), noise(2, frames));
    let options = ExportOptions {
        cd: true,
        gain_db: 18.0,
        limit_dbtp: Some(-1.0),
        ..ExportOptions::default()
    };
    let format = options.format(FileKind::Wav, source, Depth::Float32)?;
    let mut files = Vec::new();
    for block in [frames, 4096, 37] {
        let path = dir.join(format!("{block}.wav"));
        let mut chain = Chain::create(&path, &path, source, format, 2, &options, 0, None)?;
        for (left, right) in left.chunks(block).zip(right.chunks(block)) {
            chain.push(left, right)?;
        }
        let written = chain.finish()?;
        ensure(written.frames == 27_563, "wrong length")?;
        ensure(written.measured.true_peak <= -0.99, "above the ceiling")?;
        files.push(std::fs::read(path).map_err(text)?);
    }
    ensure(
        files[0] == files[1] && files[0] == files[2],
        "the block size changes the file",
    )?;
    Ok("converted, limited, dithered CD file identical in blocks of 37, 4096 and whole".into())
}

fn stem(bundle: &Path, song: &Song, part: Id) -> Result<[Vec<f32>; 2], String> {
    let config = PlayerConfig {
        stem: Some(part),
        ..PlayerConfig::default()
    };
    let (mut player, mut audio) = Player::open(bundle, song, config).map_err(text)?;
    render(&mut player, &mut audio, 512)
}

fn check_stems(dir: &Path) -> Outcome {
    let (mut p, bundle) = new_song(dir)?;
    let parts = [p.song().parts[0].id, p.song().parts[1].id];
    let mut ops = vec![Op::SetStudioRoom(StudioRoom::Barn)];
    for (i, &part) in parts.iter().enumerate() {
        let audio = [noise(3 + i as u32, 48_000)];
        let t = take(&mut p, &format!("Take {i}"), &audio)?;
        ops.push(add_clip(part, t, Position::in_song(0), 48_000));
        ops.push(Op::SetDistance {
            part,
            distance: 600,
        });
    }
    ops.push(Op::SetMakeRoom {
        part: parts[1],
        key: parts[0],
        band: tonewood_dsp::ClearBand::Vocal,
        amount: Some(600),
    });
    p.apply("Mix", &ops).map_err(text)?;
    let song = saved(p)?;
    let (mut player, mut audio) = open(&bundle, &song, 0)?;
    let mix = render(&mut player, &mut audio, 512)?;
    let stems = [
        stem(&bundle, &song, parts[0])?,
        stem(&bundle, &song, parts[1])?,
    ];
    let mut worst = 0.0_f64;
    for side in 0..2 {
        for stem in &stems {
            ensure(stem[side].len() == mix[side].len(), "not of one length")?;
        }
        for (i, &want) in mix[side].iter().enumerate() {
            let sum = f64::from(stems[0][side][i]) + f64::from(stems[1][side][i]);
            worst = worst.max((sum - f64::from(want)).abs());
        }
    }
    ensure(worst < 3.0e-6, "the stems do not add up to the mix")?;
    Ok(format!(
        "two stems with a room and making room add up to the mix within {:.0} dBFS",
        db(worst.max(1.0e-12))
    ))
}

pub fn run_export_checks() -> Vec<GraphCheck> {
    vec![
        run("export_dither", check_dither),
        run("export_rate_conversion", check_conversion),
        run("export_block_size", check_blocks),
        run("export_stems_sum", check_stems),
    ]
}
