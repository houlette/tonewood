use std::thread;

use tonewood_dsp::{compute_null_report, SampleRate, DEFAULT_NULL_GATE_DBFS};
use tonewood_kernel::{
    assert_zero_allocations, build_engine, count_allocations, mpsc_channel, spsc_channel,
    CountingAllocator, EngineCommand, EngineConfig, PARAM_MASTER_GAIN, PARAM_PARALLEL_BLEND,
    PARAM_TRACK_GAIN,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn counting_allocator_detects_heap_allocation() {
    let (boxed, stats) = count_allocations(|| Box::new(99_u64));
    assert_eq!(*boxed, 99);
    assert_eq!(stats.alloc_ops, 1);
    drop(boxed);
}

#[test]
fn spsc_wrap_around_preserves_order_and_zero_alloc() {
    let (mut tx, mut rx) = spsc_channel::<u64>(8);
    assert_eq!(tx.capacity(), 8);

    assert_zero_allocations("spsc_wrap_around", || {
        let mut next_push = 0_u64;
        let mut next_pop = 0_u64;
        for _ in 0..500 {
            for _ in 0..5 {
                tx.try_push(next_push).unwrap();
                next_push += 1;
            }
            for _ in 0..5 {
                assert_eq!(rx.try_pop(), Some(next_pop));
                next_pop += 1;
            }
        }
        assert!(rx.try_pop().is_none());
    });
}

#[test]
fn mpsc_multi_producer_stress_delivers_all_messages() {
    const PRODUCERS: usize = 4;
    const PER_PRODUCER: usize = 10_000;
    const TOTAL: usize = PRODUCERS * PER_PRODUCER;

    let (tx, mut rx) = mpsc_channel::<usize>(256);
    let consumer = thread::spawn(move || {
        let mut received = Vec::with_capacity(TOTAL);
        while received.len() < TOTAL {
            if let Some(v) = rx.try_pop() {
                received.push(v);
            } else {
                thread::yield_now();
            }
        }
        received
    });

    let mut handles = Vec::new();
    for pid in 0..PRODUCERS {
        let ptx = tx.clone();
        handles.push(thread::spawn(move || {
            for i in 0..PER_PRODUCER {
                let value = pid * PER_PRODUCER + i;
                while ptx.try_push(value).is_err() {
                    thread::yield_now();
                }
            }
        }));
    }
    drop(tx);

    for h in handles {
        h.join().unwrap();
    }
    let mut received = consumer.join().unwrap();
    assert_eq!(received.len(), TOTAL);
    received.sort_unstable();
    for (idx, val) in received.into_iter().enumerate() {
        assert_eq!(val, idx);
    }
}

#[test]
fn process_block_zero_alloc_across_1024_blocks_with_concurrent_commands() {
    let config = EngineConfig {
        sample_rate: SampleRate::Hz48000,
        num_channels: 2,
        max_frames: 64,
        ..EngineConfig::default()
    };
    let (mut engine, mut controller) = build_engine(config);
    let cmd_tx = controller.command_producer();

    let writer = thread::spawn(move || {
        for i in 0..1024 {
            let gain = 0.5 + ((i % 10) as f32) * 0.05;
            let _ = cmd_tx.try_push(EngineCommand::SetParamSmoothed {
                id: PARAM_TRACK_GAIN,
                value: gain,
            });
            controller.set_param_target(PARAM_MASTER_GAIN, 1.0);
            while controller.poll_meter().is_some() {}
        }
    });

    let in_l = [0.25_f32; 64];
    let in_r = [-0.25_f32; 64];
    let mut out_l = [0.0_f32; 64];
    let mut out_r = [0.0_f32; 64];

    assert_zero_allocations("KernelEngine::process_block x1024", || {
        let inputs: [&[f32]; 2] = [&in_l, &in_r];
        let mut outputs: [&mut [f32]; 2] = [&mut out_l, &mut out_r];
        for _ in 0..1024 {
            engine.process_block(&inputs, &mut outputs, 64);
        }
    });

    writer.join().unwrap();
}

#[test]
fn unity_and_parallel_blend_null_below_minus_130_dbfs_across_all_rates() {
    let frames = 256;
    for rate in SampleRate::ALL {
        let config = EngineConfig {
            sample_rate: rate,
            num_channels: 2,
            max_frames: frames,
            ..EngineConfig::default()
        };
        let (mut engine, controller) = build_engine(config);

        let in_l: Vec<f32> = (0..frames)
            .map(|i| ((i as f64) * 0.09).sin() as f32 * 0.7)
            .collect();
        let in_r: Vec<f32> = (0..frames)
            .map(|i| ((i as f64) * 0.13 + 0.5).cos() as f32 * 0.6)
            .collect();
        let mut out_l = vec![0.0_f32; frames];
        let mut out_r = vec![0.0_f32; frames];

        for blend in [0.0_f32, 0.25, 0.5, 0.68, 1.0] {
            controller
                .send_command(EngineCommand::SetParamImmediate {
                    id: PARAM_PARALLEL_BLEND,
                    value: blend,
                })
                .unwrap();
            controller
                .send_command(EngineCommand::SetParamImmediate {
                    id: PARAM_TRACK_GAIN,
                    value: 1.0,
                })
                .unwrap();
            controller
                .send_command(EngineCommand::SetParamImmediate {
                    id: PARAM_MASTER_GAIN,
                    value: 1.0,
                })
                .unwrap();

            assert_zero_allocations("unity_null_block", || {
                let inputs: [&[f32]; 2] = [&in_l, &in_r];
                let mut outputs: [&mut [f32]; 2] = [&mut out_l, &mut out_r];
                engine.process_block(&inputs, &mut outputs, frames);
            });

            let rep_l = compute_null_report(&in_l, &out_l);
            let rep_r = compute_null_report(&in_r, &out_r);
            assert!(
                rep_l.passes_gate(DEFAULT_NULL_GATE_DBFS),
                "rate={rate:?} blend={blend} L residual {} dBFS",
                rep_l.peak_residual_dbfs
            );
            assert!(
                rep_r.passes_gate(DEFAULT_NULL_GATE_DBFS),
                "rate={rate:?} blend={blend} R residual {} dBFS",
                rep_r.peak_residual_dbfs
            );
        }
    }
}
