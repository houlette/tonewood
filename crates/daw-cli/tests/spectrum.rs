//! `daw-cli spectrum` on real files.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tonewood_dsp::{write_bwf_wav, SampleRate, SineGenerator, WavBitDepth, WavSpec};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("tonewood_spectrum_{name}_{id}"));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// A mono recording of one tone.
    fn tone(&self, name: &str, hz: f64, level: f64, frames: usize) -> PathBuf {
        let rate = SampleRate::Hz48000;
        let mut audio = vec![0.0; frames];
        SineGenerator::new(hz, level, rate).fill_slice(&mut audio);
        let path = self.0.join(name);
        let spec = WavSpec::new(rate, 1, WavBitDepth::Float32);
        write_bwf_wav(&path, &spec, &[&audio]).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn spectrum(args: &[&Path]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_daw-cli"))
        .arg("spectrum")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn it_shows_the_eq_and_what_hides_a_part() {
    let dir = Folder::new("shows");
    let guitar = dir.tone("guitar.wav", 632.5, 0.1, 48_000);
    let organ = dir.tone("organ.wav", 632.5, 0.5, 48_000);
    let csv = dir.0.join("tables/guitar.csv");
    let out = spectrum(&[
        "--input".as_ref(),
        &guitar,
        "--band".as_ref(),
        "bell:632.5:-6:1".as_ref(),
        "--against".as_ref(),
        &organ,
        "--csv".as_ref(),
        &csv,
    ]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(text.contains("hidden most at 6"), "{text}");
    let table = fs::read_to_string(&csv).unwrap();
    let mut lines = table.lines();
    let head = lines.next().unwrap();
    assert_eq!(head, "hz,level_db,after_eq_db,others_db,hidden_db");
    let rows: Vec<Vec<f64>> = lines
        .map(|l| l.split(',').map(|x| x.parse().unwrap()).collect())
        .collect();
    assert_eq!(rows.len(), 241);
    // -20 dBFS, 6 dB less after the EQ, against -6 dBFS: hidden by 14 dB.
    for (got, want) in rows[120].iter().zip([632.46, -20.0, -26.0, -6.02, 13.98]) {
        assert!((got - want).abs() < 0.1, "{:?}", rows[120]);
    }
}

#[test]
fn it_refuses_what_it_cannot_do() {
    let dir = Folder::new("refuses");
    let take = dir.tone("take.wav", 440.0, 0.5, 48_000);
    let short = dir.tone("short.wav", 440.0, 0.5, 5000);
    let before = fs::read(&take).unwrap();
    let input = Path::new("--input");
    for (args, why) in [
        (vec![], "--input is required"),
        (vec![input, &short], "shorter than 171 ms"),
        (vec![input, &take, "--csv".as_ref(), &take], "another file"),
        (vec![input, "missing.wav".as_ref()], "missing.wav"),
    ] {
        let out = spectrum(&args);
        assert!(!out.status.success(), "{args:?}");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(error.contains(why), "{error}");
    }
    assert_eq!(fs::read(&take).unwrap(), before);
}
