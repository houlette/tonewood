//! What the app draws of a song, through the C functions.

mod common;

use std::ffi::CStr;
use std::path::Path;
use std::ptr::{null, null_mut};

use common::*;
use serde_json::{json, Value};
use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_ffi::*;

fn layout(song: &Song) -> Value {
    // SAFETY: the string is live until freed.
    unsafe {
        let text = tonewood_song_layout(song.0);
        let value = serde_json::from_slice(CStr::from_ptr(text).to_bytes()).expect("JSON");
        tonewood_string_free(text);
        value
    }
}

fn grid<const N: usize>(song: &Song, first_bar: i64, per_bar: u32) -> [i64; N] {
    let mut frames = [0; N];
    // SAFETY: live arguments.
    let code =
        unsafe { tonewood_song_grid(song.0, first_bar, per_bar, frames.as_mut_ptr(), N as u32) };
    assert_eq!(code, TONEWOOD_OK);
    frames
}

fn waveform(song: &Song, take: u64, first: u64, per_peak: u32, count: usize) -> Read {
    let mut peaks = vec![9.0_f32; 2 * count];
    // SAFETY: live arguments.
    answer(|r| unsafe {
        let count = count as u32;
        tonewood_song_waveform(song.0, take, first, per_peak, peaks.as_mut_ptr(), count, r)
    })?;
    Ok(peaks.chunks(2).map(|p| (p[0], p[1])).collect())
}

type Read = Result<Vec<(f32, f32)>, (i32, String)>;

/// Adds a section of `bars` 4/4 bars and returns its id.
fn section(song: &Song, name: &str, bars: i64) -> u64 {
    let now = song.json();
    let arrangement = &now["song"]["active_arrangement"];
    let index = now["song"]["sections"].as_array().expect("sections").len();
    let op = json!([{"add_section": {"arrangement": arrangement, "index": index,
        "name": name, "length_ticks": bars * 3_840, "time_signature": null}}]);
    song.edit("Section added", &op.to_string())
        .expect("section");
    song.json()["song"]["sections"][index]["id"]
        .as_u64()
        .expect("id")
}

fn recorded(dir: &Path, audio: &[f32], rate: SampleRate) -> (Song, u64) {
    let song = Song::open(&recorded_song(dir, "River", audio, rate)).expect("open");
    let take = song.json()["song"]["takes"][0]["id"].as_u64().expect("id");
    (song, take)
}

