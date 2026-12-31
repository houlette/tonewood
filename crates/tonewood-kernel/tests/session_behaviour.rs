//! The whole session callback against a simulated device.

mod common;

use common::{config, random_layout, settings, temp_path, Rig, Rng, Streams};
use tonewood_dsp::{
    read_bwf_wav, write_bwf_wav, ClickConfig, ClickRouting, MapClick, MeterChange, SampleRate,
    TempoChange, TempoMap, WavBitDepth, WavError, WavSpec,
};
use tonewood_kernel::session::{
    detect_ping, ping_signal, BlockTime, Fault, HalBuffer, RecordError, SessionError, PING_LEN,
};
use tonewood_kernel::{
    midi_input, open_stream, DiskStreamer, InputKind, LatchReason, MidiMessage, StreamConfig,
    HEADPHONE_CEILING, MAX_PROBE_LEVEL,
};

fn mono() -> WavSpec {
    WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32)
}

fn noise(rng: &mut Rng, frames: usize, level: f32) -> Vec<f32> {
    (0..frames)
        .map(|_| (rng.below(20_001) as f32 / 10_000.0 - 1.0) * level)
        .collect()
}

#[test]
fn any_stream_layout_and_block_size_captures_and_routes_exactly() {
    let mut rng = Rng(0x1234_5678);
    for round in 0..30 {
        let inputs = 2 + rng.below(9);
        let outputs = 4 + rng.below(11);
        let capture = [1 + rng.below(inputs - 1)];
        let mut rig = Rig::new(config(inputs, outputs, &capture));
        rig.input_layout = random_layout(&mut rng, inputs);
        rig.output_layout = random_layout(&mut rng, outputs);
        rig.ctl.set_monitored(1, true).expect("monitor");
        // Past the latch hold, so line monitoring reaches the speakers.
        rig.silence(16_000);
        let total = 12_000;
        let audio: Vec<Vec<f32>> = (0..inputs).map(|_| noise(&mut rng, total, 0.5)).collect();
        let path = temp_path("layout");
        rig.ctl.arm(&path, &mono()).expect("arm");
        rig.silence(64);
        rig.ctl.punch_in().expect("a line input needs no mute");
        let mut out = vec![Vec::new(); outputs];
        let mut at = 0;
        while at < total {
            // Also far larger than the session's chunk.
            let n = (1 + rng.below(1_500)).min(total - at);
            rig.block(&audio, at, n, &mut out);
            at += n;
            rig.ctl.service_capture().expect("capture");
        }
        rig.ctl.punch_out().expect("punch out");
        rig.silence(64);
        assert!(rig.ctl.service_capture().expect("finalize").is_some());
        let take = read_bwf_wav(&path).expect("read");
        std::fs::remove_file(&path).expect("remove");
        assert_eq!(
            take.channels[0][..total],
            audio[capture[0]],
            "round {round}"
        );
        // Line input 1 on every output; the mic is not monitored.
        assert_eq!(out[0], audio[1], "round {round}: mains");
        assert_eq!(out[1], audio[1]);
        assert_eq!(out[2], audio[1]);
        for other in &out[4..] {
            assert_eq!(other, &audio[1]);
        }
        assert_eq!(rig.ctl.status().fault, None);
    }
}

#[test]
fn a_layout_that_does_not_match_the_session_stops_it_in_silence() {
    for (inputs, outputs) in [(2, 6), (3, 4), (0, 4), (2, 0), (80, 4)] {
        let mut rig = Rig::new(config(2, 4, &[]));
        let input = Streams::new(&[inputs.max(1)][..usize::from(inputs > 0)], 64, 0.5);
        let mut output = Streams::new(&[outputs.max(1)][..usize::from(outputs > 0)], 64, 7.0);
        // SAFETY: the buffers own their data.
        unsafe {
            rig.callback
                .render(&input.buffers, &mut output.buffers, BlockTime::default())
        };
        assert!(output.data.iter().flatten().all(|&s| s == 0.0));
        assert_eq!(rig.ctl.status().fault, Some(Fault::StreamConfigChanged));
    }
}

