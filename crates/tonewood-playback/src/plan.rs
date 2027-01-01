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

use crate::automation::{SongFade, StripCurves};
use crate::carve::SharedCarve;
use crate::effects::{Chain, Late};
use crate::envelope::Envelope;
use crate::looped::Loop;
use crate::ring::Ring;
use crate::room::SharedRoom;
use crate::schedule::SourceKey;

/// Something that changes over the song, with a number no other edit's has.
/// Kept as long as an edit leaves it alone.
#[derive(Debug)]
pub(crate) struct Moving<T> {
    /// Never 0.
    pub revision: u64,
    pub curve: T,
}

/// One gain: either smoothed towards a target, or following the song.
pub(crate) struct Control {
    target: AtomicF32,
    /// Touched only by the audio thread.
    state: UnsafeCell<ControlState>,
}

struct ControlState {
    smoother: OnePoleSmoother,
    /// The [`Moving`] it follows, 0 for the target.
    revision: u64,
    /// What is left of the way from where an edit found it.
    glide: OnePoleSmoother,
}

// SAFETY: `target` is atomic and `state` belongs to the one audio thread.
unsafe impl Sync for Control {}
unsafe impl Send for Control {}

impl Control {
    /// Starts settled at `value`, or on what the song has under `revision`.
    pub fn new(value: f32, revision: u64, rate: SampleRate) -> Self {
        Self {
            target: AtomicF32::new(value),
            state: UnsafeCell::new(ControlState {
                smoother: OnePoleSmoother::new(value, DEFAULT_SMOOTHING_MS, rate),
                revision,
                glide: OnePoleSmoother::new(0.0, DEFAULT_SMOOTHING_MS, rate),
            }),
        }
    }

    pub fn set(&self, value: f32) {
        self.target.store(value, Ordering::Relaxed);
    }

    /// Whether it is 1 and staying there.
    ///
    /// # Safety
    /// Audio thread only.
    #[nonblocking]
    pub unsafe fn is_unity(&self) -> bool {
        // SAFETY: as the caller promises.
        self.target.load(Ordering::Relaxed) == 1.0 && unsafe { self.is_idle_at(1.0) }
    }

    /// The gain for each of the next `out.len()` frames.
    ///
    /// # Safety
    /// Audio thread only.
    #[nonblocking]
    pub unsafe fn ramp(&self, out: &mut [f32]) {
        let target = self.target.load(Ordering::Relaxed);
        // SAFETY: the caller is the only user of the state.
        let state = unsafe { &mut *self.state.get() };
        state.revision = 0;
        for gain in out {
            *gain = state.smoother.next_value(target);
        }
    }

    /// Whether it is settled at `value` and following nothing.
    ///
    /// # Safety
    /// Audio thread only.
    #[nonblocking]
    pub unsafe fn is_idle_at(&self, value: f32) -> bool {
        // SAFETY: as in `ramp`.
        let state = unsafe { &*self.state.get() };
        state.revision == 0 && state.smoother.current() == value
    }

    /// Takes over the gains the song has for the next `gains.len()` frames, from
    /// `revision`. They are left exactly as they are, but for a short glide
    /// from where the gain was after an edit has changed them.
    ///
    /// # Safety
    /// Audio thread only.
    #[nonblocking]
    pub unsafe fn follow(&self, revision: u64, gains: &mut [f32]) {
        let (Some(&first), Some(&last)) = (gains.first(), gains.last()) else {
            return;
        };
        // SAFETY: as in `ramp`.
        let state = unsafe { &mut *self.state.get() };
        if state.revision != revision {
            state.revision = revision;
            let away = state.smoother.current() - first;
            state.glide.set_target_immediate(away);
        }
        let mut now = last;
        if state.glide.current() != 0.0 {
            for gain in gains {
                *gain += state.glide.next_value(0.0);
                now = *gain;
            }
        }
        state.smoother.set_target_immediate(now);
    }

