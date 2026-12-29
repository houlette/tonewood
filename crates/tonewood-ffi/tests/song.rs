//! Song files through the C functions, as the app uses them.

mod common;

use std::ffi::CStr;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::Instant;

use common::*;
use serde_json::Value;
use tonewood_ffi::*;

struct Song(*mut TonewoodSong);

impl Drop for Song {
    fn drop(&mut self) {
        // SAFETY: the test is done with it.
        unsafe { tonewood_song_close(self.0) };
    }
}

type Answer = Result<(), (i32, String)>;

fn answer(call: impl FnOnce(*mut TonewoodSongResult)) -> Answer {
    // SAFETY: zero is a valid result.
    let mut result: TonewoodSongResult = unsafe { std::mem::zeroed() };
    result.code = -1;
    call(&mut result);
    match result.code {
        TONEWOOD_SONG_OK => Ok(()),
        code => Err((code, text(&result.text))),
    }
}

impl Song {
    fn create(file: &Path, title: &str) -> Result<Self, (i32, String)> {
        let (file, title) = (path(file), cstr(title));
        let mut song = null_mut();
        // SAFETY: live arguments (here and below).
        let said = answer(|r| unsafe {
            song = tonewood_song_create(file.as_ptr(), title.as_ptr(), r);
        });
        assert_eq!(said.is_ok(), !song.is_null());
        said.map(|()| Self(song))
    }

    fn open(file: &Path) -> Result<Self, (i32, String)> {
        let file = path(file);
        let mut song = null_mut();
        let said = answer(|r| unsafe { song = tonewood_song_open(file.as_ptr(), r) });
        assert_eq!(said.is_ok(), !song.is_null());
        said.map(|()| Self(song))
    }

    fn edit(&self, label: &str, ops: &str) -> Answer {
        let (label, ops) = (cstr(label), cstr(ops));
        answer(|r| unsafe { tonewood_song_edit(self.0, label.as_ptr(), ops.as_ptr(), r) })
    }

    fn undo(&self, redo: u32) -> Answer {
        answer(|r| unsafe { tonewood_song_undo(self.0, redo, r) })
    }

    fn save(&self) -> Answer {
        answer(|r| unsafe { tonewood_song_save(self.0, r) })
    }

    fn json(&self) -> Value {
        // SAFETY: the string is live until freed.
        unsafe {
            let json = tonewood_song_json(self.0);
            let value = serde_json::from_slice(CStr::from_ptr(json).to_bytes()).expect("JSON");
            tonewood_string_free(json);
            value
        }
    }

    fn save_status(&self) -> TonewoodSaveStatus {
        // SAFETY: zero is a valid status.
        unsafe {
            let mut status = std::mem::zeroed();
            assert_eq!(tonewood_song_save_status(self.0, &mut status), TONEWOOD_OK);
            status
        }
    }

    fn wait_saved(&self) {
        let start = Instant::now();
        while self.save_status().state != TONEWOOD_SAVE_SAVED {
            assert!(start.elapsed() < PATIENCE, "never saved");
            std::thread::yield_now();
        }
    }

    fn place(&self, rate: u32, frame: f64) -> TonewoodPlace {
        let mut place = TonewoodPlace::default();
        let code = unsafe { tonewood_song_place(self.0, rate, frame, &mut place) };
        assert_eq!(code, TONEWOOD_OK);
        place
    }

    fn bars(&self, first: i64) -> [u32; 4] {
        let mut beats = [0; 4];
        let code = unsafe { tonewood_song_bars(self.0, first, beats.as_mut_ptr(), 4) };
        assert_eq!(code, TONEWOOD_OK);
        beats
    }
}

