//! Dynamic audio DAG for Tonewood (Spec Sections 2.1 and 3).
//!
//! * [`GraphSpec`] is an immutable-at-runtime description built on a
//!   non-real-time thread (UI / project loader / `daw-cli`). It has **no hard
//!   track cap**: Band Parts, sub-lanes, group buses, parallel splits and
//!   sidechains are just nodes and edges.
//! * [`GraphSpec::compile`] validates the DAG (cycle detection), computes
//!   topological *levels* (nodes in the same level are mutually independent
//!   and can run in parallel), and computes automatic sample-accurate Plugin
//!   Delay Compensation (PDC): every edge into a node receives a pre-allocated
//!   compensation delay equal to `arrival_latency(node) - output_latency(src)`
//!   so serial inserts, parallel splits and sidechain ports all line up with
//!   `0` samples of relative drift.
//! * [`CompiledGraph`] owns every buffer and delay line. It is published to
//!   the audio thread by pointer swap (see [`crate::rcu`]) and executed with
//!   zero allocations, locks or syscalls.
//!
//! Precision model: per-track inserts run at 32-bit float; [`NodeKind::GroupBus`]
//! and [`NodeKind::MasterOutput`] sum their inputs at 64-bit double precision.

use std::fmt;
use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{DelayLine, MasterBusAccumulator64, PlanarAudioBuffer};

/// Largest node count addressable by the lock-free parallel scheduler claim
/// word (22-bit node index). This is an addressing limit, not a track cap.
pub const MAX_GRAPH_NODES: usize = (1 << 22) - 1;

/// Stable identifier of a node inside a [`GraphSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

impl NodeId {
    #[inline]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// Input port of a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Port {
    /// Main audio input.
    Main,
    /// Sidechain key input (only accepted by sidechain-capable processors).
    Sidechain,
}

/// Processor type of a graph node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NodeKind {
    /// Reads engine input channels `first_channel..first_channel + num_channels`
    /// (hardware input, disk stream, or instrument source).
    Input { first_channel: usize },
    /// 32-bit float static-gain insert.
    Gain { gain: f32 },
    /// Fixed-latency 32-bit float insert, modelling a look-ahead plugin that
    /// reports `samples` of processing latency to the host.
    Latency { samples: usize },
    /// Sidechain VCA: `main * sidechain`. Produces output only where the two
    /// ports are sample-aligned, which makes it a strict sidechain PDC probe.
    SidechainVca,
    /// 64-bit double-precision group/sub-mix bus.
    GroupBus,
    /// 64-bit double-precision master bus feeding the device output.
    /// Exactly one per graph.
    MasterOutput,
    /// A [`SharedProcessor`], by its place in the spec. Made by
    /// [`GraphSpec::add_shared`].
    Shared { index: usize },
}

/// A processor whose state is not part of any one graph, so that it carries on
/// when a graph is replaced by an edited one: a reverb goes on ringing.
///
/// It works on the sum of its main inputs, and may listen to the sum of its
/// sidechain inputs (silence without any). It must meet the audio thread's rules:
/// no allocation, locks or system calls. It adds no latency for PDC.
pub trait SharedProcessor: fmt::Debug + Send + Sync {
    /// Fills the first `frames` frames of every channel of `output`.
    ///
    /// # Safety
    /// Never called again before it has returned, from any thread, and calls
    /// on different threads are synchronized with each other.
    unsafe fn process(
        &self,
        input: &PlanarAudioBuffer,
        sidechain: &PlanarAudioBuffer,
        output: &mut PlanarAudioBuffer,
        frames: usize,
    );
}

impl NodeKind {
    /// Processing latency the node reports to the host for PDC.
    #[inline]
    pub fn intrinsic_latency(&self) -> usize {
        match *self {
            NodeKind::Latency { samples } => samples,
            _ => 0,
        }
    }

    #[inline]
    fn accepts_sidechain(&self) -> bool {
        matches!(self, NodeKind::SidechainVca | NodeKind::Shared { .. })
    }

    #[inline]
    fn is_summing_bus(&self) -> bool {
        matches!(self, NodeKind::GroupBus | NodeKind::MasterOutput)
    }
}

