//! Live monitoring: the Monitor Feedback Safety Latch and the performer's
//! headphone cue (Spec Sections 2.2, 2.3 and 3).
//!
//! [`MonitorEngine`] turns one block of raw inputs, the stereo playback bus and
//! the mono click into device outputs. It only reads its inputs, so capture
//! ([`crate::CaptureTap`]) records exactly what arrived, never the cue mix or
//! the Comfort Reverb.
//!
//! # Signal flow
//!
//! * **Headphone outputs:** `me_gain * (dry Me + reverb) + band_gain *
//!   (playback + click + section cues)`, where "Me" is the sum of the monitored inputs and the
//!   gains come from the "More Me <-> More Band" tilt. A stereo-linked
//!   zero-latency peak limiter holds this mix at or below
//!   [`HEADPHONE_CEILING`] (-1 dBFS sample peak); below it, the mix is
//!   untouched.
//! * **Every other output** (Mains, Other, Unknown): playback + click (per
//!   [`ClickRouting`]) + monitored Instrument/Line/Digital inputs (software mode), then the
//!   safety latch. Mic and Unknown inputs are never routed here, armed or not.
//!
//! Successive outputs of the same group take left, right, left, right... in
//! channel order.
//!
//! The playback bus must not carry live input: the engine cannot tell it from
//! recorded material, and only the latch would stand between it and speakers.
//!
//! # Safety latch
//!
//! Engaged while any record-armed input is Mic or Unknown, and until the first
//! configuration arrives. It fades non-headphone outputs to exactly `0.0` in
//! under 5 ms, and after the condition clears stays silent for 250 ms before
//! fading back over 20 ms (start-up included). Before the first configuration
//! every output is silent, because no output is known to be headphones.
//!
//! # What software cannot mute: hardware direct monitoring
//!
//! **CueMix direct monitoring is mixed inside the MOTU interface and never
//! passes through this engine. If CueMix routes a microphone to the main
//! outputs, the latch cannot stop the feedback.** When the engine is told
//! hardware direct monitoring is on ([`MonitoringMode::HardwareDirect`]) and a
//! Mic or Unknown input is armed, [`MonitorStatus::hardware_direct_mic_risk`]
//! is set so the UI can warn. The engine knows only the mode it is given; it
//! does not read the interface's CueMix settings.
//!
//! # Test signal
//!
//! [`MonitorEngine::process_with_probe`] replaces the mix of chosen outputs
//! with a test signal (channel identification, latency ping). It is clamped to
//! [`MAX_PROBE_LEVEL`] and non-headphone outputs still pass the latch.
//!
//! # Threads
//!
//! [`MonitorController`] publishes the whole configuration and arm state as one
//! snapshot over the RCU channel; the engine picks up the newest one at the
//! start of the next block. If it cannot be queued the caller gets
//! [`MonitorError::Busy`] and nothing changes.

mod latch;
mod limiter;

use std::fmt;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{tilt_gains, ClickRouting, ComfortReverb, OnePoleSmoother, SampleRate};

use crate::aliases::IoAliases;
use crate::params::AtomicF32;
use crate::rcu::{swap_channel, SwapPublisher, SwapReceiver, DEFAULT_SWAP_CAPACITY};
use latch::Latch;
use limiter::Limiter;
pub use limiter::HEADPHONE_CEILING;

/// Most input or output channels a monitor engine handles.
pub const MAX_MONITOR_CHANNELS: usize = 64;

/// Time constant of every monitor gain change.
const SMOOTHING_MS: f32 = 5.0;

/// Hard ceiling of the test signal (-20 dBFS).
pub const MAX_PROBE_LEVEL: f32 = 0.1;

/// What is plugged into an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputKind {
    Mic,
    Instrument,
    Line,
    Digital,
    /// Not confirmed by the user; treated like a microphone.
    #[default]
    Unknown,
}

impl InputKind {
    /// Whether this input could be picking up the speakers.
    #[inline]
    #[nonblocking]
    pub fn can_feed_back(self) -> bool {
        matches!(self, InputKind::Mic | InputKind::Unknown)
    }
}

