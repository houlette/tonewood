//! The bridge's behaviour on the simulated device.

mod common;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::*;
use tonewood_dsp::read_bwf_wav;
use tonewood_ffi::*;
use tonewood_kernel::session::Fault;

#[test]
fn full_lifecycle_on_the_paced_simulated_device() {
    let bridge = Bridge::paced();
    bridge.wait_event(TONEWOOD_EVENT_DEVICES_CHANGED);
    let closed = bridge.status();
    assert_eq!(
        (closed.state, closed.sample_rate_hz),
        (TONEWOOD_STATE_CLOSED, 0)
    );

    // SAFETY: zero is valid for these, and the pointers are live.
    unsafe {
        let mut snapshot = TonewoodSnapshot::default();
        assert_eq!(tonewood_snapshot(bridge.ptr, &mut snapshot), TONEWOOD_OK);
        let mut device: TonewoodDevice = std::mem::zeroed();
        let last = snapshot.device_count - 1;
        let generation = snapshot.generation;
        assert_eq!(
            tonewood_device_at(bridge.ptr, generation, last, &mut device),
            TONEWOOD_OK
        );
        assert_eq!(text(&device.uid), TONEWOOD_SIMULATED_UID);
        assert_eq!(device.simulated, 1);
        assert!(text(&device.name).contains("Simulated"));
        assert_eq!((device.input_channels, device.output_channels), (10, 14));
    }

    bridge.label(TONEWOOD_INPUT_LINE);
    let opened = bridge.ok(bridge.open_request(TONEWOOD_SIMULATED_UID, 96_000, 256, &[0]));
    assert_eq!((opened.value0, opened.value1), (96_000, 256));
    let status = bridge.status();
    assert_eq!(status.state, TONEWOOD_STATE_OPEN);
    assert_eq!(status.simulated, 1);
    assert_eq!((status.input_channels, status.output_channels), (10, 14));
    assert_eq!(status.aliases_pending, 0);

    bridge.ok(bridge.locate(1_000_000));
    bridge.wait_status("located", |s| s.transport_frame == 1_000_000);
    // SAFETY: live bridge.
    unsafe {
        bridge.ok(tonewood_set_bpm(bridge.ptr, 120.0));
        bridge.ok(tonewood_set_tilt(bridge.ptr, 0.5));
        bridge.ok(tonewood_set_reverb_level(bridge.ptr, 0.3));
        bridge.ok(tonewood_set_monitored(bridge.ptr, 0, 1));
        bridge.ok(tonewood_set_monitoring_mode(
            bridge.ptr,
            TONEWOOD_MONITOR_SOFTWARE,
        ));
        bridge.ok(tonewood_set_click_routing(bridge.ptr, 1, 1, 0.5, 0.5));
    }
    bridge.ok(bridge.play());
    let playing = bridge.wait_status("playing", |s| {
        s.playing == 1 && s.transport_frame > 1_000_000
    });
    assert!(playing.transport_host_ns <= tonewood_host_time_ns() + 1_000_000_000);
    // The click, routed to mains and cue, shows on the meters.
    bridge.wait_status("click on mains and headphones", |s| {
        s.output_peak[0] > 0.0 && s.output_peak[10] > 0.0
    });
    bridge.ok(bridge.stop());
    bridge.wait_status("stopped", |s| s.playing == 0);
    bridge.ok(bridge.close());
    let closed = bridge.status();
    assert_eq!(
        (closed.state, closed.sample_rate_hz, closed.callbacks),
        (TONEWOOD_STATE_CLOSED, 0, 0)
    );
    assert!(closed.input_peak.iter().all(|&p| p == 0.0));
    bridge.code(bridge.play(), TONEWOOD_CODE_NOT_OPEN);
    bridge.open(&[]);
    bridge.destroy();
}

/// Records `blocks` or more and returns the punch-out's answer.
fn record(bridge: &Bridge, block: &mut u64, blocks: u64) -> TonewoodEvent {
    let punched = bridge.stepped(bridge.punch_in(), block);
    assert_eq!(punched.code, TONEWOOD_CODE_OK, "{}", text(&punched.text));
    for _ in 0..blocks {
        bridge.step(block);
    }
    let out = bridge.stepped(bridge.punch_out(), block);
    assert_eq!(out.code, TONEWOOD_CODE_OK, "{}", text(&out.text));
    out
}

/// The ramp fed to the device, unbroken.
fn assert_ramp(samples: &[f32]) {
    let first = (samples[0] * 2048.0) as u64;
    for (i, &s) in (0..).zip(samples) {
        assert_eq!(s, ramp(first + i), "frame {i}");
    }
}