/// Directed audio connection `from -> to` with a 32-bit send gain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    pub from: NodeId,
    pub to: NodeId,
    pub port: Port,
    pub gain: f32,
}

/// Graph compilation failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    UnknownNode(NodeId),
    SelfLoop(NodeId),
    Cycle,
    MissingMasterOutput,
    MultipleMasterOutputs,
    MasterHasOutgoingEdges,
    SidechainNotSupported(NodeId),
    InputNodeHasIncomingEdges(NodeId),
    InvalidChannelCount,
    /// Names no processor of the spec, or one another node already runs.
    InvalidSharedNode(NodeId),
    TooManyNodes(usize),
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GraphError::UnknownNode(id) => write!(f, "edge references unknown node {}", id.0),
            GraphError::SelfLoop(id) => write!(f, "node {} is connected to itself", id.0),
            GraphError::Cycle => write!(f, "audio graph contains a feedback cycle"),
            GraphError::MissingMasterOutput => write!(f, "graph has no MasterOutput node"),
            GraphError::MultipleMasterOutputs => {
                write!(f, "graph has more than one MasterOutput node")
            }
            GraphError::MasterHasOutgoingEdges => {
                write!(f, "MasterOutput must not feed other nodes")
            }
            GraphError::SidechainNotSupported(id) => {
                write!(f, "node {} does not accept a sidechain input", id.0)
            }
            GraphError::InputNodeHasIncomingEdges(id) => {
                write!(f, "input node {} cannot have incoming edges", id.0)
            }
            GraphError::InvalidChannelCount => write!(f, "graph channel count must be >= 1"),
            GraphError::InvalidSharedNode(id) => {
                write!(f, "node {} has no shared processor of its own", id.0)
            }
            GraphError::TooManyNodes(n) => {
                write!(
                    f,
                    "graph has {n} nodes; scheduler addressing limit is {MAX_GRAPH_NODES}"
                )
            }
        }
    }
}

impl std::error::Error for GraphError {}

/// Buffer geometry used to pre-allocate a [`CompiledGraph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphConfig {
    pub num_channels: usize,
    pub max_frames: usize,
}

/// Non-real-time description of an audio DAG.
#[derive(Debug, Clone, Default)]
pub struct GraphSpec {
    nodes: Vec<NodeKind>,
    edges: Vec<Edge>,
    shared: Vec<Arc<dyn SharedProcessor>>,
}

