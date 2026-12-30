//! Playing a song's recordings through the C functions. The simulated device
//! loops its outputs back, so what the speakers get can be recorded and
//! compared, sample by sample, with the take it came from.

mod common;

use std::path::Path;
use std::ptr::null;

use common::*;
use tonewood_dsp::{read_bwf_wav, SampleRate};
use tonewood_ffi::*;

const BLOCK: usize = 128;
/// Long enough for a transport fade to be over.
const SETTLED: u64 = 2_000;

fn give(bridge: &Bridge, song: *const TonewoodSong) -> u64 {
    // SAFETY: live arguments.
    unsafe { tonewood_set_song(bridge.ptr, song) }
}

/// Recording what the speakers get, with the click in the headphones only.
fn speakers() -> Bridge {
    let bridge = Bridge::new(SimOptions {
        loopback: true,
        ..SimOptions::default()
    });
    bridge.label(TONEWOOD_INPUT_LINE);
    bridge.ok(bridge.output_alias(0, TONEWOOD_OUTPUT_MAINS));
    bridge.open(&[0]);
    bridge.wait_status("the speakers open", |s| {
        s.latch_reason == TONEWOOD_LATCH_OPEN
    });
    bridge
}

/// Records while `meanwhile` runs: where the take starts, and its samples.
fn record(bridge: &Bridge, file: &Path, meanwhile: impl FnOnce()) -> (usize, Vec<f32>) {
    bridge.ok(bridge.arm(file));
    bridge.ok(bridge.punch_in());
    meanwhile();
    bridge.ok(bridge.punch_out());
    bridge.ok(bridge.disarm());
    let take = read_bwf_wav(file).expect("take");
    let mut samples = take.channels.into_iter().next().expect("mono");
    // The outputs arrive a block late. What came before them is dropped.
    samples.drain(..BLOCK);
    (take.spec.time_reference as usize, samples)
}

fn play_on(bridge: &Bridge, frames: u64) {
    let from = bridge.status().transport_frame;
    bridge.wait_status("playing on", |s| s.transport_frame >= from + frames);
}

