//! `daw-cli project instrument` and `notes`, from the command line to the
//! render.

use std::path::PathBuf;
use std::process::Command;

use tonewood_dsp::read_bwf_wav;
use tonewood_project::inspect;

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let name = format!("tonewood_notes_{tag}_{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn song(&self) -> String {
        let song = self.0.join("Keys.songproj").to_str().unwrap().to_string();
        let (ok, said) = project(&["new", &song]);
        assert!(ok, "{said}");
        song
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

fn done(args: &[&str]) -> String {
    let (ok, said) = project(args);
    assert!(ok, "{args:?}: {said}");
    said
}

#[test]
fn a_song_is_played_from_the_command_line() {
    let dir = Temp::new("all");
    let song = dir.song();
    assert!(done(&["instrument", &song]).contains("No instruments"));
    assert!(done(&["notes", &song]).contains("No notes"));
    let parts = inspect(&song).unwrap().document.song.parts;
    let [first, second] = [0, 1].map(|i| parts[i].name.clone());

    let set = ["instrument", &song, "set", "--part", &first, "--kind"];
    let bars = ["organ", "--set", "upper=008765432"];
    let said = done(&[&set[..], &bars].concat());
    assert!(said.contains("upper=008765432"), "{said}");
    let add = ["notes", &song, "add", "--part", &first];
    let chords = ["--chords", "C,Am7", "--pedal", "0-3,3.5-7"];
    let said = done(&[&add[..], &chords].concat());
    assert!(
        said.contains("0 quarter(s) after the start, 8 long, 9 note(s) from C2 to G4, 4 control"),
        "{said}"
    );
    let quiet = second.to_lowercase();
    let set = ["instrument", &song, "set", "--part", &quiet, "--kind"];
    done(&[&set[..], &["synth", "--preset", "pluck"]].concat());
    let add = ["notes", &song, "add", "--part", &quiet];
    let notes = ["--at", "1.5", "--notes", "C4:100,F#4@0.5+0.25"];
    let said = done(&[&add[..], &notes].concat());
    let line = "1.5 quarter(s) after the start, 1 long, 2 note(s) from C4 to F#4";
    assert!(said.contains(line), "{said}");
    let info = done(&["info", &song]);
    assert!(info.contains(line) && info.contains(": synth"), "{info}");

    done(&["check", &song]);

    // Both are heard, and each has its stem.
    let render = |name: &str| {
        let out = dir.0.join(name);
        done(&["render", &song, "--out", out.to_str().unwrap()]);
        read_bwf_wav(&out).unwrap().channels
    };
    let peak = |x: &[f32]| x.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    let whole = render("whole.wav");
    assert!(peak(&whole[0]) > 0.05);
    let stems = dir.0.join("stems");
    done(&["render", &song, "--stems", "--out", stems.to_str().unwrap()]);
    assert_eq!(std::fs::read_dir(&stems).unwrap().count(), 2);

    let change = ["instrument", &song, "change", "--part", &quiet];
    let said = done(&[&change[..], &["--set", "cutoff_centi_hz=100000"]].concat());
    assert!(said.contains("cutoff_centi_hz=100000"), "{said}");
    assert_ne!(render("darker.wav"), whole);

    let clips = inspect(&song).unwrap().document.song.note_clips;
    for clip in clips {
        done(&["notes", &song, "remove", "--id", &clip.id.to_string()]);
    }
    done(&["instrument", &song, "remove", "--part", &quiet]);
    let out = dir.0.join("empty.wav");
    let (ok, said) = project(&["render", &song, "--out", out.to_str().unwrap()]);
    assert!(!ok && said.contains("nothing to render"), "{said}");
}

#[test]
fn what_cannot_be_is_refused_and_the_song_left_alone() {
    let dir = Temp::new("refused");
    let song = dir.song();
    let before = inspect(&song).unwrap().document;
    let part = before.song.parts[0].name.clone();
    let set = ["instrument", &song, "set", "--part", &part, "--kind"];
    let add = ["notes", &song, "add", "--part", &part];
    for (args, why) in [
        ([&set[..], &["kazoo"]].concat(), "there are organ"),
        ([&set[..], &["organ", "--preset", "saw"]].concat(), "preset"),
        (
            [&set[..], &["organ", "--set", "upper=888"]].concat(),
            "upper",
        ),
        ([&set[..], &["synth", "--set", "bark=1"]].concat(), "bark"),
        ([&add[..], &["--notes", "H3"]].concat(), "not a note"),
        (
            [&add[..], &["--lane", "x", "--notes", "C3"]].concat(),
            "lanes",
        ),
        (
            [&add[..], &["--section", "x", "--notes", "C3"]].concat(),
            "no section",
        ),
        ([&add[..], &["--at", "-1", "--notes", "C3"]].concat(), ""),
        (add.to_vec(), "give --notes"),
        (
            vec!["notes", &song, "remove", "--id", "999"],
            "no such note clip",
        ),
        (vec!["notes", &song, "hum"], "notes needs"),
        (vec!["instrument", &song, "tune"], "instrument needs"),
        (
            vec!["instrument", &song, "change", "--part", &part],
            "nothing to change",
        ),
        (vec!["instrument", &song, "remove", "--part", &part], ""),
    ] {
        let (ok, said) = project(&args);
        assert!(!ok && said.contains(why), "{args:?}: {said}");
    }
    assert_eq!(inspect(&song).unwrap().document, before);
    let kinds = done(&["instrument", "--kinds"]);
    for words in ["9 drawbars", "starts at 888000000", "pluck", "bark"] {
        assert!(kinds.contains(words), "{words}: {kinds}");
    }
}