/// Where an output goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputRole {
    Mains,
    /// The only role the safety latch leaves alone.
    Headphones,
    Other,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MonitoringMode {
    /// The engine provides the dry "Me" signal.
    #[default]
    Software,
    /// The interface (CueMix) provides dry monitoring, so the engine omits the
    /// dry signal and adds only the Comfort Reverb. The tilt cannot turn down
    /// what the interface mixes itself.
    HardwareDirect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputState {
    pub kind: InputKind,
    /// Record-armed.
    pub armed: bool,
    /// Part of "Me" (software monitored).
    pub monitored: bool,
}

/// Configuration and arm state, applied atomically.
#[derive(Debug, Clone, PartialEq)]
pub struct MonitorSettings {
    pub inputs: Vec<InputState>,
    pub outputs: Vec<OutputRole>,
    pub mode: MonitoringMode,
    pub click: ClickRouting,
}

impl MonitorSettings {
    /// Kinds and roles of `device_uid`'s channels from the alias table, with
    /// nothing armed or monitored.
    pub fn from_aliases(
        aliases: &IoAliases,
        device_uid: &str,
        num_inputs: usize,
        num_outputs: usize,
    ) -> Self {
        let mut settings = Self::new(num_inputs, num_outputs);
        for (ch, input) in (0..).zip(settings.inputs.iter_mut()) {
            input.kind = aliases.input_kind(device_uid, ch);
        }
        for (ch, role) in (0..).zip(settings.outputs.iter_mut()) {
            *role = aliases.output_role(device_uid, ch);
        }
        settings
    }

    /// All channels Unknown, nothing armed or monitored.
    pub fn new(num_inputs: usize, num_outputs: usize) -> Self {
        Self {
            inputs: vec![InputState::default(); num_inputs],
            outputs: vec![OutputRole::Unknown; num_outputs],
            mode: MonitoringMode::default(),
            click: ClickRouting::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorError {
    /// The audio thread has not taken earlier updates; nothing was changed.
    Busy,
    /// [`MonitorController::configure`] has not succeeded yet.
    NotConfigured,
    ChannelOutOfRange,
    /// The settings don't match the engine's channel counts.
    ChannelCountMismatch,
    /// A click gain is negative or not finite.
    InvalidClickGain,
}

impl fmt::Display for MonitorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MonitorError::Busy => "monitor update queue is full",
            MonitorError::NotConfigured => "monitoring is not configured",
            MonitorError::ChannelOutOfRange => "channel out of range",
            MonitorError::ChannelCountMismatch => "channel count does not match the engine",
            MonitorError::InvalidClickGain => "click gain must be finite and not negative",
        })
    }
}

impl std::error::Error for MonitorError {}

/// Why non-headphone outputs are (or aren't) muted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatchReason {
    NoConfiguration,
    MicArmed,
    UnknownInputArmed,
    /// Condition cleared; waiting out the hold.
    ReleaseHold,
    FadingIn,
    /// Outputs are open.
    Open,
}

const REASONS: [LatchReason; 6] = [
    LatchReason::NoConfiguration,
    LatchReason::MicArmed,
    LatchReason::UnknownInputArmed,
    LatchReason::ReleaseHold,
    LatchReason::FadingIn,
    LatchReason::Open,
];

/// State of the latch as of the last processed block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorStatus {
    /// The engage condition is true.
    pub engaged: bool,
    /// Non-headphone outputs are at exactly zero.
    pub fully_muted: bool,
    pub reason: LatchReason,
    /// A Mic or Unknown input is armed while hardware direct monitoring is on.
    /// Software cannot mute that path; see the module docs.
    pub hardware_direct_mic_risk: bool,
}

const STATUS_ENGAGED: u32 = 1;
const STATUS_MUTED: u32 = 2;
const STATUS_HW_RISK: u32 = 4;
const STATUS_REASON_SHIFT: u32 = 8;

impl MonitorStatus {
    #[nonblocking]
    fn pack(self) -> u32 {
        let mut bits = (self.reason as u32) << STATUS_REASON_SHIFT;
        if self.engaged {
            bits |= STATUS_ENGAGED;
        }
        if self.fully_muted {
            bits |= STATUS_MUTED;
        }
        if self.hardware_direct_mic_risk {
            bits |= STATUS_HW_RISK;
        }
        bits
    }