impl GraphSpec {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a node and returns its stable id.
    pub fn add_node(&mut self, kind: NodeKind) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(kind);
        id
    }

    /// Adds a node that runs `processor`.
    ///
    /// # Safety
    /// `processor` must be in this spec once only, and no two graphs holding
    /// it, whether from this spec or another, may be processed at the same
    /// time. Swapping one for the other on the audio thread is fine.
    pub unsafe fn add_shared(&mut self, processor: Arc<dyn SharedProcessor>) -> NodeId {
        self.shared.push(processor);
        self.add_node(NodeKind::Shared {
            index: self.shared.len() - 1,
        })
    }

    /// Connects `from -> to` on the main port at unity gain.
    pub fn connect(&mut self, from: NodeId, to: NodeId) -> &mut Self {
        self.connect_with(from, to, Port::Main, 1.0)
    }

    /// Connects `from -> to` on `port` with send `gain`.
    pub fn connect_with(&mut self, from: NodeId, to: NodeId, port: Port, gain: f32) -> &mut Self {
        self.edges.push(Edge {
            from,
            to,
            port,
            gain,
        });
        self
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    pub fn node_kind(&self, id: NodeId) -> Option<NodeKind> {
        self.nodes.get(id.index()).copied()
    }

    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// Validates the DAG, computes topological levels and PDC, and
    /// pre-allocates every buffer and delay line. Runs off the audio thread.
    pub fn compile(&self, config: GraphConfig) -> Result<CompiledGraph, GraphError> {
        if config.num_channels == 0 {
            return Err(GraphError::InvalidChannelCount);
        }
        let n = self.nodes.len();
        if n > MAX_GRAPH_NODES {
            return Err(GraphError::TooManyNodes(n));
        }
        let max_frames = config.max_frames.max(1);
        let ch = config.num_channels;

        // --- Validation -------------------------------------------------
        let mut master: Option<usize> = None;
        for (i, kind) in self.nodes.iter().enumerate() {
            if matches!(kind, NodeKind::MasterOutput) {
                if master.is_some() {
                    return Err(GraphError::MultipleMasterOutputs);
                }
                master = Some(i);
            }
        }
        let master = master.ok_or(GraphError::MissingMasterOutput)?;
        // `add_node` takes any kind, so a shared node need not have come from
        // `add_shared`, whose caller vouches for each processor running once.
        let mut used = vec![false; self.shared.len()];
        for (i, kind) in self.nodes.iter().enumerate() {
            if let NodeKind::Shared { index } = *kind {
                match used.get_mut(index) {
                    Some(used) if !*used => *used = true,
                    _ => return Err(GraphError::InvalidSharedNode(NodeId(i as u32))),
                }
            }
        }

        let mut incoming: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (e_idx, e) in self.edges.iter().enumerate() {
            let (from, to) = (e.from.index(), e.to.index());
            if from >= n {
                return Err(GraphError::UnknownNode(e.from));
            }
            if to >= n {
                return Err(GraphError::UnknownNode(e.to));
            }
            if from == to {
                return Err(GraphError::SelfLoop(e.from));
            }
            if from == master {
                return Err(GraphError::MasterHasOutgoingEdges);
            }
            if matches!(self.nodes[to], NodeKind::Input { .. }) {
                return Err(GraphError::InputNodeHasIncomingEdges(e.to));
            }
            if e.port == Port::Sidechain && !self.nodes[to].accepts_sidechain() {
                return Err(GraphError::SidechainNotSupported(e.to));
            }
            incoming[to].push(e_idx);
            outgoing[from].push(e_idx);
        }

        // --- Kahn topological sort (deterministic, ascending id) ---------
        let mut indegree: Vec<usize> = incoming.iter().map(|v| v.len()).collect();
        let mut ready: std::collections::BinaryHeap<std::cmp::Reverse<usize>> = indegree
            .iter()
            .enumerate()
            .filter(|(_, &d)| d == 0)
            .map(|(i, _)| std::cmp::Reverse(i))
            .collect();
        let mut topo = Vec::with_capacity(n);
        while let Some(std::cmp::Reverse(u)) = ready.pop() {
            topo.push(u);
            for &e_idx in &outgoing[u] {
                let v = self.edges[e_idx].to.index();
                indegree[v] -= 1;
                if indegree[v] == 0 {
                    ready.push(std::cmp::Reverse(v));
                }
            }
        }
        if topo.len() != n {
            return Err(GraphError::Cycle);
        }

        // --- Levels + PDC latency propagation ----------------------------
        let mut level = vec![0_usize; n];
        let mut arrival = vec![0_usize; n];
        let mut out_latency = vec![0_usize; n];
        for &u in &topo {
            let mut lvl = 0;
            let mut arr = 0;
            for &e_idx in &incoming[u] {
                let src = self.edges[e_idx].from.index();
                lvl = lvl.max(level[src] + 1);
                arr = arr.max(out_latency[src]);
            }
            level[u] = lvl;
            arrival[u] = arr;
            out_latency[u] = arr + self.nodes[u].intrinsic_latency();
        }

        // Runtime order: sorted by (level, id) so every level is a contiguous
        // index range and all predecessors live at lower indices.
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| (level[i], i));
        let mut runtime_index = vec![0_usize; n];
        for (rt, &spec_idx) in order.iter().enumerate() {
            runtime_index[spec_idx] = rt;
        }

        let level_count = order.last().map(|&i| level[i] + 1).unwrap_or(0);
        let mut levels = Vec::with_capacity(level_count);
        let mut start = 0;
        while start < n {
            let lvl = level[order[start]];
            let mut end = start;
            while end < n && level[order[end]] == lvl {
                end += 1;
            }
            levels.push(LevelRange { start, end });
            start = end;
        }

        let mut total_compensation = 0_usize;
        let mut nodes = Vec::with_capacity(n);
        for &spec_idx in &order {
            let kind = self.nodes[spec_idx];
            let mut inputs = Vec::with_capacity(incoming[spec_idx].len());
            for &e_idx in &incoming[spec_idx] {
                let e = self.edges[e_idx];
                let src = e.from.index();
                let comp = arrival[spec_idx] - out_latency[src];
                total_compensation += comp;
                inputs.push(EdgeRuntime {
                    src: runtime_index[src],
                    port: e.port,
                    gain: e.gain,
                    compensation: DelayLine::new(ch, comp),
                });
            }
            let processor = match kind {
                NodeKind::Input { first_channel } => Processor::Input { first_channel },
                NodeKind::Gain { gain } => Processor::Gain { gain },
                NodeKind::Latency { samples } => Processor::Latency {
                    line: DelayLine::new(ch, samples),
                },
                NodeKind::SidechainVca => Processor::SidechainVca,
                NodeKind::GroupBus => Processor::GroupBus,
                NodeKind::MasterOutput => Processor::MasterOutput,
                NodeKind::Shared { index } => Processor::Shared {
                    processor: Arc::clone(&self.shared[index]),
                },
            };
            let needs_f32_in = matches!(
                kind,
                NodeKind::Gain { .. }
                    | NodeKind::Latency { .. }
                    | NodeKind::SidechainVca
                    | NodeKind::Shared { .. }
            );
            nodes.push(NodeRuntime {
                id: NodeId(spec_idx as u32),
                processor,
                inputs,
                main_in: PlanarAudioBuffer::new(ch, if needs_f32_in { max_frames } else { 0 }),
                side_in: PlanarAudioBuffer::new(
                    ch,
                    if kind.accepts_sidechain() {
                        max_frames
                    } else {
                        0
                    },
                ),
                sum64: MasterBusAccumulator64::new(
                    ch,
                    if kind.is_summing_bus() { max_frames } else { 0 },
                ),
                out: PlanarAudioBuffer::new(ch, max_frames),
            });
        }

        let max_parallelism = levels.iter().map(|l| l.end - l.start).max().unwrap_or(0);

        Ok(CompiledGraph {
            nodes,
            levels,
            master_index: runtime_index[master],
            num_channels: ch,
            max_frames,
            latency_samples: arrival[master],
            spec_to_runtime: runtime_index,
            out_latency_by_spec: out_latency,
            total_compensation_samples: total_compensation,
            max_parallelism,
        })
    }
}

