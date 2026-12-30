//! `daw-cli project lanes`, from the command line to the render.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use tonewood_dsp::{read_bwf_wav, write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_project::{inspect, Op, Position, Project};

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn project(args: &[&str]) -> (bool, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_daw-cli"));
    let output = command.arg("project").args(args).output().unwrap();
    let said = [output.stdout, output.stderr].concat();
    let said = String::from_utf8_lossy(&said).into_owned();
    (output.status.success(), said)
}

#[test]
fn voices_are_set_placed_and_heard() {
    let dir = format!("tonewood_lanes_{}", std::process::id());
    let dir = Temp(std::env::temp_dir().join(dir));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let bundle = dir.0.join("Stack.songproj");
    let song = bundle.to_str().unwrap();
    assert!(project(&["new", song]).0);
    let lanes = |args: &[&str]| project(&[&["lanes", song], args].concat());
    assert!(lanes(&[]).1.contains("No lanes"));
    for (name, voice) in [("Low one", "low"), ("Top", "high"), ("Tune", "lead")] {
        let (ok, said) = lanes(&["add", "--part", "vocals", "--name", name, "--voice", voice]);
        assert!(ok, "{said}");
    }
    let ids: Vec<_> = {
        let found = inspect(&bundle).unwrap();
        // Each was one step.
        assert_eq!(found.undo_steps, 3);
        let lanes = &found.document.song.parts[0].lanes;
        lanes.iter().map(|l| l.id).collect()
    };
    let (_, said) = project(&["info", song]);
    for line in [
        format!("Low one (id {}), low: 50% right, blend 50%", ids[0]),
        format!("Top (id {}), high: 50% left, blend 50%", ids[1]),
        format!("Tune (id {}), lead: middle, blend 50%", ids[2]),
    ] {
        assert!(said.contains(&line), "{line}: {said}");
    }

    // A steady tone on the low harmony.
    let mut p = Project::open(&bundle).unwrap();
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    write_bwf_wav(bundle.join("Audio/T.wav"), &spec, &[&[0.25; 4800]]).unwrap();
    let take = Op::AddTake {
        file: "Audio/T.wav".into(),
        name: "T".into(),
        frames: 4800,
        sample_rate: 48_000,
        channels: 1,
    };
    let take = p.apply("Take", &[take]).unwrap().created[0];
    let clip = Op::AddClip {
        part: p.song().parts[0].id,
        lane: Some(ids[0]),
        take,
        at: Position::in_song(0),
        source_offset_frames: 0,
        length_frames: 4800,
    };
    p.apply("Clip", &[clip]).unwrap();
    p.close(Duration::from_secs(60)).unwrap();

    let out = dir.0.join("out.wav");
    let out = out.to_str().unwrap();
    let render = |more: &[&str]| {
        let (ok, said) = project(&[&["render", song, "--out", out], more].concat());
        assert!(ok, "{said}");
        let wav = read_bwf_wav(out).unwrap().channels;
        ([wav[0][2000], wav[1][2000]], said)
    };
    let near = |got: [f32; 2], want: [f32; 2]| {
        let off = got.iter().zip(want).map(|(a, b)| (a - b).abs());
        assert!(off.fold(0.0, f32::max) < 1e-6, "{got:?}, not {want:?}");
    };
    let full = [0.25 * 0.5_f32.sqrt(), 0.25 * 1.5_f32.sqrt()];
    near(render(&[]).0, full);
    let back = 10.0_f32.powf(-9.0 / 20.0);
    let top = ids[1].to_string();
    let (got, said) = render(&["--recording", &top]);
    near(got, full.map(|x| x * back));
    assert!(said.contains("while Top is recorded"), "{said}");
    near(render(&["--recording", &ids[2].to_string()]).0, full);

    let low = ids[0].to_string();
    let (ok, said) = lanes(&["set", "--id", &low, "--pan", "-1000"]);
    assert!(ok && said.contains("100% left (by hand)"), "{said}");
    near(render(&[]).0, [0.25 * 2.0_f32.sqrt(), 0.0]);
    let (ok, said) = lanes(&["set", "--id", &low, "--pan", "auto", "--voice", "none"]);
    assert!(ok && said.contains("Low one (id"), "{said}");
    near(render(&[]).0, [0.25; 2]);

    for (args, why) in [
        (&["set", "--id", &low][..], "nothing to set"),
        (&["set", "--id", &low, "--pan", "1001"], "pan"),
        (&["set", "--id", "999", "--blend", "1"], "no lane 999"),
        (&["set", "--id", &low, "--voice", "alto"], "no voice"),
        (&["add", "--part", "vocals"], "missing --name"),
        (&["sing"], "add or set"),
    ] {
        let (ok, said) = lanes(args);
        assert!(!ok && said.contains(why), "{args:?}: {said}");
    }
    for more in [
        &["--recording", "999"][..],
        &["--recording", &top, "--stems"],
    ] {
        let (ok, said) = project(&[&["render", song, "--out", out], more].concat());
        assert!(!ok, "{said}");
    }
}
