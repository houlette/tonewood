//! Recording a take into a song as the app does. The simulated device loops its
//! outputs back a block late, like an interface with a cable from its output to
//! its input, so a take of the song must play back as the song did.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use tonewood_dsp::{read_bwf_wav, SampleRate};
use tonewood_ffi::*;
use tonewood_kernel::session::Fault;

/// Long enough for a transport fade to be over.
const SETTLED: usize = 2_000;
/// A bar at 120 beats a minute, 4/4 and 48 kHz.
const BAR: u64 = 96_000;

struct Studio {
    dir: PathBuf,
    audio: Vec<f32>,
    song: Song,
    bridge: Bridge,
    parts: Vec<u64>,
}

impl Drop for Studio {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A song on the open device, whose first input hears it.
fn studio(tag: &str, frames: usize) -> Studio {
    let dir = temp(tag);
    let audio = recording(frames);
    let song = Song::open(&recorded_song(&dir, "River", &audio, SampleRate::Hz48000));
    let song = song.expect("open");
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
    bridge.ok(bridge.give(&song));
    let parts = song.json()["song"]["parts"]
        .as_array()
        .expect("parts")
        .iter()
        .map(|p| p["id"].as_u64().expect("id"))
        .collect();
    Studio {
        dir,
        audio,
        song,
        bridge,
        parts,
    }
}

impl Studio {
    fn clips(&self) -> usize {
        self.song.json()["song"]["clips"]
            .as_array()
            .expect("clips")
            .len()
    }

    /// Ends the take and puts the transport to rest: the frames and the start.
    fn finish(&self) -> (u64, u64) {
        let out = self.bridge.ok(self.bridge.punch_out());
        self.bridge.ok(self.bridge.stop());
        self.bridge.ok(self.bridge.disarm());
        (out.value0, out.value1)
    }