#[test]
fn a_song_is_made_edited_and_opened_again() {
    let dir = temp("song");
    let file = dir.join("River.songproj");
    {
        let song = Song::create(&file, "River").expect("create");
        assert_eq!(song.json()["song"]["title"], "River");
        assert_eq!(song.json()["undo"], Value::Null);
        song.edit(
            "Tempo changed",
            r#"[{"set_tempo":{"milli_bpm":92000}},{"set_key":{"tonic":"G","mode":"major"}}]"#,
        )
        .expect("edit");
        song.edit("Title changed", r#"[{"set_title":"Rivière"}]"#)
            .expect("edit");
        song.undo(0).expect("undo");
        song.undo(1).expect("redo");
        song.undo(0).expect("undo again");
        assert_eq!(song.json()["redo"], "Title changed");
        song.wait_saved();
        assert_eq!(song.save_status().unsaved, 0);

        // The song on disk is in use until it is closed.
        let error = Song::open(&file).err().expect("locked");
        assert_eq!(error.0, TONEWOOD_SONG_IN_USE);
        let error = Song::create(&file, "Other").err().expect("exists");
        assert_eq!(error.0, TONEWOOD_SONG_REFUSED);
        assert!(error.1.contains("already exists"), "{}", error.1);
        song.save().expect("save");
    }
    let song = Song::open(&file).expect("open");
    let json = song.json();
    assert_eq!(json["song"]["title"], "River");
    assert_eq!(json["song"]["tempo_milli_bpm"], 92_000);
    assert_eq!(json["song"]["key"]["tonic"], "G");
    assert_eq!(json["undo"], "Tempo changed");
    assert_eq!(json["redo"], "Title changed");
    assert_eq!(json["recovered_edits"], 0);
    song.undo(0).expect("undo from before");
    assert_eq!(song.undo(0), Err((TONEWOOD_SONG_NOTHING, String::new())));
    drop(song);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn refused_edits_change_nothing() {
    let dir = temp("song_refused");
    let song = Song::create(&dir.join("A.songproj"), "A").expect("create");
    let before = song.json();
    for (ops, code) in [
        // The second edit is out of range, so the first goes too.
        (
            r#"[{"set_title":"B"},{"set_tempo":{"milli_bpm":1}}]"#,
            TONEWOOD_SONG_REFUSED,
        ),
        (r#"[{"set_mood":"blue"}]"#, TONEWOOD_SONG_BAD_ARGUMENT),
        (
            r#"[{"set_tempo":{"milli_bpm":90000,"swing":3}}]"#,
            TONEWOOD_SONG_BAD_ARGUMENT,
        ),
        ("", TONEWOOD_SONG_BAD_ARGUMENT),
    ] {
        let error = song.edit("x", ops).expect_err(ops);
        assert_eq!(error.0, code, "{ops}: {}", error.1);
        assert!(!error.1.is_empty());
    }
    assert_eq!(song.json(), before);
    drop(song);

    let code = |r: Result<Song, (i32, String)>| r.err().map(|e| e.0);
    assert_eq!(
        code(Song::create(&dir.join("A.song"), "A")),
        Some(TONEWOOD_SONG_REFUSED)
    );
    let missing = dir.join("nowhere/A.songproj");
    assert_eq!(code(Song::create(&missing, "A")), Some(TONEWOOD_SONG_IO));
    assert!(Song::open(&missing).is_err());
    let damaged = dir.join("A.songproj");
    std::fs::write(damaged.join("project.json"), "{").expect("damage");
    assert_eq!(code(Song::open(&damaged)), Some(TONEWOOD_SONG_DAMAGED));
    std::fs::write(damaged.join("project.json"), r#"{"format_version":99}"#).expect("newer");
    assert_eq!(code(Song::open(&damaged)), Some(TONEWOOD_SONG_NEWER));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn null_songs_and_arguments_are_refused() {
    // SAFETY: null is what every function accepts.
    unsafe {
        tonewood_song_close(null_mut());
        tonewood_string_free(null_mut());
        assert!(tonewood_song_open(null(), null_mut()).is_null());
        assert!(tonewood_song_create(null(), null(), null_mut()).is_null());
        assert!(tonewood_song_json(null()).is_null());
        assert_eq!(
            tonewood_song_save_status(null(), null_mut()),
            TONEWOOD_ERR_NULL
        );
        assert_eq!(
            tonewood_song_place(null(), 48_000, 0.0, null_mut()),
            TONEWOOD_ERR_NULL
        );
        assert_eq!(
            tonewood_song_bars(null(), 1, null_mut(), 1),
            TONEWOOD_ERR_NULL
        );
        assert_eq!(tonewood_set_song(null(), null()), 0);
        for said in [
            answer(|r| tonewood_song_save(null(), r)),
            answer(|r| tonewood_song_edit(null(), null(), null(), r)),
            answer(|r| tonewood_song_undo(null(), 0, r)),
        ] {
            assert_eq!(said.expect_err("no song").0, TONEWOOD_SONG_BAD_ARGUMENT);
        }
    }
    let dir = temp("song_null");
    let song = Song::create(&dir.join("A.songproj"), "A").expect("create");
    let mut place = TonewoodPlace::default();
    let mut beats = 0;
    // SAFETY: live arguments.
    unsafe {
        assert_eq!(
            tonewood_song_place(song.0, 47, 0.0, &mut place),
            TONEWOOD_ERR_RANGE
        );
        assert_eq!(
            tonewood_song_bars(song.0, 0, &mut beats, 1),
            TONEWOOD_ERR_RANGE
        );
    }
    drop(song);
    let _ = std::fs::remove_dir_all(dir);
}

/// 2 bars of 3/4 at 120, a bar cut short by the next section, then 6/8.
fn odd_song(dir: &Path) -> Song {
    let song = Song::create(&dir.join("Odd.songproj"), "Odd").expect("create");
    let arrangement = &song.json()["song"]["active_arrangement"];
    let section = |index, length, beats, unit| {
        format!(
            r#"{{"add_section":{{"arrangement":{arrangement},"index":{index},"name":"S",
               "length_ticks":{length},"time_signature":[{beats},{unit}]}}}}"#
        )
    };
    let ops = [section(0, 7 * 960, 3, 4), section(1, 5_760, 6, 8)].join(",");
    song.edit("Sections added", &format!("[{ops}]"))
        .expect("sections");
    song
}

#[test]
fn bars_and_beats_follow_the_songs_signatures() {
    let dir = temp("song_bars");
    let song = odd_song(&dir);
    assert_eq!(song.bars(1), [3, 3, 1, 6]);
    assert_eq!(song.bars(4), [6, 6, 6, 6]);
    for rate in [44_100, 48_000, 96_000] {
        let beat = f64::from(rate) / 2.0;
        for (beats, bar, count, of, part) in [
            (0.0, 1, 1, 3, 0.0),
            (1.5, 1, 2, 3, 0.5),
            (5.0, 2, 3, 3, 2.0 / 3.0),
            (6.5, 3, 1, 1, 0.5),
            // An eighth is half a beat.
            (7.0, 4, 1, 6, 0.0),
            (8.5, 4, 4, 6, 0.5),
        ] {
            let place = song.place(rate, beats * beat);
            assert_eq!(
                (place.bar, place.beat, place.beats),
                (bar, count, of),
                "beat {beats} at {rate}"
            );
            assert!((place.bar_part - part).abs() < 1e-3, "{place:?}");
        }
        assert_eq!(song.place(rate, 7.0 * beat - 1.0).bar, 3);
    }
    // Smooth between ticks: every frame moves on by the same.
    let parts: Vec<f64> = (0..100)
        .map(|i| song.place(48_000, 1_000.0 + f64::from(i)).bar_part)
        .collect();
    for pair in parts.windows(2) {
        assert!((pair[1] - pair[0] - 1.0 / 72_000.0).abs() < 1e-9);
    }
    drop(song);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_click_follows_the_song_on_any_device_opened() {
    let dir = temp("song_click");
    let song = Song::create(&dir.join("Fast.songproj"), "Fast").expect("create");
    song.edit(
        "Changed",
        r#"[{"set_tempo":{"milli_bpm":240000}},{"set_time_signature":{"beats":3,"unit":4}}]"#,
    )
    .expect("edit");
    let bridge = Bridge::manual();
    bridge.label(TONEWOOD_INPUT_LINE);
    // SAFETY: live arguments; the song may go once the call returns.
    let set = |song: *const TonewoodSong| unsafe { tonewood_set_song(bridge.ptr, song) };
    bridge.ok(set(song.0));
    drop(song);

    // The headphones' peak in each 3,000 frames.
    let mut block = 0;
    let mut heard = |from: u64| -> Vec<f32> {
        bridge.ok(bridge.locate(from));
        bridge.ok(bridge.play());
        (0..8)
            .map(|_| {
                bridge.status();
                for _ in 0..24 {
                    bridge.step(&mut block);
                }
                bridge.status().output_peak[10]
            })
            .collect()
    };
    for _ in 0..2 {
        bridge.ok(bridge.open_request(TONEWOOD_SIMULATED_UID, 48_000, 125, &[]));
        // Clicks at 0 and 12,000, and the accent of bar 2 at 36,000.
        let peaks = heard(0);
        assert!(peaks[0] > 0.05 && peaks[4] > 0.05, "{peaks:?}");
        assert!(peaks[2] < 0.01 && peaks[6] < 0.01, "{peaks:?}");
        assert!(
            heard(36_000)[0] > heard(12_000)[0] * 1.2,
            "no accent on bar 2"
        );
        bridge.ok(bridge.close());
    }
    // And lets go of it: 120 BPM again.
    bridge.ok(bridge.open_request(TONEWOOD_SIMULATED_UID, 48_000, 125, &[]));
    bridge.ok(set(null()));
    let peaks = heard(0);
    assert!(peaks[0] > 0.05 && peaks[4] < 0.01, "{peaks:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_song_that_cannot_be_saved_says_so_and_recovers() {
    let dir = temp("song_failing");
    let file = dir.join("A.songproj");
    let song = Song::create(&file, "A").expect("create");
    // Checkpoints write into the bundle; a file in the way of the journal's
    // folder makes them fail, whoever runs the test.
    let journal = file.join("journal");
    let aside = dir.join("aside");
    std::fs::rename(&journal, &aside).expect("move");
    std::fs::write(&journal, "").expect("block");
    assert_eq!(song.save().expect_err("fails").0, TONEWOOD_SONG_NOT_SAVED);
    let status = song.save_status();
    assert_eq!(status.state, TONEWOOD_SAVE_FAILED);
    assert!(!text(&status.text).is_empty());
    let refused = song.edit("x", r#"[{"set_title":"B"}]"#);
    assert_eq!(refused.expect_err("refused").0, TONEWOOD_SONG_NOT_SAVED);

    std::fs::remove_file(&journal).expect("unblock");
    std::fs::rename(&aside, &journal).expect("move back");
    song.save().expect("retry");
    song.edit("x", r#"[{"set_title":"B"}]"#).expect("edit");
    song.wait_saved();
    drop(song);
    assert_eq!(
        Song::open(&file).expect("open").json()["song"]["title"],
        "B"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rooms_go_by_the_names_in_song_files() {
    let dir = temp("song_room");
    let song = Song::create(&dir.join("River.songproj"), "River").expect("created");
    song.edit("Room", r#"[{"set_studio_room":"plate"}]"#)
        .expect("a room");
    assert_eq!(song.json()["song"]["studio_room"], "plate");
    let (code, _) = song
        .edit("Room", r#"[{"set_studio_room":"cave"}]"#)
        .expect_err("no such room");
    assert_eq!(code, TONEWOOD_SONG_BAD_ARGUMENT);
}

#[test]
fn a_part_makes_room_by_the_names_in_song_files() {
    let dir = temp("song_make_room");
    let song = Song::create(&dir.join("River.songproj"), "River").expect("created");
    let edit = |band| {
        let make = format!(r#"{{"part":2,"key":1,"band":"{band}","amount":50}}"#);
        song.edit("Make room", &format!(r#"[{{"set_make_room":{make}}}]"#))
    };
    edit("vocal").expect("room for the vocals");
    assert_eq!(
        song.json()["song"]["parts"][1]["make_room"][0]["band"],
        "vocal"
    );
    assert_eq!(
        edit("tuba").expect_err("no such band").0,
        TONEWOOD_SONG_BAD_ARGUMENT
    );
}
