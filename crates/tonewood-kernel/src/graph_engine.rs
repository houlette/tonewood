//! Graph-based real-time engine: RCU-swapped [`CompiledGraph`] executed by the
//! lock-free [`ParallelScheduler`] (Spec Sections 2.1, 3 and 9.1.3).

use rtsan_standalone::nonblocking;
use tonewood_dsp::SampleRate;

use crate::graph::{BlockIo, CompiledGraph, GraphConfig, GraphError, GraphReport, GraphSpec};
use crate::rcu::{swap_channel, SwapPublisher, SwapReceiver, DEFAULT_SWAP_CAPACITY};
use crate::scheduler::{ParallelScheduler, SchedulerConfig, WorkgroupHandle};

/// Construction parameters for [`build_graph_engine`].
#[derive(Debug, Clone, Copy)]
pub struct GraphEngineConfig {
    pub sample_rate: SampleRate,
    pub num_channels: usize,
    pub max_frames: usize,
    /// Extra DSP worker threads (the audio thread always participates).
    pub worker_threads: usize,
    /// Optional macOS CoreAudio IO workgroup for the workers to join.
    pub workgroup: Option<WorkgroupHandle>,
    /// Maximum compiled graphs in flight between UI and audio threads.
    pub swap_capacity: usize,
}

impl Default for GraphEngineConfig {
    fn default() -> Self {
        Self {
            sample_rate: SampleRate::Hz48000,
            num_channels: 2,
            max_frames: 512,
            worker_threads: 0,
            workgroup: None,
            swap_capacity: DEFAULT_SWAP_CAPACITY,
        }
    }
}

impl GraphEngineConfig {
    pub fn graph_config(&self) -> GraphConfig {
        GraphConfig {
            num_channels: self.num_channels.max(1),
            max_frames: self.max_frames.max(1),
        }
    }
}

/// Error returned by [`GraphController::publish`].
#[derive(Debug)]
pub enum GraphPublishError {
    Compile(GraphError),
    /// Too many graphs still in flight; retry after the audio thread has
    /// processed a block.
    Backpressure,
}

impl std::fmt::Display for GraphPublishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphPublishError::Compile(e) => write!(f, "graph compile error: {e}"),
            GraphPublishError::Backpressure => write!(f, "graph swap queue is full"),
        }
    }
}

impl std::error::Error for GraphPublishError {}

/// Audio-thread-owned graph engine.
pub struct GraphEngine {
    config: GraphEngineConfig,
    graph: Box<CompiledGraph>,
    swaps: SwapReceiver<CompiledGraph>,
    scheduler: ParallelScheduler,
    swaps_applied: u64,
    blocks_processed: u64,
}

/// Non-real-time handle that compiles and publishes new graphs.
pub struct GraphController {
    config: GraphEngineConfig,
    publisher: SwapPublisher<CompiledGraph>,
}

/// Compiles `initial`, spawns the scheduler workers and returns the split
/// `(audio_thread_engine, control_handle)` pair.
pub fn build_graph_engine(
    config: GraphEngineConfig,
    initial: &GraphSpec,
) -> Result<(GraphEngine, GraphController), GraphError> {
    let graph = Box::new(initial.compile(config.graph_config())?);
    let (publisher, swaps) = swap_channel(config.swap_capacity);
    let scheduler = ParallelScheduler::new(SchedulerConfig {
        worker_threads: config.worker_threads,
        workgroup: config.workgroup,
        ..SchedulerConfig::default()
    });
    Ok((
        GraphEngine {
            config,
            graph,
            swaps,
            scheduler,
            swaps_applied: 0,
            blocks_processed: 0,
        },
        GraphController { config, publisher },
    ))
}

impl GraphController {
    /// Compiles `spec` off the audio thread and publishes it for an atomic
    /// pointer swap at the start of the next audio block.
    pub fn publish(&mut self, spec: &GraphSpec) -> Result<GraphReport, GraphPublishError> {
        let compiled = spec
            .compile(self.config.graph_config())
            .map_err(GraphPublishError::Compile)?;
        let report = compiled.report();
        self.publisher
            .publish(compiled)
            .map_err(|_| GraphPublishError::Backpressure)?;
        Ok(report)
    }

    /// Frees graphs retired by the audio thread. Returns how many were freed.
    pub fn collect_garbage(&mut self) -> usize {
        self.publisher.collect_garbage()
    }

    pub fn graphs_in_flight(&self) -> usize {
        self.publisher.in_flight()
    }

    pub fn graphs_retired_total(&self) -> u64 {
        self.publisher.retired_total()
    }
}

impl GraphEngine {
    pub fn config(&self) -> GraphEngineConfig {
        self.config
    }

    /// Report for the graph currently installed on the audio thread.
    pub fn current_report(&self) -> GraphReport {
        self.graph.report()
    }

    /// Current input-to-output latency after PDC.
    #[nonblocking]
    pub fn latency_samples(&self) -> usize {
        self.graph.latency_samples()
    }

    pub fn swaps_applied(&self) -> u64 {
        self.swaps_applied
    }

    pub fn blocks_processed(&self) -> u64 {
        self.blocks_processed
    }

    pub fn scheduler(&self) -> &ParallelScheduler {
        &self.scheduler
    }

    /// Clears all PDC / latency delay memory of the current graph.
    pub fn reset(&mut self) {
        self.graph.reset();
    }

    /// Real-time audio callback entry point: zero allocation, zero locks,
    /// zero syscalls (RTSan-guarded).
    #[nonblocking]
    pub fn process_block(
        &mut self,
        inputs: &[&[f32]],
        outputs: &mut [&mut [f32]],
        num_frames: usize,
    ) {
        self.swaps_applied += self.swaps.take_latest(&mut self.graph) as u64;

        self.graph
            .process_with(&mut self.scheduler, inputs, outputs, num_frames);
        self.blocks_processed += 1;
    }
}

impl CompiledGraph {
    /// Runs one block on `scheduler`, for an owner that swaps the graph
    /// itself, together with whatever feeds it. At most
    /// [`CompiledGraph::max_frames`] frames are processed; outputs past the
    /// graph's channels are silenced.
    #[nonblocking]
    pub fn process_with(
        &mut self,
        scheduler: &mut ParallelScheduler,
        inputs: &[&[f32]],
        outputs: &mut [&mut [f32]],
        num_frames: usize,
    ) {
        let frames = num_frames.min(self.max_frames());
        // SAFETY: `inputs` outlives every use of `io` within this call.
        let io = unsafe { BlockIo::new(inputs, frames) };
        let nodes = self.nodes.as_mut_ptr();
        for level in self.levels.iter() {
            // SAFETY: levels are contiguous, topologically ordered ranges and
            // `nodes` stays alive and unmoved for the whole block.
            unsafe { scheduler.run_level(nodes, level.start, level.end, &io) };
        }

        let master = self.master_out();
        let ch_count = self.num_channels();
        for (ch, dst) in outputs.iter_mut().enumerate() {
            let n = dst.len().min(frames);
            if ch < ch_count {
                dst[..n].copy_from_slice(&master.channel(ch, frames)[..n]);
            } else {
                dst[..n].fill(0.0);
            }
        }
    }
}
