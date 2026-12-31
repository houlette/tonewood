//! Zero-allocation gates for the monitoring and MIDI audio-thread paths. Run
//! with `RTSAN_ENABLE=1` they are also RealtimeSanitizer checked.

use tonewood_dsp::{ClickConfig, ClickGenerator, SampleRate};
use tonewood_kernel::{
    assert_zero_allocations, build_monitor, midi_input, ClockAnchor, CountingAllocator, InputKind,
    MidiMessage, MonitorBlock, MonitorConfig, MonitorSettings, MonitoringMode, OutputRole,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn monitor_processing_and_snapshot_swaps_do_not_allocate() {
    for rate in SampleRate::ALL {
        let (mut engine, mut ctl) = build_monitor(MonitorConfig {
            sample_rate: rate,
            num_inputs: 10,
            num_outputs: 14,
            max_frames: 64,
        });
        let input = [0.25_f32; 192];
        let inputs: Vec<&[f32]> = (0..10).map(|_| &input[..]).collect();
        let playback: [&[f32]; 2] = [&input, &input];
        let mut out = vec![[0.0_f32; 192]; 14];
        let mut outputs: Vec<&mut [f32]> = out.iter_mut().map(|c| &mut c[..]).collect();
        let block = MonitorBlock {
            inputs: &inputs,
            playback: &playback,
            click: &input,
            cues: &[],
        };
        let mut settings = MonitorSettings::new(10, 14);
        settings.outputs[10] = OutputRole::Headphones;
        settings.outputs[11] = OutputRole::Headphones;
        settings.inputs[0].monitored = true;
        ctl.set_reverb_level(0.5);
        for step in 0..300 {
            // Unconfigured blocks first, then a swap every third block.
            if step > 5 && step % 3 == 0 {
                settings.inputs[0].kind = if step % 2 == 0 {
                    InputKind::Mic
                } else {
                    InputKind::Line
                };
                settings.inputs[0].armed = step % 4 == 0;
                settings.mode = if step % 5 == 0 {
                    MonitoringMode::HardwareDirect
                } else {
                    MonitoringMode::Software
                };
                ctl.set_tilt((step % 7) as f32 / 3.0 - 1.0);
                ctl.configure(settings.clone()).expect("configure");
            }
            assert_zero_allocations("MonitorEngine::process_block", || {
                engine.process_block(block, &mut outputs, 192);
            });
        }
    }
}

#[test]
fn midi_push_parse_and_merge_do_not_allocate() {
    let (mut inputs, mut merger) = midi_input(4, 16, 64, 48_000);
    let anchor = ClockAnchor {
        host_ns: 0,
        sample_time: 0,
    };
    assert_zero_allocations("MIDI push + collect", || {
        for block in 0..200_u64 {
            let time = block * 1_333_333;
            for input in &mut inputs {
                input.push_bytes(time, &[0x90, 60, 100, 0xf8, 0xf0, 1, 0xf7, 7]);
                input.push_ump(time, &[0x3000_0000, 0, 0x2090_3c00]);
                // Overflow every so often to exercise the reset path.
                if block % 16 == 0 {
                    for _ in 0..40 {
                        input.push(time, MidiMessage::Clock);
                    }
                }
            }
            let events = merger.collect(anchor, block * 64, 64);
            assert!(events.iter().all(|e| e.offset < 64));
        }
    });
}

#[test]
fn song_tempo_change_does_not_allocate() {
    let mut click = ClickGenerator::new(ClickConfig::default());
    let mut out = [0.0_f32; 64];
    assert_zero_allocations("ClickGenerator tempo changes", || {
        for block in 0..2_000_u64 {
            if block % 97 == 0 {
                click.set_song_bpm(90.0 + (block % 50) as f64);
            }
            if block % 41 == 0 {
                click.set_bpm(120.0);
            }
            click.process(block * 64, &mut out);
        }
    });
}
