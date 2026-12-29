//! The audio callback, as the bridge builds it, does not allocate. Under
//! `RTSAN_ENABLE=1` it is also checked for locks and system calls.

mod common;

use common::*;
use tonewood_dsp::SampleRate;
use tonewood_ffi::*;
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn a_recording_block_is_allocation_free_and_metered() {
    let dir = temp("realtime");
    let bridge = Bridge::manual();
    bridge.label(TONEWOOD_INPUT_LINE);
    bridge.open(&[0]);
    let mut block = 0;
    bridge.ok(bridge.play());
    bridge.ok(bridge.arm(&dir.join("take.wav")));
    assert_eq!(
        bridge.stepped(bridge.punch_in(), &mut block).code,
        TONEWOOD_CODE_OK
    );
    bridge.status();
    // The stepping thread stands in for the audio thread.
    assert_zero_allocations("sim_step while recording", || {
        for n in 0..256 {
            assert!(bridge.rust().sim_step(n, |channel, _| match channel {
                0 => -0.5,
                3 => 0.25,
                _ => 0.0,
            }));
        }
    });
    let status = bridge.status();
    assert_eq!(
        status.input_peak[..5],
        [0.5, 0.0, 0.0, 0.25, 0.0],
        "raw inputs, by channel"
    );
    assert!(status.input_peak[10..].iter().all(|&p| p == 0.0));
    // Consumed by the read above; nothing has run since.
    assert!(bridge.status().input_peak.iter().all(|&p| p == 0.0));
    bridge.ok(bridge.close());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_song_plays_moves_and_changes_without_allocating() {
    let dir = temp("realtime_song");
    let open = |name| {
        let file = recorded_song(&dir, name, &recording(240_000), SampleRate::Hz48000);
        Song::open(&file).expect("open")
    };
    let songs = [open("One"), open("Two")];
    let bridge = Bridge::manual();
    bridge.open(&[]);
    // SAFETY: live arguments.
    let give = |song: &Song| unsafe { tonewood_set_song(bridge.ptr, song.0) };
    let mut host = 0;
    let mut run = |what: &str| {
        for _ in 0..200 {
            host += 1;
            assert_zero_allocations(what, || bridge.rust().sim_step(host, |_, _| 0.0));
            // For the disk and control threads.
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
    };
    bridge.ok(give(&songs[0]));
    bridge.ok(bridge.play());
    run("opening");
    bridge.wait_event(TONEWOOD_EVENT_SONG);
    run("playing");
    assert!(bridge.status().transport_frame > 0);
    bridge.ok(bridge.locate(100_000));
    run("moving");
    bridge.ok(give(&songs[1]));
    run("changing songs");
    songs[1]
        .edit("Quieter", r#"[{"set_level":{"part":1,"centi_db":-600}}]"#)
        .expect("edit");
    bridge.ok(give(&songs[1]));
    run("editing");
    bridge.ok(bridge.stop());
    run("stopping");
    let _ = std::fs::remove_dir_all(dir);
}