#[test]
fn a_take_holds_exactly_what_arrived() {
    let dir = temp("take");
    let file = dir.join("take.wav");
    let bridge = Bridge::manual();
    bridge.label(TONEWOOD_INPUT_LINE);
    bridge.open(&[0, 1]);
    let mut block = 0;
    bridge.ok(bridge.locate(12_345));
    bridge.ok(bridge.arm(&file));
    let status = bridge.status();
    assert_eq!((status.armed, status.recording), (1, 0));

    let out = record(&bridge, &mut block, 40);
    let finished = bridge.wait_event(TONEWOOD_EVENT_TAKE_FINISHED);
    assert_eq!(text(&finished.text), file.to_str().unwrap());
    assert_eq!((finished.value0, finished.value1), (out.value0, out.value1));
    assert!(out.value0 >= 40 * 128, "{}", out.value0);
    assert_eq!(out.value1, 12_345, "stopped, so the take starts there");

    let wav = read_bwf_wav(&file).expect("take");
    assert_eq!(wav.spec.time_reference, 12_345);
    assert_eq!(wav.spec.sample_rate.as_hz(), 48_000);
    assert_eq!(wav.channels.len(), 2);
    assert_eq!(wav.channels[0].len() as u64, out.value0);
    // The manual device feeds input 1 the same ramp as input 0.
    assert_ramp(&wav.channels[0]);
    assert_eq!(wav.channels[0], wav.channels[1]);
    assert_eq!(bridge.status().capture_dropped_frames, 0);

    // Still armed until disarmed, and a second take needs a second file.
    assert_eq!(bridge.status().armed, 1);
    bridge.code(bridge.arm(&file), TONEWOOD_CODE_FILE_EXISTS);
    let second = dir.join("second.wav");
    bridge.ok(bridge.arm(&second));
    bridge.ok(bridge.disarm());
    assert!(!second.exists(), "an unused take leaves no file");
    assert_eq!(bridge.status().armed, 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_mic_take_starts_only_behind_the_latch() {
    let dir = temp("mic");
    let bridge = Bridge::manual();
    bridge.label(TONEWOOD_INPUT_MIC);
    bridge.open(&[0]);
    let mut block = 0;
    // Open the speakers: the latch holds for 250 ms after the start.
    bridge.wait_status("open speakers", |s| {
        bridge.step(&mut 0);
        s.latch_reason == TONEWOOD_LATCH_OPEN
    });
    assert_eq!(bridge.status().fully_muted, 0);

    bridge.ok(bridge.arm(&dir.join("mic.wav")));
    let punch = bridge.punch_in();
    // No block runs, so the mute cannot have happened: the punch-in waits.
    let waiting = bridge.wait_status("waiting", |s| s.punch_in_pending == 1);
    assert_eq!((waiting.recording, waiting.fully_muted), (0, 0));
    assert!(!bridge.answered(punch));

    let answer = bridge.stepped(punch, &mut block);
    assert_eq!(answer.code, TONEWOOD_CODE_OK, "{}", text(&answer.text));
    let status = bridge.status();
    assert_eq!(status.recording, 1);
    assert_eq!(status.fully_muted, 1);
    assert_eq!(status.latch_engaged, 1);
    assert_eq!(status.latch_reason, TONEWOOD_LATCH_MIC_ARMED);
    assert_eq!(status.hardware_direct_mic_risk, 0);

    // Muted speakers, live headphones.
    bridge.ok(bridge.play());
    bridge.step(&mut block);
    bridge.status();
    bridge.wait_status("click in the headphones only", |s| {
        assert_eq!(s.output_peak[0], 0.0, "mains while a mic records");
        bridge.step(&mut block.clone());
        s.output_peak[10] > 0.0
    });

    bridge.code(bridge.disarm(), TONEWOOD_CODE_RECORDING);
    // SAFETY: live bridge.
    bridge
        .ok(unsafe { tonewood_set_monitoring_mode(bridge.ptr, TONEWOOD_MONITOR_HARDWARE_DIRECT) });
    bridge.step(&mut block);
    bridge.wait_status("warning", |s| s.hardware_direct_mic_risk == 1);
    let out = bridge.stepped(bridge.punch_out(), &mut block);
    assert_eq!(out.code, TONEWOOD_CODE_OK);
    bridge.ok(bridge.disarm());
    bridge.wait_status("released", |s| {
        bridge.step(&mut 0);
        s.fully_muted == 0 && s.armed == 0
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_waiting_punch_in_can_be_cancelled_or_times_out() {
    let dir = temp("cancel");
    let bridge = Bridge::manual();
    bridge.open(&[0]);
    let file = dir.join("never.wav");
    // Nothing is stepped, so the arm is never applied.
    bridge.ok(bridge.arm(&file));
    let punch = bridge.punch_in();
    let second = bridge.punch_in();
    bridge.code(second, TONEWOOD_CODE_BUSY);
    let out = bridge.punch_out();
    bridge.code(punch, TONEWOOD_CODE_CANCELLED);
    bridge.ok(out);

    let punch = bridge.punch_in();
    let disarm = bridge.disarm();
    bridge.code(punch, TONEWOOD_CODE_CANCELLED);
    bridge.ok(disarm);
    assert!(!file.exists());
    assert_eq!(bridge.status().armed, 0);

    bridge.ok(bridge.arm(&file));
    let start = Instant::now();
    let event = bridge.result(bridge.punch_in());
    assert_eq!(
        event.code,
        TONEWOOD_CODE_NOT_APPLIED,
        "{}",
        text(&event.text)
    );
    assert!(start.elapsed() >= Duration::from_millis(1_900));
    let status = bridge.status();
    assert_eq!((status.recording, status.punch_in_pending), (0, 0));

    let punch = bridge.punch_in();
    let close = bridge.close();
    bridge.code(punch, TONEWOOD_CODE_CANCELLED);
    bridge.ok(close);
    assert!(!file.exists());
    let _ = std::fs::remove_dir_all(dir);
}

/// The session accepted the punch-in, but no block has run since.
#[test]
fn a_punch_in_the_audio_thread_has_not_seen() {
    let dir = temp("unseen");
    let bridge = Bridge::manual();
    bridge.label(TONEWOOD_INPUT_LINE);
    bridge.open(&[0]);
    let mut block = 0;
    let sent = |name: &str, block: &mut u64| {
        let file = dir.join(name);
        bridge.ok(bridge.arm(&file));
        bridge.step(block);
        let punch = bridge.punch_in();
        bridge.wait_status("pending", |s| s.punch_in_pending == 1);
        (file, punch)
    };

    // Unarmed punch-out of a punch-in still waiting for the arm: nothing ran,
    // so the answer carries no take.
    bridge.ok(bridge.arm(&dir.join("first.wav")));
    record(&bridge, &mut block, 4);
    bridge.ok(bridge.arm(&dir.join("waiting.wav")));
    let punch = bridge.punch_in();
    let out = bridge.punch_out();
    bridge.code(punch, TONEWOOD_CODE_CANCELLED);
    let out = bridge.ok(out);
    assert_eq!((out.value0, out.value1), (0, 0));
    bridge.ok(bridge.disarm());

    // Unanswered for too long: withdrawn.
    let (_, punch) = sent("late.wav", &mut block);
    bridge.code(punch, TONEWOOD_CODE_TIMEOUT);
    // The withdrawal is behind the punch-in in the queue, so the take is empty.
    let finished = bridge.wait_event_with(
        |e| e.kind == TONEWOOD_EVENT_TAKE_FINISHED && text(&e.text).ends_with("late.wav"),
        || bridge.step(&mut 0),
    );
    assert_eq!(finished.value0, 0);
    bridge.ok(bridge.disarm());

    // Punched out before it started, with an earlier take to confuse it with.
    let (_, punch) = sent("cancelled.wav", &mut block);
    let out = bridge.punch_out();
    bridge.code(punch, TONEWOOD_CODE_CANCELLED);
    assert_eq!(bridge.stepped(out, &mut block).code, TONEWOOD_CODE_OK);
    bridge.ok(bridge.disarm());

    // Closed, and faulted, with the device never running again.
    let (file, punch) = sent("closed.wav", &mut block);
    let close = bridge.close();
    bridge.code(punch, TONEWOOD_CODE_CANCELLED);
    bridge.ok(close);
    assert!(!file.exists(), "an empty take is left behind");
    bridge.open(&[0]);
    let (file, punch) = sent("faulted.wav", &mut block);
    bridge.rust().sim_fault(Fault::Slept);
    bridge.code(punch, TONEWOOD_CODE_FAULTED);
    bridge.wait_event(TONEWOOD_EVENT_FAULT);
    assert!(!file.exists(), "an empty take is left behind");
    while let Some(event) = bridge.poll() {
        assert_ne!(event.kind, TONEWOOD_EVENT_TAKE_ERROR);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn refusals_report_their_reason() {
    let dir = temp("refuse");
    let bridge = Bridge::manual();
    for request in [
        bridge.play(),
        bridge.stop(),
        bridge.locate(1),
        bridge.punch_in(),
        bridge.punch_out(),
        bridge.disarm(),
        bridge.close(),
        bridge.arm(&dir.join("a.wav")),
    ] {
        bridge.code(request, TONEWOOD_CODE_NOT_OPEN);
    }
    let sim = TONEWOOD_SIMULATED_UID;
    let elsewhere = bridge.open_request("no-such-device", 48_000, 64, &[]);
    let expected = if cfg!(target_os = "macos") {
        TONEWOOD_CODE_NO_SUCH_DEVICE
    } else {
        TONEWOOD_CODE_UNSUPPORTED
    };
    bridge.code(elsewhere, expected);
    bridge.code(
        bridge.open_request(sim, 22_050, 64, &[]),
        TONEWOOD_CODE_UNSUPPORTED_RATE,
    );
    assert_eq!(bridge.status().state, TONEWOOD_STATE_CLOSED);

    // An input the device lacks keeps it from recording, not from opening.
    bridge.open(&[0, 10]);
    let missing = dir.join("missing.wav");
    bridge.code(bridge.arm(&missing), TONEWOOD_CODE_CHANNEL_OUT_OF_RANGE);
    assert!(!missing.exists());
    bridge.ok(bridge.play());
    bridge.ok(bridge.close());

    bridge.open(&[]);
    bridge.code(
        bridge.open_request(sim, 48_000, 64, &[]),
        TONEWOOD_CODE_ALREADY_OPEN,
    );
    bridge.code(
        bridge.arm(&dir.join("a.wav")),
        TONEWOOD_CODE_NO_CAPTURE_INPUTS,
    );
    bridge.code(bridge.punch_in(), TONEWOOD_CODE_NOT_ARMED);
    bridge.code(bridge.punch_out(), TONEWOOD_CODE_NOT_ARMED);
    // SAFETY: live bridge.
    unsafe {
        bridge.code(
            tonewood_set_monitored(bridge.ptr, 40, 1),
            TONEWOOD_CODE_CHANNEL_OUT_OF_RANGE,
        );
        bridge.code(
            tonewood_set_click_routing(bridge.ptr, 1, 1, -1.0, 1.0),
            TONEWOOD_CODE_MONITOR_ERROR,
        );
    }
    bridge.ok(bridge.close());

    // A simulated device that was not asked for does not exist.
    let plain = Bridge::wrap(tonewood_bridge_create(0));
    plain.code(
        plain.open_request(sim, 48_000, 64, &[]),
        TONEWOOD_CODE_NO_SUCH_DEVICE,
    );
    let devices = plain.wait_event(TONEWOOD_EVENT_DEVICES_CHANGED);
    assert_eq!(devices.code, TONEWOOD_CODE_OK);
    if !cfg!(target_os = "macos") {
        let mut snapshot = TonewoodSnapshot::default();
        // SAFETY: live bridge and struct.
        unsafe { tonewood_snapshot(plain.ptr, &mut snapshot) };
        assert_eq!(snapshot.device_count, 0);
    }

    bridge.open(&[0]);
    bridge.code(
        bridge.arm(&dir.join("missing").join("a.wav")),
        TONEWOOD_CODE_FILE_ERROR,
    );
    #[cfg(unix)]
    {
        let link = dir.join("link.wav");
        std::os::unix::fs::symlink(dir.join("target.wav"), &link).expect("link");
        bridge.code(bridge.arm(&link), TONEWOOD_CODE_FILE_EXISTS);
        assert!(!dir.join("target.wav").exists());
    }
    bridge.ok(bridge.arm(&dir.join("a.wav")));
    bridge.code(bridge.arm(&dir.join("b.wav")), TONEWOOD_CODE_ALREADY_ARMED);
    assert!(!dir.join("b.wav").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn aliases_are_listed_saved_and_applied_at_the_next_open() {
    let dir = temp("alias");
    let file = path(&dir.join("aliases.txt"));
    let bridge = Bridge::manual();
    bridge.wait_event(TONEWOOD_EVENT_DEVICES_CHANGED);
    // SAFETY: live bridge and strings.
    let load = |b: &Bridge| b.result(unsafe { tonewood_load_aliases(b.ptr, file.as_ptr()) });
    assert_eq!(load(&bridge).code, TONEWOOD_CODE_OK, "missing file");
    bridge.open(&[]);
    let edit = bridge.ok(bridge.input_alias(3, TONEWOOD_INPUT_MIC));
    assert_eq!(edit.value0, 1, "{}", text(&edit.text));
    assert_eq!(bridge.status().aliases_pending, 1);
    bridge.ok(bridge.output_alias(12, TONEWOOD_OUTPUT_MAINS));
    // SAFETY: as above.
    bridge.ok(unsafe { tonewood_save_aliases(bridge.ptr, file.as_ptr()) });
    bridge.ok(bridge.close());
    bridge.open(&[]);
    assert_eq!(bridge.status().aliases_pending, 0);
    drop(bridge);

    let bridge = Bridge::manual();
    assert_eq!(load(&bridge).code, TONEWOOD_CODE_OK);
    // SAFETY: zero is valid, pointers live.
    unsafe {
        let mut snapshot = TonewoodSnapshot::default();
        assert_eq!(tonewood_snapshot(bridge.ptr, &mut snapshot), TONEWOOD_OK);
        assert_eq!(snapshot.alias_count, 2);
        let mut alias: TonewoodAlias = std::mem::zeroed();
        let at =
            |i, out: &mut TonewoodAlias| tonewood_alias_at(bridge.ptr, snapshot.generation, i, out);
        assert_eq!(at(0, &mut alias), TONEWOOD_OK);
        assert_eq!(text(&alias.device_uid), TONEWOOD_SIMULATED_UID);
        assert_eq!(text(&alias.name), "in");
        assert_eq!(
            (alias.direction, alias.channel, alias.kind_or_role),
            (TONEWOOD_ALIAS_INPUT, 3, TONEWOOD_INPUT_MIC)
        );
        assert_eq!(at(1, &mut alias), TONEWOOD_OK);
        assert_eq!(
            (alias.direction, alias.channel, alias.kind_or_role),
            (TONEWOOD_ALIAS_OUTPUT, 12, TONEWOOD_OUTPUT_MAINS)
        );
        assert_eq!(at(2, &mut alias), TONEWOOD_ERR_RANGE);
        // A list that changed is reported, not mixed with the old one.
        bridge.ok(bridge.input_alias(4, TONEWOOD_INPUT_LINE));
        assert_eq!(at(0, &mut alias), TONEWOOD_ERR_STALE);
    }

    std::fs::write(dir.join("aliases.txt"), "garbage").expect("corrupt");
    assert_eq!(load(&bridge).code, TONEWOOD_CODE_ALIAS_FILE);
    // SAFETY: live bridge and strings.
    bridge.code(
        unsafe { tonewood_save_aliases(bridge.ptr, file.as_ptr()) },
        TONEWOOD_CODE_ALIAS_FILE,
    );
    assert_eq!(std::fs::read(dir.join("aliases.txt")).unwrap(), b"garbage");

    // An edit still in the queue at destroy is not lost.
    let late = dir.join("late.txt");
    let late_c = path(&late);
    bridge.input_alias(5, TONEWOOD_INPUT_MIC);
    // SAFETY: as above.
    unsafe { tonewood_save_aliases(bridge.ptr, late_c.as_ptr()) };
    bridge.destroy();
    assert!(std::fs::read_to_string(late).unwrap().contains(" 5 mic "));
    let _ = std::fs::remove_dir_all(dir);
}

/// An alias file for the simulated device: `kind` on input 0, headphones on
/// outputs 10 and 11.
fn labels(file: &std::path::Path, kind: &str, name: &str) {
    let uid = TONEWOOD_SIMULATED_UID;
    let table = format!(
        "tonewood-io-aliases v1\ninput \"{uid}\" 0 {kind} \"{name}\"\n\
         output \"{uid}\" 10 headphones \"L\"\noutput \"{uid}\" 11 headphones \"R\"\nend 3\n"
    );
    std::fs::write(file, table).expect("alias file");
}

fn load(bridge: &Bridge, file: &std::path::Path) -> TonewoodEvent {
    let file = path(file);
    // SAFETY: live bridge and string.
    bridge.ok(unsafe { tonewood_load_aliases(bridge.ptr, file.as_ptr()) })
}

fn save(bridge: &Bridge, file: &std::path::Path) -> u64 {
    let file = path(file);
    // SAFETY: live bridge and string.
    unsafe { tonewood_save_aliases(bridge.ptr, file.as_ptr()) }
}

fn monitor(bridge: &Bridge, on: u32) -> u64 {
    // SAFETY: live bridge.
    unsafe { tonewood_set_monitored(bridge.ptr, 0, on) }
}

#[test]
fn relabelling_an_open_device_blocks_recording_until_reopened() {
    let dir = temp("relabel");
    let bridge = Bridge::manual();
    bridge.label(TONEWOOD_INPUT_LINE);
    bridge.open(&[0]);
    let file = dir.join("take.wav");

    // A new name, or a channel the device does not have, changes nothing.
    assert_eq!(
        bridge.ok(bridge.input_alias(0, TONEWOOD_INPUT_LINE)).value0,
        0
    );
    assert_eq!(
        bridge.ok(bridge.input_alias(20, TONEWOOD_INPUT_MIC)).value0,
        0
    );
    assert_eq!(bridge.status().aliases_pending, 0);
    bridge.ok(bridge.arm(&file));
    bridge.ok(bridge.disarm());

    let mut block = 0;
    for input in [true, false] {
        let change = if input {
            bridge.input_alias(0, TONEWOOD_INPUT_MIC)
        } else {
            bridge.output_alias(10, TONEWOOD_OUTPUT_MAINS)
        };
        assert_eq!(bridge.ok(change).value0, 1);
        assert_eq!(bridge.status().aliases_pending, 1);
        for refused in [bridge.arm(&file), bridge.punch_in(), monitor(&bridge, 1)] {
            bridge.code(refused, TONEWOOD_CODE_ALIASES_PENDING);
        }
        assert!(!file.exists());
        // Nothing drains the monitor queue until a block runs.
        bridge.step(&mut block);
        for allowed in [monitor(&bridge, 0), bridge.stop(), bridge.disarm()] {
            bridge.ok(allowed);
        }
        bridge.step(&mut block);
        bridge.ok(if input {
            bridge.input_alias(0, TONEWOOD_INPUT_LINE)
        } else {
            bridge.output_alias(10, TONEWOOD_OUTPUT_HEADPHONES)
        });
        assert_eq!(bridge.status().aliases_pending, 0);
        bridge.ok(bridge.arm(&file));
        bridge.ok(bridge.disarm());
    }

    // Reopening takes the new kind into force: now arming mutes.
    bridge.ok(bridge.input_alias(0, TONEWOOD_INPUT_MIC));
    bridge.ok(bridge.close());
    bridge.open(&[0]);
    assert_eq!(bridge.status().aliases_pending, 0);
    bridge.ok(bridge.arm(&file));
    let punched = bridge.stepped(bridge.punch_in(), &mut block);
    assert_eq!(punched.code, TONEWOOD_CODE_OK, "{}", text(&punched.text));
    let status = bridge.status();
    assert_eq!(status.fully_muted, 1);
    assert_eq!(status.latch_reason, TONEWOOD_LATCH_MIC_ARMED);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn relabelling_cancels_a_waiting_punch_in_but_not_a_take() {
    let dir = temp("relabel_take");
    let bridge = Bridge::manual();
    bridge.label(TONEWOOD_INPUT_LINE);
    bridge.open(&[0]);
    let mut block = 0;

    // Waiting for the arm to be applied, then waiting for the audio thread.
    for (name, applied) in [("unsent.wav", false), ("sent.wav", true)] {
        bridge.ok(bridge.arm(&dir.join(name)));
        if applied {
            bridge.step(&mut block);
        }
        let punch = bridge.punch_in();
        bridge.wait_status("pending", |s| s.punch_in_pending == 1);
        let edit = bridge.input_alias(0, TONEWOOD_INPUT_MIC);
        bridge.code(punch, TONEWOOD_CODE_ALIASES_PENDING);
        bridge.ok(edit);
        let disarm = bridge.stepped(bridge.disarm(), &mut block);
        assert_eq!(disarm.code, TONEWOOD_CODE_OK, "{}", text(&disarm.text));
        bridge.step(&mut block);
        let status = bridge.wait_status("idle", |s| s.armed == 0);
        assert_eq!((status.recording, status.punch_in_pending), (0, 0));
        bridge.ok(bridge.input_alias(0, TONEWOOD_INPUT_LINE));
    }

    bridge.ok(bridge.arm(&dir.join("rolling.wav")));
    let punched = bridge.stepped(bridge.punch_in(), &mut block);
    assert_eq!(punched.code, TONEWOOD_CODE_OK);
    bridge.ok(bridge.input_alias(0, TONEWOOD_INPUT_MIC));
    bridge.step(&mut block);
    let status = bridge.status();
    assert_eq!((status.recording, status.aliases_pending), (1, 1));
    let out = bridge.stepped(bridge.punch_out(), &mut block);
    assert_eq!(out.code, TONEWOOD_CODE_OK);
    assert!(out.value0 > 0);
    bridge.ok(bridge.disarm());
    let _ = std::fs::remove_dir_all(dir);
}

/// A Line input 0 monitored into Mains outputs 0 and 1 and the headphones,
/// running until both are audible.
fn monitored_line(block: &mut u64) -> Bridge {
    let bridge = Bridge::manual();
    bridge.label(TONEWOOD_INPUT_LINE);
    bridge.ok(bridge.output_alias(0, TONEWOOD_OUTPUT_MAINS));
    bridge.ok(bridge.output_alias(1, TONEWOOD_OUTPUT_MAINS));
    bridge.open(&[0]);
    bridge.ok(monitor(&bridge, 1));
    hear(&bridge, block);
    bridge
}

fn hear(bridge: &Bridge, block: &mut u64) {
    let start = Instant::now();
    loop {
        bridge.step(block);
        let status = bridge.status();
        if status.output_peak[0] > 0.0 && status.output_peak[10] > 0.0 {
            return;
        }
        assert!(start.elapsed() < PATIENCE, "never heard the input");
    }
}

/// The input still arrives but, once the gains have run down, reaches no
/// output at all. The transport is stopped, so nothing else plays.
fn assert_silent(bridge: &Bridge, block: &mut u64) {
    for _ in 0..50 {
        bridge.step(block);
    }
    bridge.status();
    for _ in 0..50 {
        bridge.step(block);
    }
    let status = bridge.status();
    assert!(status.input_peak[0] > 0.0);
    for (ch, &peak) in status.output_peak.iter().enumerate() {
        assert_eq!(peak, 0.0, "output {ch}");
    }
}

#[test]
fn relabelling_takes_monitoring_off_the_speakers() {
    let mut block = 0;
    for input in [true, false] {
        let bridge = monitored_line(&mut block);
        let request = if input {
            bridge.input_alias(0, TONEWOOD_INPUT_MIC)
        } else {
            bridge.output_alias(10, TONEWOOD_OUTPUT_MAINS)
        };
        let edit = bridge.ok(request);
        assert_eq!(edit.value0, 1);
        assert!(text(&edit.text).contains("monitoring is off"));
        assert_silent(&bridge, &mut block);

        // The old label again does not bring it back; asking does.
        bridge.ok(if input {
            bridge.input_alias(0, TONEWOOD_INPUT_LINE)
        } else {
            bridge.output_alias(10, TONEWOOD_OUTPUT_HEADPHONES)
        });
        assert_eq!(bridge.status().aliases_pending, 0);
        assert_silent(&bridge, &mut block);
        bridge.ok(monitor(&bridge, 1));
        hear(&bridge, &mut block);
    }
}

#[test]
fn monitoring_off_is_retried_until_the_session_takes_it() {
    let mut block = 0;
    let bridge = monitored_line(&mut block);
    // With no block running, repeats fill the monitor queue.
    let start = Instant::now();
    while bridge.result(monitor(&bridge, 1)).code != TONEWOOD_CODE_BUSY {
        assert!(start.elapsed() < PATIENCE, "the queue never filled");
    }
    bridge.ok(bridge.input_alias(0, TONEWOOD_INPUT_MIC));
    bridge.ok(bridge.input_alias(0, TONEWOOD_INPUT_LINE));
    // Still owed, so turning it on now would be undone.
    bridge.code(monitor(&bridge, 1), TONEWOOD_CODE_BUSY);
    // Blocks drain the queue; the control thread then retries on its own.
    let start = Instant::now();
    loop {
        bridge.status();
        bridge.step(&mut block);
        if bridge.status().output_peak[0] == 0.0 {
            break;
        }
        assert!(start.elapsed() < PATIENCE, "never switched off");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_silent(&bridge, &mut block);
}

#[test]
fn a_take_survives_monitoring_being_switched_off() {
    let dir = temp("relabel_monitor");
    let file = dir.join("take.wav");
    let mut block = 0;
    let bridge = monitored_line(&mut block);
    bridge.ok(bridge.arm(&file));
    let punched = bridge.stepped(bridge.punch_in(), &mut block);
    assert_eq!(punched.code, TONEWOOD_CODE_OK);
    for _ in 0..20 {
        bridge.step(&mut block);
    }
    bridge.ok(bridge.input_alias(0, TONEWOOD_INPUT_MIC));
    assert_silent(&bridge, &mut block);
    assert_eq!(bridge.status().recording, 1);
    let out = bridge.stepped(bridge.punch_out(), &mut block);
    assert_eq!(out.code, TONEWOOD_CODE_OK);
    assert!(out.value0 >= 120 * 128, "{}", out.value0);
    bridge.wait_event(TONEWOOD_EVENT_TAKE_FINISHED);
    let wav = read_bwf_wav(&file).expect("take");
    assert_eq!(wav.channels[0].len() as u64, out.value0);
    assert_ramp(&wav.channels[0]);
    assert_eq!(bridge.status().capture_dropped_frames, 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn loaded_labels_are_held_to_the_same_rule() {
    let dir = temp("relabel_load");
    let (line, renamed, mic) = (dir.join("line"), dir.join("renamed"), dir.join("mic"));
    labels(&line, "line", "DI");
    labels(&renamed, "line", "Bass DI");
    labels(&mic, "mic", "Vocal");
    let bridge = Bridge::manual();
    load(&bridge, &line);
    bridge.open(&[0]);
    assert_eq!(load(&bridge, &renamed).value0, 0);
    assert_eq!(bridge.status().aliases_pending, 0);

    bridge.ok(bridge.arm(&dir.join("take.wav")));
    let punch = bridge.punch_in();
    let loaded = {
        let file = path(&mic);
        // SAFETY: live bridge and string.
        unsafe { tonewood_load_aliases(bridge.ptr, file.as_ptr()) }
    };
    bridge.code(punch, TONEWOOD_CODE_ALIASES_PENDING);
    assert_eq!(bridge.ok(loaded).value0, 1);
    bridge.ok(bridge.disarm());
    bridge.code(
        bridge.arm(&dir.join("take.wav")),
        TONEWOOD_CODE_ALIASES_PENDING,
    );
    load(&bridge, &line);
    assert_eq!(bridge.status().aliases_pending, 0);
    bridge.ok(bridge.arm(&dir.join("take.wav")));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saving_never_replaces_labels_that_were_not_loaded() {
    let dir = temp("save_guard");
    let file = dir.join("aliases.txt");
    labels(&file, "mic", "Vocal");
    let old = std::fs::read(&file).expect("read");
    let bridge = Bridge::manual();
    bridge.ok(bridge.input_alias(3, TONEWOOD_INPUT_LINE));
    bridge.code(save(&bridge, &file), TONEWOOD_CODE_ALIAS_NOT_LOADED);
    assert_eq!(std::fs::read(&file).expect("read"), old);

    load(&bridge, &file);
    bridge.ok(bridge.input_alias(3, TONEWOOD_INPUT_LINE));
    // Another spelling of the same path is the same file.
    bridge.ok(save(&bridge, &dir.join(".").join("aliases.txt")));
    let saved = std::fs::read_to_string(&file).expect("read");
    assert!(saved.contains("0 mic \"Vocal\""), "{saved}");
    assert!(saved.contains("3 line \"in\""), "{saved}");
    bridge.ok(save(&bridge, &file));

    // A new file may be written, after which it is the one that was saved.
    let copy = dir.join("copy.txt");
    bridge.ok(save(&bridge, &copy));
    bridge.ok(save(&bridge, &copy));
    bridge.code(save(&bridge, &file), TONEWOOD_CODE_ALIAS_NOT_LOADED);

    // Loading a missing file empties the table, so nothing may be replaced.
    load(&bridge, &file);
    load(&bridge, &dir.join("missing.txt"));
    let kept = std::fs::read(&file).expect("read");
    bridge.code(save(&bridge, &file), TONEWOOD_CODE_ALIAS_NOT_LOADED);
    assert_eq!(std::fs::read(&file).expect("read"), kept);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_fault_ends_the_take_and_only_a_new_session_recovers() {
    let dir = temp("fault");
    let file = dir.join("take.wav");
    let bridge = Bridge::manual();
    bridge.label(TONEWOOD_INPUT_LINE);
    bridge.open(&[0]);
    let mut block = 0;
    bridge.ok(bridge.arm(&file));
    assert_eq!(
        bridge.stepped(bridge.punch_in(), &mut block).code,
        TONEWOOD_CODE_OK
    );
    for _ in 0..20 {
        bridge.step(&mut block);
    }
    bridge.rust().sim_fault(Fault::DeviceRemoved);
    let finished = bridge.wait_event(TONEWOOD_EVENT_TAKE_FINISHED);
    let fault = bridge.wait_event(TONEWOOD_EVENT_FAULT);
    assert_eq!(fault.value0, u64::from(TONEWOOD_FAULT_DEVICE_REMOVED));
    assert!(finished.value0 >= 20 * 128);
    assert_eq!(
        read_bwf_wav(&file).expect("take").channels[0].len() as u64,
        finished.value0
    );
    let status = bridge.status();
    assert_eq!(status.state, TONEWOOD_STATE_FAULTED);
    assert_eq!(status.fault, TONEWOOD_FAULT_DEVICE_REMOVED);
    assert_eq!((status.playing, status.recording), (0, 0));
    bridge.code(bridge.play(), TONEWOOD_CODE_FAULTED);
    bridge.code(bridge.punch_in(), TONEWOOD_CODE_FAULTED);
    // Opening again replaces the dead session.
    bridge.open(&[0]);
    let status = bridge.status();
    assert_eq!(
        (status.state, status.fault, status.armed),
        (TONEWOOD_STATE_OPEN, TONEWOOD_FAULT_NONE, 0)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_full_queue_refuses_without_waiting() {
    let bridge = Bridge::new(SimOptions {
        manual: true,
        open_delay: Duration::from_millis(500),
        ..SimOptions::default()
    });
    let open = bridge.open_request(TONEWOOD_SIMULATED_UID, 48_000, 64, &[]);
    bridge.wait_status("opening", |s| s.state == TONEWOOD_STATE_OPENING);
    let start = Instant::now();
    let ids: Vec<u64> = (0..200).map(|i| bridge.locate(i)).collect();
    assert!(start.elapsed() < Duration::from_millis(400), "it waited");
    let accepted: Vec<u64> = ids.iter().copied().filter(|&id| id != 0).collect();
    assert_eq!(accepted.len(), 64, "the queue's capacity");
    bridge.ok(open);
    for id in accepted {
        bridge.ok(id);
    }
    assert_eq!(bridge.status().events_dropped, 0);
}

#[test]
fn unpolled_events_are_counted_when_lost_and_results_go_last() {
    let bridge = Bridge::manual();
    bridge.open(&[]);
    let mut last = 0;
    for batch in 0..8 {
        for i in 0..50 {
            last = bridge.locate(batch * 50 + i);
            assert_ne!(last, 0);
        }
        // Without reading events, watch the queue drain.
        let block = batch * 50 + 49;
        bridge.wait_status("batch done", |s| {
            bridge.rust().sim_step(0, |_, _| 0.0);
            s.transport_frame == block
        });
    }
    let status = bridge.wait_status("losses", |s| s.events_dropped > 100);
    bridge.ok(last);
    assert!(status.events_dropped < 400);
}

#[test]
fn destroy_while_recording_leaves_a_readable_take() {
    let dir = temp("destroy");
    let file = dir.join("take.wav");
    let bridge = Bridge::new(SimOptions {
        loopback: true,
        ..SimOptions::default()
    });
    bridge.label(TONEWOOD_INPUT_LINE);
    bridge.open(&[0]);
    bridge.ok(bridge.play());
    bridge.ok(bridge.arm(&file));
    bridge.ok(bridge.punch_in());
    std::thread::sleep(Duration::from_millis(100));
    bridge.destroy();
    let wav = read_bwf_wav(&file).expect("take");
    assert!(wav.channels[0].len() > 1_000, "{}", wav.channels[0].len());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn destroy_while_opening() {
    for delay in [0, 1, 20, 100] {
        let bridge = Bridge::new(SimOptions {
            open_delay: Duration::from_millis(delay),
            ..SimOptions::default()
        });
        bridge.open_request(TONEWOOD_SIMULATED_UID, 48_000, 64, &[0]);
        bridge.arm(std::path::Path::new("/nonexistent/take.wav"));
        bridge.destroy();
    }
}

#[test]
fn the_app_reads_flat_out_while_commands_arrive() {
    let dir = temp("hammer");
    let bridge = Bridge::paced();
    // The raw pointer is shared as the app shares it between threads.
    let address = bridge.ptr as usize;
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let readers: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    let ptr = address as *const TonewoodBridge;
                    let (mut reads, mut sequence) = (0_u64, 0);
                    while !done.load(Ordering::Relaxed) {
                        // SAFETY: the bridge outlives the scope.
                        let status = unsafe {
                            let mut status: TonewoodStatus = std::mem::zeroed();
                            if tonewood_status(ptr, &mut status) != TONEWOOD_OK {
                                continue;
                            }
                            status
                        };
                        reads += 1;
                        assert!(status.sequence >= sequence, "went back");
                        sequence = status.sequence;
                        if status.state == TONEWOOD_STATE_CLOSED {
                            assert_eq!((status.sample_rate_hz, status.recording), (0, 0));
                        } else if status.sample_rate_hz != 0 {
                            assert!(
                                matches!(
                                    (status.sample_rate_hz, status.buffer_frames),
                                    (48_000, 128) | (96_000, 256)
                                ),
                                "torn: {} {}",
                                status.sample_rate_hz,
                                status.buffer_frames
                            );
                        }
                        assert!(status.recording <= status.armed, "recording unarmed");
                    }
                    reads
                })
            })
            .collect();
        let events = scope.spawn(|| {
            let ptr = address as *const TonewoodBridge;
            let mut results = BTreeSet::new();
            loop {
                let finishing = done.load(Ordering::Relaxed);
                // SAFETY: as above.
                unsafe {
                    let mut event: TonewoodEvent = std::mem::zeroed();
                    let mut snapshot = TonewoodSnapshot::default();
                    tonewood_snapshot(ptr, &mut snapshot);
                    let mut device: TonewoodDevice = std::mem::zeroed();
                    tonewood_device_at(ptr, snapshot.generation, 0, &mut device);
                    while tonewood_poll_event(ptr, &mut event) == 1 {
                        if event.kind == TONEWOOD_EVENT_RESULT {
                            assert!(results.insert(event.request_id), "answered twice");
                        }
                    }
                }
                if finishing {
                    return results;
                }
                std::thread::yield_now();
            }
        });

        let mut sent = Vec::new();
        for round in 0..20_u64 {
            let (rate, buffer) = [(48_000, 128), (96_000, 256)][round as usize % 2];
            sent.push(bridge.open_request(TONEWOOD_SIMULATED_UID, rate, buffer, &[0]));
            sent.push(bridge.input_alias(0, TONEWOOD_INPUT_LINE));
            sent.push(bridge.refresh());
            sent.push(bridge.play());
            sent.push(bridge.arm(&dir.join(format!("{round}.wav"))));
            sent.push(bridge.punch_in());
            std::thread::sleep(Duration::from_millis(u64::from(round % 3 == 0) * 10));
            sent.push(bridge.locate(round * 1_000));
            sent.push(bridge.punch_out());
            sent.push(bridge.disarm());
            sent.push(bridge.stop());
            sent.push(bridge.close());
            // Lets the queue drain, so nothing is refused.
            bridge.wait_status("round done", |s| s.state == TONEWOOD_STATE_CLOSED);
            std::thread::sleep(Duration::from_millis(30));
        }
        sent.push(bridge.locate(0));
        std::thread::sleep(Duration::from_millis(200));
        done.store(true, Ordering::Relaxed);
        for reader in readers {
            assert!(reader.join().expect("reader") > 100);
        }
        let results = events.join().expect("events");
        let accepted: BTreeSet<u64> = sent.into_iter().filter(|&id| id != 0).collect();
        assert!(accepted.len() > 200, "{}", accepted.len());
        assert_eq!(results, accepted, "one answer per accepted request");
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// The frame and its host time are read as one: on a device whose host time
/// counts its frames, their difference never changes while playing.
#[test]
fn the_playhead_and_its_time_are_one_pair() {
    let bridge = Bridge::manual();
    bridge.open(&[]);
    bridge.ok(bridge.play());
    let done = AtomicBool::new(false);
    let address = bridge.ptr as usize;
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let ptr = address as *const TonewoodBridge;
            let (mut seen, mut offset, mut last) = (0_u64, None, 0);
            while !done.load(Ordering::Relaxed) || seen == 0 {
                // SAFETY: the bridge outlives the scope.
                let status = unsafe {
                    let mut status: TonewoodStatus = std::mem::zeroed();
                    if tonewood_status(ptr, &mut status) != TONEWOOD_OK {
                        continue;
                    }
                    status
                };
                if status.playing == 1 && status.transport_host_ns > 0 {
                    let now = status.transport_host_ns - status.transport_frame;
                    assert_eq!(*offset.get_or_insert(now), now, "a torn pair");
                    assert!(status.transport_frame >= last);
                    last = status.transport_frame;
                    seen += 1;
                }
            }
            seen
        });
        // Host time = 1 + frames rendered before the block.
        for block in 0..20_000_u64 {
            bridge.rust().sim_step(1 + block * 128, |_, _| 0.0);
            if block % 64 == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        done.store(true, Ordering::Relaxed);
        assert!(reader.join().expect("reader") > 0);
    });
}

#[test]
fn a_dead_control_thread_is_reported_and_refuses_commands() {
    let bridge = Bridge::manual();
    bridge.open(&[]);
    bridge.rust().debug_panic();
    bridge.wait_event(TONEWOOD_EVENT_BRIDGE_FAILED);
    assert_eq!(bridge.status().state, TONEWOOD_STATE_BRIDGE_FAILED);
    // The receiver is gone once the thread has ended.
    let start = Instant::now();
    while bridge.play() != 0 {
        assert!(start.elapsed() < PATIENCE);
        std::thread::sleep(Duration::from_millis(1));
    }
    bridge.destroy();
}
