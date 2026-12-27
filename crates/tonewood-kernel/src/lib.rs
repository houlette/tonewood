//! Real-time audio kernel primitives for Tonewood:
//! - Cache-line-padded lock-free SPSC and bounded MPSC command queues
//! - Shared atomic parameter bank with per-sample denormal-safe smoothing
//! - Zero-allocation `KernelEngine::process_block` guarded by `#[nonblocking]`
//! - Thread-local `CountingAllocator` for zero-allocation test gates

pub mod alloc_guard;
pub mod cache_padded;
pub mod engine;
pub mod params;
pub mod queue;

pub use alloc_guard::{assert_zero_allocations, count_allocations, AllocStats, CountingAllocator};
pub use cache_padded::CachePadded;
pub use engine::{
    build_engine, EngineCommand, EngineConfig, KernelController, KernelEngine, MeterSnapshot,
    DEFAULT_COMMAND_QUEUE_CAPACITY, DEFAULT_MAX_CHANNELS, DEFAULT_METER_QUEUE_CAPACITY,
};
pub use params::{
    AtomicF32, ParamId, ParamSmootherBank, ParameterBank, DEFAULT_PARAM_COUNT,
    DEFAULT_SMOOTHING_MS, PARAM_MASTER_GAIN, PARAM_PARALLEL_BLEND, PARAM_TRACK_GAIN,
};
pub use queue::{
    mpsc_channel, spsc_channel, MpscConsumer, MpscProducer, SpscConsumer, SpscProducer,
};
