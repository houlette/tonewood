//! Keeping what was played without recording, and putting it into a song, as the
//! app does.

mod common;

use common::*;
use tonewood_dsp::{read_bwf_wav, SampleRate};
use tonewood_ffi::*;
use tonewood_kernel::session::Fault;

const SECOND: u64 = 48_000;

/// The simulated device loops its outputs back a block late, so what is kept
/// while a song plays must lie with the song once that is taken off.
#[test]
fn what_was_played_along_with_the_song_lands_there() {
    let dir = temp("keep_song");
    let audio = recording(10 * SECOND as usize);
    let song = Song::open(&recorded_song(&dir, "River", &audio, SampleRate::Hz48000));
    let song = song.expect("open");
    let b = Bridge::new(SimOptions {
        loopback: true,
        ..SimOptions::default()
    });
    b.label(TONEWOOD_INPUT_LINE);
    b.ok(b.output_alias(0, TONEWOOD_OUTPUT_MAINS));
    b.open(&[0]);
    b.wait_status("the speakers open", |s| {
        s.latch_reason == TONEWOOD_LATCH_OPEN
    });
    b.ok(b.give(&song));
    b.wait_event(TONEWOOD_EVENT_SONG);
    b.ok(b.locate(SECOND + 7));
    b.ok(b.play());
    b.wait_status("played", |s| s.transport_frame > 3 * SECOND);

    // While it plays, and again once it has stopped.
    for playing in [true, false] {
        if !playing {
            b.ok(b.stop());
            // Taken at once, but playing ends a block or so later.
            b.wait_status("stopped", |s| s.playing == 0);
        }
        let file = song.take_path("Played");
        let kept = b.ok(b.keep(&file));
        let status = b.status();
        assert_eq!(status.playing, u8::from(playing));
        assert_eq!((status.armed, status.recording), (0, 0));
        // The loop is a block late, and half a second of silence is left if
        // there is as much.
        assert_eq!(kept.value2, SECOND + 7);
        let latency = u64::from(status.latency_frames);
        song.add_played(
            &file,
            2,
            kept.value2,
            kept.value0 + latency,
            kept.value1 - latency,
        )
        .expect("added");

        let json = song.json();
        let clip = json["song"]["clips"].as_array().unwrap().last().unwrap();
        let number = |key: &str| clip[key].as_u64().expect("a number") as usize;
        // On the first tick after it, 25 frames apart at this tempo.
        let tick = clip["at"]["tick"].as_u64().expect("a tick") as usize;
        let at = tick * 25;
        assert!((SECOND as usize + 7..SECOND as usize + 32).contains(&at));
        let whole = read_bwf_wav(&file).expect("file").channels.swap_remove(0);
        let (from, frames) = (number("source_offset_frames"), number("length_frames"));
        assert!(whole.len() >= from + frames && frames > SECOND as usize);
        // Past the fade that the transport starts with, and before the last.
        let (begin, end) = (2_000, frames - 26_000);
        assert!(end > begin + 10_000);
        assert!(whole[from + begin..from + end] == audio[at + begin..at + end]);
        // One step, which leaves the file.
        song.undo(0).expect("undo");
        assert_eq!(song.json()["song"]["clips"].as_array().unwrap().len(), 1);
        assert!(file.exists());
    }
    drop(b);
    let _ = std::fs::remove_dir_all(dir);
}