    /// Jumps to the target, or to what the song has under `revision`; for when
    /// nothing is sounding.
    ///
    /// # Safety
    /// Audio thread only.
    #[nonblocking]
    pub unsafe fn snap(&self, revision: u64) {
        let target = self.target.load(Ordering::Relaxed);
        // SAFETY: as in `ramp`.
        let state = unsafe { &mut *self.state.get() };
        state.smoother.set_target_immediate(target);
        state.glide.set_target_immediate(0.0);
        state.revision = revision;
    }
}

impl<T> Moving<T> {
    /// The number of `moving`, 0 for something that stays put.
    pub fn revision(moving: Option<&Arc<Self>>) -> u64 {
        moving.map_or(0, |m| m.revision)
    }
}

pub(crate) struct PlanSource {
    pub key: SourceKey,
    pub ring: Arc<Ring>,
    /// Whether an instrument plays in it. If so it is faded over to what an
    /// edit makes of it, as a change of its sound can come in mid-note.
    pub notes: bool,
    /// The lane's blend; `None` for clips without a lane.
    pub blend: Option<Arc<Control>>,
    /// Set if the blend changes over the song.
    pub blend_curve: Option<Arc<Moving<Envelope>>>,
    /// The lane's pan, and what it steps back by while another is recorded:
    /// gains of left and right on top of the blend. `None` as for `blend`.
    pub sides: Option<Sides>,
    pub looped: Option<Loop>,
    /// Index into the parts of the plan.
    pub part: usize,
    /// The lane's effects, before its blend.
    pub chain: Option<Arc<Chain>>,
}

/// Left and right.
pub(crate) type Sides = [Arc<Control>; 2];

/// A Band Part's fader, with level, pan, mute, solo and distance together:
/// left and right of its direct sound, then of what it sends to the room.
pub(crate) type Strip = [Arc<Control>; STRIP];
pub(crate) const STRIP: usize = 4;

pub(crate) struct PlanStrip {
    pub controls: Strip,
    /// Set if any of it changes over the song.
    pub curves: Option<Arc<Moving<StripCurves>>>,
    /// The part's effects, before its carves and fader.
    pub chain: Option<Arc<Chain>>,
    /// Whether its fader leads anywhere; false while another part's stem is
    /// played. It can still be the key that room is made for.
    pub in_mix: bool,
}

/// Where the sound that room is made for comes from: after its effects, but
/// before that part's own carves and fader, so parts may make room for each
/// other.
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
    /// Set if the sound it listens to is of a part the song silences at times:
    /// nobody makes room for what is not heard.
    pub heard: Option<Arc<Moving<StripCurves>>>,
    /// Set for a lane of a part whose effects work late.
    pub late: Option<Arc<Late>>,
}

pub(crate) struct Plan {
    pub sources: Vec<PlanSource>,
    pub strips: Vec<PlanStrip>,
    pub carves: Vec<Arc<SharedCarve>>,
    pub lates: Vec<Arc<Late>>,
    /// Each [`PlanCarve::heard`] there is.
    pub heard: Vec<Arc<Moving<StripCurves>>>,
    /// The song fade-out, if playback applies it.
    pub fade: Option<Moving<SongFade>>,
    pub graph: CompiledGraph,
    /// Planar graph inputs: two channels per source, then [`STRIP`] per part
    /// carrying its fader's ramps, then two per source with effects,
    /// for its blend and pan, then two alike per entry of `heard`.
    pub staging: Vec<f32>,
    /// Room for a slice per input, refilled each block without allocating.
    pub inputs: Vec<&'static [f32]>,
    pub max_frames: usize,
}

/// The first channel of the faders' ramps, of the blends' and of `heard`.
fn sections(sources: &[PlanSource], strips: &[PlanStrip]) -> [usize; 3] {
    let faders = 2 * sources.len();
    let blends = faders + STRIP * strips.len();
    let chained = sources.iter().filter(|s| s.chain.is_some()).count();
    [faders, blends, blends + 2 * chained]
}