    fn play_on(&self, frames: u64) {
        let from = self.bridge.status().transport_frame;
        self.bridge
            .wait_status("playing on", |s| s.transport_frame >= from + frames);
    }
}

fn samples(file: &Path) -> Vec<f32> {
    read_bwf_wav(file).expect("take").channels.swap_remove(0)
}

#[test]
fn a_take_lands_where_it_was_played() {
    let s = studio("take", 480_000);
    let b = &s.bridge;
    // In the second bar, and where no tick begins.
    for (at, beats, from) in [(BAR + 30_000, 4, BAR), (5_003, 0, 5_003)] {
        b.ok(b.locate(at));
        let file = s.song.take_path("Vocals 1");
        b.ok(b.arm(&file));
        // At once: it waits for the song to be read.
        b.ok(b.start_take(beats));
        let status = b.status();
        assert_eq!(
            (status.recording, status.playing, status.count_in),
            (1, 1, 0)
        );
        assert_eq!(status.latency_frames, 128);
        s.play_on(24_000);
        let (frames, start) = s.finish();
        assert_eq!(start, from);
        s.song
            .add_take(&file, s.parts[1], status.latency_frames)
            .expect("added");

        // Alone in the song, it sounds as what it recorded.
        let first = &s.song.json()["song"]["clips"][0]["id"];
        s.song
            .edit(
                "Alone",
                &format!(r#"[{{"remove_clip":{{"clip":{first}}}}}]"#),
            )
            .expect("edit");
        b.ok(b.give(&s.song));
        b.wait_event(TONEWOOD_EVENT_SONG);
        b.ok(b.locate(0));
        let check = s.dir.join("check.wav");
        b.ok(b.arm(&check));
        b.ok(b.start_take(0));
        b.wait_status("past the take", |st| {
            st.transport_frame > start + frames + 4_800
        });
        s.finish();
        let heard = samples(&check);
        let start = start as usize;
        // From the tick after the start, once the transport had faded in.
        let (begin, end) = (start + SETTLED, start + frames as usize - 128);
        assert!(heard[128..start + 128].iter().all(|&x| x == 0.0));
        assert!(heard[begin + 128..end + 128] == s.audio[begin..end]);
        assert!(heard[end + 256..].iter().all(|&x| x == 0.0));

        // Out of the song again, and the file is still there.
        s.song.undo(0).expect("undo");
        s.song.undo(0).expect("undo");
        assert_eq!((s.clips(), file.exists()), (1, true));
        assert_eq!(s.song.json()["song"]["takes"].as_array().unwrap().len(), 1);
        assert_ne!(s.song.take_path("Vocals 1"), file);
        let _ = std::fs::remove_file(check);
        b.ok(b.give(&s.song));
        b.wait_event(TONEWOOD_EVENT_SONG);
    }
}

#[test]
fn the_count_in_counts_down_and_can_be_called_off() {
    let s = studio("count_in", 96_000);
    let b = &s.bridge;
    // Half a beat's length, so that the test is quick.
    s.song
        .edit("Tempo", r#"[{"set_tempo":{"milli_bpm":240000}}]"#)
        .expect("edit");
    b.ok(b.give(&s.song));
    let file = s.song.take_path("Take");
    b.ok(b.arm(&file));
    // Before the first bar.
    let started = b.start_take(4);
    for left in (1..=4).rev() {
        let status = b.wait_status("a beat", |st| st.count_in <= left && st.count_in > 0);
        assert_eq!(status.count_in, left);
        assert_eq!((status.recording, status.transport_frame), (0, 0));
        assert_eq!((status.playing, status.punch_in_pending), (1, 1));
    }
    b.ok(started);
    s.play_on(1_000);
    let (frames, start) = s.finish();
    assert!(frames >= 1_000 && start == 0);

    type CallOff = (&'static str, i32, fn(&Bridge) -> u64);
    let ways: [CallOff; 4] = [
        ("stop", TONEWOOD_CODE_REFUSED, Bridge::stop),
        ("locate", TONEWOOD_CODE_REFUSED, |b| b.locate(0)),
        ("punch-out", TONEWOOD_CODE_CANCELLED, Bridge::punch_out),
        ("disarm", TONEWOOD_CODE_CANCELLED, Bridge::disarm),
    ];
    for (name, code, call_off) in ways {
        let file = s.song.take_path("Never");
        b.ok(b.arm(&file));
        let started = b.start_take(8);
        b.wait_status("counting", |st| st.count_in > 0);
        assert_eq!(b.ok(call_off(b)).value0, 0, "{name}");
        b.code(started, code);
        let status = b.wait_status("still", |st| st.playing == 0 && st.count_in == 0);
        assert_eq!(status.recording, 0, "{name}");
        if name != "disarm" {
            assert_eq!(status.armed, 1, "{name}");
            b.ok(b.disarm());
        }
        assert!(!file.exists(), "{name} left an empty file");
    }

    // Closing does the same.
    let file = s.song.take_path("Never");
    b.ok(b.arm(&file));
    let started = b.start_take(8);
    b.wait_status("counting", |st| st.count_in > 0);
    b.ok(b.close());
    b.code(started, TONEWOOD_CODE_CANCELLED);
    assert!(!file.exists());
}

#[test]
fn a_take_that_cannot_start_says_why() {
    let s = studio("take_refused", 48_000);
    let b = &s.bridge;
    assert_eq!(b.start_take(TONEWOOD_COUNT_IN_MAX + 1), 0);
    b.code(b.start_take(0), TONEWOOD_CODE_NOT_ARMED);
    let file = s.song.take_path("Take");
    b.ok(b.arm(&file));
    b.ok(b.play());
    b.wait_status("playing", |st| st.transport_frame > 0);
    b.code(b.start_take(0), TONEWOOD_CODE_NOT_APPLIED);
    b.ok(b.stop());
    // SAFETY: a live bridge and no song.
    b.ok(unsafe { tonewood_set_song(b.ptr, std::ptr::null()) });
    b.code(b.start_take(4), TONEWOOD_CODE_SONG_ERROR);
    b.ok(b.start_take(0));
    s.finish();
    b.ok(b.close());
    b.code(b.start_take(0), TONEWOOD_CODE_NOT_OPEN);
    // Nothing to hear in it once the latency is taken off.
    let error = s.song.add_take(&file, s.parts[0], 1 << 30);
    assert_eq!(error.expect_err("too short").0, TONEWOOD_SONG_REFUSED);
    assert_eq!(s.clips(), 1);
}

/// The input is a microphone, so the speakers have to mute first.
#[test]
fn a_microphone_take_waits_for_the_speakers() {
    let s = studio("take_mic", 48_000);
    let b = &s.bridge;
    b.ok(b.close());
    b.label(TONEWOOD_INPUT_MIC);
    b.open(&[0]);
    let file = s.song.take_path("Take");
    b.ok(b.arm(&file));
    b.ok(b.start_take(1));
    assert_eq!(b.status().fully_muted, 1);
    s.play_on(4_800);
    s.finish();
    assert!(samples(&file).iter().all(|&x| x == 0.0), "speakers open");
}

#[test]
fn an_unplugged_interface_leaves_what_was_recorded() {
    let s = studio("take_fault", 96_000);
    let b = &s.bridge;
    let file = s.song.take_path("Take");
    b.ok(b.arm(&file));
    b.ok(b.start_take(0));
    s.play_on(9_600);
    b.rust().sim_fault(Fault::DeviceRemoved);
    let kept = b.wait_event(TONEWOOD_EVENT_TAKE_FINISHED);
    assert_eq!(
        b.wait_event(TONEWOOD_EVENT_FAULT).value0,
        u64::from(TONEWOOD_FAULT_DEVICE_REMOVED)
    );
    assert!(kept.value0 >= 9_600);
    s.song.add_take(&file, s.parts[0], 128).expect("added");
    assert_eq!(s.clips(), 2);

    // Before it began there is nothing to keep.
    b.open(&[0]);
    let file = s.song.take_path("Take");
    b.ok(b.arm(&file));
    let started = b.start_take(8);
    b.wait_status("counting", |st| st.count_in > 0);
    b.rust().sim_fault(Fault::DeviceRemoved);
    b.code(started, TONEWOOD_CODE_FAULTED);
    b.wait_event(TONEWOOD_EVENT_FAULT);
    assert_eq!(b.status().count_in, 0);
    // A song the stopped session cannot take keeps nobody waiting.
    b.ok(b.give(&s.song));
    b.code(b.start_take(0), TONEWOOD_CODE_FAULTED);
    b.code(b.punch_in(), TONEWOOD_CODE_FAULTED);
    b.ok(b.close());
    assert!(!file.exists());
}

/// What the player plays along with has a hole where the punch goes, and what
/// is punched in is heard there and nowhere else.
#[test]
fn a_punch_goes_into_the_hole_left_for_it() {
    /// A crossfade, and a tick or two.
    const EDGE: usize = 600;
    let s = studio("punch", 200_000);
    let b = &s.bridge;
    let part = s.song.json()["song"]["clips"][0]["part"].as_u64().unwrap();
    let (from, to) = (60_000, 100_000);
    b.wait_event(TONEWOOD_EVENT_SONG);
    let record = |file: &Path| {
        b.ok(b.locate(0));
        b.ok(b.arm(file));
        b.ok(b.start_take(0));
        s.play_on(130_000);
        s.finish();
        // The loop is a block late.
        samples(file).split_off(128)
    };
    b.ok(b.give_without(&s.song, part, from as u64, to as u64));
    b.wait_event(TONEWOOD_EVENT_SONG);
    let file = s.song.take_path("Punch");
    let along = record(&file);
    assert!(along[SETTLED..from - EDGE] == s.audio[SETTLED..from - EDGE]);
    assert!(along[from + EDGE..to - EDGE].iter().all(|&x| x == 0.0));
    assert!(along[to + EDGE..120_000] == s.audio[to + EDGE..120_000]);
    assert_eq!(s.clips(), 1);

    // It heard nothing there, so nothing is what it brings.
    s.song
        .add_punched(&file, part, 128, from as u64, to as u64)
        .expect("punched");
    assert_eq!(s.clips(), 3);
    b.ok(b.give(&s.song));
    b.wait_event(TONEWOOD_EVENT_SONG);
    let check = s.dir.join("check.wav");
    let after = record(&check);
    assert!(after[SETTLED..from - EDGE] == s.audio[SETTLED..from - EDGE]);
    assert!(after[from + EDGE..to - EDGE].iter().all(|&x| x == 0.0));
    assert!(after[to + EDGE..120_000] == s.audio[to + EDGE..120_000]);

    // The first take chosen again fills the hole.
    let first = s.song.json()["song"]["takes"][0]["id"].as_u64().unwrap();
    s.song
        .choose(first, from as u64, to as u64)
        .expect("chosen");
    assert_eq!(s.clips(), 1);
    b.ok(b.give(&s.song));
    b.wait_event(TONEWOOD_EVENT_SONG);
    std::fs::remove_file(&check).expect("remove");
    let whole = record(&check);
    assert!(whole[SETTLED..120_000] == s.audio[SETTLED..120_000]);

    assert_eq!(b.give_without(&s.song, 999, 0, 1), 0);
    assert_eq!(
        s.song.choose(999, 0, 48_000).expect_err("no take").0,
        TONEWOOD_SONG_REFUSED
    );
}

/// Bars played over and over while another part records them: the song comes
/// round without a gap, and each pass is a take that lies where it was played.
#[test]
fn a_loop_comes_round_without_a_gap_and_leaves_a_take_a_pass() {
    let s = studio("loop", 200_000);
    let b = &s.bridge;
    let (from, to) = (60_000_usize, 100_000_usize);
    b.wait_event(TONEWOOD_EVENT_SONG);
    // On a part of its own, along with the one that is there.
    b.ok(b.give_looped(&s.song, s.parts[1], from as u64, to as u64));
    let file = s.song.take_path("Looped");
    b.ok(b.locate(20_000));
    b.ok(b.arm(&file));
    // At once: it waits for the song to be read.
    b.ok(b.start_take(0));
    s.play_on(130_000);
    let position = b.status().transport_frame;
    let (frames, start) = s.finish();
    assert_eq!(start, 20_000);
    // It counts on past the loop's end.
    assert!(position > to as u64 && start + frames >= position);

    // The device is a block late.
    let heard = samples(&file).split_off(128);
    let place = |n: usize| match (n + 20_000).checked_sub(to) {
        None => n + 20_000,
        Some(over) => from + over % (to - from),
    };
    for (n, &x) in heard.iter().enumerate().take(125_000).skip(SETTLED) {
        // The recording goes on across both ends, so it is faded there.
        let near = [from, to].iter().any(|&end| place(n).abs_diff(end) <= 96);
        assert!(near || x == s.audio[place(n)], "frame {n}");
    }

    s.song
        .add_looped(&file, s.parts[1], 128, from as u64, to as u64)
        .expect("added");
    let song = s.song.json();
    let takes = song["song"]["takes"].as_array().unwrap();
    let names: Vec<&str> = takes.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names[1..3], ["Looped", "Looped, pass 2"]);
    assert_eq!(s.clips(), 2);

    // Alone, the pass that is heard is the song's own bars.
    let first = &song["song"]["clips"][0]["id"];
    s.song
        .edit(
            "Alone",
            &format!(r#"[{{"remove_clip":{{"clip":{first}}}}}]"#),
        )
        .expect("edit");
    b.ok(b.give(&s.song));
    b.wait_event(TONEWOOD_EVENT_SONG);
    let check = s.dir.join("check.wav");
    b.ok(b.locate(0));
    b.ok(b.arm(&check));
    b.ok(b.start_take(0));
    s.play_on(130_000);
    s.finish();
    let after = samples(&check).split_off(128);
    let inside = from + 600..to - 600;
    assert!(after[inside.clone()] == s.audio[inside]);
    assert!(after[to + 600..125_000].iter().all(|&x| x == 0.0));

    // One step.
    s.song.undo(0).expect("undo");
    s.song.undo(0).expect("undo");
    assert_eq!(s.clips(), 1);
    assert_eq!(b.give_looped(&s.song, s.parts[1], 5, 5), 0);
    assert_eq!(b.give_looped(&s.song, 999, 0, 5), 0);
}

#[test]
fn a_keyboards_buttons_and_knobs_are_told() {
    let s = studio("keyboard", 48_000);
    let b = &s.bridge;
    let send = |bytes: &[u8]| {
        // SAFETY: a live bridge and slice.
        unsafe { tonewood_simulate_midi(b.ptr, bytes.as_ptr(), bytes.len() as u32) }
    };
    // Play, pressed and let go, with a note between, which is none.
    let sent = [0xbf, 117, 127, 0x90, 60, 100, 0xbf, 117, 0];
    assert_eq!(send(&sent), TONEWOOD_OK);
    for value in [127, 0] {
        let event = b.wait_event(TONEWOOD_EVENT_CONTROL);
        assert_eq!((event.value0, event.value1), (15 * 256 + 117, value));
        assert_eq!(text(&event.text), TONEWOOD_SIMULATED_KEYBOARD);
    }
    b.ok(b.close());
    assert_eq!(send(&sent), TONEWOOD_ERR_RANGE);
}
