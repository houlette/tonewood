//! Recording what is played on keys, as the app does.

mod common;

use common::*;
use tonewood_dsp::SampleRate;
use tonewood_ffi::*;
use tonewood_kernel::session::Fault;

const SECOND: u64 = 48_000;

fn add(song: &Song, b: &Bridge, got: &TonewoodEvent, from: u64, to: u64) -> Answer {
    let (label, latency) = (cstr("Recorded"), b.status().latency_frames);
    // SAFETY: live arguments.
    answer(|r| unsafe {
        tonewood_song_add_notes(
            song.0,
            b.ptr,
            4,
            label.as_ptr(),
            latency,
            got.value2,
            got.value0,
            got.value1,
            from,
            to,
            r,
        );
    })
}

fn clips(song: &Song) -> Vec<serde_json::Value> {
    let clips = song.json()["song"]["note_clips"].as_array().cloned();
    clips.unwrap_or_default()
}

/// Nothing is armed and there is no input, so nothing is muted either.
#[test]
fn notes_are_recorded_after_a_count_in_without_any_input() {
    let dir = temp("notes");
    let silence = vec![0.0; 10 * SECOND as usize];
    let song = Song::open(&recorded_song(&dir, "Keys", &silence, SampleRate::Hz48000));
    let song = song.expect("open");
    let b = Bridge::paced();
    b.ok(b.output_alias(0, TONEWOOD_OUTPUT_MAINS));
    b.open(&[]);
    b.ok(b.give(&song));
    b.wait_event(TONEWOOD_EVENT_SONG);
    b.code(b.end_notes(), TONEWOOD_CODE_NOT_ARMED);

    // Called off while it counts in.
    let start = b.start_notes(4);
    b.wait_status("counting", |s| s.count_in > 0);
    b.code(b.start_notes(4), TONEWOOD_CODE_BUSY);
    assert_eq!(b.ok(b.end_notes()).value1, 0);
    b.code(start, TONEWOOD_CODE_CANCELLED);
    b.wait_status("stopped", |s| s.playing == 0);

    b.ok(b.start_notes(1));
    let status = b.status();
    assert_eq!((status.armed, status.recording), (0, 0));
    assert_eq!(status.latch_reason, TONEWOOD_LATCH_OPEN);
    b.code(b.start_notes(0), TONEWOOD_CODE_BUSY);
    let struck = b.wait_status("a while", |s| s.transport_frame > SECOND / 2);
    b.play_midi(&[0x90, 60, 100]);
    b.wait_status("held", |s| s.transport_frame > SECOND);
    b.play_midi(&[0x80, 60, 0, 0x90, 64, 80]);
    let ended = b.wait_status("held on", |s| s.transport_frame > SECOND * 3 / 2);
    let got = b.ok(b.end_notes());
    assert_eq!(got.value2, 0, "from the start of the song");
    assert!(got.value1 >= ended.transport_frame);
    assert_eq!(b.status().playing, 1, "the transport is left alone");
    b.ok(b.stop());

    add(&song, &b, &got, 0, u64::MAX).expect("added");
    let all = clips(&song);
    assert_eq!(all.len(), 1);
    let notes = all[0]["notes"].as_array().expect("notes");
    assert_eq!(notes.len(), 2);
    assert_eq!(
        (&notes[0]["key"], &notes[1]["key"]),
        (&60.into(), &64.into())
    );
    // 25 frames a tick. The keyboard has no instrument here, and was late by
    // no more than the test is.
    let at = all[0]["at"]["tick"].as_u64().expect("tick") * 25;
    let near = struck.transport_frame..struck.transport_frame + SECOND / 4;
    assert!(near.contains(&(at + 1_000)), "{at}");

    // A second pass over the same bars takes the place of the first.
    b.ok(b.locate(0));
    b.ok(b.start_notes(0));
    b.play_midi(&[0x90, 72, 100]);
    b.wait_status("played over", |s| s.transport_frame > SECOND * 2);
    b.play_midi(&[0x80, 72, 0]);
    let got = b.ok(b.end_notes());
    add(&song, &b, &got, 0, u64::MAX).expect("added again");
    let all = clips(&song);
    assert_eq!((all.len(), &all[0]["notes"][0]["key"]), (1, &72.into()));
    song.undo(0).expect("undo");
    assert_eq!(clips(&song)[0]["notes"][0]["key"], 60);

    // Nothing was played: refused, and nothing changes.
    b.ok(b.stop());
    b.wait_status("stopped again", |s| s.playing == 0);
    b.ok(b.start_notes(0));
    b.wait_status("silence", |s| s.transport_frame > 0);
    let got = b.ok(b.end_notes());
    let none = add(&song, &b, &got, 0, u64::MAX).expect_err("no notes");
    assert_eq!(none.0, TONEWOOD_SONG_REFUSED);
    drop(b);
    let _ = std::fs::remove_dir_all(dir);
}

/// What was played before an interface was unplugged is still there, and also
/// if it was closed.
#[test]
fn notes_outlast_the_device() {
    let dir = temp("notes_fault");
    let silence = vec![0.0; 10 * SECOND as usize];
    let song = Song::open(&recorded_song(&dir, "Keys", &silence, SampleRate::Hz48000));
    let song = song.expect("open");
    for unplugged in [true, false] {
        let b = Bridge::paced();
        b.open(&[]);
        b.ok(b.give(&song));
        b.wait_event(TONEWOOD_EVENT_SONG);
        b.ok(b.start_notes(0));
        b.play_midi(&[0x90, 60, 100]);
        b.wait_status("held", |s| s.transport_frame > SECOND / 2);
        if unplugged {
            b.rust().sim_fault(Fault::DeviceRemoved);
            b.wait_event(TONEWOOD_EVENT_FAULT);
        } else {
            b.ok(b.close());
        }
        let got = b.ok(b.end_notes());
        assert!(got.value1 > SECOND / 2);
        add(&song, &b, &got, 0, u64::MAX).expect("added");
        assert_eq!(clips(&song).len(), 1);
        song.undo(0).expect("undo");
        assert_eq!(clips(&song).len(), 0);
    }
    let _ = std::fs::remove_dir_all(dir);
}