    fn unpack(bits: u32) -> Self {
        Self {
            engaged: bits & STATUS_ENGAGED != 0,
            fully_muted: bits & STATUS_MUTED != 0,
            reason: REASONS
                .get((bits >> STATUS_REASON_SHIFT) as usize)
                .copied()
                .unwrap_or(LatchReason::NoConfiguration),
            hardware_direct_mic_risk: bits & STATUS_HW_RISK != 0,
        }
    }
}

const START_STATUS: MonitorStatus = MonitorStatus {
    engaged: true,
    fully_muted: true,
    reason: LatchReason::NoConfiguration,
    hardware_direct_mic_risk: false,
};

/// Which stereo side an output carries, and of which mix.
#[derive(Debug, Clone, Copy)]
struct OutputFeed {
    headphones: bool,
    side: usize,
}

/// Settings plus everything derived from them off the audio thread.
struct Snapshot {
    /// Counts successful [`MonitorController::configure`] calls.
    revision: u64,
    settings: MonitorSettings,
    outputs: Vec<OutputFeed>,
    configured: bool,
    engage_reason: Option<LatchReason>,
    hardware_direct_mic_risk: bool,
}

impl Snapshot {
    fn unconfigured(num_inputs: usize, num_outputs: usize) -> Self {
        Self::build(MonitorSettings::new(num_inputs, num_outputs), false)
    }

    fn build(settings: MonitorSettings, configured: bool) -> Self {
        let mut counts = [0_usize; 2];
        let outputs = settings
            .outputs
            .iter()
            .map(|&role| {
                let headphones = role == OutputRole::Headphones;
                let count = &mut counts[usize::from(headphones)];
                let side = *count % 2;
                *count += 1;
                OutputFeed { headphones, side }
            })
            .collect();
        let armed = |kind| settings.inputs.iter().any(|i| i.armed && i.kind == kind);
        let engage_reason = if !configured {
            Some(LatchReason::NoConfiguration)
        } else if armed(InputKind::Mic) {
            Some(LatchReason::MicArmed)
        } else if armed(InputKind::Unknown) {
            Some(LatchReason::UnknownInputArmed)
        } else {
            None
        };
        let hardware_direct_mic_risk = configured
            && settings.mode == MonitoringMode::HardwareDirect
            && settings
                .inputs
                .iter()
                .any(|i| i.armed && i.kind.can_feed_back());
        Self {
            revision: 0,
            settings,
            outputs,
            configured,
            engage_reason,
            hardware_direct_mic_risk,
        }
    }
}

struct Shared {
    tilt: AtomicF32,
    reverb_level: AtomicF32,
    status: AtomicU32,
    /// Revision of the configuration the last block used.
    applied_revision: AtomicU64,
}

/// Construction parameters for [`build_monitor`].
#[derive(Debug, Clone, Copy)]
pub struct MonitorConfig {
    pub sample_rate: SampleRate,
    pub num_inputs: usize,
    pub num_outputs: usize,
    /// Internal chunk size; larger blocks are processed in pieces.
    pub max_frames: usize,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            sample_rate: SampleRate::Hz48000,
            num_inputs: 10,
            num_outputs: 14,
            max_frames: 512,
        }
    }
}

/// One block of audio going into the engine.
#[derive(Debug, Clone, Copy)]
pub struct MonitorBlock<'a> {
    /// Raw device inputs, one slice per channel.
    pub inputs: &'a [&'a [f32]],
    /// Stereo playback bus. One channel is played on both sides.
    pub playback: &'a [&'a [f32]],
    /// Mono click, before routing.
    pub click: &'a [f32],
    /// Mono section cues. They go to the headphones and nowhere else.
    pub cues: &'a [f32],
}

#[derive(Debug, Clone, Copy)]
struct InputSmoothers {
    cue: OnePoleSmoother,
    speakers: OnePoleSmoother,
}