#[test]
fn a_songs_recordings_are_played_sample_for_sample() {
    let dir = temp("play");
    let audio = recording(96_000);
    let song = Song::open(&recorded_song(&dir, "River", &audio, SampleRate::Hz48000));
    let song = song.expect("open");
    let bridge = speakers();
    bridge.ok(give(&bridge, song.0));
    // At once: it waits until the song is read, and then plays all of it.
    bridge.ok(bridge.play());
    let ready = bridge.wait_event(TONEWOOD_EVENT_SONG);
    assert_eq!((ready.code, ready.value0), (TONEWOOD_CODE_OK, 0));
    bridge.wait_status("past the fade", |s| s.transport_frame > SETTLED);
    let (at, heard) = record(&bridge, &dir.join("a.wav"), || play_on(&bridge, 9_600));
    assert!(heard.len() > 9_000);
    assert!(heard == audio[at..][..heard.len()], "from {at}");

    // The same after a jump, with the song's file closed meanwhile.
    drop(song);
    bridge.ok(bridge.locate(60_000));
    bridge.wait_status("moved", |s| s.transport_frame > 60_000 + SETTLED);
    let (at, heard) = record(&bridge, &dir.join("b.wav"), || play_on(&bridge, 4_800));
    assert!(at > 60_000);
    assert!(heard == audio[at..][..heard.len()], "from {at}");

    let status = bridge.status();
    assert_eq!((status.waiting, status.song_missed_frames), (0, 0));
    bridge.ok(bridge.stop());
    let stopped = bridge.wait_status("stopped", |s| s.playing == 0);
    assert_eq!(stopped.waiting, 0);

    // On a device opened later too, and gone once taken away.
    bridge.ok(bridge.close());
    bridge.open(&[0]);
    assert_eq!(
        bridge.wait_event(TONEWOOD_EVENT_SONG).code,
        TONEWOOD_CODE_OK
    );
    bridge.ok(give(&bridge, null()));
    bridge.wait_status("the speakers open", |s| {
        s.latch_reason == TONEWOOD_LATCH_OPEN
    });
    bridge.ok(bridge.play());
    let (_, heard) = record(&bridge, &dir.join("c.wav"), || play_on(&bridge, 4_800));
    assert!(heard.iter().all(|&s| s == 0.0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn edits_are_heard_without_stopping() {
    let dir = temp("play_edit");
    let audio = recording(480_000);
    let song = Song::open(&recorded_song(&dir, "River", &audio, SampleRate::Hz48000));
    let song = song.expect("open");
    let bridge = speakers();
    bridge.ok(give(&bridge, song.0));
    bridge.wait_event(TONEWOOD_EVENT_SONG);
    bridge.ok(bridge.play());
    bridge.wait_status("past the fade", |s| s.transport_frame > SETTLED);
    let (at, heard) = record(&bridge, &dir.join("take.wav"), || {
        play_on(&bridge, 1_000);
        // The same recording on another part: twice as loud.
        let clip = &song.json()["song"]["clips"][0];
        let (take, place, length) = (&clip["take"], &clip["at"], audio.len());
        let ops = format!(
            r#"[{{"add_clip":{{"part":2,"lane":null,"take":{take},"at":{place},
               "source_offset_frames":0,"length_frames":{length}}}}}]"#
        );
        song.edit("Doubled", &ops).expect("edit");
        bridge.ok(give(&bridge, song.0));
        assert_eq!(
            bridge.wait_event(TONEWOOD_EVENT_SONG).code,
            TONEWOOD_CODE_OK
        );
        play_on(&bridge, 2_000);
        song.undo(0).expect("undo");
        bridge.ok(give(&bridge, song.0));
        bridge.wait_event(TONEWOOD_EVENT_SONG);
        play_on(&bridge, 2_000);
    });
    let played = &audio[at..][..heard.len()];
    let once = heard.iter().zip(played).take_while(|(h, a)| h == a).count();
    let twice = heard[once..]
        .iter()
        .zip(&played[once..])
        .take_while(|(h, a)| **h == **a * 2.0)
        .count();
    let rest = once + twice;
    assert!(once > 500 && twice > 1_500 && heard.len() - rest > 1_500);
    assert!(heard[rest..] == played[rest..], "a gap at the second edit");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_level_is_heard_while_it_is_dragged() {
    let dir = temp("play_drag");
    let audio = recording(480_000);
    let song = Song::open(&recorded_song(&dir, "River", &audio, SampleRate::Hz48000));
    let song = song.expect("open");
    let bridge = speakers();
    bridge.ok(give(&bridge, song.0));
    bridge.wait_event(TONEWOOD_EVENT_SONG);
    bridge.ok(bridge.play());
    bridge.wait_status("past the fade", |s| s.transport_frame > SETTLED);
    let edit = |ops: &str| {
        song.drag("level 1", "Vocals level changed", ops)
            .expect("drag");
        bridge.ok(give(&bridge, song.0));
        let told = bridge.wait_event(TONEWOOD_EVENT_SONG);
        assert_eq!(told.code, TONEWOOD_CODE_OK);
    };
    let (at, heard) = record(&bridge, &dir.join("take.wav"), || {
        play_on(&bridge, 1_000);
        for step in 1..=20 {
            edit(&format!(
                r#"[{{"set_level":{{"part":1,"centi_db":{}}}}}]"#,
                -100 * step
            ));
        }
        play_on(&bridge, 6_000);
        // Nothing sounds while another part is solo, and all of it after.
        edit(r#"[{"set_solo":{"part":2,"solo":true}}]"#);
        play_on(&bridge, 6_000);
        song.end_drag();
        song.undo(0).expect("undo");
        bridge.ok(give(&bridge, song.0));
        bridge.wait_event(TONEWOOD_EVENT_SONG);
        play_on(&bridge, 6_000);
    });
    // How loud each stretch is, against the recording.
    let played = &audio[at..][..heard.len()];
    let power = |x: &[f32]| x.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
    let gains: Vec<f64> = heard
        .chunks_exact(500)
        .zip(played.chunks_exact(500))
        .map(|(h, a)| (power(h) / power(a)).sqrt())
        .collect();
    let quiet = 10_f64.powf(-20.0 / 20.0);
    let near = |gain: f64| gains.iter().filter(|g| (**g - gain).abs() < 1e-3).count();
    assert!(near(1.0) >= 8, "{gains:?}");
    assert!(near(quiet) >= 6, "{gains:?}");
    assert!(near(0.0) >= 6, "{gains:?}");
    // It only goes down until it is silent: no gap on the way.
    let silent = gains.iter().position(|g| *g < 1e-3).expect("silent");
    assert!(gains[..silent].windows(2).all(|g| g[1] < g[0] + 1e-3));
    assert!((gains[gains.len() - 1] - 1.0).abs() < 1e-3);
    assert_eq!(
        song.json()["undo"],
        "Clip added",
        "one step for the whole drag"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn another_song_takes_over_where_the_transport_is() {
    let dir = temp("play_other");
    let first = recording(480_000);
    let second: Vec<f32> = first.iter().map(|s| s * -0.5).collect();
    let open = |name, audio: &[f32]| {
        Song::open(&recorded_song(&dir, name, audio, SampleRate::Hz48000)).expect("open")
    };
    let (one, two) = (open("One", &first), open("Two", &second));
    let bridge = speakers();
    bridge.ok(give(&bridge, one.0));
    bridge.ok(bridge.play());
    bridge.wait_status("playing", |s| s.transport_frame > SETTLED);
    // Before the first has answered: only what is given last plays.
    bridge.ok(give(&bridge, two.0));
    bridge.ok(give(&bridge, one.0));
    bridge.ok(give(&bridge, two.0));
    bridge.wait_status("held", |s| s.waiting == 0);
    let from = bridge.status().transport_frame;
    bridge.wait_status("playing the other", |s| {
        s.waiting == 0 && s.transport_frame > from + 24_000
    });
    let (at, heard) = record(&bridge, &dir.join("take.wav"), || play_on(&bridge, 4_800));
    assert!(heard == second[at..][..heard.len()], "from {at}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The loader only does the last of what it is asked in quick succession, so it
/// may never hear that the song was away.
#[test]
fn a_song_given_again_at_once_still_plays() {
    let dir = temp("play_again");
    let audio = recording(96_000);
    let song = Song::open(&recorded_song(&dir, "River", &audio, SampleRate::Hz48000));
    let song = song.expect("open");
    let bridge = speakers();
    bridge.ok(give(&bridge, song.0));
    bridge.ok(bridge.play());
    for _ in 0..50 {
        bridge.wait_status("playing", |s| s.waiting == 0 && s.transport_frame > 0);
        bridge.ok(bridge.locate(0));
        for request in [give(&bridge, null()), give(&bridge, song.0)] {
            bridge.ok(request);
        }
    }
    bridge.wait_status("playing on", |s| {
        s.waiting == 0 && s.transport_frame > SETTLED
    });
    drop(bridge);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_cannot_be_played_is_told() {
    let dir = temp("play_refused");
    let audio = recording(48_000);
    let bridge = speakers();

    // Recorded at another rate: the click plays on its own.
    let slow = Song::open(&recorded_song(&dir, "Slow", &audio, SampleRate::Hz44100));
    let slow = slow.expect("open");
    bridge.ok(give(&bridge, slow.0));
    let refused = bridge.wait_event(TONEWOOD_EVENT_SONG);
    assert_eq!(refused.code, TONEWOOD_CODE_SONG_RATE);
    assert!(
        text(&refused.text).contains("48000"),
        "{}",
        text(&refused.text)
    );
    bridge.ok(bridge.play());
    bridge.wait_status("playing", |s| s.waiting == 0 && s.transport_frame > 1_000);
    bridge.ok(bridge.stop());
    // At its own rate it plays, without being given again.
    bridge.ok(bridge.close());
    bridge.ok(bridge.open_request(TONEWOOD_SIMULATED_UID, 44_100, 128, &[]));
    assert_eq!(
        bridge.wait_event(TONEWOOD_EVENT_SONG).code,
        TONEWOOD_CODE_OK
    );
    bridge.ok(bridge.close());

    let file = recorded_song(&dir, "Lost", &audio, SampleRate::Hz48000);
    let pool = file.join("Audio");
    for entry in std::fs::read_dir(&pool).expect("pool") {
        std::fs::remove_file(entry.expect("entry").path()).expect("remove");
    }
    let lost = Song::open(&file).expect("open");
    bridge.open(&[]);
    bridge.wait_event(TONEWOOD_EVENT_SONG);
    bridge.ok(give(&bridge, lost.0));
    let told = bridge.wait_event_with(|e| e.kind == TONEWOOD_EVENT_SONG && e.value0 > 0, || {});
    assert_eq!(
        (told.code, told.value0, told.value1),
        (TONEWOOD_CODE_OK, 1, 1)
    );
    assert!(
        text(&told.text).ends_with("is missing"),
        "{}",
        text(&told.text)
    );
    let _ = std::fs::remove_dir_all(dir);
}
