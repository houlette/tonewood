//! Song files through the C functions, as the app uses them.

mod common;

use std::path::Path;
use std::ptr::{null, null_mut};

use common::*;
use serde_json::Value;
use tonewood_ffi::*;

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
fn a_drag_is_one_undo_step() {
    let dir = temp("song_drag");
    let song = Song::create(&dir.join("A.songproj"), "A").expect("create");
    let level = |song: &Song| song.json()["song"]["parts"][4]["level_centi_db"].clone();
    let drag = |centi_db: i32| {
        let ops = format!(r#"[{{"set_level":{{"part":5,"centi_db":{centi_db}}}}}]"#);
        song.drag("level 5", "Bass level changed", &ops)
    };
    for db in 1..=50 {
        drag(-10 * db).expect("drag");
    }
    song.end_drag();
    drag(-700).expect("another drag");
    drag(-800).expect("another drag");
    // Refused, and the drag goes on.
    assert_eq!(drag(99_999).expect_err("too loud").0, TONEWOOD_SONG_REFUSED);
    drag(-900).expect("still the same drag");
    // SAFETY: null is refused.
    let unnamed = answer(|r| unsafe { tonewood_song_drag(song.0, null(), null(), null(), r) });
    assert_eq!(
        unnamed.expect_err("no gesture").0,
        TONEWOOD_SONG_BAD_ARGUMENT
    );

    assert_eq!(level(&song), -900);
    song.undo(0).expect("undo");
    assert_eq!(level(&song), -500);
    assert_eq!(song.json()["undo"], "Bass level changed");
    song.undo(0).expect("undo");
    assert_eq!(level(&song), 0);
    assert_eq!(song.json()["undo"], Value::Null);
    song.undo(1).expect("redo");
    assert_eq!(level(&song), -500);
    drop(song);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_curve_of_a_parts_eq_is_drawn() {
    let dir = temp("song_curve");
    let song = Song::create(&dir.join("A.songproj"), "A").expect("create");
    assert_eq!(song.eq_curve(1), Ok([0.0; 31]));
    assert_eq!(song.eq_curve(999), Err(TONEWOOD_ERR_RANGE));
    song.edit("EQ", r#"[{"add_effect":{"owner":1,"kind":"eq"}}]"#)
        .expect("add");
    let eq = song.json()["song"]["parts"][0]["effects"][0]["id"].clone();
    let edit = |ops: String| song.edit("EQ", &ops).expect("edit");
    // Ten steps to a decade: the 11th is 200 Hz and the 21st 2 kHz.
    edit(format!(
        r#"[{{"set_effect":{{"effect":{eq},"band":0,"settings":
             {{"frequency_centi_hz":20000,"gain_centi_db":600}}}}}},
            {{"set_effect":{{"effect":{eq},"band":1,"settings":
             {{"frequency_centi_hz":200000,"gain_centi_db":-900,"placement":"side"}}}}}}]"#
    ));
    let curve = song.eq_curve(1).expect("curve");
    assert!((curve[10] - 6.0).abs() < 0.01, "{curve:?}");
    assert!(curve[20].abs() < 0.2, "only the sides: {curve:?}");
    assert_eq!(song.eq_curve(2), Ok([0.0; 31]), "another part");
    // Half of it: half way between the amplitudes.
    edit(format!(
        r#"[{{"set_effect_blend":{{"effect":{eq},"blend":500}}}}]"#
    ));
    let half = 20.0 * ((1.0 + 10f32.powf(0.3)) / 2.0).log10();
    let curve = song.eq_curve(1).expect("curve");
    assert!((curve[10] - half).abs() < 0.01, "{curve:?}");
    edit(format!(
        r#"[{{"set_effect_bypass":{{"effect":{eq},"bypass":true}}}}]"#
    ));
    assert_eq!(song.eq_curve(1), Ok([0.0; 31]));

    let mut db = [0f32; 4];
    for (low, high) in [(0.0, 100.0), (20.0, f64::NAN), (20.0, 30_000.0)] {
        // SAFETY: live arguments, or null, which is refused.
        let code = unsafe { tonewood_song_eq_curve(song.0, 1, low, high, db.as_mut_ptr(), 4) };
        assert_eq!(code, TONEWOOD_ERR_RANGE);
    }
    let code = unsafe { tonewood_song_eq_curve(song.0, 1, 20.0, 99.0, null_mut(), 4) };
    assert_eq!(code, TONEWOOD_ERR_NULL);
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
        tonewood_song_end_drag(null());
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
        assert!(tonewood_song_layout(null()).is_null());
        assert_eq!(
            tonewood_song_grid(null(), 1, 1, null_mut(), 1),
            TONEWOOD_ERR_NULL
        );
        assert_eq!(tonewood_set_song(null(), null()), 0);
        for said in [
            answer(|r| tonewood_song_save(null(), r)),
            answer(|r| tonewood_song_edit(null(), null(), null(), r)),
            answer(|r| tonewood_song_drag(null(), null(), null(), null(), r)),
            answer(|r| tonewood_song_undo(null(), 0, r)),
            answer(|r| tonewood_song_add_take(null(), null(), 1, null(), null(), 0, r)),
            answer(|r| assert!(tonewood_song_take_path(null(), null(), r).is_null())),
            answer(|r| tonewood_song_waveform(null(), 1, 0, 1, null_mut(), 1, r)),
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
        // Until the song is read, playing waits.
        bridge.wait_event(TONEWOOD_EVENT_SONG);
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
