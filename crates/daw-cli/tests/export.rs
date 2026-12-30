//! `daw-cli export`: a finished WAV into the formats it is handed out in.

use std::f64::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tonewood_dsp::{
    read_bwf_wav, write_bwf_wav, LoudnessMeter, SampleRate, WavBitDepth, WavSpec,
};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("tw-export-cli-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn export(input: &Path, out: &Path, flags: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_daw-cli"))
        .arg("export")
        .arg(input)
        .arg("--out")
        .arg(out)
        .args(flags)
        .output()
        .unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), said)
}

fn ok(input: &Path, out: &Path, flags: &[&str]) -> (Vec<u8>, String) {
    let (success, said) = export(input, out, flags);
    assert!(success, "{said}");
    (fs::read(out).unwrap(), said)
}

fn write(path: &Path, rate: SampleRate, channels: &[&[f32]]) {
    let spec = WavSpec::new(rate, channels.len() as u16, WavBitDepth::Float32);
    write_bwf_wav(path, &spec, channels).unwrap();
}

fn sine(hz: f64, rate: f64, amplitude: f64, phase: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (amplitude * (TAU * hz * i as f64 / rate + phase).sin()) as f32)
        .collect()
}

/// The samples of a 16-bit WAV with a plain header.
fn cd_samples(file: &[u8]) -> Vec<i16> {
    assert_eq!(&file[36..40], b"data");
    file[44..]
        .chunks(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

#[test]
fn a_cd_file_is_44100_16_bit_stereo_dithered_and_repeatable() {
    let dir = Temp::new("cd");
    let input = dir.0.join("in.wav");
    let tone = sine(1000.0, 48_000.0, 0.5, 0.0, 48_000);
    write(&input, SampleRate::Hz48000, &[&tone]);
    let out = dir.0.join("cd.wav");
    let (file, said) = ok(&input, &out, &["--cd"]);
    for words in [
        "44100 frames",
        "44100 Hz, 16-bit, TPDF dither",
        "from 48000",
    ] {
        assert!(said.contains(words), "{words}: {said}");
    }
    // PCM, stereo, 44100 Hz, 16 bits.
    assert_eq!(file[20..28], [1, 0, 2, 0, 0x44, 0xAC, 0, 0]);
    assert_eq!(file[34..36], [16, 0]);
    let samples = cd_samples(&file);
    assert_eq!(samples.len(), 2 * 44_100);
    // The mono sound is on both sides, each with its own dither.
    let apart = samples.chunks(2).filter(|f| f[0] != f[1]).count();
    assert!(apart > 10_000, "{apart}");
    assert!(samples.chunks(2).all(|f| (f[0] - f[1]).abs() <= 3));
    let peak = samples.iter().map(|x| x.unsigned_abs()).max().unwrap();
    assert!((16_383..=16_386).contains(&peak), "{peak}");

    assert_eq!(ok(&input, &out, &["--cd"]).0, file);
    assert_ne!(ok(&input, &out, &["--cd", "--seed", "2"]).0, file);
    let (shaped, said) = ok(&input, &out, &["--cd", "--dither", "shaped"]);
    assert!(said.contains("noise-shaped dither"), "{said}");
    assert_ne!(shaped, file);

    // AIFF holds the same numbers.
    let (aiff, _) = ok(&input, &dir.0.join("cd.aif"), &["--cd"]);
    assert_eq!(&aiff[8..12], b"AIFF");
    let data: Vec<i16> = aiff[54..]
        .chunks(2)
        .map(|b| i16::from_be_bytes([b[0], b[1]]))
        .collect();
    assert_eq!(data, samples);
}

#[test]
fn a_file_at_the_same_rate_and_depth_is_not_changed() {
    let dir = Temp::new("same");
    let input = dir.0.join("in.wav");
    let left: Vec<f32> = (-32_768..32_768)
        .map(|i: i32| i as f32 / 32_768.0)
        .collect();
    let right: Vec<f32> = left.iter().rev().copied().collect();
    write(&input, SampleRate::Hz44100, &[&left, &right]);
    // Every 16-bit value comes through as itself.
    let flags = ["--bit-depth", "16", "--dither", "none"];
    let (file, _) = ok(&input, &dir.0.join("a.wav"), &flags);
    let want: Vec<i16> = left
        .iter()
        .zip(&right)
        .flat_map(|(&l, &r)| [(l * 32_768.0) as i16, (r * 32_768.0) as i16])
        .collect();
    assert_eq!(cd_samples(&file), want);
    // And 24-bit values too, also by way of a 24-bit WAV.
    let first = dir.0.join("b.wav");
    let (file, said) = ok(&input, &first, &["--bit-depth", "24"]);
    assert!(!said.contains("dither"), "{said}");
    assert_eq!(ok(&first, &dir.0.join("c.wav"), &[]).0, file);
    let (dithered, _) = ok(&input, &dir.0.join("d.wav"), &["--dither", "tpdf"]);
    assert_ne!(dithered, file);
    // 32f is the sound itself.
    let floats = dir.0.join("e.wav");
    ok(&input, &floats, &["--bit-depth", "32f"]);
    assert_eq!(read_bwf_wav(&floats).unwrap().channels, [left, right]);
}

#[test]
fn a_flac_file_has_the_right_stream_information() {
    let dir = Temp::new("flac");
    let input = dir.0.join("in.wav");
    let tone = sine(300.0, 96_000.0, 0.5, 0.0, 9600);
    write(&input, SampleRate::Hz96000, &[&tone, &tone]);
    let (file, said) = ok(&input, &dir.0.join("out.flac"), &["--sample-rate", "48000"]);
    assert!(said.contains("24-bit FLAC"), "{said}");
    let reader = claxon::FlacReader::new(&file[..]).unwrap();
    let info = reader.streaminfo();
    assert_eq!(
        (info.sample_rate, info.channels, info.bits_per_sample),
        (48_000, 2, 24)
    );
    assert_eq!(info.samples, Some(4800));
}

#[test]
fn the_limiter_holds_at_the_files_rate_and_overs_are_reported() {
    let dir = Temp::new("peaks");
    let input = dir.0.join("in.wav");
    // A square wave at full scale: conversion rings well above it.
    let square: Vec<f32> = (0..96_000)
        .map(|i| if (i / 37) % 2 == 0 { 0.99 } else { -0.99 })
        .collect();
    write(&input, SampleRate::Hz48000, &[&square, &square]);
    let out = dir.0.join("out.wav");
    let (_, said) = ok(&input, &out, &["--cd"]);
    assert!(said.contains("the file is clipped"), "{said}");
    assert!(
        said.contains("samples did not fit and were held"),
        "{said}"
    );

    let (file, said) = ok(&input, &out, &["--cd", "--limit", "-1"]);
    assert!(said.contains("limited to -1.00 dBTP"), "{said}");
    assert!(!said.contains("warning"), "{said}");
    let samples = cd_samples(&file);
    assert_eq!(samples.len(), 2 * 88_200);
    // Measured again, from the file alone.
    let side: Vec<f32> = samples
        .iter()
        .step_by(2)
        .map(|&x| f32::from(x) / 32_768.0)
        .collect();
    let mut meter = LoudnessMeter::new(SampleRate::Hz44100);
    meter.process(&side, &side);
    let report = meter.finish();
    assert!(report.true_peak <= -0.99, "{}", report.true_peak);
}

#[test]
fn what_cannot_be_written_is_refused_and_nothing_is_left() {
    let dir = Temp::new("refused");
    let input = dir.0.join("in.wav");
    write(&input, SampleRate::Hz96000, &[&[0.1; 100]]);
    let before = fs::read(&input).unwrap();
    let song = dir.0.join("A.songproj");
    fs::create_dir(&song).unwrap();
    for (out, flags) in [
        ("a.mp3", &[][..]),
        ("a.flac", &["--cd"][..]),
        ("a.wav", &["--cd", "--bit-depth", "24"][..]),
        ("a.aiff", &["--bit-depth", "32f"][..]),
        ("a.wav", &["--bit-depth", "32f", "--dither", "tpdf"][..]),
        ("a.wav", &["--dither", "shaped"][..]),
        ("a.wav", &["--sample-rate", "22050"][..]),
        ("A.songproj/a.wav", &[][..]),
        ("in.wav", &[][..]),
    ] {
        let (success, said) = export(&input, &dir.0.join(out), flags);
        assert!(!success, "{out} {flags:?}: {said}");
    }
    let (success, said) = export(&dir.0.join("none.wav"), &dir.0.join("a.wav"), &[]);
    assert!(!success, "{said}");
    fs::write(dir.0.join("bad.wav"), b"RIFF nonsense").unwrap();
    let (success, said) = export(&dir.0.join("bad.wav"), &dir.0.join("a.wav"), &[]);
    assert!(!success, "{said}");
    assert_eq!(fs::read(&input).unwrap(), before);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
    assert_eq!(fs::read_dir(&song).unwrap().count(), 0);
}