/// Contiguous runtime index range of mutually independent nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelRange {
    pub start: usize,
    pub end: usize,
}

impl LevelRange {
    #[inline]
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.end == self.start
    }
}

/// Summary of a compiled graph (cheap `Copy` value for reporting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphReport {
    pub node_count: usize,
    pub level_count: usize,
    pub max_parallelism: usize,
    pub latency_samples: usize,
    pub total_compensation_samples: usize,
}

pub(crate) struct EdgeRuntime {
    src: usize,
    port: Port,
    gain: f32,
    compensation: DelayLine,
}

pub(crate) enum Processor {
    Input { first_channel: usize },
    Gain { gain: f32 },
    Latency { line: DelayLine },
    SidechainVca,
    GroupBus,
    MasterOutput,
    Shared { processor: Arc<dyn SharedProcessor> },
}

/// Fully pre-allocated runtime node.
pub(crate) struct NodeRuntime {
    #[allow(dead_code)]
    id: NodeId,
    processor: Processor,
    inputs: Vec<EdgeRuntime>,
    main_in: PlanarAudioBuffer,
    side_in: PlanarAudioBuffer,
    sum64: MasterBusAccumulator64,
    out: PlanarAudioBuffer,
}

/// Real-time I/O view for one audio block. Raw pointers so it can be shared
/// with scheduler worker threads without allocation.
#[derive(Clone, Copy)]
pub(crate) struct BlockIo {
    pub inputs: *const &'static [f32],
    pub inputs_len: usize,
    pub frames: usize,
}

impl BlockIo {
    /// # Safety
    /// `inputs` must outlive every use of the returned `BlockIo`.
    #[inline]
    pub(crate) unsafe fn new(inputs: &[&[f32]], frames: usize) -> Self {
        Self {
            inputs: inputs.as_ptr().cast::<&'static [f32]>(),
            inputs_len: inputs.len(),
            frames,
        }
    }

