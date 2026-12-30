//! `daw-cli project phase`, from the command line.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_project::{Op, Position, Project};

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn phase(song: &str) -> (bool, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_daw-cli"));
    let output = command.args(["project", "phase", song]).output().unwrap();
    let said = [output.stdout, output.stderr].concat();
    let said = String::from_utf8_lossy(&said).into_owned();
    (output.status.success(), said)
}

#[test]
fn it_says_which_microphone_is_late_and_what_it_costs() {
    let dir = format!("tonewood_phase_{}", std::process::id());
    let dir = Temp(std::env::temp_dir().join(dir));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let bundle = dir.0.join("Mics.songproj");
    let song = bundle.to_str().unwrap();
    Project::create(&bundle, "Mics")
        .and_then(|p| p.close(Duration::from_secs(60)))
        .unwrap();
    let (ok, said) = phase(song);
    assert!(ok && said.contains("No two lanes"), "{said}");

    let mut x = 1_u32;
    let mut noise = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as f32 / u32::MAX as f32 - 0.5
    };
    let neck: Vec<f32> = (0..100_000).map(|_| noise()).collect();
    let body = [&[0.0; 48], &neck[..neck.len() - 48]].concat();
    let mut p = Project::open(&bundle).unwrap();
    let part = p.song().parts[1].id;
    for (name, audio) in [("Neck", &neck), ("Body", &body)] {
        let file = format!("Audio/{name}.wav");
        let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
        write_bwf_wav(bundle.join(&file), &spec, &[&audio[..]]).unwrap();
        let take = Op::AddTake {
            file,
            name: format!("{name} 1"),
            frames: audio.len() as u64,
            sample_rate: 48_000,
            channels: 1,
        };
        let take = p.apply("Take", &[take]).unwrap().created[0];
        let name = name.to_string();
        let lane = Op::AddLane { part, name };
        let lane = p.apply("Lane", &[lane]).unwrap().created[0];
        let clip = Op::AddClip {
            part,
            lane: Some(lane),
            take,
            // One second in.
            at: Position::in_song(1920),
            source_offset_frames: 0,
            length_frames: audio.len() as u64,
        };
        p.apply("Clip", &[clip]).unwrap();
    }
    p.close(Duration::from_secs(60)).unwrap();

    let (ok, said) = phase(song);
    assert!(ok, "{said}");
    for line in [
        "Neck and Body, from 0:01.0 (Neck 1 and Body 1):",
        "Body comes 1.00 ms (48 frames) after Neck. ",
        "is lost; lined up, 0.",
    ] {
        assert!(said.contains(line), "{line}: {said}");
    }

    std::fs::remove_file(bundle.join("Audio/Body.wav")).unwrap();
    let (ok, said) = phase(song);
    assert!(ok, "{said}");
    assert!(
        said.contains("Audio/Body.wav is missing; not compared"),
        "{said}"
    );
    assert!(!phase("nowhere.songproj").0);
}