/// A test signal for some outputs.
#[derive(Debug, Clone, Copy)]
pub struct MonitorProbe<'a> {
    /// Bit `n` selects output channel `n`.
    pub outputs: u64,
    /// Mono, one sample per frame; missing samples are silent.
    pub signal: &'a [f32],
}

/// Scratch for one chunk.
struct Mixes {
    cue: [Box<[f32]>; 2],
    speakers: [Box<[f32]>; 2],
    latch: Box<[f32]>,
}

/// Audio-thread monitoring engine. See the module documentation.
pub struct MonitorEngine {
    max_frames: usize,
    snapshot: Box<Snapshot>,
    updates: SwapReceiver<Snapshot>,
    shared: Arc<Shared>,
    latch: Latch,
    inputs: Box<[InputSmoothers]>,
    dry: OnePoleSmoother,
    me: OnePoleSmoother,
    band: OnePoleSmoother,
    reverb_level: OnePoleSmoother,
    click_cue: OnePoleSmoother,
    click_speakers: OnePoleSmoother,
    reverb: ComfortReverb,
    limiter: Limiter,
    mixes: Mixes,
    /// A configuration has been applied.
    primed: bool,
}

/// Non-real-time handle to a [`MonitorEngine`].
pub struct MonitorController {
    publisher: SwapPublisher<Snapshot>,
    shared: Arc<Shared>,
    num_inputs: usize,
    num_outputs: usize,
    /// Last settings successfully published.
    settings: Option<MonitorSettings>,
    revision: u64,
}

/// Allocates a monitor engine, engaged and silent until configured. Channel
/// counts are capped at [`MAX_MONITOR_CHANNELS`].
pub fn build_monitor(config: MonitorConfig) -> (MonitorEngine, MonitorController) {
    let num_inputs = config.num_inputs.min(MAX_MONITOR_CHANNELS);
    let num_outputs = config.num_outputs.min(MAX_MONITOR_CHANNELS);
    let max_frames = config.max_frames.max(1);
    let rate = config.sample_rate;
    let smoother = |value| OnePoleSmoother::new(value, SMOOTHING_MS, rate);
    let buffer = || vec![0.0_f32; max_frames].into_boxed_slice();
    let (publisher, updates) = swap_channel(DEFAULT_SWAP_CAPACITY);
    let shared = Arc::new(Shared {
        tilt: AtomicF32::new(0.0),
        reverb_level: AtomicF32::new(0.0),
        status: AtomicU32::new(START_STATUS.pack()),
        applied_revision: AtomicU64::new(0),
    });
    let engine = MonitorEngine {
        max_frames,
        snapshot: Box::new(Snapshot::unconfigured(num_inputs, num_outputs)),
        updates,
        shared: Arc::clone(&shared),
        latch: Latch::new(rate),
        inputs: vec![
            InputSmoothers {
                cue: smoother(0.0),
                speakers: smoother(0.0),
            };
            num_inputs
        ]
        .into_boxed_slice(),
        dry: smoother(1.0),
        me: smoother(1.0),
        band: smoother(1.0),
        reverb_level: smoother(0.0),
        click_cue: smoother(0.0),
        click_speakers: smoother(0.0),
        reverb: ComfortReverb::new(rate),
        limiter: Limiter::new(rate),
        mixes: Mixes {
            cue: [buffer(), buffer()],
            speakers: [buffer(), buffer()],
            latch: buffer(),
        },
        primed: false,
    };
    let controller = MonitorController {
        publisher,
        shared,
        num_inputs,
        num_outputs,
        settings: None,
        revision: 0,
    };
    (engine, controller)
}

impl MonitorController {
    /// Publishes a complete configuration and arm state for the next block.
    ///
    /// On error nothing changes, and the engine keeps what it had.
    pub fn configure(&mut self, settings: MonitorSettings) -> Result<(), MonitorError> {
        if settings.inputs.len() != self.num_inputs || settings.outputs.len() != self.num_outputs {
            return Err(MonitorError::ChannelCountMismatch);
        }
        let gains = [settings.click.cue_gain, settings.click.mains_gain];
        if gains.iter().any(|g| !g.is_finite() || *g < 0.0) {
            return Err(MonitorError::InvalidClickGain);
        }
        let mut snapshot = Snapshot::build(settings.clone(), true);
        snapshot.revision = self.revision + 1;
        self.publisher
            .publish(snapshot)
            .map_err(|_| MonitorError::Busy)?;
        self.revision += 1;
        self.settings = Some(settings);
        Ok(())
    }

