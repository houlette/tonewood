//! What the audio thread plays between two edits: the rings, the mix controls
//! and the compiled graph. Built off the audio thread and swapped in whole, so
//! the graph and what feeds it always agree. Rings and controls are shared
//! with the plan before, which is how unchanged sources and ramps carry on.

use std::cell::UnsafeCell;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{OnePoleSmoother, SampleRate};
use tonewood_kernel::{
    AtomicF32, CompiledGraph, GraphConfig, GraphError, GraphSpec, NodeKind, Port,
    DEFAULT_SMOOTHING_MS,
};

use crate::ring::Ring;

/// One smoothed gain.
pub(crate) struct Control {
    target: AtomicF32,
    /// Touched only by the audio thread.
    smoother: UnsafeCell<OnePoleSmoother>,
}

// SAFETY: `target` is atomic and `smoother` belongs to the one audio thread.
unsafe impl Sync for Control {}
unsafe impl Send for Control {}

impl Control {
    pub fn new(value: f32, rate: SampleRate) -> Self {
        Self {
            target: AtomicF32::new(value),
            smoother: UnsafeCell::new(OnePoleSmoother::new(value, DEFAULT_SMOOTHING_MS, rate)),
        }
    }

    pub fn set(&self, value: f32) {
        self.target.store(value, Ordering::Relaxed);
    }

    /// The gain for each of the next `out.len()` frames.
    ///
    /// # Safety
    /// Audio thread only.
    #[nonblocking]
    pub unsafe fn ramp(&self, out: &mut [f32]) {
        let target = self.target.load(Ordering::Relaxed);
        // SAFETY: the caller is the only user of the smoother.
        let smoother = unsafe { &mut *self.smoother.get() };
        for gain in out {
            *gain = smoother.next_value(target);
        }
    }

    /// Jumps to the target; for when nothing is sounding.
    ///
    /// # Safety
    /// Audio thread only.
    #[nonblocking]
    pub unsafe fn snap(&self) {
        let target = self.target.load(Ordering::Relaxed);
        // SAFETY: as in `ramp`.
        unsafe { (*self.smoother.get()).set_target_immediate(target) };
    }
}

pub(crate) struct PlanSource {
    pub ring: Arc<Ring>,
    /// The lane's blend; `None` for clips without a lane.
    pub blend: Option<Arc<Control>>,
    /// Index into the parts of the plan.
    pub part: usize,
}

/// A Band Part's fader, left and right: level, pan, mute and solo together.
pub(crate) type Strip = [Arc<Control>; 2];

pub(crate) struct Plan {
    pub sources: Vec<PlanSource>,
    pub strips: Vec<Strip>,
    pub graph: CompiledGraph,
    /// Planar graph inputs: two channels per source, then two per part
    /// carrying its fader's ramp.
    pub staging: Vec<f32>,
    /// Room for a slice per input, refilled each block without allocating.
    pub inputs: Vec<&'static [f32]>,
    pub max_frames: usize,
}

impl Plan {
    pub fn new(
        sources: Vec<PlanSource>,
        strips: Vec<Strip>,
        max_frames: usize,
    ) -> Result<Self, GraphError> {
        let mut spec = GraphSpec::new();
        let master = spec.add_node(NodeKind::MasterOutput);
        let buses: Vec<_> = (0..strips.len())
            .map(|i| {
                let bus = spec.add_node(NodeKind::GroupBus);
                let ramp = spec.add_node(NodeKind::Input {
                    first_channel: 2 * (sources.len() + i),
                });
                // The fader multiplies the part's sum by its ramp.
                let fader = spec.add_node(NodeKind::SidechainVca);
                spec.connect(bus, fader)
                    .connect_with(ramp, fader, Port::Sidechain, 1.0)
                    .connect(fader, master);
                bus
            })
            .collect();
        for (i, source) in sources.iter().enumerate() {
            let input = spec.add_node(NodeKind::Input {
                first_channel: 2 * i,
            });
            spec.connect(input, buses[source.part]);
        }
        let graph = spec.compile(GraphConfig {
            num_channels: 2,
            max_frames,
        })?;
        let channels = 2 * (sources.len() + strips.len());
        Ok(Self {
            sources,
            strips,
            graph,
            staging: vec![0.0; channels * max_frames],
            inputs: Vec::with_capacity(channels),
            max_frames,
        })
    }
}