/// Plays a key through the song's own instrument, keeps the note, and has the
/// song play it: the speakers must give the same as they did live.
#[test]
fn a_kept_note_sounds_where_it_was_heard_live() {
    let dir = temp("keep_live");
    let silence = vec![0.0; 10 * SECOND as usize];
    let song = Song::open(&recorded_song(&dir, "Keys", &silence, SampleRate::Hz48000));
    let song = song.expect("open");
    // Both the organ and the effect work late.
    let ops = r#"[
        {"set_instrument":{"owner":4,"kind":"organ","settings":{}}},
        {"add_effect":{"owner":4,"kind":"saturation","settings":{}}}
    ]"#;
    song.edit("Organ", ops).expect("edit");
    let b = Bridge::new(SimOptions {
        loopback: true,
        ..SimOptions::default()
    });
    b.label(TONEWOOD_INPUT_LINE);
    b.ok(b.output_alias(0, TONEWOOD_OUTPUT_MAINS));
    b.open(&[0]);
    b.wait_status("the speakers open", |s| {
        s.latch_reason == TONEWOOD_LATCH_OPEN
    });
    b.ok(b.give(&song));
    b.wait_event(TONEWOOD_EVENT_SONG);
    // SAFETY: a live bridge, here and below.
    b.ok(unsafe { tonewood_set_live_part(b.ptr, 4, 0) });

    // Plays the first seconds and returns what the speakers gave from the
    // song's frame `value2` on, and the answer.
    let pass = |name: &str, live: bool| {
        b.ok(b.locate(0));
        b.wait_status("at the start", |s| s.transport_frame == 0);
        b.ok(b.play());
        if live {
            b.wait_status("a second", |s| s.transport_frame > SECOND);
            assert!(b.rust().sim_midi(&[0x90, 45, 100]));
            b.wait_status("held", |s| s.transport_frame > 2 * SECOND);
            assert!(b.rust().sim_midi(&[0x80, 45, 0]));
        }
        b.wait_status("over", |s| s.transport_frame > 3 * SECOND);
        b.ok(b.stop());
        b.wait_status("stopped", |s| s.playing == 0);
        let file = dir.join(name);
        let kept = b.ok(b.keep(&file));
        let latency = u64::from(b.status().latency_frames);
        let audio = read_bwf_wav(&file).expect("file").channels.swap_remove(0);
        (kept, latency, audio)
    };
    let onset = |audio: &[f32]| audio.iter().position(|x| x.abs() > 0.001).expect("sound");

    let (kept, latency, live) = pass("live.wav", true);
    let (first, frames) = (kept.value0 + latency, kept.value1 - latency);
    answer(|r| unsafe {
        let (name, label) = (cstr("Keys 1"), cstr("Kept"));
        tonewood_song_add_played(
            song.0,
            b.ptr,
            std::ptr::null(),
            4,
            4,
            name.as_ptr(),
            label.as_ptr(),
            kept.value2,
            first,
            frames,
            r,
        );
    })
    .expect("kept");
    let live = &live[first as usize..];
    let heard = kept.value2 as usize + onset(live);

    b.ok(unsafe { tonewood_set_live_part(b.ptr, 0, 0) });
    // What was played on the other device is forgotten.
    b.ok(b.close());
    b.open(&[0]);
    b.wait_status("the speakers open again", |s| {
        s.latch_reason == TONEWOOD_LATCH_OPEN
    });
    b.ok(b.give(&song));
    b.wait_event(TONEWOOD_EVENT_SONG);
    let (again, latency, played) = pass("song.wav", false);
    let played = &played[(again.value0 + latency) as usize..];
    let sounds = again.value2 as usize + onset(played);
    // On the tick it falls in, which is 25 frames long at this tempo.
    let early = heard.checked_sub(sounds).expect("not late");
    assert!(early < 25, "{early} frames early");
    // And the sound is the same, up to where the key is let go.
    let (live, played) = (&live[onset(live)..], &played[onset(played)..]);
    let most = (live.iter().zip(played).take(SECOND as usize / 2))
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(most < 1.0e-6, "{most} apart");
    drop(b);
    let _ = std::fs::remove_dir_all(dir);
}

