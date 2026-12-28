//! `daw-cli project render` as a user runs it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use tonewood_dsp::{read_bwf_wav, write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_project::{Op, Position, Project, PPQ};

const WAIT: Duration = Duration::from_secs(60);

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("tonewood_render_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A loud take used twice: a pickup into the first section and, at the same
/// time as it, a clip that doubles it over full scale.
fn song(dir: &Path) -> PathBuf {
    let bundle = dir.join("Song.songproj");
    let mut p = Project::create(&bundle, "Song").unwrap();
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    write_bwf_wav(bundle.join("Audio/loud.wav"), &spec, &[&[0.75; 48_000]]).unwrap();
    let take = p
        .apply(
            "Take",
            &[Op::AddTake {
                file: "Audio/loud.wav".into(),
                name: "Loud".into(),
                frames: 48_000,
                sample_rate: 48_000,
                channels: 1,
            }],
        )
        .unwrap()
        .created[0];
    let arrangement = p.song().arrangements[0].id;
    let section = p
        .apply(
            "Section",
            &[Op::AddSection {
                arrangement,
                index: 0,
                name: "Verse".into(),
                length_ticks: 8 * PPQ,
                time_signature: None,
            }],
        )
        .unwrap()
        .created[0];
    for part in 0..2 {
        let part = p.song().parts[part].id;
        p.apply(
            "Clip",
            &[Op::AddClip {
                part,
                lane: None,
                take,
                at: Position::in_section(section, -PPQ),
                source_offset_frames: 0,
                length_frames: 48_000,
            }],
        )
        .unwrap();
    }
    p.close(WAIT).unwrap();
    bundle
}

fn render(bundle: &Path, out: &Path, flags: &[&str]) -> (Output, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_daw-cli"))
        .args(["project", "render"])
        .arg(bundle)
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
    (output, said)
}

#[test]
fn a_pickup_is_announced_and_a_hot_mix_warned_about() {
    let dir = Temp::new("pickup");
    let bundle = song(&dir.0);
    let out = dir.0.join("out/mix.wav");
    let (output, said) = render(&bundle, &out, &[]);
    assert!(output.status.success(), "{said}");
    for words in [
        "starts 24000 frames (0.500 s) before",
        "peak 3.52 dBFS",
        "LUFS, loudest 3 s",
        "dBTP",
        "above 0 dBFS",
    ] {
        assert!(said.contains(words), "{words}: {said}");
    }
    let wav = read_bwf_wav(&out).unwrap();
    assert_eq!(wav.spec.time_reference, 0);
    assert!(wav.spec.description.contains("24000 frames before"));
    // Pickup half a second early, then silence to the end of the two bars.
    assert_eq!(wav.channels[0].len(), 24_000 + 192_000);
    assert_eq!(wav.channels[0][..48_000], vec![1.5; 48_000]);
    assert!(wav.channels[1][48_000..].iter().all(|&x| x == 0.0));

    let (output, said) = render(&bundle, &out, &["--bit-depth", "24"]);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("the file is clipped"), "{said}");
    assert_eq!(read_bwf_wav(&out).unwrap().channels[0][0], 1.0);
    let (output, said) = render(&bundle, &out, &["--sample-rate", "44100"]);
    assert!(!output.status.success());
    assert!(said.contains("\"Loud\" (48000 Hz)"), "{said}");
}

#[test]
fn missing_audio_is_refused_unless_allowed() {
    let dir = Temp::new("missing");
    let bundle = song(&dir.0);
    fs::remove_file(bundle.join("Audio/loud.wav")).unwrap();
    let out = dir.0.join("mix.wav");
    fs::write(&out, b"an earlier render").unwrap();
    let (output, said) = render(&bundle, &out, &[]);
    assert!(!output.status.success());
    assert!(said.contains("Audio/loud.wav is missing"), "{said}");
    assert_eq!(fs::read(&out).unwrap(), b"an earlier render");
    let (output, said) = render(&bundle, &out, &["--allow-missing"]);
    assert!(output.status.success(), "{said}");
    assert!(
        said.contains("warning: Audio/loud.wav is missing"),
        "{said}"
    );
    assert!(read_bwf_wav(&out).unwrap().channels[0]
        .iter()
        .all(|&x| x == 0.0));
    // Nothing is left beside it.
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
}

#[test]
fn nothing_is_written_into_the_song() {
    let dir = Temp::new("inside");
    let bundle = song(&dir.0);
    let take = bundle.join("Audio/loud.wav");
    let before = fs::read(&take).unwrap();
    for out in [
        take.clone(),
        bundle.join("mix.wav"),
        bundle.join("new/mix.wav"),
    ] {
        let (output, said) = render(&bundle, &out, &[]);
        assert!(!output.status.success(), "{said}");
        assert!(said.contains("outside the .songproj"), "{said}");
    }
    assert!(!bundle.join("new").exists() && !bundle.join("mix.wav").exists());
    // Links to a take are replaced, not written through.
    for (name, soft) in [("soft.wav", true), ("hard.wav", false)] {
        let out = dir.0.join(name);
        if soft {
            std::os::unix::fs::symlink(&take, &out).unwrap();
        } else {
            fs::hard_link(&take, &out).unwrap();
        }
        let (output, said) = render(&bundle, &out, &[]);
        assert!(output.status.success(), "{said}");
    }
    assert_eq!(fs::read(&take).unwrap(), before);
}