    /// Edits the current settings and publishes the result.
    pub fn update(&mut self, edit: impl FnOnce(&mut MonitorSettings)) -> Result<(), MonitorError> {
        let mut next = self.settings.clone().ok_or(MonitorError::NotConfigured)?;
        edit(&mut next);
        self.configure(next)
    }

    fn update_input(
        &mut self,
        channel: usize,
        edit: impl FnOnce(&mut InputState),
    ) -> Result<(), MonitorError> {
        if channel >= self.num_inputs {
            return Err(MonitorError::ChannelOutOfRange);
        }
        self.update(|s| {
            if let Some(input) = s.inputs.get_mut(channel) {
                edit(input);
            }
        })
    }

    pub fn set_armed(&mut self, channel: usize, armed: bool) -> Result<(), MonitorError> {
        self.update_input(channel, |i| i.armed = armed)
    }

    pub fn set_monitored(&mut self, channel: usize, monitored: bool) -> Result<(), MonitorError> {
        self.update_input(channel, |i| i.monitored = monitored)
    }

    pub fn set_mode(&mut self, mode: MonitoringMode) -> Result<(), MonitorError> {
        self.update(|s| s.mode = mode)
    }

    /// Settings last accepted by [`Self::configure`].
    pub fn settings(&self) -> Option<&MonitorSettings> {
        self.settings.as_ref()
    }

    /// "More Me (-1) <-> More Band (+1)". Non-finite values are ignored.
    pub fn set_tilt(&self, tilt: f32) {
        if tilt.is_finite() {
            self.shared
                .tilt
                .store(tilt.clamp(-1.0, 1.0), Ordering::Relaxed);
        }
    }

    /// Comfort Reverb level in `0..=1`; `0` is off. Non-finite values are
    /// ignored.
    pub fn set_reverb_level(&self, level: f32) {
        if level.is_finite() {
            self.shared
                .reverb_level
                .store(level.clamp(0.0, 1.0), Ordering::Relaxed);
        }
    }

    /// Number of the configuration last accepted by [`Self::configure`].
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Number of the configuration the engine has applied. A [`Self::status`]
    /// read afterwards is at least as new.
    pub fn applied_revision(&self) -> u64 {
        self.shared.applied_revision.load(Ordering::Acquire)
    }

    pub fn status(&self) -> MonitorStatus {
        MonitorStatus::unpack(self.shared.status.load(Ordering::Acquire))
    }

    /// Frees snapshots the engine has finished with. Publishing does this too.
    pub fn collect_garbage(&mut self) -> usize {
        self.publisher.collect_garbage()
    }
}

#[inline]
#[nonblocking]
fn dry_gain(mode: MonitoringMode) -> f32 {
    match mode {
        MonitoringMode::Software => 1.0,
        MonitoringMode::HardwareDirect => 0.0,
    }
}

/// `(cue, speakers)` click gains.
#[inline]
#[nonblocking]
fn click_gains(routing: ClickRouting) -> (f32, f32) {
    let routed = |on: bool, gain: f32| if on { gain } else { 0.0 };
    (
        routed(routing.to_cue, routing.cue_gain),
        routed(routing.to_mains, routing.mains_gain),
    )
}

#[inline]
#[nonblocking]
fn finite(x: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        0.0
    }
}

#[inline]
#[nonblocking]
fn sample(channel: Option<&&[f32]>, frame: usize) -> f32 {
    finite(channel.and_then(|c| c.get(frame)).copied().unwrap_or(0.0))
}

impl MonitorEngine {
    /// Processes `frames` of audio into `outputs`, one slice per device
    /// channel. Missing input samples read as silence; output samples beyond
    /// `frames`, and channels beyond the configured count, are zeroed.
    #[nonblocking]
    pub fn process_block(
        &mut self,
        block: MonitorBlock<'_>,
        outputs: &mut [&mut [f32]],
        frames: usize,
    ) {
        self.process_with_probe(block, None, outputs, frames);
    }