/// One second of sound between silence, with the transport standing still.
#[test]
fn what_was_played_while_stopped_has_no_place_of_its_own() {
    let dir = temp("keep_still");
    let b = Bridge::manual();
    b.label(TONEWOOD_INPUT_MIC);
    b.open(&[0, 1]);
    let blocks = |from: u64, count: u64, level: f32| {
        for n in from..from + count {
            b.rust().sim_step(n * 1_000, |channel, _| match channel {
                1 => level,
                2 => 0.9,
                _ => 0.0,
            });
        }
    };
    let file = dir.join("riff.wav");
    blocks(0, 750, 0.0);
    b.code(b.keep(&file), TONEWOOD_CODE_NOTHING_PLAYED);
    assert!(!file.exists());
    blocks(750, 375, 0.25);
    blocks(1_125, 750, 0.0);

    let kept = b.ok(b.keep(&file));
    // 96 000 frames, 48 000 of sound, 96 000; whole tenths of a second.
    assert_eq!(
        (kept.value0, kept.value1, kept.value2),
        (72_000, 96_000, TONEWOOD_NO_POSITION)
    );
    let whole = read_bwf_wav(&file).expect("file");
    assert_eq!(whole.channels.len(), 2);
    assert_eq!(whole.channels[0].len(), 240_000);
    assert!(whole.channels[0].iter().all(|&x| x == 0.0));
    assert_eq!(whole.channels[1][95_999..96_001], [0.0, 0.25]);

    // Never over another file, and still there after a fault.
    b.code(b.keep(&file), TONEWOOD_CODE_FILE_EXISTS);
    b.rust().sim_fault(Fault::DeviceRemoved);
    b.wait_event(TONEWOOD_EVENT_FAULT);
    let again = dir.join("again.wav");
    assert_eq!(b.ok(b.keep(&again)).value1, 96_000);

    // Put in the song where the app says.
    let song = Song::create(&dir.join("Song.songproj"), "Song").expect("song");
    song.add_played(&file, 1, 2 * 96_000, 72_000, 96_000)
        .expect("added");
    let clip = &song.json()["song"]["clips"][0];
    assert_eq!(clip["at"]["tick"].as_u64(), Some(2 * 4 * 960));
    assert_eq!(clip["source_offset_frames"].as_u64(), Some(72_000));
    assert_eq!(clip["length_frames"].as_u64(), Some(96_000));
    let past = song.add_played(&file, 1, 0, 240_000, 1);
    assert_eq!(past.expect_err("past the end").0, TONEWOOD_SONG_REFUSED);

    b.ok(b.close());
    b.code(b.keep(&again), TONEWOOD_CODE_NOT_OPEN);
    b.open(&[]);
    // Without inputs there are still the keys: here those of the app itself.
    let keys = dir.join("keys.wav");
    blocks(0, 100, 0.9);
    b.code(b.keep(&keys), TONEWOOD_CODE_NOTHING_PLAYED);
    b.play_midi(&[0x90, 60, 100]);
    b.live_blocks(100);
    b.play_midi(&[0x80, 60, 0]);
    b.live_blocks(100);
    let kept = b.ok(b.keep(&keys));
    assert_eq!((kept.text[0], kept.value2), (0, TONEWOOD_NO_POSITION));
    assert!(kept.value1 > 0 && !keys.exists());
    drop(b);
    let _ = std::fs::remove_dir_all(dir);
}

/// Quitting right after asking still gives a whole file.
#[test]
fn destroying_the_bridge_finishes_the_file() {
    let dir = temp("keep_quit");
    let b = Bridge::manual();
    b.label(TONEWOOD_INPUT_LINE);
    b.open(&[0]);
    for n in 0..1_000 {
        b.rust().sim_step(n * 1_000, |_, _| 0.5);
    }
    let file = dir.join("last.wav");
    assert_ne!(b.keep(&file), 0);
    // For the request to be taken up.
    b.ok(b.stop());
    b.destroy();
    assert_eq!(
        read_bwf_wav(&file).expect("file").channels[0].len(),
        128_000
    );
    let _ = std::fs::remove_dir_all(dir);
}