    #[inline]
    unsafe fn input(&self, ch: usize) -> Option<&[f32]> {
        if ch < self.inputs_len {
            Some(unsafe { *self.inputs.add(ch) })
        } else {
            None
        }
    }
}

/// Compiled, fully pre-allocated audio DAG ready for real-time execution.
pub struct CompiledGraph {
    pub(crate) nodes: Vec<NodeRuntime>,
    pub(crate) levels: Vec<LevelRange>,
    pub(crate) master_index: usize,
    num_channels: usize,
    max_frames: usize,
    latency_samples: usize,
    spec_to_runtime: Vec<usize>,
    out_latency_by_spec: Vec<usize>,
    total_compensation_samples: usize,
    max_parallelism: usize,
}

impl CompiledGraph {
    /// Total input-to-master latency after PDC (reported to the transport).
    pub fn latency_samples(&self) -> usize {
        self.latency_samples
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn num_channels(&self) -> usize {
        self.num_channels
    }

    pub fn max_frames(&self) -> usize {
        self.max_frames
    }

    pub fn levels(&self) -> &[LevelRange] {
        &self.levels
    }

    /// Latency (in samples) at the output of `id`, relative to graph inputs.
    pub fn node_output_latency(&self, id: NodeId) -> Option<usize> {
        self.out_latency_by_spec.get(id.index()).copied()
    }

    /// Runtime execution index of `id` (level-sorted order).
    pub fn runtime_index(&self, id: NodeId) -> Option<usize> {
        self.spec_to_runtime.get(id.index()).copied()
    }

    pub fn report(&self) -> GraphReport {
        GraphReport {
            node_count: self.nodes.len(),
            level_count: self.levels.len(),
            max_parallelism: self.max_parallelism,
            latency_samples: self.latency_samples,
            total_compensation_samples: self.total_compensation_samples,
        }
    }

    /// Clears every delay line (PDC and latency processors). Shared
    /// processors are left alone.
    pub fn reset(&mut self) {
        for node in &mut self.nodes {
            for e in &mut node.inputs {
                e.compensation.reset();
            }
            if let Processor::Latency { line } = &mut node.processor {
                line.reset();
            }
        }
    }

    /// Master bus output buffer (valid after the block was processed).
    #[inline]
    pub(crate) fn master_out(&self) -> &PlanarAudioBuffer {
        &self.nodes[self.master_index].out
    }
}

/// Processes a single node.
///
/// # Safety
/// * `nodes` must point to a live `[NodeRuntime]` of the compiled graph.
/// * `idx` must be in-bounds and not concurrently accessed by another thread.
/// * All predecessors of `idx` (indices `< level.start`) must be fully
///   processed for this block and must not be mutated concurrently.
#[nonblocking]
pub(crate) unsafe fn process_node(nodes: *mut NodeRuntime, idx: usize, io: &BlockIo) {
    let frames = io.frames;
    // SAFETY: caller guarantees exclusive access to `idx`.
    let node = unsafe { &mut *nodes.add(idx) };
    let NodeRuntime {
        processor,
        inputs,
        main_in,
        side_in,
        sum64,
        out,
        ..
    } = node;
    let ch_count = out.num_channels();

    match processor {
        Processor::Input { first_channel } => {
            for ch in 0..ch_count {
                let dst = out.channel_mut(ch, frames);
                // SAFETY: io.inputs outlives the block.
                match unsafe { io.input(*first_channel + ch) } {
                    Some(src) => {
                        let n = src.len().min(dst.len());
                        dst[..n].copy_from_slice(&src[..n]);
                        dst[n..].fill(0.0);
                    }
                    None => dst.fill(0.0),
                }
            }
        }
        Processor::GroupBus | Processor::MasterOutput => {
            sum64.clear(frames);
            for edge in inputs.iter_mut() {
                debug_assert_ne!(edge.src, idx);
                // SAFETY: predecessors are complete and read-only this level.
                let src = unsafe { &(*nodes.add(edge.src)).out };
                let gain = edge.gain as f64;
                for ch in 0..ch_count {
                    let s = src.channel(ch, frames);
                    let d = sum64.channel_f64_mut(ch, frames);
                    for (f, (acc, &x)) in d.iter_mut().zip(s.iter()).enumerate() {
                        let y = edge.compensation.process_sample(ch, f, x);
                        *acc += (y as f64) * gain;
                    }
                }
                edge.compensation.commit_block(frames);
            }
            for ch in 0..ch_count {
                sum64.write_to_f32(ch, out.channel_mut(ch, frames));
            }
        }
        Processor::Gain { .. }
        | Processor::Latency { .. }
        | Processor::SidechainVca
        | Processor::Shared { .. } => {
            main_in.clear(frames);
            side_in.clear(frames);
            for edge in inputs.iter_mut() {
                debug_assert_ne!(edge.src, idx);
                // SAFETY: predecessors are complete and read-only this level.
                let src = unsafe { &(*nodes.add(edge.src)).out };
                let dst = match edge.port {
                    Port::Main => &mut *main_in,
                    Port::Sidechain => &mut *side_in,
                };
                let gain = edge.gain;
                for ch in 0..ch_count {
                    let s = src.channel(ch, frames);
                    let d = dst.channel_mut(ch, frames);
                    for (f, (acc, &x)) in d.iter_mut().zip(s.iter()).enumerate() {
                        let y = edge.compensation.process_sample(ch, f, x);
                        *acc += y * gain;
                    }
                }
                edge.compensation.commit_block(frames);
            }
            match processor {
                Processor::Gain { gain } => {
                    let g = *gain;
                    for ch in 0..ch_count {
                        let s = main_in.channel(ch, frames);
                        let d = out.channel_mut(ch, frames);
                        for (o, &x) in d.iter_mut().zip(s.iter()) {
                            *o = x * g;
                        }
                    }
                }
                Processor::Latency { line } => {
                    for ch in 0..ch_count {
                        let d = out.channel_mut(ch, frames);
                        d.copy_from_slice(main_in.channel(ch, frames));
                        line.process_channel_in_place(ch, d);
                    }
                    line.commit_block(frames);
                }
                Processor::SidechainVca => {
                    for ch in 0..ch_count {
                        let m = main_in.channel(ch, frames);
                        let k = side_in.channel(ch, frames);
                        let d = out.channel_mut(ch, frames);
                        for ((o, &a), &b) in d.iter_mut().zip(m.iter()).zip(k.iter()) {
                            *o = a * b;
                        }
                    }
                }
                Processor::Shared { processor } => {
                    // SAFETY: `compile` made sure that one node runs it, and
                    // the caller of `add_shared` that no other graph does now.
                    unsafe { processor.process(main_in, side_in, out, frames) };
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> GraphConfig {
        GraphConfig {
            num_channels: 2,
            max_frames: 64,
        }
    }

    #[test]
    fn rejects_cycles_and_invalid_topologies() {
        let mut g = GraphSpec::new();
        let a = g.add_node(NodeKind::Gain { gain: 1.0 });
        let b = g.add_node(NodeKind::Gain { gain: 1.0 });
        let m = g.add_node(NodeKind::MasterOutput);
        g.connect(a, b).connect(b, a).connect(b, m);
        assert_eq!(g.compile(cfg()).err(), Some(GraphError::Cycle));

        let mut g = GraphSpec::new();
        let a = g.add_node(NodeKind::Gain { gain: 1.0 });
        g.add_node(NodeKind::MasterOutput);
        g.connect(a, a);
        assert_eq!(g.compile(cfg()).err(), Some(GraphError::SelfLoop(a)));

        let mut g = GraphSpec::new();
        g.add_node(NodeKind::Gain { gain: 1.0 });
        assert_eq!(
            g.compile(cfg()).err(),
            Some(GraphError::MissingMasterOutput)
        );

        let mut g = GraphSpec::new();
        let i = g.add_node(NodeKind::Input { first_channel: 0 });
        let b = g.add_node(NodeKind::GroupBus);
        let m = g.add_node(NodeKind::MasterOutput);
        g.connect_with(i, b, Port::Sidechain, 1.0).connect(b, m);
        assert_eq!(
            g.compile(cfg()).err(),
            Some(GraphError::SidechainNotSupported(b))
        );
    }

    #[derive(Debug, Default)]
    struct Counter(std::sync::atomic::AtomicU32);

    impl SharedProcessor for Counter {
        unsafe fn process(
            &self,
            input: &PlanarAudioBuffer,
            sidechain: &PlanarAudioBuffer,
            output: &mut PlanarAudioBuffer,
            frames: usize,
        ) {
            let n = self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) as f32;
            for ch in 0..output.num_channels() {
                let input = input.channel(ch, frames);
                let side = sidechain.channel(ch, frames);
                let output = output.channel_mut(ch, frames).iter_mut();
                for ((o, &x), &key) in output.zip(input).zip(side) {
                    *o = x + n + 10.0 * key;
                }
            }
        }
    }

    #[test]
    fn a_shared_processor_sums_its_inputs_and_outlives_a_graph() {
        let counter: Arc<dyn SharedProcessor> = Arc::new(Counter::default());
        let graph = || {
            let mut g = GraphSpec::new();
            let input = g.add_node(NodeKind::Input { first_channel: 0 });
            let slow = g.add_node(NodeKind::Latency { samples: 0 });
            // SAFETY: the graphs run one after another.
            let shared = unsafe { g.add_shared(Arc::clone(&counter)) };
            let master = g.add_node(NodeKind::MasterOutput);
            g.connect(input, slow)
                .connect(input, shared)
                .connect(slow, shared)
                .connect_with(input, shared, Port::Sidechain, 1.0)
                .connect(shared, master);
            g.compile(cfg()).unwrap()
        };
        let mut scheduler = crate::ParallelScheduler::new(crate::SchedulerConfig {
            worker_threads: 0,
            ..Default::default()
        });
        for block in 0..3 {
            // A new graph every block.
            let mut out = [[0.0_f32; 8]; 2];
            let [l, r] = &mut out;
            graph().process_with(&mut scheduler, &[&[0.5; 8], &[1.0; 8]], &mut [l, r], 8);
            assert_eq!(out, [[6.0 + block as f32; 8], [12.0 + block as f32; 8]]);
        }
    }

    #[test]
    fn a_shared_processor_cannot_be_run_by_two_nodes() {
        let mut g = GraphSpec::new();
        g.add_node(NodeKind::MasterOutput);
        let stray = g.add_node(NodeKind::Shared { index: 0 });
        assert_eq!(
            g.compile(cfg()).err(),
            Some(GraphError::InvalidSharedNode(stray))
        );
        // SAFETY: never processed.
        let second = unsafe { g.add_shared(Arc::new(Counter::default())) };
        assert_eq!(
            g.compile(cfg()).err(),
            Some(GraphError::InvalidSharedNode(second))
        );
    }

    #[test]
    fn computes_levels_and_pdc_latency() {
        let mut g = GraphSpec::new();
        let input = g.add_node(NodeKind::Input { first_channel: 0 });
        let fast = g.add_node(NodeKind::Gain { gain: 1.0 });
        let slow_a = g.add_node(NodeKind::Latency { samples: 100 });
        let slow_b = g.add_node(NodeKind::Latency { samples: 28 });
        let bus = g.add_node(NodeKind::GroupBus);
        let master = g.add_node(NodeKind::MasterOutput);
        g.connect(input, fast)
            .connect(input, slow_a)
            .connect(slow_a, slow_b)
            .connect(fast, bus)
            .connect(slow_b, bus)
            .connect(bus, master);
        let compiled = g.compile(cfg()).unwrap();
        assert_eq!(compiled.latency_samples(), 128);
        assert_eq!(compiled.node_output_latency(fast), Some(0));
        assert_eq!(compiled.node_output_latency(slow_b), Some(128));
        let report = compiled.report();
        assert_eq!(report.total_compensation_samples, 128);
        assert_eq!(report.level_count, 5);
        assert_eq!(report.max_parallelism, 2);
        // Every node's predecessors live at lower runtime indices.
        for e in g.edges() {
            assert!(compiled.runtime_index(e.from) < compiled.runtime_index(e.to));
        }
    }
}
