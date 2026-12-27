//! P1.2 headless coverage: dynamic DAG, automatic PDC, 64-bit summing and
//! the parallel scheduler, exercised through the exact kernel code path.

use std::time::Instant;

use tonewood_dsp::{compute_null_report, SampleRate, DEFAULT_NULL_GATE_DBFS};
use tonewood_kernel::{build_graph_engine, GraphEngineConfig, GraphSpec, NodeId, NodeKind, Port};

pub struct GraphCheck {
    pub name: &'static str,
    pub passed: bool,
    pub detail: String,
    pub residual_dbfs: Option<f64>,
}

const BLOCK: usize = 64;

fn engine_config(workers: usize, max_frames: usize, rate: SampleRate) -> GraphEngineConfig {
    GraphEngineConfig {
        sample_rate: rate,
        num_channels: 2,
        max_frames,
        worker_threads: workers,
        ..GraphEngineConfig::default()
    }
}

/// Renders a mono signal (duplicated to stereo) and returns the left channel
/// plus the worker-executed node count.
fn render(spec: &GraphSpec, workers: usize, block: usize, input: &[f32]) -> (Vec<f32>, u64) {
    let (mut engine, _ctl) =
        build_graph_engine(engine_config(workers, block, SampleRate::Hz48000), spec)
            .expect("graph compile");
    let mut out = vec![0.0_f32; input.len()];
    let mut right = vec![0.0_f32; block];
    let mut pos = 0;
    while pos < input.len() {
        let n = block.min(input.len() - pos);
        let blk = &input[pos..pos + n];
        let inputs: [&[f32]; 2] = [blk, blk];
        let mut outputs: [&mut [f32]; 2] = [&mut out[pos..pos + n], &mut right[..n]];
        engine.process_block(&inputs, &mut outputs, n);
        pos += n;
    }
    let by_workers = engine.scheduler().nodes_executed_by_workers();
    (out, by_workers)
}

/// Three parallel branches (0 / 64 / 1000+37 samples) on a 64f group bus,
/// followed by a 5-sample master insert. Returns `(spec, expected_latency)`.
pub fn asymmetric_pdc_graph(gains: [f32; 3]) -> (GraphSpec, usize) {
    let mut g = GraphSpec::new();
    let input = g.add_node(NodeKind::Input { first_channel: 0 });
    let a = g.add_node(NodeKind::Gain { gain: gains[0] });
    let b1 = g.add_node(NodeKind::Latency { samples: 64 });
    let b2 = g.add_node(NodeKind::Gain { gain: gains[1] });
    let c1 = g.add_node(NodeKind::Latency { samples: 1000 });
    let c2 = g.add_node(NodeKind::Latency { samples: 37 });
    let c3 = g.add_node(NodeKind::Gain { gain: gains[2] });
    let bus = g.add_node(NodeKind::GroupBus);
    let ins = g.add_node(NodeKind::Latency { samples: 5 });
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
        .connect(bus, ins)
        .connect(ins, master);
    (g, 1042)
}

/// `tracks` Band Part lanes (every `latency_every`-th with a look-ahead
/// insert) feeding 8 group buses into the master. Unity overall gain.
pub fn band_mix_graph(tracks: usize, latency_every: usize) -> GraphSpec {
    let mut g = GraphSpec::new();
    let input = g.add_node(NodeKind::Input { first_channel: 0 });
    let groups: Vec<NodeId> = (0..8).map(|_| g.add_node(NodeKind::GroupBus)).collect();
    let master = g.add_node(NodeKind::MasterOutput);
    let gain = 1.0 / tracks.max(1) as f32;
    for t in 0..tracks {
        let src = if latency_every > 0 && t % latency_every == 0 {
            let l = g.add_node(NodeKind::Latency {
                samples: (t % 97) + 1,
            });
            g.connect(input, l);
            l
        } else {
            input
        };
        let fader = g.add_node(NodeKind::Gain { gain });
        g.connect(src, fader);
        g.connect(fader, groups[t % groups.len()]);
    }
    for &grp in &groups {
        g.connect(grp, master);
    }
    g
}

fn test_signal(len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| 0.8 * ((i as f32) * 0.031).sin() * ((i as f32) * 0.0021).cos())
        .collect()
}

fn nonzero(v: &[f32]) -> Vec<usize> {
    v.iter()
        .enumerate()
        .filter(|(_, &s)| s != 0.0)
        .map(|(i, _)| i)
        .collect()
}