    /// [`Self::process_block`] with a test signal replacing the mix of the
    /// outputs it selects. See the module documentation.
    #[nonblocking]
    pub fn process_with_probe(
        &mut self,
        block: MonitorBlock<'_>,
        probe: Option<MonitorProbe<'_>>,
        outputs: &mut [&mut [f32]],
        frames: usize,
    ) {
        if self.updates.take_latest(&mut self.snapshot) > 0 {
            self.apply_snapshot();
        }
        let mut start = 0;
        while start < frames {
            let n = (frames - start).min(self.max_frames);
            self.mix(&block, start, n);
            self.write(outputs, start, n);
            if let Some(probe) = probe {
                self.write_probe(probe, outputs, start, n);
            }
            start += n;
        }
        for out in outputs.iter_mut() {
            if let Some(rest) = out.get_mut(frames..) {
                rest.fill(0.0);
            }
        }
        self.publish_status();
    }

    /// Overwrites the selected outputs of one chunk with the test signal.
    #[nonblocking]
    fn write_probe(
        &mut self,
        probe: MonitorProbe<'_>,
        outputs: &mut [&mut [f32]],
        start: usize,
        n: usize,
    ) {
        if !self.snapshot.configured {
            return;
        }
        for (ch, out) in outputs.iter_mut().enumerate().take(MAX_MONITOR_CHANNELS) {
            let Some(feed) = self.snapshot.outputs.get(ch) else {
                continue;
            };
            if probe.outputs & (1 << ch) == 0 {
                continue;
            }
            let end = out.len().min(start + n);
            let Some(dst) = out.get_mut(start..end) else {
                continue;
            };
            for (i, d) in dst.iter_mut().enumerate() {
                let x = finite(probe.signal.get(start + i).copied().unwrap_or(0.0))
                    .clamp(-MAX_PROBE_LEVEL, MAX_PROBE_LEVEL);
                let g = if feed.headphones {
                    1.0
                } else {
                    self.mixes.latch.get(i).copied().unwrap_or(0.0)
                };
                *d = if g == 0.0 { 0.0 } else { x * g };
            }
        }
    }

    /// Revision of the configuration the last block used.
    #[nonblocking]
    pub(crate) fn applied_now(&self) -> u64 {
        self.snapshot.revision
    }

    /// Whether non-headphone outputs were at zero at the end of the last block.
    #[nonblocking]
    pub(crate) fn muted_now(&self) -> bool {
        self.latch.fully_muted()
    }

    /// Reacts to a new snapshot before any of it is heard.
    #[nonblocking]
    fn apply_snapshot(&mut self) {
        let settings = &self.snapshot.settings;
        // Start the first configuration in its mode and routing, not ramping
        // towards them.
        if !self.primed {
            self.primed = true;
            self.dry.set_target_immediate(dry_gain(settings.mode));
            let (cue, speakers) = click_gains(settings.click);
            self.click_cue.set_target_immediate(cue);
            self.click_speakers.set_target_immediate(speakers);
        }
        for (input, smoothers) in settings.inputs.iter().zip(self.inputs.iter_mut()) {
            // A microphone must leave the speaker mix at once, not fade out.
            if input.kind.can_feed_back() {
                smoothers.speakers.set_target_immediate(0.0);
            }
        }
    }

