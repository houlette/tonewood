//! Zero-allocation (and, with `RTSAN_ENABLE=1`, RealtimeSanitizer) coverage of
//! the whole session callback with everything happening at once.

mod common;

use common::{config, random_layout, settings, temp_path, Rng, Streams};
use tonewood_dsp::{
    write_bwf_wav, MeterChange, SampleRate, TempoChange, TempoMap, WavBitDepth, WavSpec,
};
use tonewood_kernel::session::{build_session, BlockTime, Fault};
use tonewood_kernel::{
    assert_zero_allocations, midi_input, open_stream, CountingAllocator, DiskStreamer, GraphSpec,
    NodeKind, StreamConfig,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn the_session_callback_does_not_allocate() {
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    let clip = temp_path("rt_clip");
    write_bwf_wav(&clip, &spec, &[&vec![0.1; 96_000]]).expect("write");
    let mut streamer = DiskStreamer::new();
    let voices = (0..4)
        .map(|_| {
            let (voice, disk) = open_stream(&clip, StreamConfig::default()).expect("open");
            streamer.add(disk);
            voice
        })
        .collect();
    let (mut ports, merger) = midi_input(3, 64, 512, 48_000);
    let mut settings = settings(10, 14);
    settings.inputs[1].monitored = true;
    let mut config = config(10, 14, &[0, 1]);
    config.worker_threads = 2;
    config.retrospective_seconds = 10;
    let (mut callback, mut ctl) =
        build_session(config, settings, voices, Some(merger)).expect("session");

    let tempo = [(0, None), (960, Some(300)), (96_000, None)].map(|(tick, bend)| TempoChange {
        tick,
        milli_bpm: 90_000 + tick as u32,
        bend,
    });
    let meter = MeterChange {
        tick: 0,
        beats: 7,
        unit: 8,
    };
    let map = TempoMap::new(SampleRate::Hz48000, &tempo, &[meter]).expect("map");
    let mut rng = Rng(99);
    let take = temp_path("rt_take");
    let second = temp_path("rt_second_take");
    let take_spec = WavSpec::new(SampleRate::Hz48000, 2, WavBitDepth::Float32);
    let mut frames = 0_u64;
    for step in 0..600_usize {
        match step {
            1 => ctl.play().expect("play"),
            100 => ctl.arm(&take, &take_spec).expect("arm"),
            110 => ctl.punch_in().expect("punch in"),
            200 => ctl.locate(50_000).expect("locate"),
            210 => ctl.start_tone(&[2], 440.0, 0.01, 2_000).expect("tone"),
            250 => ctl.stop_probe().expect("stop probe"),
            300 => ctl.start_ping(0, 1, 0.01).expect("ping"),
            320 => ctl.punch_out().expect("punch out"),
            340 => ctl.set_bpm(97.0).expect("bpm"),
            150 | 370 | 400 => ctl.set_tempo_map(Some(map.clone())).expect("map"),
            390 => ctl.set_tempo_map(None).expect("no map"),
            350 => ctl.stop().expect("stop"),
            360 => ctl.play().expect("play again"),
            380 => {
                let mut graph = GraphSpec::new();
                graph.add_node(NodeKind::MasterOutput);
                ctl.publish_graph(&graph).expect("graph swap");
            }
            405 => ctl.stop().expect("stop again"),
            410 => ctl.arm(&second, &take_spec).expect("arm again"),
            415 => ctl.start_take(20_000, 3_000).expect("start"),
            416 => assert!(ctl.count_in_frames() > 0),
            430 => assert!(ctl.status().recording),
            440 => ctl.punch_out().expect("punch out again"),
            // As for notes: counted in, without a take.
            442 => ctl.stop().expect("stop once more"),
            444 => ctl.start_counted(20_000, 3_000).expect("start notes"),
            445 => assert!(ctl.count_in_frames() > 0),
            450 => ctl.faults().overload(),
            500 => ctl.faults().raise(Fault::IoStopped),
            _ => {}
        }
        streamer.service_all();
        let _ = ctl.service_capture().expect("capture");
        for port in &mut ports {
            port.push_bytes(frames * 20_833, &[0x90, 60, 100, 0xf8]);
        }
        while ctl.next_midi_event().is_some() {}
        let n = 1 + rng.below(700);
        let input = Streams::new(&random_layout(&mut rng, 10), n, 0.01);
        let mut output = Streams::new(&random_layout(&mut rng, 14), n, 0.0);
        let time = BlockTime {
            host_ns: frames * 20_833,
            sleep_offset_ns: 0,
        };
        assert_zero_allocations("SessionCallback::render", || {
            // SAFETY: the buffers own their data.
            unsafe { callback.render(&input.buffers, &mut output.buffers, time) };
        });
        frames += n as u64;
    }
    // The fault stopped the session, so faulted blocks were covered too.
    assert_eq!(ctl.status().fault, Some(Fault::IoStopped));
    assert_eq!(ctl.status().overloads, 1);
    assert!(ctl.status().position > 0);
    let kept = ctl.retrospective().expect("kept").take(u64::MAX);
    assert!(kept.frames > 48_000, "still there after the fault");
    assert!(!kept.midi.is_empty() && kept.spans.len() > 1);
    let _ = std::fs::remove_file(clip);
    let _ = std::fs::remove_file(take);
    let _ = std::fs::remove_file(second);
}
