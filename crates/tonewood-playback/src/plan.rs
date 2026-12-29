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
    AtomicF32, CompiledGraph, GraphConfig, GraphError, GraphSpec, NodeKind, Port, SharedProcessor,
    DEFAULT_SMOOTHING_MS,
};

use crate::carve::SharedCarve;
use crate::ring::Ring;
use crate::room::SharedRoom;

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

/// A Band Part's fader, with level, pan, mute, solo and distance together:
/// left and right of its direct sound, then of what it sends to the room.
pub(crate) type Strip = [Arc<Control>; STRIP];
pub(crate) const STRIP: usize = 4;

/// Where the sound that room is made for comes from: before that part's own
/// carves and fader, so parts may make room for each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tap {
    /// Index into the sources of the plan.
    Source(usize),
    /// Index into the parts of the plan.
    Part(usize),
    /// It has nothing to play.
    Silent,
}

pub(crate) struct PlanCarve {
    pub carve: Arc<SharedCarve>,
    /// Index into the parts of the plan: the one that is carved.
    pub part: usize,
    pub tap: Tap,
}

pub(crate) struct Plan {
    pub sources: Vec<PlanSource>,
    pub strips: Vec<Strip>,
    pub carves: Vec<Arc<SharedCarve>>,
    pub graph: CompiledGraph,
    /// Planar graph inputs: two channels per source, then [`STRIP`] per part
    /// carrying its fader's ramps.
    pub staging: Vec<f32>,
    /// Room for a slice per input, refilled each block without allocating.
    pub inputs: Vec<&'static [f32]>,
    pub max_frames: usize,
}

impl Plan {
    pub fn new(
        sources: Vec<PlanSource>,
        strips: Vec<Strip>,
        carves: Vec<PlanCarve>,
        room: &Arc<SharedRoom>,
        max_frames: usize,
    ) -> Result<Self, GraphError> {
        let mut spec = GraphSpec::new();
        let master = spec.add_node(NodeKind::MasterOutput);
        // SAFETY: once in this graph, and a player's plans are only ever
        // processed by its one audio half, one at a time.
        let studio = unsafe { spec.add_shared(Arc::clone(room) as Arc<dyn SharedProcessor>) };
        spec.connect(studio, master);
        let buses: Vec<_> = (0..strips.len())
            .map(|_| spec.add_node(NodeKind::GroupBus))
            .collect();
        let inputs: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(i, source)| {
                let input = spec.add_node(NodeKind::Input {
                    first_channel: 2 * i,
                });
                spec.connect(input, buses[source.part]);
                input
            })
            .collect();
        // Each part's sound after its carves, one after another.
        let mut carved = buses.clone();
        for c in &carves {
            // SAFETY: as for the room; each carve is in the list once.
            let node = unsafe { spec.add_shared(Arc::clone(&c.carve) as Arc<dyn SharedProcessor>) };
            spec.connect(carved[c.part], node);
            match c.tap {
                Tap::Source(i) => {
                    spec.connect_with(inputs[i], node, Port::Sidechain, 1.0);
                }
                Tap::Part(i) => {
                    spec.connect_with(buses[i], node, Port::Sidechain, 1.0);
                }
                Tap::Silent => {}
            }
            carved[c.part] = node;
        }
        for (i, sound) in carved.into_iter().enumerate() {
            for (pair, to) in [master, studio].into_iter().enumerate() {
                let ramp = spec.add_node(NodeKind::Input {
                    first_channel: 2 * sources.len() + STRIP * i + 2 * pair,
                });
                // Multiplies the part's sum by the ramp.
                let fader = spec.add_node(NodeKind::SidechainVca);
                spec.connect(sound, fader)
                    .connect_with(ramp, fader, Port::Sidechain, 1.0)
                    .connect(fader, to);
            }
        }
        let graph = spec.compile(GraphConfig {
            num_channels: 2,
            max_frames,
        })?;
        let channels = 2 * sources.len() + STRIP * strips.len();
        Ok(Self {
            sources,
            strips,
            carves: carves.into_iter().map(|c| c.carve).collect(),
            graph,
            staging: vec![0.0; channels * max_frames],
            inputs: Vec::with_capacity(channels),
            max_frames,
        })
    }
}
