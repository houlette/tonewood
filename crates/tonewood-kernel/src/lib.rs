//! Real-time audio kernel primitives for Tonewood:
//! - Cache-line-padded lock-free SPSC and bounded MPSC command queues
//! - Shared atomic parameter bank with per-sample denormal-safe smoothing
//! - Zero-allocation `KernelEngine::process_block` guarded by `#[nonblocking]`
//! - Thread-local `CountingAllocator` for zero-allocation test gates
//! - Dynamic audio DAG with automatic sample-accurate PDC (`graph`)
//! - Lock-free RCU pointer swapping of compiled graphs (`rcu`)
//! - Level-parallel real-time scheduler with macOS AudioWorkgroup join (`scheduler`)
//! - Direct-from-disk SSD streaming with underrun telemetry (`streaming`)
//! - Real-time 24-bit / 32f Broadcast WAV capture (`capture`)
//! - The last two minutes of the inputs, always kept (`retrospective`)
//! - Monitor Feedback Safety Latch and headphone cue (`monitor`)
//! - Handing audio to a spectrum analyzer off the audio thread (`spectrum`)
//! - Persistent user-named I/O aliases (`aliases`)
//! - MIDI parsing and sample-accurate multi-port merging (`midi`)
//! - The hardware session: one audio callback and its controller (`session`)
//! - Raising the open file limit for streaming (`open_files`)
//! - A lock-free single-writer value for tear-free readback (`seqlock`)

pub mod aliases;
pub mod alloc_guard;
pub mod cache_padded;
pub mod capture;
pub mod engine;
pub mod graph;
pub mod graph_engine;
pub mod midi;
pub mod monitor;
pub mod open_files;
pub mod params;
pub mod queue;
pub mod rcu;
pub mod retrospective;
pub mod sample_ring;
pub mod scheduler;
pub mod seqlock;
pub mod session;
pub mod spectrum;
pub mod streaming;

pub use aliases::{
    AliasError, InputAlias, IoAliases, OutputAlias, MOTU_ULTRALITE_MK3_INPUTS,
    MOTU_ULTRALITE_MK3_OUTPUTS,
};
pub use alloc_guard::{assert_zero_allocations, count_allocations, AllocStats, CountingAllocator};
pub use cache_padded::CachePadded;
pub use capture::{
    capture_channel, CaptureConfig, CaptureStatus, CaptureTap, CaptureTelemetry, CaptureWriter,
};
pub use engine::{
    build_engine, EngineCommand, EngineConfig, KernelController, KernelEngine, MeterSnapshot,
    DEFAULT_COMMAND_QUEUE_CAPACITY, DEFAULT_MAX_CHANNELS, DEFAULT_METER_QUEUE_CAPACITY,
};
pub use graph::{
    CompiledGraph, Edge, GraphConfig, GraphError, GraphReport, GraphSpec, LevelRange, NodeId,
    NodeKind, Port, SharedProcessor, MAX_GRAPH_NODES,
};
pub use graph_engine::{
    build_graph_engine, GraphController, GraphEngine, GraphEngineConfig, GraphPublishError,
};
pub use midi::{
    decode_ump_word, for_each_event_packet, midi_input, BlockMidiEvent, ClockAnchor, HostClock,
    MidiEvent, MidiMerger, MidiMessage, MidiPortInput, MidiStreamParser, PortAction, PortId,
    PortRegistry, PortResetHandle, SourceId, SourceInfo, UmpDecoder, DEFAULT_BLOCK_EVENTS,
    MAX_MIDI_PORTS,
};
pub use monitor::{
    build_monitor, InputKind, InputState, LatchReason, MonitorBlock, MonitorConfig,
    MonitorController, MonitorEngine, MonitorError, MonitorProbe, MonitorSettings, MonitorStatus,
    MonitoringMode, OutputRole, HEADPHONE_CEILING, MAX_MONITOR_CHANNELS, MAX_PROBE_LEVEL,
};
pub use params::{
    AtomicF32, ParamId, ParamSmootherBank, ParameterBank, DEFAULT_PARAM_COUNT,
    DEFAULT_SMOOTHING_MS, PARAM_MASTER_GAIN, PARAM_PARALLEL_BLEND, PARAM_TRACK_GAIN,
};
pub use queue::{
    mpsc_channel, spsc_channel, MpscConsumer, MpscProducer, SpscConsumer, SpscProducer,
};
pub use rcu::{swap_channel, SwapPublisher, SwapReceiver, DEFAULT_SWAP_CAPACITY};
pub use retrospective::{
    retrospective, CapturedKey, CapturedMidi, Played, Retrospective, RetrospectiveConfig,
    RetrospectiveReader, RetrospectiveTap, Span, RESET_CONTROLLERS, RETROSPECTIVE_SECONDS,
};
pub use sample_ring::{sample_ring, SampleRingConsumer, SampleRingProducer};
pub use scheduler::{ParallelScheduler, SchedulerConfig, WorkgroupHandle};
pub use seqlock::SeqCell;
pub use spectrum::{spectrum_tap, SpectrumReader, SpectrumTap};
pub use streaming::{
    open_stream, DiskStreamer, DiskThread, DiskVoice, StreamConfig, StreamError, StreamTelemetry,
    StreamTelemetryHandle, StreamVoice, DEFAULT_MAX_OPEN_FILES, MAX_PRELOAD_BYTES,
    MIN_PRELOAD_BYTES, STREAMING_MEMORY_BUDGET_BYTES,
};