    /// Fills the scratch mixes for frames `start..start + n`.
    #[nonblocking]
    fn mix(&mut self, block: &MonitorBlock<'_>, start: usize, n: usize) {
        let snapshot = &*self.snapshot;
        let settings = &snapshot.settings;
        let engaged = snapshot.engage_reason.is_some();
        let dry_target = dry_gain(settings.mode);
        let (me_target, band_target) = tilt_gains(self.shared.tilt.load(Ordering::Relaxed));
        let level_target = self.shared.reverb_level.load(Ordering::Relaxed);
        let (click_cue_target, click_speakers_target) = click_gains(settings.click);
        let right = block.playback.get(1).or_else(|| block.playback.first());
        let playback = [block.playback.first(), right];

        for i in 0..n {
            let f = start + i;
            // "Me" and its speaker-safe part, summed at 64 bits.
            let mut me = 0.0_f64;
            let mut live = 0.0_f64;
            for (ch, (input, smoothers)) in settings
                .inputs
                .iter()
                .zip(self.inputs.iter_mut())
                .enumerate()
            {
                let x = f64::from(sample(block.inputs.get(ch), f));
                let on = if input.monitored { 1.0 } else { 0.0 };
                me += x * f64::from(smoothers.cue.next_value(on));
                if !input.kind.can_feed_back() {
                    live += x * f64::from(smoothers.speakers.next_value(on));
                }
            }
            let dry = self.dry.next_value(dry_target);
            let me_gain = self.me.next_value(me_target);
            let band_gain = self.band.next_value(band_target);
            let level = self.reverb_level.next_value(level_target);
            let click = finite(block.click.get(f).copied().unwrap_or(0.0));
            let click_cue = click * self.click_cue.next_value(click_cue_target);
            let said = finite(block.cues.get(f).copied().unwrap_or(0.0));
            let click_speakers = click * self.click_speakers.next_value(click_speakers_target);
            let (wet_l, wet_r) = self.reverb.next_wet(finite(me as f32));
            let dry_me = (me * f64::from(dry)) as f32;
            let live = (live * f64::from(dry)) as f32;

            let wet = [wet_l, wet_r];
            let mut cue = [0.0_f32; 2];
            for side in 0..2 {
                let band = sample(playback[side], f);
                let mut own = dry_me;
                // Skipped at zero so "off" is bit-identical to no reverb.
                if level != 0.0 {
                    own += wet[side] * level;
                }
                cue[side] = me_gain * own + band_gain * (band + click_cue + said);
                if let Some(s) = self.mixes.speakers[side].get_mut(i) {
                    *s = finite(band + click_speakers + live);
                }
            }
            let (left, right) = self.limiter.next(cue[0], cue[1]);
            for (mix, x) in self.mixes.cue.iter_mut().zip([left, right]) {
                if let Some(s) = mix.get_mut(i) {
                    *s = x;
                }
            }
            let gain = self.latch.next_gain(engaged);
            if let Some(s) = self.mixes.latch.get_mut(i) {
                *s = gain;
            }
        }
    }

    /// Copies the mixes to the outputs, applying the latch last.
    #[nonblocking]
    fn write(&mut self, outputs: &mut [&mut [f32]], start: usize, n: usize) {
        let configured = self.snapshot.configured;
        for (ch, out) in outputs.iter_mut().enumerate() {
            let end = out.len().min(start + n);
            let Some(dst) = out.get_mut(start..end) else {
                continue;
            };
            match self.snapshot.outputs.get(ch) {
                Some(feed) if configured && feed.headphones => {
                    for (d, &s) in dst.iter_mut().zip(self.mixes.cue[feed.side & 1].iter()) {
                        *d = s;
                    }
                }
                Some(feed) if configured => {
                    let mix = self.mixes.speakers[feed.side & 1].iter();
                    for ((d, &s), &g) in dst.iter_mut().zip(mix).zip(self.mixes.latch.iter()) {
                        *d = if g == 0.0 { 0.0 } else { s * g };
                    }
                }
                _ => dst.fill(0.0),
            }
        }
    }

    #[nonblocking]
    fn publish_status(&mut self) {
        let engaged = self.snapshot.engage_reason.is_some();
        let reason = match self.snapshot.engage_reason {
            Some(reason) => reason,
            None if self.latch.holding() => LatchReason::ReleaseHold,
            None if self.latch.fading_in() => LatchReason::FadingIn,
            None => LatchReason::Open,
        };
        let status = MonitorStatus {
            engaged,
            fully_muted: self.latch.fully_muted(),
            reason,
            hardware_direct_mic_risk: self.snapshot.hardware_direct_mic_risk,
        };
        self.shared.status.store(status.pack(), Ordering::Release);
        self.shared
            .applied_revision
            .store(self.snapshot.revision, Ordering::Release);
    }
}
