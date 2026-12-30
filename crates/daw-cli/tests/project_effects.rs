//! `daw-cli project effects`, from the command line to the render.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use tonewood_dsp::{read_bwf_wav, write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_project::{inspect, Op, Position, Project};

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let name = format!("tonewood_effects_{tag}_{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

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

/// A song with a decaying tone on a lane of its first part.
fn song(dir: &Temp) -> String {
    let bundle = dir.0.join("Fx.songproj");
    let mut p = Project::create(&bundle, "Fx").unwrap();
    let tone = |i: i32| (i as f32 * 0.05).sin() * 0.5 * (1.0 - i as f32 / 48_000.0);
    let tone: Vec<f32> = (0..48_000).map(tone).collect();
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    write_bwf_wav(bundle.join("Audio/T.wav"), &spec, &[&tone]).unwrap();
    let take = Op::AddTake {
        file: "Audio/T.wav".into(),
        name: "T".into(),
        frames: 48_000,
        sample_rate: 48_000,
        channels: 1,
    };
    let part = p.song().parts[0].id;
    let name = "Lead".into();
    let made = p.apply("Set up", &[take, Op::AddLane { part, name }]);
    let made = made.unwrap().created;
    let clip = Op::AddClip {
        part,
        lane: Some(made[1]),
        take: made[0],
        at: Position::in_song(0),
        source_offset_frames: 0,
        length_frames: 48_000,
    };
    p.apply("Clip", &[clip]).unwrap();
    p.close(Duration::from_secs(60)).unwrap();
    bundle.to_str().unwrap().to_string()
}

#[test]
fn effects_go_in_are_heard_and_come_out() {
    let dir = Temp::new("all");
    let song = song(&dir);
    let part = inspect(&song).unwrap().document.song.parts[0].name.clone();
    let effects = |args: &[&str]| {
        let (ok, said) = project(&[&["effects", &song], args].concat());
        assert!(ok, "{said}");
        said
    };
    let render = |name: &str| {
        let out = dir.0.join(name);
        let (ok, said) = project(&["render", &song, "--out", out.to_str().unwrap()]);
        assert!(ok, "{said}");
        read_bwf_wav(&out).unwrap().channels
    };
    assert!(effects(&[]).contains("No effects"));
    let dry = render("dry.wav");

    let quiet = part.to_lowercase();
    let on_lane = ["add", "--part", &quiet, "--lane", "lead", "--kind"];
    effects(&[&on_lane[..], &["compressor", "--set", "character=opto"]].concat());
    let eq = [
        "eq",
        "--at",
        "0",
        "--set",
        "shape=low_cut",
        "--set",
        "frequency_centi_hz=20000",
    ];
    effects(&[&on_lane[..], &eq].concat());
    let room = ["add", "--part", &part, "--kind", "reverb", "--blend", "400"];
    let said = effects(&[&room[..], &["--set", "space=hall"]].concat());
    for words in [
        "Lead:",
        "0. eq (id",
        "band 0: ",
        "shape=low_cut",
        "1. compressor (id",
        "character=opto",
        "0. reverb (id",
        "blend 40%",
        "decay_ms=2600",
    ] {
        assert!(said.contains(words), "{words}: {said}");
    }
    let (_, info) = project(&["info", &song]);
    assert!(info.contains("1. compressor (id"), "{info}");
    let found = inspect(&song).unwrap();
    assert!(found.report.problems.is_empty());
    let first = &found.document.song.parts[0];
    let [eq, comp] = [0, 1].map(|i| first.lanes[0].effects[i].id.to_string());
    let reverb = first.effects[0].id.to_string();
    let wet = render("wet.wav");
    assert!(wet[0].len() > dry[0].len() + 48_000, "no tail");
    assert!(wet[0][..48_000] != dry[0][..48_000]);

    let said = effects(&["move", "--id", &comp, "--at", "0"]);
    assert!(said.contains("0. compressor"), "{said}");
    let said = effects(&["set", "--id", &reverb, "--off", "--set", "decay_ms=900"]);
    assert!(said.contains(", off") && said.contains("decay_ms=900"));
    effects(&["set", "--id", &eq, "--band", "1", "--set", "q=2000"]);
    let steps = inspect(&song).unwrap().undo_steps;
    for id in [eq, comp, reverb] {
        effects(&["remove", "--id", &id]);
    }
    assert_eq!(inspect(&song).unwrap().undo_steps, steps + 3);
    assert_eq!(render("again.wav"), dry);
}

#[test]
fn what_cannot_be_is_refused_and_the_song_left_alone() {
    let dir = Temp::new("refused");
    let song = song(&dir);
    let before = inspect(&song).unwrap().document;
    let part = before.song.parts[0].name.clone();
    let add = ["add", "--part", &part, "--kind"];
    for (args, why) in [
        (vec!["add", "--part", "Kazoo", "--kind", "eq"], "no part"),
        ([&add[..], &["shimmer"]].concat(), "there are eq"),
        ([&add[..], &["delay", "--set", "speed=3"]].concat(), "speed"),
        (
            [&add[..], &["delay", "--set", "feedback=5000"]].concat(),
            "from 0 to 950",
        ),
        ([&add[..], &["delay", "--band", "0"]].concat(), "no bands"),
        ([&add[..], &["eq", "--blend", "1001"]].concat(), "blend"),
        (vec!["remove", "--id", "999"], "no effect 999"),
        (vec!["set", "--id", "1"], "nothing to set"),
        (vec!["polish"], "effects needs"),
    ] {
        let (ok, said) = project(&[&["effects", &song], &args[..]].concat());
        assert!(!ok && said.contains(why), "{args:?}: {said}");
    }
    assert_eq!(inspect(&song).unwrap().document, before);
    let (ok, said) = project(&["effects", "--kinds"]);
    assert!(ok && said.contains("feedback"), "{said}");
}
