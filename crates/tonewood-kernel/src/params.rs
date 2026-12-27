//! Lock-free atomic parameter bank and audio-thread smoother bank.

use std::sync::atomic::{AtomicU32, Ordering};

use rtsan_standalone::nonblocking;
use tonewood_dsp::{OnePoleSmoother, SampleRate};

/// Stable numeric identifier for an engine parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct ParamId(pub u16);

/// Master bus linear gain (`1.0` = 0 dB unity).
pub const PARAM_MASTER_GAIN: ParamId = ParamId(0);
/// Inline parallel dry/wet blend (`0.0` = 100% dry, `1.0` = 100% wet).
pub const PARAM_PARALLEL_BLEND: ParamId = ParamId(1);
/// Wet path track linear gain (`1.0` = 0 dB unity).
pub const PARAM_TRACK_GAIN: ParamId = ParamId(2);

/// Default number of pre-allocated parameter slots.
pub const DEFAULT_PARAM_COUNT: usize = 64;
/// Default parameter smoothing time constant in milliseconds.
pub const DEFAULT_SMOOTHING_MS: f32 = 5.0;

/// Atomic `f32` backed by `AtomicU32` bit-casting for lock-free parameter updates.
#[derive(Debug, Default)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub fn new(value: f32) -> Self {
        Self(AtomicU32::new(value.to_bits()))
    }

    #[inline]
    #[nonblocking]
    pub fn load(&self, ordering: Ordering) -> f32 {
        f32::from_bits(self.0.load(ordering))
    }

    #[inline]
    #[nonblocking]
    pub fn store(&self, value: f32, ordering: Ordering) {
        self.0.store(value.to_bits(), ordering);
    }
}

/// Shared, pre-allocated array of atomic parameter targets.
pub struct ParameterBank {
    slots: Box<[AtomicF32]>,
}

impl ParameterBank {
    /// Allocates `count` slots initialized to `0.0`, with unity defaults for
    /// `PARAM_MASTER_GAIN`, `PARAM_PARALLEL_BLEND`, and `PARAM_TRACK_GAIN`.
    pub fn new(count: usize) -> Self {
        let len = count.max(3);
        let slots: Box<[AtomicF32]> = (0..len)
            .map(|_| AtomicF32::new(0.0))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let bank = Self { slots };
        bank.set_target(PARAM_MASTER_GAIN, 1.0);
        bank.set_target(PARAM_PARALLEL_BLEND, 1.0);
        bank.set_target(PARAM_TRACK_GAIN, 1.0);
        bank
    }

    #[inline]
    #[nonblocking]
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    #[inline]
    #[nonblocking]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Reads the target value for `id` (`0.0` if out of bounds).
    #[inline]
    #[nonblocking]
    pub fn get_target(&self, id: ParamId) -> f32 {
        self.slots
            .get(id.0 as usize)
            .map(|slot| slot.load(Ordering::Relaxed))
            .unwrap_or(0.0)
    }

    /// Writes a new target value for `id` (ignores out-of-bounds IDs).
    #[inline]
    #[nonblocking]
    pub fn set_target(&self, id: ParamId, value: f32) {
        if let Some(slot) = self.slots.get(id.0 as usize) {
            slot.store(value, Ordering::Relaxed);
        }
    }
}

/// Audio-thread-owned bank of one-pole smoothers matching a [`ParameterBank`].
pub struct ParamSmootherBank {
    smoothers: Box<[OnePoleSmoother]>,
}

impl ParamSmootherBank {
    /// Initializes every smoother directly at `bank`'s current target so unity
    /// defaults have zero startup ramp transient on sample 0.
    pub fn new(bank: &ParameterBank, smoothing_ms: f32, sample_rate: SampleRate) -> Self {
        let smoothers = (0..bank.len())
            .map(|i| {
                let init = bank.get_target(ParamId(i as u16));
                OnePoleSmoother::new(init, smoothing_ms, sample_rate)
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self { smoothers }
    }

    /// Advances parameter `id` one sample toward its target in `bank`.
    #[inline]
    #[nonblocking]
    pub fn next_smoothed(&mut self, id: ParamId, bank: &ParameterBank) -> f32 {
        let target = bank.get_target(id);
        if let Some(smoother) = self.smoothers.get_mut(id.0 as usize) {
            smoother.next_value(target)
        } else {
            target
        }
    }

    /// Snaps parameter `id`'s smoother immediately to `value`.
    #[inline]
    #[nonblocking]
    pub fn snap_param(&mut self, id: ParamId, value: f32) {
        if let Some(smoother) = self.smoothers.get_mut(id.0 as usize) {
            smoother.set_target_immediate(value);
        }
    }

    /// Updates sample rate smoothing coefficients across all parameters.
    #[nonblocking]
    pub fn update_sample_rate(&mut self, smoothing_ms: f32, sample_rate: SampleRate) {
        for smoother in self.smoothers.iter_mut() {
            smoother.set_time_ms(smoothing_ms, sample_rate);
        }
    }
}
