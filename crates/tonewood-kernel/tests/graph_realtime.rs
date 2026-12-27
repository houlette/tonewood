//! P1.2 verification gates for the dynamic audio DAG:
//! * 1-sample Dirac impulse alignment with `0-sample` drift across asymmetric
//!   serial / parallel / sidechain latencies (automatic PDC).
//! * 64-bit summing null across 1000 tracks (no hard track cap).
//! * Bit-identical output for serial vs. parallel scheduling.
//! * Zero heap allocation in `GraphEngine::process_block`, including during
//!   an RCU graph pointer swap.

use tonewood_dsp::{compute_null_report, DEFAULT_NULL_GATE_DBFS};
use tonewood_kernel::{
    assert_zero_allocations, build_graph_engine, CountingAllocator, GraphEngineConfig, GraphSpec,
    NodeId, NodeKind, Port,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

const BLOCK: usize = 64;

fn config(workers: usize) -> GraphEngineConfig {
    GraphEngineConfig {
        num_channels: 2,
        max_frames: BLOCK,
        worker_threads: workers,
        ..GraphEngineConfig::default()
    }
}

/// Renders `input` (mono, duplicated to 2ch) through `spec`, returns channel 0.
fn render(spec: &GraphSpec, workers: usize, input: &[f32]) -> Vec<f32> {
    let (mut engine, _ctl) = build_graph_engine(config(workers), spec).expect("compile");
    let mut out = vec![0.0_f32; input.len()];
    let mut out_r = vec![0.0_f32; BLOCK];
    let mut pos = 0;
    while pos < input.len() {
        let n = BLOCK.min(input.len() - pos);
        let blk = &input[pos..pos + n];
        let inputs: [&[f32]; 2] = [blk, blk];
        let (l, _) = out.split_at_mut(pos + n);
        let mut outputs: [&mut [f32]; 2] = [&mut l[pos..pos + n], &mut out_r[..n]];
        engine.process_block(&inputs, &mut outputs, n);
        pos += n;
    }
    out
}

fn impulse(len: usize, at: usize) -> Vec<f32> {
    let mut v = vec![0.0_f32; len];
    v[at] = 1.0;
    v
}

fn nonzero_indices(v: &[f32]) -> Vec<usize> {
    v.iter()
        .enumerate()
        .filter(|(_, &s)| s != 0.0)
        .map(|(i, _)| i)
        .collect()
}

/// Input splits into three parallel branches with asymmetric latencies
/// (0, 64 and 1000+37 samples, the last as a serial chain), summed on a
/// 64-bit group bus, then a 5-sample master insert.
fn asymmetric_split(branch_gains: [f32; 3]) -> (GraphSpec, usize) {
    let mut g = GraphSpec::new();
    let input = g.add_node(NodeKind::Input { first_channel: 0 });
    let a = g.add_node(NodeKind::Gain {
        gain: branch_gains[0],
    });
    let b1 = g.add_node(NodeKind::Latency { samples: 64 });
    let b2 = g.add_node(NodeKind::Gain {
        gain: branch_gains[1],
    });
    let c1 = g.add_node(NodeKind::Latency { samples: 1000 });
    let c2 = g.add_node(NodeKind::Latency { samples: 37 });
    let c3 = g.add_node(NodeKind::Gain {
        gain: branch_gains[2],
    });
    let bus = g.add_node(NodeKind::GroupBus);
    let master_insert = g.add_node(NodeKind::Latency { samples: 5 });
    let master = g.add_node(NodeKind::MasterOutput);
    g.connect(input, a)
        .connect(input, b1)
        .connect(b1, b2)
        .connect(input, c1)
        .connect(c1, c2)
        .connect(c2, c3)
        .connect(a, bus)
        .connect(b2, bus)
        .connect(c3, bus)
        .connect(bus, master_insert)
        .connect(master_insert, master);
    (g, 1000 + 37 + 5)
}

#[test]
fn dirac_impulse_zero_drift_across_asymmetric_branches() {
    let at = 300; // crosses several block boundaries
    let len = 4096;
    let input = impulse(len, at);

    for workers in [0, 3] {
        // Each branch alone must land on exactly the same sample.
        for (i, gains) in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
            .into_iter()
            .enumerate()
        {
            let (spec, latency) = asymmetric_split(gains);
            let out = render(&spec, workers, &input);
            assert_eq!(
                nonzero_indices(&out),
                vec![at + latency],
                "branch {i} drifted (workers={workers})"
            );
            assert_eq!(out[at + latency], 1.0);
        }
        // All branches together: a single coherent impulse of summed gain.
        let (spec, latency) = asymmetric_split([0.25, 0.5, 0.25]);
        let compiled = spec
            .compile(config(workers).graph_config())
            .expect("compile");
        assert_eq!(compiled.latency_samples(), latency);
        let out = render(&spec, workers, &input);
        assert_eq!(nonzero_indices(&out), vec![at + latency]);
        assert_eq!(out[at + latency], 1.0);
    }
}

#[test]
fn sidechain_key_is_phase_aligned_with_main_path() {
    // main: Input -> Latency(256) -> VCA.main ; key: Input -> Gain -> VCA.side
    // A VCA multiplying two impulses only yields output if they coincide.
    let mut g = GraphSpec::new();
    let input = g.add_node(NodeKind::Input { first_channel: 0 });
    let look_ahead = g.add_node(NodeKind::Latency { samples: 256 });
    let key = g.add_node(NodeKind::Gain { gain: 0.5 });
    let vca = g.add_node(NodeKind::SidechainVca);
    let master = g.add_node(NodeKind::MasterOutput);
    g.connect(input, look_ahead)
        .connect(input, key)
        .connect(look_ahead, vca)
        .connect_with(key, vca, Port::Sidechain, 1.0)
        .connect(vca, master);
    let input_sig = impulse(2048, 777);
    let out = render(&g, 2, &input_sig);
    assert_eq!(nonzero_indices(&out), vec![777 + 256]);
    assert_eq!(out[777 + 256], 0.5);
}

fn wide_mix(tracks: usize, latency_every: usize) -> (GraphSpec, Vec<NodeId>) {
    let mut g = GraphSpec::new();
    let input = g.add_node(NodeKind::Input { first_channel: 0 });
    let groups: Vec<NodeId> = (0..8).map(|_| g.add_node(NodeKind::GroupBus)).collect();
    let master = g.add_node(NodeKind::MasterOutput);
    let gain = 1.0 / tracks as f32;
    let mut track_nodes = Vec::with_capacity(tracks);
    for t in 0..tracks {
        let insert = if latency_every > 0 && t % latency_every == 0 {
            let l = g.add_node(NodeKind::Latency {
                samples: (t % 97) + 1,
            });
            g.connect(input, l);
            l
        } else {
            input
        };
        let fader = g.add_node(NodeKind::Gain { gain });
        g.connect(insert, fader);
        g.connect(fader, groups[t % groups.len()]);
        track_nodes.push(fader);
    }
    for &grp in &groups {
        g.connect(grp, master);
    }
    (g, track_nodes)
}

#[test]
fn summing_1000_tracks_in_64f_nulls_below_gate() {
    // 1/1000 is not exactly representable in f32, so rounding in the per-track
    // products and the sum is real; a power-of-two count would hide it.
    let tracks = 1000;
    let (spec, _) = wide_mix(tracks, 0);
    let len = 2048;
    let input: Vec<f32> = (0..len)
        .map(|i| 0.8 * ((i as f32) * 0.031).sin() * ((i as f32) * 0.0021).cos())
        .collect();
    let out = render(&spec, 3, &input);
    let report = compute_null_report(&input, &out);
    assert!(
        report.passes_gate(DEFAULT_NULL_GATE_DBFS),
        "64f summing residual {} dBFS",
        report.peak_residual_dbfs
    );

    // Contrast: a naive serial 32-bit accumulator over the same lanes.
    let gain = 1.0 / tracks as f32;
    let naive: Vec<f32> = input
        .iter()
        .map(|&x| {
            let mut acc = 0.0_f32;
            for _ in 0..tracks {
                acc += x * gain;
            }
            acc
        })
        .collect();
    let naive_report = compute_null_report(&input, &naive);
    assert!(
        report.peak_residual_dbfs < naive_report.peak_residual_dbfs,
        "64f residual {} dBFS must beat naive f32 residual {} dBFS",
        report.peak_residual_dbfs,
        naive_report.peak_residual_dbfs
    );
    eprintln!(
        "1000-track null: 64f graph {:.1} dBFS vs naive f32 {:.1} dBFS",
        report.peak_residual_dbfs, naive_report.peak_residual_dbfs
    );
}

#[test]
fn parallel_schedule_is_bit_identical_to_serial() {
    let (spec, _) = wide_mix(256, 3);
    let input: Vec<f32> = (0..3000)
        .map(|i| ((i * 7919) % 2001) as f32 / 1000.0 - 1.0)
        .collect();
    let serial = render(&spec, 0, &input);
    for workers in [1, 2, 4] {
        let parallel = render(&spec, workers, &input);
        assert!(
            serial
                .iter()
                .zip(parallel.iter())
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "parallel ({workers} workers) output differs from serial"
        );
    }
}

#[test]
fn process_block_and_rcu_swap_are_allocation_free() {
    for workers in [0, 2] {
        let (spec_a, _) = wide_mix(64, 4);
        let (spec_b, _) = asymmetric_split([0.3, 0.3, 0.4]);
        let (mut engine, mut ctl) = build_graph_engine(config(workers), &spec_a).unwrap();
        let input = vec![0.25_f32; BLOCK];
        let mut l = vec![0.0_f32; BLOCK];
        let mut r = vec![0.0_f32; BLOCK];

        // Warm-up (first-touch of thread-locals etc.).
        {
            let inputs: [&[f32]; 2] = [&input, &input];
            let mut outputs: [&mut [f32]; 2] = [&mut l, &mut r];
            engine.process_block(&inputs, &mut outputs, BLOCK);
        }

        for round in 0..6 {
            let spec = if round % 2 == 0 { &spec_b } else { &spec_a };
            ctl.publish(spec).expect("publish");
            let inputs: [&[f32]; 2] = [&input, &input];
            let mut outputs: [&mut [f32]; 2] = [&mut l, &mut r];
            assert_zero_allocations("GraphEngine::process_block with RCU swap", || {
                for _ in 0..4 {
                    engine.process_block(&inputs, &mut outputs, BLOCK);
                }
            });
            // Old graph is reclaimed on this (non-real-time) thread.
            assert_eq!(ctl.collect_garbage(), 1);
        }
        assert_eq!(engine.swaps_applied(), 6);
        assert_eq!(ctl.graphs_in_flight(), 0);
        assert_eq!(engine.latency_samples(), 61); // spec_a: max (t % 97) + 1 over t % 4 == 0, t < 64
    }
}

#[test]
fn graph_hot_swap_updates_reported_latency() {
    let (spec_a, lat_a) = asymmetric_split([1.0, 0.0, 0.0]);
    let mut spec_b = GraphSpec::new();
    let i = spec_b.add_node(NodeKind::Input { first_channel: 0 });
    let m = spec_b.add_node(NodeKind::MasterOutput);
    spec_b.connect(i, m);

    let (mut engine, mut ctl) = build_graph_engine(config(1), &spec_a).unwrap();
    assert_eq!(engine.latency_samples(), lat_a);
    let report = ctl.publish(&spec_b).unwrap();
    assert_eq!(report.latency_samples, 0);
    let input = vec![0.0_f32; BLOCK];
    let mut l = vec![0.0_f32; BLOCK];
    let mut r = vec![0.0_f32; BLOCK];
    let inputs: [&[f32]; 2] = [&input, &input];
    let mut outputs: [&mut [f32]; 2] = [&mut l, &mut r];
    engine.process_block(&inputs, &mut outputs, BLOCK);
    assert_eq!(engine.latency_samples(), 0);
    assert_eq!(engine.current_report().node_count, 2);
}