#[test]
fn clips_and_sections_lie_where_they_play() {
    let dir = temp("layout");
    // A second at 44.1 kHz lasts a second on any scale.
    let (song, take) = recorded(&dir, &recording(44_100), SampleRate::Hz44100);
    let first = song.json()["song"]["clips"][0]["id"].clone();
    let part = song.json()["song"]["clips"][0]["part"].clone();
    assert_eq!(
        layout(&song),
        json!({"sections": [], "clips": [{"id": first, "start": 0, "end": 48_000.0}],
            "note_clips": [], "lanes": [],
            "takes": [{"id": take, "part": part, "start": 0, "end": 48_000.0, "source_offset_frames": 0}]})
    );

    let verse = section(&song, "Verse", 2);
    let chorus = section(&song, "Chorus", 4);
    // Half the tempo in the verse: its two bars take 8 seconds, not 4.
    let slow = json!([
        {"set_section_tempo": {"section": verse, "points": [{"tick": 0, "milli_bpm": 60_000}]}},
        {"add_clip": {"part": 2, "take": take, "at": {"section": chorus, "tick": 960},
            "source_offset_frames": 0, "length_frames": 22_050}},
        // The second note rings past the end, and the third is not heard.
        {"add_note_clip": {"part": 4, "at": {"section": verse, "tick": 960}, "length_ticks": 1_920,
            "notes": [
                {"tick": 0, "length_ticks": 480, "key": 60, "velocity": 90},
                {"tick": 960, "length_ticks": 9_600, "key": 64, "velocity": 90},
                {"tick": 1_920, "length_ticks": 480, "key": 67, "velocity": 90}]}},
    ]);
    song.edit("Clips added", &slow.to_string()).expect("clips");
    let laid = layout(&song);
    let bars: Vec<_> = laid["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .map(|s| (s["name"].clone(), s["first_bar"].clone(), s["bars"].clone()))
        .collect();
    assert_eq!(
        bars,
        [
            (json!("Verse"), json!(1), json!(2)),
            (json!("Chorus"), json!(3), json!(4))
        ]
    );
    let beat = 24_000;
    assert_eq!(laid["clips"][1]["start"], 16 * beat + beat);
    assert_eq!(laid["clips"][1]["end"], (17 * beat + 24_000) as f64);

    // In the slow verse a beat is twice as long.
    let notes = &laid["note_clips"][0];
    assert_eq!(notes["part"], 4);
    assert_eq!(
        (&notes["start"], &notes["end"]),
        (&json!(2 * beat), &json!(6 * beat))
    );
    assert_eq!(
        notes["notes"],
        json!([[2 * beat, 3 * beat, 60], [4 * beat, 6 * beat, 64]])
    );

    // Lanes stand where their voice puts them, or the user.
    let lanes = json!([
        {"add_lane": {"part": 1, "name": "Double"}}, {"add_lane": {"part": 1, "name": "Double 2"}},
        {"add_lane": {"part": 1, "name": "Lead"}},
    ]);
    song.edit("Lanes", &lanes.to_string()).expect("lanes");
    let ids: Vec<_> = (0..3)
        .map(|i| song.json()["song"]["parts"][0]["lanes"][i]["id"].clone())
        .collect();
    let voices = json!([
        {"set_lane_voice": {"lane": ids[0], "voice": "double"}},
        {"set_lane_voice": {"lane": ids[1], "voice": "double"}},
        {"set_lane_pan": {"lane": ids[2], "pan": 125}},
    ]);
    song.edit("Voices", &voices.to_string()).expect("voices");
    assert_eq!(
        layout(&song)["lanes"],
        json!([{"id": ids[0], "pan": -800}, {"id": ids[1], "pan": 800}, {"id": ids[2], "pan": 125}])
    );
    assert_eq!(layout(&song)["note_clips"][0]["lane"], Value::Null);

    // The grid follows the tempo too.
    assert_eq!(
        grid(&song, 1, 2),
        [
            0,
            4 * beat,
            8 * beat,
            12 * beat,
            16 * beat,
            18 * beat,
            20 * beat
        ]
    );
    assert_eq!(grid(&song, 3, 4), [16, 17, 18, 19, 20].map(|n| n * beat));

    // What goes with a section is no longer drawn.
    let out = json!([{"delete_section": {"arrangement": song.json()["song"]["active_arrangement"],
        "section": chorus}}]);
    song.edit("Section deleted", &out.to_string())
        .expect("deleted");
    assert_eq!(layout(&song)["clips"].as_array().expect("clips").len(), 1);
    drop(song);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_waveform_is_the_recordings_own_in_any_pieces() {
    let dir = temp("waveform");
    let audio = recording(100_003);
    let (song, take) = recorded(&dir, &audio, SampleRate::Hz48000);
    let expected: Vec<(f32, f32)> = audio
        .chunks(256)
        .map(|run| {
            run.iter().fold((0.0_f32, 0.0_f32), |(low, high), &s| {
                (low.min(s), high.max(s))
            })
        })
        .collect();
    assert_eq!(expected.len(), 391);
    assert_eq!(waveform(&song, take, 0, 256, 391), Ok(expected.clone()));
    let mut pieces = Vec::new();
    for first in (0..391).step_by(100) {
        let count = 100.min(391 - first);
        pieces.extend(waveform(&song, take, first as u64 * 256, 256, count).expect("a piece"));
    }
    assert_eq!(pieces, expected);
    // Past the end there is nothing.
    let last = waveform(&song, take, 390 * 256, 256, 3).expect("the end");
    assert_eq!(last, [expected[390], (0.0, 0.0), (0.0, 0.0)]);
    let far = waveform(&song, take, u64::MAX, u32::MAX, 2).expect("far past the end");
    assert_eq!(far, [(0.0, 0.0); 2]);
    drop(song);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_file_of_another_format_is_not_drawn() {
    let dir = temp("waveform_channels");
    let (song, take) = recorded(&dir, &recording(1_000), SampleRate::Hz48000);
    let file = song.json()["song"]["takes"][0]["file"].clone();
    let file = dir
        .join("River.songproj")
        .join(file.as_str().expect("file"));
    let spec = WavSpec::new(SampleRate::Hz48000, 3, WavBitDepth::Float32);
    write_bwf_wav(&file, &spec, &[&[0.5; 1_000][..]; 3]).expect("write");
    let changed = waveform(&song, take, 0, 100, 10).expect_err("another format");
    assert_eq!(changed.0, TONEWOOD_SONG_AUDIO_UNUSABLE);
    drop(song);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_recording_that_cannot_be_played_says_why() {
    let dir = temp("waveform_lost");
    let (song, take) = recorded(&dir, &recording(1_000), SampleRate::Hz48000);
    let file = song.json()["song"]["takes"][0]["file"].clone();
    let file = dir
        .join("River.songproj")
        .join(file.as_str().expect("file"));
    let whole = std::fs::read(&file).expect("read");

    std::fs::remove_file(&file).expect("remove");
    let missing = waveform(&song, take, 0, 256, 4).expect_err("missing");
    assert_eq!(
        missing,
        (TONEWOOD_SONG_AUDIO_MISSING, "is missing".to_string())
    );
    std::fs::write(&file, &whole[..whole.len() / 2]).expect("write");
    let cut = waveform(&song, take, 0, 256, 4).expect_err("cut short");
    assert_eq!(cut.0, TONEWOOD_SONG_AUDIO_UNUSABLE);
    std::fs::write(&file, &whole).expect("write");
    assert!(waveform(&song, take, 0, 256, 4).is_ok());

    let unknown = waveform(&song, take + 100, 0, 256, 4).expect_err("no such take");
    assert_eq!(unknown.0, TONEWOOD_SONG_BAD_ARGUMENT);
    assert_eq!(
        waveform(&song, take, 0, 0, 4).expect_err("no step").0,
        TONEWOOD_SONG_BAD_ARGUMENT
    );
    // SAFETY: null is accepted, and so are these.
    unsafe {
        let none = answer(|r| tonewood_song_waveform(song.0, take, 0, 256, null_mut(), 4, r));
        assert_eq!(none.expect_err("nowhere").0, TONEWOOD_SONG_BAD_ARGUMENT);
        let mut frame = 0;
        for (first_bar, per_bar) in [(0, 1), (1, 0)] {
            assert_eq!(
                tonewood_song_grid(song.0, first_bar, per_bar, &mut frame, 1),
                TONEWOOD_ERR_RANGE
            );
        }
    }
    drop(song);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn sections_keep_their_bars_and_words_when_moved() {
    let dir = temp("arrange");
    let audio = vec![0.25; 48_000 * 8];
    let (song, take) = recorded(&dir, &audio, SampleRate::Hz48000);
    let verse = section(&song, "Verse", 2);
    let chorus = section(&song, "Chorus", 2);
    let (label, typed) = (cstr("Words"), cstr("[G]We left\nand [C]went"));
    let words = |song: *const TonewoodSong, section, text| {
        // SAFETY: valid pointers, or null.
        answer(|r| unsafe { tonewood_song_set_words(song, label.as_ptr(), section, text, r) })
    };
    words(song.0, chorus, typed.as_ptr()).expect("words");
    let cells = |section: usize| layout(&song)["sections"][section]["phrases"].clone();
    let first = json!({"at": 2.0, "chord": "G", "words": "We left"});
    assert_eq!(cells(1)[0]["cells"], json!([first]));
    assert_eq!(cells(1)[1]["cells"][0]["at"], json!(2.75));
    assert_eq!(layout(&song)["takes"].as_array().expect("takes").len(), 1);

    let arrangement = &song.json()["song"]["active_arrangement"];
    let edit = json!([{"move_section": {
        "arrangement": arrangement, "section": chorus, "to_index": 0}}]);
    let edit = cstr(&edit.to_string());
    let arrange = |song: *const TonewoodSong| {
        // SAFETY: valid pointers, or null.
        answer(|r| unsafe { tonewood_song_arrange(song, label.as_ptr(), edit.as_ptr(), r) })
    };
    arrange(song.0).expect("moved");
    let laid = layout(&song);
    assert_eq!(laid["sections"][0]["id"], json!(chorus));
    assert_eq!(laid["sections"][1]["id"], json!(verse));
    assert_eq!(cells(0)[0]["cells"][0]["at"], json!(0.0));
    assert_eq!(cells(0)[1]["cells"][0]["at"], json!(0.75));
    assert_eq!(
        laid["sections"][0]["words"],
        json!("[G]We left\nand [C]went")
    );
    let takes = laid["takes"].as_array().expect("takes");
    assert_eq!(takes.len(), 2, "in two pieces: {takes:?}");
    assert!(takes.iter().all(|t| t["id"] == json!(take)));

    let code = |answer: Answer| answer.expect_err("refused").0;
    let bad = TONEWOOD_SONG_BAD_ARGUMENT;
    assert_eq!(code(arrange(null_mut())), bad);
    assert_eq!(code(words(song.0, verse, null_mut())), bad);
    assert_ne!(code(words(song.0, 999, typed.as_ptr())), TONEWOOD_SONG_OK);
}

#[test]
fn a_recording_is_shaped_where_the_layout_shows_it() {
    let dir = temp("shape");
    let audio = vec![0.25; 44_100 * 8];
    let (song, _) = recorded(&dir, &audio, SampleRate::Hz44100);
    let clips = |song: &Song| layout(song)["clips"].as_array().expect("clips").clone();
    let id = clips(&song)[0]["id"].as_u64().expect("its id");
    let label = cstr("Shaped");
    let shape = |song: *const TonewoodSong, gesture: Option<&str>, ids: &[u64], shape: Value| {
        let (gesture, shape) = (gesture.map(cstr), cstr(&shape.to_string()));
        let gesture = gesture.as_ref().map_or(null(), |g| g.as_ptr());
        // SAFETY: valid pointers, or null.
        answer(|r| unsafe {
            tonewood_song_shape(
                song,
                gesture,
                label.as_ptr(),
                ids.as_ptr(),
                ids.len() as u32,
                shape.as_ptr(),
                r,
            )
        })
    };
    // Whatever rate it was recorded at, frames are those of the layout.
    let second = f64::from(TONEWOOD_LAYOUT_RATE);
    let place = |song: &Song, index: usize| {
        let clip = &clips(song)[index];
        ["start", "end"].map(|k| (clip[k].as_f64().expect(k) / second * 100.0).round() / 100.0)
    };
    assert_eq!(place(&song, 0), [0.0, 8.0]);
    let frame = |seconds: f64| (seconds * second) as u64;
    shape(
        song.0,
        None,
        &[id],
        json!({"move": {"from": 0, "to": frame(2.0)}}),
    )
    .expect("moved");
    assert_eq!(place(&song, 0), [2.0, 10.0]);
    shape(song.0, None, &[id], json!({"end": frame(9.0)})).expect("trimmed");
    assert_eq!(place(&song, 0), [2.0, 9.0]);
    shape(song.0, None, &[id], json!({"split": frame(4.0)})).expect("split");
    assert_eq!([place(&song, 0), place(&song, 1)], [[2.0, 4.0], [4.0, 9.0]]);
    // One drag, one undo step.
    for gain in [-100, -200, -300] {
        shape(song.0, Some("level"), &[id], json!({"gain": gain})).expect("softer");
    }
    // SAFETY: an open song.
    let undo = || answer(|r| unsafe { tonewood_song_undo(song.0, 0, r) });
    undo().expect("undone");
    assert_eq!(song.json()["song"]["clips"][0]["gain_centi_db"], json!(0));
    undo().expect("undone");
    assert_eq!(clips(&song).len(), 1);
    shape(song.0, None, &[id], json!("remove")).expect("taken off");
    assert_eq!(clips(&song).len(), 0);

    let code = |answer: Answer| answer.expect_err("refused").0;
    let bad = TONEWOOD_SONG_BAD_ARGUMENT;
    assert_eq!(code(shape(null(), None, &[id], json!("remove"))), bad);
    assert_eq!(code(shape(song.0, None, &[id], json!("fold"))), bad);
    assert_ne!(
        code(shape(song.0, None, &[id], json!("remove"))),
        TONEWOOD_SONG_OK
    );
    assert_ne!(
        code(shape(song.0, None, &[], json!("remove"))),
        TONEWOOD_SONG_OK
    );
}