impl Plan {
    /// Every chain of effects.
    #[nonblocking]
    pub fn chains(&self) -> impl Iterator<Item = &Chain> {
        let lanes = self.sources.iter().filter_map(|s| s.chain.as_deref());
        lanes.chain(self.strips.iter().filter_map(|s| s.chain.as_deref()))
    }

    /// The first channel of `staging` with faders' ramps, with blends' and with
    /// `heard`.
    pub fn sections(&self) -> [usize; 3] {
        sections(&self.sources, &self.strips)
    }

    pub fn new(
        sources: Vec<PlanSource>,
        strips: Vec<PlanStrip>,
        carves: Vec<PlanCarve>,
        fade: Option<Moving<SongFade>>,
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
        let [_, mut ramps, after_ramps] = sections(&sources, &strips);
        let inputs: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(i, source)| {
                let mut sound = spec.add_node(NodeKind::Input {
                    first_channel: 2 * i,
                });
                if let Some(chain) = &source.chain {
                    // SAFETY: as for the room; a chain is made for one plan and
                    // one place in it, and an effect is in one chain of a plan.
                    let node = unsafe { spec.add_shared(Arc::clone(chain) as Arc<_>) };
                    let ramp = spec.add_node(NodeKind::Input {
                        first_channel: ramps,
                    });
                    ramps += 2;
                    let blend = spec.add_node(NodeKind::SidechainVca);
                    spec.connect(sound, node).connect(node, blend).connect_with(
                        ramp,
                        blend,
                        Port::Sidechain,
                        1.0,
                    );
                    sound = blend;
                }
                spec.connect(sound, buses[source.part]);
                sound
            })
            .collect();
        // Each part's sound after its effects, and then after its carves, one
        // after another.
        let sounds: Vec<_> = buses
            .iter()
            .zip(&strips)
            .map(|(&bus, strip)| match &strip.chain {
                Some(chain) => {
                    // SAFETY: as above.
                    let node = unsafe { spec.add_shared(Arc::clone(chain) as Arc<_>) };
                    spec.connect(bus, node);
                    node
                }
                None => bus,
            })
            .collect();
        let mut carved = sounds.clone();
        let mut lates = Vec::new();
        let mut heard = Vec::new();
        for c in &carves {
            // SAFETY: as for the room; each carve is in the list once.
            let node = unsafe { spec.add_shared(Arc::clone(&c.carve) as Arc<dyn SharedProcessor>) };
            spec.connect(carved[c.part], node);
            let key = match c.tap {
                Tap::Source(i) => Some(inputs[i]),
                Tap::Part(i) => Some(sounds[i]),
                Tap::Silent => None,
            };
            let key = match (key, &c.late) {
                (Some(key), Some(late)) => {
                    // SAFETY: as for the room; each is in the list once.
                    let node = unsafe { spec.add_shared(Arc::clone(late) as Arc<_>) };
                    lates.push(Arc::clone(late));
                    spec.connect(key, node);
                    Some(node)
                }
                (key, _) => key,
            };
            match (key, &c.heard) {
                (Some(key), Some(curves)) => {
                    let ramp = spec.add_node(NodeKind::Input {
                        first_channel: after_ramps + 2 * heard.len(),
                    });
                    heard.push(Arc::clone(curves));
                    let gate = spec.add_node(NodeKind::SidechainVca);
                    spec.connect(key, gate)
                        .connect_with(ramp, gate, Port::Sidechain, 1.0)
                        .connect_with(gate, node, Port::Sidechain, 1.0);
                }
                (Some(key), None) => {
                    spec.connect_with(key, node, Port::Sidechain, 1.0);
                }
                (None, _) => {}
            }
            carved[c.part] = node;
        }
        for (i, sound) in carved.into_iter().enumerate() {
            if !strips[i].in_mix {
                continue;
            }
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
        let channels = after_ramps + 2 * heard.len();
        Ok(Self {
            sources,
            strips,
            carves: carves.into_iter().map(|c| c.carve).collect(),
            lates,
            heard,
            fade,
            graph,
            staging: vec![0.0; channels * max_frames],
            inputs: Vec::with_capacity(channels),
            max_frames,
        })
    }
}