pub fn run_graph_checks() -> Vec<GraphCheck> {
    let mut checks = Vec::new();

    // 1. Dirac impulse PDC alignment: every branch alone and all together must
    //    land on exactly the same sample (0-sample relative drift).
    let at = 300;
    let impulse: Vec<f32> = (0..4096).map(|i| if i == at { 1.0 } else { 0.0 }).collect();
    let mut positions = Vec::new();
    let mut ok = true;
    for gains in [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.25, 0.5, 0.25],
    ] {
        let (spec, latency) = asymmetric_pdc_graph(gains);
        for workers in [0, 3] {
            let (out, _) = render(&spec, workers, BLOCK, &impulse);
            let nz = nonzero(&out);
            ok &= nz == vec![at + latency] && out[at + latency] == 1.0;
            positions.push(nz.first().copied().unwrap_or(usize::MAX));
        }
    }
    let drift = positions.iter().max().unwrap_or(&0) - positions.iter().min().unwrap_or(&0);
    ok &= drift == 0;
    checks.push(GraphCheck {
        name: "pdc_dirac_zero_drift",
        passed: ok,
        detail: format!(
            "branches 0/64/1037 spl + 5 spl master insert, latency 1042, drift {drift} spl"
        ),
        residual_dbfs: None,
    });

    // 2. Sidechain PDC: VCA(main delayed 256, key undelayed) only passes the
    //    impulse if the key is compensated onto the same sample.
    let mut g = GraphSpec::new();
    let input = g.add_node(NodeKind::Input { first_channel: 0 });
    let look = g.add_node(NodeKind::Latency { samples: 256 });
    let key = g.add_node(NodeKind::Gain { gain: 1.0 });
    let vca = g.add_node(NodeKind::SidechainVca);
    let master = g.add_node(NodeKind::MasterOutput);
    g.connect(input, look)
        .connect(input, key)
        .connect(look, vca)
        .connect_with(key, vca, Port::Sidechain, 1.0)
        .connect(vca, master);
    let (out, _) = render(&g, 2, BLOCK, &impulse);
    let nz = nonzero(&out);
    checks.push(GraphCheck {
        name: "sidechain_pdc_alignment",
        passed: nz == vec![at + 256] && out[at + 256] == 1.0,
        detail: format!("key aligned to 256-spl look-ahead main path, hits={nz:?}"),
        residual_dbfs: None,
    });

    // 3. 64-bit summing null across 1000 tracks (no hard track cap).
    let sig = test_signal(4096);
    let (out, _) = render(&band_mix_graph(1000, 0), 3, BLOCK, &sig);
    let report = compute_null_report(&sig, &out);
    checks.push(GraphCheck {
        name: "summing_64f_1000_tracks",
        passed: report.passes_gate(DEFAULT_NULL_GATE_DBFS),
        detail: "1000 lanes x 1/1000 -> 8 groups -> master, gate < -130.0 dBFS".to_string(),
        residual_dbfs: Some(report.peak_residual_dbfs),
    });

    // 4. Parallel scheduling is bit-identical to serial execution.
    let spec = band_mix_graph(256, 3);
    let (serial, _) = render(&spec, 0, BLOCK, &sig);
    let mut identical = true;
    for workers in [1, 2, 4] {
        let (par, _) = render(&spec, workers, BLOCK, &sig);
        identical &= serial
            .iter()
            .zip(par.iter())
            .all(|(a, b)| a.to_bits() == b.to_bits());
    }
    checks.push(GraphCheck {
        name: "parallel_schedule_bit_identical",
        passed: identical,
        detail: "256 lanes w/ PDC, 0 vs 1/2/4 workers".to_string(),
        residual_dbfs: if identical {
            Some(f64::NEG_INFINITY)
        } else {
            None
        },
    });

    checks
}

/// Result of `daw-cli graph-bench`.
pub struct BenchSummary {
    pub tracks: usize,
    pub workers: usize,
    pub buffer_size: usize,
    pub sample_rate_hz: u32,
    pub nodes: usize,
    pub levels: usize,
    pub latency_samples: usize,
    pub seconds_rendered: f64,
    pub wall_ms: f64,
    pub dsp_load_percent: f64,
    pub worker_nodes: u64,
    pub workgroup_joined: usize,
}

pub fn run_graph_bench(
    tracks: usize,
    workers: usize,
    buffer_size: usize,
    rate: SampleRate,
    seconds: f64,
) -> BenchSummary {
    let spec = band_mix_graph(tracks, 4);
    let (mut engine, _ctl) =
        build_graph_engine(engine_config(workers, buffer_size, rate), &spec).expect("compile");
    let report = engine.current_report();
    let hz = rate.as_hz();
    let total = ((hz as f64) * seconds).round() as usize;
    let input = test_signal(buffer_size);
    let mut l = vec![0.0_f32; buffer_size];
    let mut r = vec![0.0_f32; buffer_size];

    let start = Instant::now();
    let mut pos = 0;
    while pos < total {
        let n = buffer_size.min(total - pos);
        let inputs: [&[f32]; 2] = [&input[..n], &input[..n]];
        let mut outputs: [&mut [f32]; 2] = [&mut l[..n], &mut r[..n]];
        engine.process_block(&inputs, &mut outputs, n);
        pos += n;
    }
    let wall = start.elapsed().as_secs_f64();
    let rendered = total as f64 / hz as f64;
    BenchSummary {
        tracks,
        workers,
        buffer_size,
        sample_rate_hz: hz,
        nodes: report.node_count,
        levels: report.level_count,
        latency_samples: report.latency_samples,
        seconds_rendered: rendered,
        wall_ms: wall * 1000.0,
        dsp_load_percent: if rendered > 0.0 {
            100.0 * wall / rendered
        } else {
            0.0
        },
        worker_nodes: engine.scheduler().nodes_executed_by_workers(),
        workgroup_joined: engine.scheduler().workgroup_joined_workers(),
    }
}