#[test]
fn null_and_misaligned_buffers_are_skipped() {
    let mut rig = Rig::new(config(2, 4, &[]));
    let mut bytes = vec![7_u8; 64 * 2 * 4 + 8];
    let misaligned = bytes.as_mut_ptr().wrapping_add(1);
    let inputs = [HalBuffer {
        channels: 2,
        byte_size: 512,
        data: std::ptr::null_mut(),
    }];
    let mut outputs = [
        HalBuffer {
            channels: 2,
            byte_size: 512,
            data: misaligned.cast(),
        },
        HalBuffer {
            channels: 2,
            byte_size: 0,
            data: std::ptr::null_mut(),
        },
    ];
    // SAFETY: `misaligned` is valid for 512 bytes within `bytes`.
    unsafe {
        rig.callback
            .render(&inputs, &mut outputs, BlockTime::default())
    };
    assert!(bytes[1..=512].iter().all(|&b| b == 0));
    assert_eq!(rig.ctl.status().fault, None);
}

#[test]
fn live_input_stays_out_of_the_playback_bus() {
    let mut rig = Rig::new(config(2, 4, &[0]));
    rig.ctl
        .set_click_routing(ClickRouting {
            to_cue: false,
            ..ClickRouting::default()
        })
        .expect("click off");
    rig.silence(16_000);
    let audio = vec![vec![0.9; 4_096], vec![0.9; 4_096]];
    let mut out = vec![Vec::new(); 4];
    rig.ctl.play().expect("play");
    for at in (0..4_096).step_by(64) {
        rig.block(&audio, at, 64, &mut out);
    }
    // Nothing monitored: live input must not appear anywhere.
    assert!(out.iter().flatten().all(|&s| s == 0.0));
}

#[test]
fn punch_in_waits_for_the_arm_and_the_mute() {
    let mut rig = Rig::new(config(2, 4, &[0]));
    rig.silence(16_000);
    assert!(!rig.ctl.status().monitor.fully_muted);
    assert!(matches!(rig.ctl.punch_in(), Err(RecordError::NotArmed)));
    let path = temp_path("mic");
    rig.ctl.arm(&path, &mono()).expect("arm");
    assert!(matches!(rig.ctl.punch_in(), Err(RecordError::NotApplied)));
    assert!(matches!(
        rig.ctl.arm(temp_path("again"), &mono()),
        Err(RecordError::AlreadyArmed)
    ));
    // Applied, but still fading down.
    rig.silence(16);
    assert!(matches!(rig.ctl.punch_in(), Err(RecordError::NotMuted)));
    assert!(!rig.ctl.status().recording);
    rig.silence(256);
    rig.ctl.punch_in().expect("muted");
    assert!(matches!(rig.ctl.disarm(), Err(RecordError::Recording)));
    rig.silence(64);
    assert!(rig.ctl.status().recording);
    assert_eq!(rig.ctl.status().monitor.reason, LatchReason::MicArmed);
    assert!(matches!(rig.ctl.disarm(), Err(RecordError::Recording)));
    rig.ctl.punch_out().expect("punch out");
    // Not yet taken by the audio thread.
    assert!(matches!(rig.ctl.disarm(), Err(RecordError::Recording)));
    rig.silence(64);
    rig.ctl.disarm().expect("disarm after punch-out");
    assert!(rig.ctl.service_capture().expect("finalize").is_some());
    rig.silence(64);
    assert!(rig
        .ctl
        .settings()
        .expect("set")
        .inputs
        .iter()
        .all(|i| !i.armed));
    assert_eq!(rig.ctl.status().monitor.reason, LatchReason::ReleaseHold);
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_busy_or_failed_arm_makes_punch_in_fail() {
    let mut rig = Rig::new(config(2, 4, &[0]));
    // The audio thread takes nothing, so configurations pile up.
    let mut n = 0;
    while rig.ctl.set_monitored(1, n % 2 == 0).is_ok() {
        n += 1;
        assert!(n < 100);
    }
    let path = temp_path("busy");
    assert!(matches!(
        rig.ctl.arm(&path, &mono()),
        Err(RecordError::Monitor(_))
    ));
    assert!(!path.exists(), "no take file left behind");
    rig.silence(16_000);
    assert!(matches!(rig.ctl.punch_in(), Err(RecordError::NotArmed)));
    // A file that cannot be created arms nothing either.
    let missing = temp_path("missing").join("take.wav");
    assert!(matches!(
        rig.ctl.arm(&missing, &mono()),
        Err(RecordError::Wav(WavError::Io(_)))
    ));
    rig.silence(64);
    assert!(rig.ctl.status().monitor.reason != LatchReason::MicArmed);

    let mut none = Rig::new(config(2, 4, &[]));
    assert!(matches!(
        none.ctl.arm(&path, &mono()),
        Err(RecordError::NoCaptureInputs)
    ));
}

#[test]
fn line_takes_need_no_mute_and_unknown_inputs_do() {
    for (kind, needs_mute) in [(InputKind::Line, false), (InputKind::Unknown, true)] {
        let mut s = settings(2, 4);
        s.inputs[1].kind = kind;
        let mut rig = Rig::with(config(2, 4, &[1]), s, Vec::new(), None);
        rig.silence(16_000);
        let path = temp_path("kind");
        rig.ctl.arm(&path, &mono()).expect("arm");
        rig.silence(8);
        assert_eq!(rig.ctl.punch_in().is_err(), needs_mute, "{kind:?}");
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn a_take_keeps_recording_through_an_overload() {
    let mut rig = Rig::new(config(2, 4, &[1]));
    rig.silence(16_000);
    let path = temp_path("overload");
    rig.ctl.arm(&path, &mono()).expect("arm");
    rig.silence(64);
    rig.ctl.punch_in().expect("punch");
    let audio = vec![vec![0.25; 640], vec![0.25; 640]];
    let mut out = vec![Vec::new(); 4];
    rig.block(&audio, 0, 640, &mut out);
    for count in 1..=2 {
        rig.ctl.faults().overload();
        rig.block(&audio, 0, 640, &mut out);
        let status = rig.ctl.status();
        assert_eq!(status.overloads, count);
        assert_eq!(status.fault, None);
        assert!(status.recording);
    }
    rig.ctl.punch_out().expect("punch out");
    rig.silence(8);
    assert!(rig.ctl.service_capture().expect("finalize").is_some());
    let take = read_bwf_wav(&path).expect("read");
    assert_eq!(take.channels[0].len(), 3 * 640);
    assert!(take.channels[0].iter().all(|&s| s == 0.25));
    let _ = std::fs::remove_file(path);
}

#[test]
fn every_fault_silences_the_outputs_and_ends_the_take() {
    for fault in [Fault::DeviceRemoved, Fault::Slept, Fault::IoStopped] {
        let mut rig = Rig::new(config(2, 4, &[1]));
        rig.ctl.set_monitored(1, true).expect("monitor");
        rig.silence(32_000);
        let path = temp_path("fault");
        rig.ctl.arm(&path, &mono()).expect("arm");
        rig.silence(64);
        rig.ctl.punch_in().expect("punch");
        let audio = vec![vec![0.25; 640], vec![0.25; 640]];
        let mut out = vec![Vec::new(); 4];
        rig.block(&audio, 0, 640, &mut out);
        assert!(out[0].iter().all(|&s| s == 0.25));
        match fault {
            Fault::Slept => rig.sleep_offset_ns += 3_000_000_000,
            other => rig.ctl.faults().raise(other),
        }
        let mut out = vec![Vec::new(); 4];
        rig.block(&audio, 0, 640, &mut out);
        assert!(out.iter().flatten().all(|&s| s == 0.0), "{fault:?}");
        assert_eq!(rig.ctl.status().fault, Some(fault));
        assert!(!rig.ctl.status().recording);
        assert!(rig.ctl.service_capture().expect("finalize").is_some());
        assert_eq!(read_bwf_wav(&path).expect("read").channels[0].len(), 640);
        assert!(matches!(rig.ctl.punch_in(), Err(RecordError::Faulted(f)) if f == fault));
        rig.ctl.punch_out().expect("state can still be wound down");
        rig.ctl.disarm().expect("disarm after a fault");
        // Nothing resumes it.
        rig.sleep_offset_ns = 0;
        rig.block(&audio, 0, 640, &mut out);
        assert!(out.iter().flatten().all(|&s| s == 0.0));
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn tearing_down_a_running_take_finalizes_it() {
    let mut rig = Rig::new(config(2, 4, &[1]));
    let path = temp_path("teardown");
    rig.ctl.arm(&path, &mono()).expect("arm");
    rig.silence(64);
    rig.ctl.punch_in().expect("punch");
    rig.silence(640);
    let Rig {
        callback, mut ctl, ..
    } = rig;
    drop(callback);
    assert!(!ctl.status().recording);
    assert!(ctl.service_capture().expect("finalize").is_some());
    let _ = std::fs::remove_file(path);
}

#[test]
fn transport_plays_stops_and_locates_the_voices() {
    let path = temp_path("voice");
    let clip: Vec<f32> = (0..200_000_u32)
        .map(|i| (i % 1_000) as f32 / 4_000.0)
        .collect();
    write_bwf_wav(&path, &mono(), &[&clip]).expect("write");
    let (voice, disk) = open_stream(&path, StreamConfig::default()).expect("open");
    let mut streamer = DiskStreamer::new();
    streamer.add(disk);
    streamer.fill_all();
    let mut s = settings(2, 4);
    s.click.to_cue = false;
    let mut rig = Rig::with(config(2, 4, &[]), s, vec![voice], None);
    rig.silence(16_000);

    let play = |rig: &mut Rig, streamer: &mut DiskStreamer, frames: usize| {
        let mut all = vec![Vec::new(); 4];
        for _ in 0..frames / 64 {
            streamer.fill_all();
            for (all, part) in all.iter_mut().zip(rig.silence(64)) {
                all.extend(part);
            }
        }
        all
    };
    rig.ctl.play().expect("play");
    let out = play(&mut rig, &mut streamer, 640);
    for ch in &out {
        assert_eq!(ch[..], clip[..640], "mono clip on every output");
    }
    assert_eq!(rig.ctl.status().position, 640);
    rig.ctl.stop().expect("stop");
    let out = play(&mut rig, &mut streamer, 640);
    assert!(out.iter().flatten().all(|&s| s == 0.0));
    assert_eq!(rig.ctl.status().position, 640);
    rig.ctl.locate(100_000).expect("locate");
    rig.ctl.play().expect("play");
    play(&mut rig, &mut streamer, 640);
    let out = play(&mut rig, &mut streamer, 640);
    assert_eq!(out[0][..], clip[100_640..101_280]);
    assert_eq!(rig.ctl.status().position, 101_280);
    assert!(rig.ctl.status().playing);
    let _ = std::fs::remove_file(path);
}

#[test]
fn midi_events_reach_the_controller_at_their_offsets() {
    let (mut ports, merger) = midi_input(2, 64, 256, 48_000);
    let mut rig = Rig::with(config(2, 4, &[]), settings(2, 4), Vec::new(), Some(merger));
    ports[1].push_bytes(100 * 1_000_000_000 / 48_000, &[0x90, 60, 100]);
    ports[0].push(0, MidiMessage::Clock);
    rig.silence(128);
    let first = rig.ctl.next_midi_event().expect("clock");
    assert_eq!((first.message, first.offset), (MidiMessage::Clock, 0));
    let second = rig.ctl.next_midi_event().expect("note");
    assert_eq!((second.port.0, second.offset), (1, 36));
    assert!(rig.ctl.next_midi_event().is_none());
}

/// A cable from output 0 to input 1 with a delay, gain (negative inverts) and
/// noise.
fn loopback_ping(delay: usize, gain: f32, noise_level: f32, seed: u64) -> Vec<f32> {
    let mut rig = Rig::new(config(2, 4, &[]));
    let mut rng = Rng(seed);
    rig.silence(16_000);
    rig.ctl
        .start_ping(0, 1, MAX_PROBE_LEVEL / 3.0)
        .expect("ping");
    let mut cable = vec![0.0_f32; delay];
    let mut sent = 0;
    let capture = loop {
        let n = 64;
        let mut hiss = noise(&mut rng, n, noise_level);
        for (i, x) in hiss.iter_mut().enumerate() {
            // Only what has already been sent can arrive.
            *x += cable.get(sent + i).copied().unwrap_or(0.0) * gain;
        }
        let audio = vec![vec![0.0; n], hiss];
        let mut out = vec![Vec::new(); 4];
        rig.block(&audio, 0, n, &mut out);
        assert!(out[1].iter().all(|&s| s == 0.0), "only the chosen output");
        assert!(out[2].iter().all(|&s| s == 0.0));
        cable.extend_from_slice(&out[0]);
        sent += n;
        if let Some(capture) = rig.ctl.ping_capture() {
            break capture;
        }
        assert!(sent < 48_000, "ping never finished");
    };
    assert!(rig.ctl.ping_capture().is_none(), "delivered once");
    capture
}

#[test]
fn ping_round_trip_is_found_through_delay_noise_inversion_and_low_level() {
    // The simulated cable must delay at least one block.
    for (delay, gain, hiss) in [
        (64, 1.0, 0.0),
        (137, 1.0, 0.0),
        (219, -1.0, 0.0),
        (300, 0.001, 0.0),
        (512, 0.5, 0.01),
        (1_000, -0.1, 0.002),
        (20_000, 0.01, 0.0001),
    ] {
        let capture = loopback_ping(delay, gain, hiss, delay as u64);
        let found = detect_ping(&capture)
            .unwrap_or_else(|| panic!("delay {delay} gain {gain} noise {hiss}: not found"));
        assert_eq!(found.lag, delay, "gain {gain} noise {hiss}");
        assert_eq!(found.inverted, gain < 0.0);
    }
}

#[test]
fn no_ping_is_reported_when_nothing_or_only_noise_returns() {
    assert_eq!(detect_ping(&loopback_ping(100, 0.0, 0.0, 1)), None);
    for seed in 1..=5 {
        assert_eq!(detect_ping(&loopback_ping(100, 0.0, 0.2, seed)), None);
    }
    // A steady offset or a hum is not the ping either.
    assert_eq!(detect_ping(&vec![0.5; 4_000]), None);
    let hum: Vec<f32> = (0..24_000)
        .map(|i| (i as f32 * 0.00785).sin() * 0.3)
        .collect();
    assert_eq!(detect_ping(&hum), None);
    assert_eq!(detect_ping(&ping_signal(0.1)[..PING_LEN - 1]), None);
}

#[test]
fn the_tone_is_clamped_latched_and_on_one_channel() {
    let mut rig = Rig::new(config(2, 4, &[0]));
    rig.silence(16_000);
    rig.ctl
        .start_tone(&[0], 440.0, 1.0, u64::MAX)
        .expect("tone");
    let out = rig.silence(9_600);
    let peak = out[0].iter().fold(0.0_f32, |m, s| m.max(s.abs()));
    assert!(
        peak <= MAX_PROBE_LEVEL && peak > 0.9 * MAX_PROBE_LEVEL,
        "{peak}"
    );
    assert!(peak < HEADPHONE_CEILING);
    assert!(out[1..].iter().flatten().all(|&s| s == 0.0));
    // Arming the mic silences it in the speakers; disarming brings it back.
    rig.ctl.arm_without_recording().expect("arm");
    rig.silence(256);
    assert!(rig.ctl.status().monitor.fully_muted);
    assert!(rig.silence(4_800)[0].iter().all(|&s| s == 0.0));
    rig.ctl.disarm().expect("disarm");
    assert!(rig.silence(11_000)[0].iter().all(|&s| s == 0.0), "hold");
    assert!(rig.silence(4_800)[0].iter().any(|&s| s != 0.0));
    rig.ctl.stop_probe().expect("stop");
    rig.silence(4_800);
    assert!(!rig.ctl.tone_playing());
    assert!(rig.silence(640)[0].iter().all(|&s| s == 0.0));
    assert!(matches!(
        rig.ctl.start_tone(&[4], 440.0, 0.01, 10),
        Err(SessionError::ChannelOutOfRange)
    ));
}

#[test]
fn all_zero_inputs_are_noticed() {
    let mut rig = Rig::new(config(2, 4, &[]));
    rig.silence(640);
    assert_eq!(rig.ctl.status().live_inputs, 0);
    assert_eq!(rig.ctl.status().input_frames, 640);
    let audio = vec![vec![0.0; 64], vec![1e-4; 64]];
    rig.block(&audio, 0, 64, &mut vec![Vec::new(); 4]);
    assert_eq!(rig.ctl.status().live_inputs, 0b10);
}

#[test]
fn the_click_follows_a_tempo_map_until_it_is_taken_away() {
    let map = |rate| {
        // 3/4 at 200, then 6/8 at 240 quarters a minute.
        let tempo = [(0, 200_000), (2_880, 240_000)].map(|(tick, milli_bpm)| TempoChange {
            tick,
            milli_bpm,
            bend: None,
        });
        let meters =
            [(0, 3, 4), (2_880, 6, 8)].map(|(tick, beats, unit)| MeterChange { tick, beats, unit });
        TempoMap::new(rate, &tempo, &meters).expect("map")
    };
    let mut rig = Rig::new(config(2, 4, &[]));
    assert!(matches!(
        rig.ctl.set_tempo_map(Some(map(SampleRate::Hz44100))),
        Err(SessionError::WrongRate)
    ));
    let song = map(SampleRate::Hz48000);
    rig.ctl.set_tempo_map(Some(song.clone())).expect("map");
    rig.silence(16_000);
    rig.ctl.play().expect("play");
    let heard = rig.silence(96_000);
    let mut click = vec![0.0; 96_000];
    MapClick::new(ClickConfig::default()).render(&song, 0, &mut click);
    // The headphones scale it, by the same amount throughout.
    let loudest = (0..click.len())
        .max_by(|&a, &b| click[a].abs().total_cmp(&click[b].abs()))
        .expect("frames");
    let gain = heard[2][loudest] / click[loudest];
    assert!(gain > 0.1, "no click in the headphones: {gain}");
    for (i, (h, c)) in heard[2].iter().zip(&click).enumerate() {
        assert!(
            (h - c * gain).abs() < 1e-5,
            "frame {i}: {h}, not {c} * {gain}"
        );
    }

    // Without a map: 120 BPM, so no click where the map had its second.
    rig.ctl.set_tempo_map(None).expect("no map");
    rig.ctl.locate(0).expect("locate");
    let heard = rig.silence(48_000);
    let loud = |from: usize| heard[2][from..from + 400].iter().any(|s| s.abs() > 0.01);
    assert!(loud(0) && loud(24_000));
    assert!(!loud(14_400));
}

#[test]
fn a_session_that_takes_no_maps_says_so() {
    let mut rig = Rig::new(config(2, 4, &[]));
    let full = (0..100).find(|_| rig.ctl.set_tempo_map(None).is_err());
    assert!(full.is_some());
    rig.silence(64);
    rig.ctl.set_tempo_map(None).expect("room again");
}

/// As when an interface has fewer inputs at a higher sample rate.
#[test]
fn a_capture_input_the_device_lacks_only_stops_recording() {
    let mut config = config(2, 4, &[1, 5]);
    config.retrospective_seconds = 1;
    let mut rig = Rig::new(config);
    rig.ctl.set_monitored(1, true).expect("monitor");
    rig.silence(16_000);
    let audio = vec![vec![0.0; 640], vec![0.25; 640]];
    assert_eq!(rig.run(&audio, 640)[0], audio[1], "monitoring works");
    // Not half of what was asked for, with silence for the rest.
    assert!(rig.ctl.retrospective().is_none());
    let path = temp_path("lacking");
    assert!(matches!(
        rig.ctl.arm(&path, &mono()),
        Err(RecordError::MissingCaptureInput)
    ));
    assert!(!path.exists());
    assert!(!rig.ctl.armed());
    assert_eq!(rig.ctl.status().fault, None);
}

#[test]
fn a_disarm_that_found_the_engine_busy_can_be_repeated() {
    let mut rig = Rig::new(config(2, 4, &[0]));
    let path = temp_path("busy");
    rig.ctl.arm(&path, &mono()).expect("arm");
    rig.silence(256);
    // The audio thread takes none of these.
    let mut on = false;
    while rig.ctl.set_monitored(1, on).is_ok() {
        on = !on;
    }
    assert!(matches!(rig.ctl.disarm(), Err(RecordError::Monitor(_))));
    assert!(matches!(rig.ctl.punch_in(), Err(RecordError::NotArmed)));
    rig.silence(64);
    rig.ctl.disarm().expect("disarm again");
    assert!(!path.exists());
    assert!(!rig.ctl.armed());
    rig.silence(16_000);
    assert!(!rig.ctl.status().monitor.fully_muted, "speakers are back");
    rig.ctl.arm(&path, &mono()).expect("arm again");
    rig.ctl.disarm().expect("disarm");
}

#[test]
fn a_take_called_off_in_the_count_in_can_be_disarmed_at_once() {
    let mut rig = Rig::new(config(2, 4, &[1]));
    let path = temp_path("called_off");
    rig.ctl.arm(&path, &mono()).expect("arm");
    rig.silence(256);
    rig.ctl.start_take(0, 48_000).expect("start");
    rig.silence(64);
    rig.ctl.punch_out().expect("punch out");
    rig.silence(64);
    // No `service_capture` in between.
    rig.ctl.disarm().expect("disarm");
    assert!(!path.exists(), "an unused take leaves no file");
    rig.ctl.arm(&path, &mono()).expect("arm again");
    rig.ctl.disarm().expect("disarm");
}
