//! The effects of a lane or part as a node of the graph.
//!
//! An effect that works a little late is not made up for by delaying
//! everything else. What goes into its chain is read that much ahead instead,
//! which costs nothing, as a song's sources are on disk: so every part comes
//! out on its frame, and an edit to one chain never touches another part. An
//! effect new to a chain that is sounding first has to catch up on that much
//! sound: see [`Chain::unprimed`].
//!
//! Like the studio room, effects are shared by every plan that has them, so
//! they carry on through edits. One that is removed stays until it has faded
//! out, and one that is added or moved starts from nothing.

use std::cell::UnsafeCell;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{
    Amp, AmpKind, AmpSettings, Band, BandKind, ChannelDelay, ChannelReverb, Character, Compression,
    Compressor, DeEsser, DeEssing, DelayLine, DelaySettings, DelayTime, DrumGate, Dynamics, Gain,
    GainSettings, Gating, ModKind, ModRate, Modulation, ModulationSettings, NoteFeel, NoteLength,
    OnePoleSmoother, ParametricEq, Placement, PlanarAudioBuffer, ReverbKind, ReverbSettings,
    SampleRate, Saturation, Saturator, Shaping, TempoMap, TransientShaper, Warmth, MAX_EQ_BANDS,
    TICKS_PER_QUARTER,
};
use tonewood_kernel::{SeqCell, SharedProcessor, DEFAULT_SMOOTHING_MS};
use tonewood_project::effects::{MAX_EFFECTS, MAX_EFFECT_VALUES};
use tonewood_project::model::Effect;
use tonewood_project::{EffectKind, Id, Song};

use crate::looped::{place, Loop};

/// The tempo is looked at whenever the song reaches a multiple of this frame.
const TEMPO_STEP: i64 = 64;
/// A wave this far from the song's beat, in quarter notes, is put right: after a
/// loop, or an edit of the tempo. Rounding alone never gets that far.
const OFF_BEAT: f64 = 1.0e-3;
/// A removed effect has faded out by then.
const FADE_OUT_SECS: f64 = 0.1;
/// Dry and wet are mixed this many frames at a time.
const CHUNK: usize = 64;
/// The latest any effect works, in frames.
const MAX_LATENCY: usize = 31;
/// The furthest ahead a lane is read: both its chain and its part's are full.
pub(crate) const MAX_AHEAD: usize = 2 * MAX_EFFECTS * MAX_LATENCY;

/// What an effect of the song is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Setting {
    pub kind: EffectKind,
    pub on: bool,
    blend: i32,
    values: [i32; MAX_EFFECT_VALUES],
}

/// How much the EQs among `effects` turn `hz` up or down, in dB, for drawing:
/// what both sides hear of it while no band reacts to the level.
pub fn eq_response_db(effects: &[Effect], hz: f64, rate: SampleRate) -> f64 {
    let eqs = effects.iter().filter_map(Setting::of);
    let eqs = eqs.filter(|e| e.kind == EffectKind::Eq && e.on);
    eqs.map(|eq| {
        let bands = (0..MAX_EQ_BANDS).map(|i| eq.band(i));
        let bands = bands.filter(|b| b.placement != Placement::Side);
        let db: f64 = bands.map(|b| b.response_db(hz, 0.0, rate)).sum();
        // Near enough: the rest of the blend is taken to be in phase.
        let share = eq.share();
        let gain = 1.0 - share + share * 10f64.powf(db / 20.0);
        20.0 * gain.max(1e-6).log10()
    })
    .sum()
}

const WORDS: usize = MAX_EFFECT_VALUES / 2 + 1;

impl Setting {
    /// `None` for a kind this version does not have.
    pub fn of(effect: &Effect) -> Option<Self> {
        Some(Self {
            kind: effect.known_kind().ok()?,
            on: !effect.bypass,
            blend: effect.blend,
            values: effect.values()?,
        })
    }

    pub fn off(self) -> Self {
        Self { on: false, ..self }
    }

    fn pack(&self) -> [u64; WORDS] {
        let pair = |a: i32, b: i32| u64::from(a as u32) << 32 | u64::from(b as u32);
        let mut words = [0; WORDS];
        words[0] = pair(self.on.into(), self.blend);
        for (word, two) in words[1..].iter_mut().zip(self.values.chunks_exact(2)) {
            *word = pair(two[0], two[1]);
        }
        words
    }

    #[nonblocking]
    fn unpack(kind: EffectKind, words: &[u64; WORDS]) -> Self {
        let mut values = [0; MAX_EFFECT_VALUES];
        for (two, word) in values.chunks_exact_mut(2).zip(&words[1..]) {
            two[0] = (word >> 32) as i32;
            two[1] = *word as i32;
        }
        Self {
            kind,
            on: words[0] >> 32 != 0,
            blend: words[0] as i32,
            values,
        }
    }

    /// The value in the `i`th place of the kind's table, on the scale of
    /// `unit` steps to 1.
    #[inline]
    #[nonblocking]
    fn at(&self, i: usize, unit: f64) -> f64 {
        f64::from(self.values[i]) / unit
    }

    #[inline]
    #[nonblocking]
    fn choice<T: Copy>(&self, i: usize, all: &[T]) -> T {
        all[(self.values[i].max(0) as usize).min(all.len() - 1)]
    }

    #[nonblocking]
    fn share(&self) -> f64 {
        f64::from(self.blend) / 1000.0
    }

    #[nonblocking]
    fn band(&self, index: usize) -> Band {
        let v = &self.values[index * (MAX_EFFECT_VALUES / MAX_EQ_BANDS)..];
        let at = |i: usize, unit: f64| f64::from(v[i]) / unit;
        let slope = v[2] as u8;
        Band {
            on: v[0] != 0 && self.on,
            kind: match v[1] {
                1 => BandKind::LowShelf,
                2 => BandKind::HighShelf,
                3 => BandKind::Tilt,
                4 => BandKind::Notch,
                5 => BandKind::LowCut { slope },
                6 => BandKind::HighCut { slope },
                _ => BandKind::Bell,
            },
            placement: match v[3] {
                1 => Placement::Mid,
                2 => Placement::Side,
                _ => Placement::Stereo,
            },
            hz: at(4, 100.0),
            gain_db: at(5, 100.0),
            q: at(6, 1000.0),
            dynamics: (v[7] != 0).then(|| Dynamics {
                range_db: at(7, 100.0),
                threshold_db: at(8, 100.0),
                ratio: at(9, 1000.0),
                attack_ms: at(10, 1000.0),
                release_ms: at(11, 1000.0),
            }),
        }
    }

    #[nonblocking]
    fn compression(&self) -> Compression {
        Compression {
            on: self.on,
            character: self.choice(0, &Character::ALL),
            threshold_db: self.at(1, 100.0),
            ratio: self.at(2, 1000.0),
            attack_ms: self.at(3, 1000.0),
            release_ms: self.at(4, 1000.0),
            makeup_db: self.at(5, 100.0),
            key_low_cut_hz: self.at(6, 100.0),
        }
    }

    #[nonblocking]
    fn de_essing(&self) -> DeEssing {
        DeEssing {
            on: self.on,
            hz: self.at(0, 100.0),
            threshold_db: self.at(1, 100.0),
            most_db: self.at(2, 100.0),
            listen: false,
        }
    }

    #[nonblocking]
    fn saturation(&self) -> Saturation {
        Saturation {
            on: self.on,
            character: self.choice(0, &Warmth::ALL),
            drive_db: self.at(1, 100.0),
            blend: self.share(),
            output_db: self.at(2, 100.0),
        }
    }

    /// What the settings `note` and `feel`, always the first two, say; `None`
    /// for `free`.
    #[nonblocking]
    fn note(&self) -> Option<(NoteLength, NoteFeel)> {
        let length = match self.values[0] {
            1 => NoteLength::Half,
            2 => NoteLength::Quarter,
            3 => NoteLength::Eighth,
            4 => NoteLength::Sixteenth,
            _ => return None,
        };
        let feels = [NoteFeel::Straight, NoteFeel::Dotted, NoteFeel::Triplet];
        Some((length, self.choice(1, &feels)))
    }

    #[nonblocking]
    fn delay(&self) -> DelaySettings {
        DelaySettings {
            on: self.on,
            time: match self.note() {
                Some((length, feel)) => DelayTime::Note(length, feel),
                None => DelayTime::Ms(self.at(2, 1000.0)),
            },
            feedback: self.at(3, 1000.0),
            low_cut_hz: self.at(4, 100.0),
            high_cut_hz: self.at(5, 100.0),
            ping_pong: self.values[6] != 0,
            duck_db: self.at(7, 100.0),
            duck_threshold_db: self.at(8, 100.0),
            duck_release_ms: self.at(9, 1000.0),
            blend: self.share(),
        }
    }

    #[nonblocking]
    fn reverb(&self) -> ReverbSettings {
        ReverbSettings {
            on: self.on,
            kind: self.choice(0, &ReverbKind::ALL),
            decay_secs: self.at(1, 1000.0),
            predelay_ms: self.at(2, 1000.0),
            damping_hz: self.at(3, 100.0),
            low_cut_hz: self.at(4, 100.0),
            blend: self.share(),
        }
    }

    #[nonblocking]
    fn gating(&self) -> Gating {
        Gating {
            on: self.on,
            threshold_db: self.at(0, 100.0),
            hysteresis_db: self.at(1, 100.0),
            ratio: self.at(2, 1000.0),
            most_db: self.at(3, 100.0),
            attack_ms: self.at(4, 1000.0),
            hold_ms: self.at(5, 1000.0),
            release_ms: self.at(6, 1000.0),
            key_low_cut_hz: self.at(7, 100.0),
            key_high_cut_hz: self.at(8, 100.0),
            listen: false,
        }
    }

    #[nonblocking]
    fn shaping(&self) -> Shaping {
        Shaping {
            on: self.on,
            attack_db: self.at(0, 100.0),
            sustain_db: self.at(1, 100.0),
            attack_ms: self.at(2, 1000.0),
            sustain_ms: self.at(3, 1000.0),
            output_db: self.at(4, 100.0),
        }
    }

    #[nonblocking]
    fn amp(&self) -> AmpSettings {
        AmpSettings {
            on: self.on,
            kind: self.choice(0, &AmpKind::ALL),
            gain: self.at(1, 1000.0),
            bass_db: self.at(2, 100.0),
            mid_db: self.at(3, 100.0),
            treble_db: self.at(4, 100.0),
            output_db: self.at(5, 100.0),
        }
    }

    /// Of a chorus, phaser or tremolo.
    #[nonblocking]
    fn modulation(&self) -> ModulationSettings {
        let last = self.at(5, 1000.0);
        let (kind, feedback, shape) = match self.kind {
            EffectKind::Phaser => (ModKind::Phaser, last, 0.0),
            EffectKind::Tremolo => (ModKind::Tremolo, 0.0, last),
            _ => (ModKind::Chorus, 0.0, 0.0),
        };
        ModulationSettings {
            on: self.on,
            kind,
            rate: match self.note() {
                Some((length, feel)) => ModRate::Note(length, feel),
                None => ModRate::Hz(self.at(2, 1000.0)),
            },
            depth: self.at(3, 1000.0),
            width: self.at(4, 1000.0),
            feedback,
            shape,
            blend: self.share(),
        }
    }

    #[nonblocking]
    fn gain(&self) -> GainSettings {
        GainSettings {
            on: self.on,
            gain_db: self.at(0, 100.0),
            trim_db: [self.at(1, 100.0), self.at(2, 100.0)],
            invert: [self.values[3] != 0, self.values[4] != 0],
        }
    }

    /// Whether what it makes depends on the tempo.
    pub fn follows_tempo(&self) -> bool {
        let can = matches!(
            self.kind,
            EffectKind::Delay | EffectKind::Chorus | EffectKind::Phaser | EffectKind::Tremolo
        );
        can && self.note().is_some()
    }

    /// How long it goes on sounding after what goes into it, at `bpm` or
    /// faster.
    pub fn tail_secs(&self, bpm: f64) -> f64 {
        if !self.on || self.blend == 0 {
            return 0.0;
        }
        match self.kind {
            EffectKind::Delay => self.delay().tail_secs(bpm),
            EffectKind::Reverb => self.reverb().tail_secs(),
            EffectKind::Chorus | EffectKind::Phaser | EffectKind::Tremolo => {
                self.modulation().tail_secs()
            }
            _ => 0.0,
        }
    }
}

/// The processor of each kind.
enum Unit {
    Eq(Box<ParametricEq>),
    Compressor(Box<Compressor>),
    DeEsser(Box<DeEsser>),
    Saturator(Box<Saturator>),
    Delay(Box<ChannelDelay>),
    Reverb(Box<ChannelReverb>),
    DrumGate(Box<DrumGate>),
    TransientShaper(Box<TransientShaper>),
    Amp(Box<Amp>),
    Modulation(Box<Modulation>),
    Gain(Box<Gain>),
}

impl Unit {
    fn new(s: &Setting, rate: SampleRate) -> Self {
        let mut new = match s.kind {
            EffectKind::Eq => Self::Eq(Box::new(ParametricEq::new(rate))),
            EffectKind::Compressor => {
                Self::Compressor(Box::new(Compressor::new(rate, s.compression())))
            }
            EffectKind::DeEsser => Self::DeEsser(Box::new(DeEsser::new(rate, s.de_essing()))),
            EffectKind::Saturation => {
                Self::Saturator(Box::new(Saturator::new(rate, s.saturation())))
            }
            // The tempo is set before the first frame.
            EffectKind::Delay => Self::Delay(Box::new(ChannelDelay::new(rate, s.delay(), 120.0))),
            EffectKind::Reverb => Self::Reverb(Box::new(ChannelReverb::new(rate, s.reverb()))),
            EffectKind::DrumGate => Self::DrumGate(Box::new(DrumGate::new(rate, s.gating()))),
            EffectKind::TransientShaper => {
                Self::TransientShaper(Box::new(TransientShaper::new(rate, s.shaping())))
            }
            EffectKind::Amp => Self::Amp(Box::new(Amp::new(rate, s.amp()))),
            EffectKind::Chorus | EffectKind::Phaser | EffectKind::Tremolo => {
                Self::Modulation(Box::new(Modulation::new(rate, s.modulation(), 120.0)))
            }
            EffectKind::Gain => Self::Gain(Box::new(Gain::new(rate, s.gain()))),
        };
        new.set(s);
        new.reset();
        new
    }

    /// How many frames later it gives out what it is given; always the same.
    fn latency(&self) -> usize {
        match self {
            Self::Saturator(x) => x.latency_frames(),
            Self::Amp(x) => x.latency_frames(),
            _ => 0,
        }
    }

    /// Whether it does the mixing of dry and wet itself.
    fn blends(&self) -> bool {
        matches!(
            self,
            Self::Saturator(_) | Self::Delay(_) | Self::Reverb(_) | Self::Modulation(_)
        )
    }

    #[nonblocking]
    fn set(&mut self, s: &Setting) {
        match self {
            Self::Eq(x) => {
                for i in 0..MAX_EQ_BANDS {
                    let band = s.band(i);
                    if x.band(i) != Some(band) {
                        x.set_band(i, band);
                    }
                }
            }
            Self::Compressor(x) => x.set(s.compression()),
            Self::DeEsser(x) => x.set(s.de_essing()),
            Self::Saturator(x) => x.set(s.saturation()),
            Self::Delay(x) => x.set(s.delay()),
            Self::Reverb(x) => x.set(s.reverb()),
            Self::DrumGate(x) => x.set(s.gating()),
            Self::TransientShaper(x) => x.set(s.shaping()),
            Self::Amp(x) => x.set(s.amp()),
            Self::Modulation(x) => x.set(s.modulation()),
            Self::Gain(x) => x.set(s.gain()),
        }
    }

    #[nonblocking]
    fn set_bpm(&mut self, bpm: f64) {
        match self {
            Self::Delay(x) => x.set_bpm(bpm),
            Self::Modulation(x) => x.set_bpm(bpm),
            _ => {}
        }
    }

    /// Nothing of it sounds, and the song is at `beat`.
    #[nonblocking]
    fn start_at(&mut self, beat: f64) {
        if let Self::Modulation(x) = self {
            x.start_at(beat);
        }
    }

    /// The song is at `beat`, if that is not where it was going to be anyway.
    #[nonblocking]
    fn keep_to(&mut self, beat: f64) {
        if let Self::Modulation(x) = self {
            if (x.beat() - beat).abs() > OFF_BEAT {
                x.set_beat(beat);
            }
        }
    }

    #[nonblocking]
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        match self {
            Self::Eq(x) => x.process(left, right),
            Self::Compressor(x) => x.process(left, right),
            Self::DeEsser(x) => x.process(left, right),
            Self::Saturator(x) => x.process(left, right),
            Self::Delay(x) => x.process(left, right),
            Self::Reverb(x) => x.process(left, right),
            Self::DrumGate(x) => x.process(left, right),
            Self::TransientShaper(x) => x.process(left, right),
            Self::Amp(x) => x.process(left, right),
            Self::Modulation(x) => x.process(left, right),
            Self::Gain(x) => x.process(left, right),
        }
    }

    #[nonblocking]
    fn reset(&mut self) {
        match self {
            Self::Eq(x) => x.reset(),
            Self::Compressor(x) => x.reset(),
            Self::DeEsser(x) => x.reset(),
            Self::Saturator(x) => x.reset(),
            Self::Delay(x) => x.reset(),
            Self::Reverb(x) => x.reset(),
            Self::DrumGate(x) => x.reset(),
            Self::TransientShaper(x) => x.reset(),
            Self::Amp(x) => x.reset(),
            Self::Modulation(x) => x.reset(),
            Self::Gain(x) => x.reset(),
        }
    }
}

/// Where the song is at the next frame.
#[derive(Clone, Copy)]
struct Moment {
    bpm: f64,
    /// In quarter notes.
    beat: f64,
    /// Whether it is at a multiple of [`TEMPO_STEP`]. Only then may a wave be
    /// put right, so that the block size makes no difference.
    on_step: bool,
}

struct State {
    unit: Unit,
    /// The dry sound, as late as the wet, unless the unit does the mixing.
    dry: DelayLine,
    /// The unit has been told where the song is.
    placed: bool,
    /// The [`SharedEffect::revision`] it is set to.
    revision: u32,
    /// Is to forget everything, and to settle, before the next frame.
    fresh: bool,
    /// Has been given as much sound as it works late.
    primed: bool,
    bpm: f64,
    /// How much of the wet sound there is, unless the unit does that itself.
    share: OnePoleSmoother,
    target: f32,
    on: bool,
    /// Frames since it was switched off.
    quiet: usize,
}

pub(crate) struct SharedEffect {
    kind: EffectKind,
    pub latency: usize,
    setting: SeqCell<WORDS>,
    /// Changes after every change of `setting`. Never 0.
    revision: AtomicU32,
    /// It is switched off and nothing is left to fade.
    idle: AtomicBool,
    fade_out: usize,
    /// Touched only by the audio thread, or the worker it has given the chain.
    state: UnsafeCell<State>,
}

// SAFETY: everything but `state` is atomic, and `state` is only used through
// the unsafe functions below, whose callers keep to one thread at a time.
unsafe impl Sync for SharedEffect {}
unsafe impl Send for SharedEffect {}

impl SharedEffect {
    /// Starts as it is set, or, on something that may be `sounding`, from
    /// nothing and then moves there.
    pub fn new(setting: Setting, sounding: bool, rate: SampleRate) -> Self {
        let first = if sounding { setting.off() } else { setting };
        let unit = Unit::new(&first, rate);
        let latency = unit.latency();
        debug_assert!(latency <= MAX_LATENCY);
        let new = Self {
            kind: setting.kind,
            latency,
            setting: SeqCell::default(),
            revision: AtomicU32::new(1),
            idle: AtomicBool::new(false),
            fade_out: (FADE_OUT_SECS * rate.as_f64()) as usize,
            state: UnsafeCell::new(State {
                dry: DelayLine::new(2, if unit.blends() { 0 } else { latency }),
                unit,
                placed: false,
                revision: 0,
                fresh: !sounding,
                primed: latency == 0,
                bpm: 0.0,
                share: OnePoleSmoother::new(first.share() as f32, DEFAULT_SMOOTHING_MS, rate),
                target: first.share() as f32,
                on: first.on,
                quiet: 0,
            }),
        };
        new.setting.write(setting.pack());
        new
    }

    /// Player side only.
    pub fn set(&self, setting: &Setting) {
        let words = setting.pack();
        if self.setting.read() == Some(words) {
            return;
        }
        self.idle.store(false, Ordering::Relaxed);
        self.setting.write(words);
        let next = self.revision.load(Ordering::Relaxed).wrapping_add(1);
        self.revision.store(next.max(1), Ordering::Release);
    }

    pub fn is_idle(&self) -> bool {
        self.idle.load(Ordering::Relaxed)
    }

    /// Forgets all sound, before it plays again.
    ///
    /// # Safety
    /// Audio thread only, between blocks.
    #[nonblocking]
    unsafe fn clear(&self) {
        // SAFETY: no graph is being processed, so nothing else uses it.
        let state = unsafe { &mut *self.state.get() };
        state.fresh = true;
        state.primed = self.latency == 0;
        self.take_setting(state);
        if !state.on {
            self.idle.store(true, Ordering::Relaxed);
        }
    }

    #[nonblocking]
    fn take_setting(&self, state: &mut State) {
        let revision = self.revision.load(Ordering::Acquire);
        if revision == state.revision {
            return;
        }
        // Losing to the writer leaves it for the next block.
        let Some(words) = self.setting.read() else {
            return;
        };
        state.revision = revision;
        let setting = Setting::unpack(self.kind, &words);
        state.unit.set(&setting);
        state.target = setting.share() as f32;
        state.on = setting.on;
        state.quiet = 0;
    }

    /// Processes the next frames in place, which come at `moment` if there is a
    /// tempo to follow.
    ///
    /// # Safety
    /// One thread at a time, as for [`SharedProcessor::process`].
    #[nonblocking]
    unsafe fn process(&self, moment: Option<Moment>, left: &mut [f32], right: &mut [f32]) {
        // SAFETY: the caller sees to it that nothing else uses it.
        let state = unsafe { &mut *self.state.get() };
        if let Some(now) = moment {
            if now.bpm != state.bpm {
                state.bpm = now.bpm;
                state.unit.set_bpm(now.bpm);
            }
            if !state.placed {
                state.placed = true;
                state.unit.start_at(now.beat);
            } else if now.on_step && !state.fresh {
                state.unit.keep_to(now.beat);
            }
        }
        self.take_setting(state);
        if state.fresh {
            state.fresh = false;
            state.unit.reset();
            state.unit.start_at(moment.map_or(0.0, |now| now.beat));
            state.dry.reset();
            state.share.set_target_immediate(state.target);
        }
        if !state.on && !self.idle.load(Ordering::Relaxed) {
            state.quiet += left.len();
            if state.quiet >= self.fade_out {
                self.idle.store(true, Ordering::Relaxed);
            }
        }
        let all_wet = state.target == 1.0 && state.share.current() == 1.0;
        // The dry sound has to be kept if it comes out later.
        if state.unit.blends() || (all_wet && self.latency == 0) {
            state.unit.process(left, right);
            return;
        }
        for (left, right) in left.chunks_mut(CHUNK).zip(right.chunks_mut(CHUNK)) {
            let mut dry = [[0.0_f32; CHUNK]; 2];
            let [dry_left, dry_right] = &mut dry;
            dry_left[..left.len()].copy_from_slice(left);
            dry_right[..right.len()].copy_from_slice(right);
            for (channel, dry) in [&mut *dry_left, &mut *dry_right].into_iter().enumerate() {
                state
                    .dry
                    .process_channel_in_place(channel, &mut dry[..left.len()]);
            }
            state.dry.commit_block(left.len());
            state.unit.process(left, right);
            if all_wet {
                continue;
            }
            let dry = dry_left.iter().zip(dry_right.iter());
            for ((l, r), (dry_l, dry_r)) in left.iter_mut().zip(right).zip(dry) {
                let share = f64::from(state.share.next_value(state.target));
                for (wet, &dry) in [(l, dry_l), (r, dry_r)] {
                    let dry = if dry.is_finite() { f64::from(dry) } else { 0.0 };
                    *wet = (dry + (f64::from(*wet) - dry) * share) as f32;
                }
            }
        }
    }
}

/// Where the song is at `frame`, in quarter notes: between two ticks too.
#[nonblocking]
fn beat_at(tempo: &TempoMap, frame: i64) -> f64 {
    let tick = tempo.tick_at(frame);
    let (from, to) = (tempo.sample_of(tick), tempo.sample_of(tick + 1));
    let into = (frame - from) as f64 / (to - from).max(1) as f64;
    (tick as f64 + into) / TICKS_PER_QUARTER as f64
}

/// The effects of one lane or part in one plan, one after another. It gives
/// out a frame when it has been given [`Self::latency`] more after it.
pub(crate) struct Chain {
    effects: Vec<Arc<SharedEffect>>,
    pub latency: usize,
    /// Set if an effect follows the tempo.
    tempo: Option<Arc<TempoMap>>,
    looped: Option<Loop>,
    /// Has an effect that may keep to the song's beat.
    has_waves: bool,
    /// The position whose frame goes into it next.
    clock: UnsafeCell<i64>,
}

// SAFETY: `clock` is written by the audio thread between blocks and read by the
// one worker it gives the chain to; for the rest see `SharedEffect`.
unsafe impl Sync for Chain {}
unsafe impl Send for Chain {}

impl fmt::Debug for Chain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Chain({})", self.effects.len())
    }
}

impl Chain {
    pub fn new(
        effects: Vec<Arc<SharedEffect>>,
        tempo: Option<Arc<TempoMap>>,
        looped: Option<Loop>,
    ) -> Self {
        Self {
            latency: effects.iter().map(|e| e.latency).sum(),
            has_waves: effects.iter().any(|e| {
                use EffectKind::{Chorus, Phaser, Tremolo};
                matches!(e.kind, Chorus | Phaser | Tremolo)
            }),
            effects,
            tempo,
            looped,
            clock: UnsafeCell::new(0),
        }
    }

    /// Says which position's frame goes into it next.
    ///
    /// # Safety
    /// Audio thread only, between blocks.
    #[inline]
    #[nonblocking]
    pub unsafe fn start_at(&self, frame: i64) {
        // SAFETY: no graph is being processed, so nothing else uses it.
        unsafe { *self.clock.get() = frame };
    }

    /// The first effect that has not been given as much sound as it works
    /// late, and how much that is. Before the chain gives out anything, the
    /// frames that follow go through up to that effect and are dropped after
    /// it. What comes before it in the chain just goes on, and what comes
    /// after it notices nothing.
    ///
    /// # Safety
    /// Audio thread only, between blocks.
    #[nonblocking]
    pub unsafe fn unprimed(&self) -> Option<(usize, usize)> {
        if self.latency == 0 {
            return None;
        }
        // SAFETY: as in `start_at`.
        let late = |e: &Arc<SharedEffect>| unsafe { !(*e.state.get()).primed };
        let at = self.effects.iter().position(late)?;
        Some((at, self.effects[at].latency))
    }

    /// # Safety
    /// Audio thread only, between blocks.
    #[nonblocking]
    pub unsafe fn set_primed(&self, effect: usize) {
        // SAFETY: as in `start_at`.
        unsafe { (*self.effects[effect].state.get()).primed = true };
    }

    /// How far ahead of what it gives out it is being read.
    ///
    /// # Safety
    /// Audio thread only, between blocks.
    #[nonblocking]
    pub unsafe fn ahead(&self) -> usize {
        // SAFETY: as in `start_at`.
        let primed = |e: &&Arc<SharedEffect>| unsafe { (*e.state.get()).primed };
        self.effects.iter().filter(primed).map(|e| e.latency).sum()
    }

    /// # Safety
    /// Audio thread only, between blocks.
    #[nonblocking]
    pub unsafe fn clear(&self) {
        for effect in &self.effects {
            // SAFETY: as in `start_at`.
            unsafe { effect.clear() };
        }
    }

    /// Sends the next frames through the first `count` effects, in place.
    ///
    /// # Safety
    /// One thread at a time, as for [`SharedProcessor::process`].
    #[nonblocking]
    pub unsafe fn run(&self, count: usize, left: &mut [f32], right: &mut [f32]) {
        let effects = &self.effects[..count.min(self.effects.len())];
        // SAFETY: the caller sees to it that nothing else uses it.
        let clock = unsafe { &mut *self.clock.get() };
        let Some(tempo) = &self.tempo else {
            for effect in effects {
                // SAFETY: as this function.
                unsafe { effect.process(None, left, right) };
            }
            return;
        };
        // In steps that depend on the song alone, not on the block size.
        let frames = left.len().min(right.len());
        let mut done = 0;
        while done < frames {
            let (frame, run) = place(self.looped, *clock);
            let into = frame.rem_euclid(TEMPO_STEP);
            let n = (frames - done).min((TEMPO_STEP - into).min(run) as usize);
            let bpm = tempo.bpm_at(tempo.tick_at(frame - into));
            let on_step = into == 0;
            let beat = match self.has_waves && (on_step || done == 0) {
                true => beat_at(tempo, frame),
                false => 0.0,
            };
            // What comes to an effect is as late as those before it are.
            let mut late = 0;
            let part = done..done + n;
            for effect in effects {
                let (left, right) = (&mut left[part.clone()], &mut right[part.clone()]);
                let moment = Moment {
                    bpm,
                    beat: beat - late as f64 * bpm / 60.0 / tempo.sample_rate().as_f64(),
                    on_step,
                };
                // SAFETY: as this function.
                unsafe { effect.process(Some(moment), left, right) };
                late += effect.latency;
            }
            *clock += n as i64;
            done += n;
        }
    }

    /// [`Self::run`] of the whole chain while the song stands still at the
    /// position given to [`Self::start_at`]: echoes keep that place's tempo, and
    /// waves go on from where they are.
    ///
    /// # Safety
    /// As for [`Self::run`].
    #[nonblocking]
    pub unsafe fn run_at_rest(&self, left: &mut [f32], right: &mut [f32]) {
        // SAFETY: the caller sees to it that nothing else uses it.
        let clock = unsafe { *self.clock.get() };
        let moment = self.tempo.as_ref().map(|tempo| {
            let (frame, _) = place(self.looped, clock);
            Moment {
                bpm: tempo.bpm_at(tempo.tick_at(frame - frame.rem_euclid(TEMPO_STEP))),
                beat: match self.has_waves {
                    true => beat_at(tempo, frame),
                    false => 0.0,
                },
                on_step: false,
            }
        });
        for effect in &self.effects {
            // SAFETY: as this function.
            unsafe { effect.process(moment, left, right) };
        }
    }
}

impl SharedProcessor for Chain {
    #[nonblocking]
    unsafe fn process(
        &self,
        input: &PlanarAudioBuffer,
        _sidechain: &PlanarAudioBuffer,
        output: &mut PlanarAudioBuffer,
        frames: usize,
    ) {
        let [left, right] = output.stereo_mut(frames);
        left.copy_from_slice(input.channel(0, frames));
        right.copy_from_slice(input.channel(1, frames));
        // SAFETY: the caller runs this node on one thread at a time.
        unsafe { self.run(self.effects.len(), left, right) };
    }
}

/// A plain delay for a lane that another part makes room for, as the lane is
/// read ahead of the song by what its part's effects need. The graph is not
/// told, or it would hold back all the rest.
pub(crate) struct Late {
    pub frames: usize,
    line: UnsafeCell<DelayLine>,
}

// SAFETY: `line` is only used through the unsafe functions below, whose
// callers keep to one thread at a time.
unsafe impl Sync for Late {}
unsafe impl Send for Late {}

impl fmt::Debug for Late {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Late({})", self.frames)
    }
}

impl Late {
    pub fn new(frames: usize) -> Self {
        Self {
            frames,
            line: UnsafeCell::new(DelayLine::new(2, frames)),
        }
    }

    /// # Safety
    /// Audio thread only, between blocks.
    #[nonblocking]
    pub unsafe fn clear(&self) {
        // SAFETY: no graph is being processed, so nothing else uses it.
        unsafe { (*self.line.get()).reset() };
    }
}

impl SharedProcessor for Late {
    #[nonblocking]
    unsafe fn process(
        &self,
        input: &PlanarAudioBuffer,
        _sidechain: &PlanarAudioBuffer,
        output: &mut PlanarAudioBuffer,
        frames: usize,
    ) {
        // SAFETY: the caller runs this node on one thread at a time.
        let line = unsafe { &mut *self.line.get() };
        for (channel, side) in output.stereo_mut(frames).into_iter().enumerate() {
            side.copy_from_slice(input.channel(channel, frames));
            line.process_channel_in_place(channel, side);
        }
        line.commit_block(frames);
    }
}

/// An effect as the player keeps it.
#[derive(Clone)]
pub(crate) struct Stage {
    pub id: Id,
    /// What it is set to. One the song no longer has is switched off and stays
    /// until it has faded out; one that works late stays until the song stops,
    /// as the chain could not be read less far ahead without a jump.
    pub setting: Setting,
    pub live: bool,
    pub effect: Arc<SharedEffect>,
}

/// The stages of a chain that was `old` and is to be `wanted`: those in the
/// same order as before go on, the others fade out where they are and in where
/// they belong. True if that is another chain than before.
pub(crate) fn merge(
    old: &[Stage],
    wanted: &[(Id, Setting)],
    sounding: bool,
    at_rest: bool,
    rate: SampleRate,
) -> (Vec<Stage>, bool) {
    let same = |a: &Stage, b: &(Id, Setting)| a.id == b.0 && a.setting.kind == b.1.kind;
    // The length of the longest common run from each pair of places on.
    let mut common = vec![vec![0_usize; wanted.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..wanted.len()).rev() {
            common[i][j] = if same(&old[i], &wanted[j]) {
                common[i + 1][j + 1] + 1
            } else {
                common[i + 1][j].max(common[i][j + 1])
            };
        }
    }
    let mut stages = Vec::new();
    let mut changed = false;
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < wanted.len() {
        if i < old.len() && j < wanted.len() && same(&old[i], &wanted[j]) {
            stages.push(Stage {
                setting: wanted[j].1,
                live: true,
                ..old[i].clone()
            });
            (i, j) = (i + 1, j + 1);
        } else if j == wanted.len() || (i < old.len() && common[i + 1][j] >= common[i][j + 1]) {
            let gone = &old[i];
            i += 1;
            let removable = gone.effect.latency == 0 || at_rest;
            if !gone.live && gone.effect.is_idle() && removable {
                changed = true;
                continue;
            }
            stages.push(Stage {
                setting: gone.setting.off(),
                live: false,
                ..gone.clone()
            });
        } else {
            let (id, setting) = wanted[j];
            j += 1;
            changed = true;
            stages.push(Stage {
                id,
                setting,
                live: true,
                effect: Arc::new(SharedEffect::new(setting, sounding, rate)),
            });
        }
    }
    // However many are taken out without ever stopping, there is a limit to how
    // far ahead can be read; past it, the oldest goes with a small jump.
    while stages.iter().filter(|s| s.effect.latency > 0).count() > MAX_EFFECTS {
        let Some(at) = stages.iter().position(|s| !s.live && s.effect.latency > 0) else {
            break;
        };
        stages.remove(at);
        changed = true;
    }
    (stages, changed)
}

/// What the song asks of effects that this version cannot do, in plain words.
pub(crate) fn notes(song: &Song) -> Vec<String> {
    let mut notes = Vec::new();
    for (owner, chain) in song.effect_chains() {
        let Some(part) = song.part_of(owner) else {
            continue;
        };
        let lane = part.lanes.iter().find(|l| l.id == owner);
        let place = &lane.map_or(&part.name, |l| &l.name);
        for effect in chain {
            match effect.known_kind() {
                Err(kind) => notes.push(format!(
                    "{place:?} has an effect this version does not have, {kind:?}; it is left out"
                )),
                Ok(kind) => {
                    let unknown = effect.unknown_settings();
                    if !unknown.is_empty() {
                        notes.push(format!(
                            "{place:?}: this version does not have these settings of the {}: {}",
                            kind.name(),
                            unknown.join(", ")
                        ));
                    }
                }
            }
        }
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonewood_project::effects::Settings;

    const RATE: SampleRate = SampleRate::Hz48000;

    fn effect(kind: EffectKind, given: &[(&str, serde_json::Value)]) -> Effect {
        let given: Settings = given
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        let mut settings = kind.starting_settings(&given);
        let mut bands = Vec::new();
        if kind.bands() > 0 {
            bands.push(std::mem::take(&mut settings));
        }
        Effect {
            id: 1,
            kind: kind.name().into(),
            bypass: false,
            blend: kind.starting_blend(),
            settings,
            bands,
            extra: Default::default(),
        }
    }

    fn setting(kind: EffectKind, given: &[(&str, serde_json::Value)]) -> Setting {
        Setting::of(&effect(kind, given)).expect("known")
    }

    #[test]
    fn new_effects_start_as_the_processors_do() {
        for (name, character) in ["vca", "fet", "opto", "bus_glue"]
            .into_iter()
            .zip(Character::ALL)
        {
            let s = setting(EffectKind::Compressor, &[("character", name.into())]);
            assert_eq!(s.compression(), character.starting_point());
        }
        for (name, kind) in ["room", "plate", "hall", "spring"]
            .into_iter()
            .zip(ReverbKind::ALL)
        {
            let s = setting(EffectKind::Reverb, &[("space", name.into())]);
            assert_eq!(s.reverb(), kind.starting_point());
        }
        let s = setting(EffectKind::DeEsser, &[]);
        assert_eq!(s.de_essing(), DeEssing::default());
        let s = setting(EffectKind::Saturation, &[]);
        assert_eq!(s.saturation(), Saturation::default());
        let s = setting(EffectKind::Delay, &[]);
        assert_eq!(s.delay(), DelaySettings::default());
        let s = setting(EffectKind::DrumGate, &[]);
        assert_eq!(s.gating(), Gating::default());
        let s = setting(EffectKind::TransientShaper, &[]);
        assert_eq!(s.shaping(), Shaping::default());
        for (name, kind) in ["clean", "crunch", "lead", "bass"]
            .into_iter()
            .zip(AmpKind::ALL)
        {
            let s = setting(EffectKind::Amp, &[("character", name.into())]);
            let want = AmpSettings {
                kind,
                ..Default::default()
            };
            assert_eq!(s.amp(), want);
        }
        for (effect, kind) in [
            (EffectKind::Chorus, ModKind::Chorus),
            (EffectKind::Phaser, ModKind::Phaser),
            (EffectKind::Tremolo, ModKind::Tremolo),
        ] {
            let s = setting(effect, &[]);
            assert_eq!(s.modulation(), ModulationSettings::of(kind));
            assert!(!s.follows_tempo());
            assert!(setting(effect, &[("note", "half".into())]).follows_tempo());
        }
        let s = setting(EffectKind::Gain, &[]);
        assert_eq!(s.gain(), GainSettings::default());
        assert!(!s.follows_tempo());
        let s = setting(EffectKind::Eq, &[]);
        let q = 0.707;
        assert_eq!(
            s.band(0),
            Band {
                q,
                ..Band::default()
            }
        );
        assert_eq!(s.band(11), s.band(0));
    }

    #[test]
    fn every_value_arrives_where_it_belongs() {
        let s = setting(
            EffectKind::Eq,
            &[
                ("on", true.into()),
                ("shape", "high_cut".into()),
                ("slope_db_per_octave", 48.into()),
                ("placement", "side".into()),
                ("frequency_centi_hz", 123_456.into()),
                ("gain_centi_db", (-321).into()),
                ("q", 2500.into()),
                ("range_centi_db", (-600).into()),
                ("threshold_centi_db", (-2450).into()),
                ("ratio", 3500.into()),
                ("attack_us", 1500.into()),
                ("release_us", 250_500.into()),
            ],
        );
        let band = Band {
            on: true,
            kind: BandKind::HighCut { slope: 48 },
            placement: Placement::Side,
            hz: 1234.56,
            gain_db: -3.21,
            q: 2.5,
            dynamics: Some(Dynamics {
                threshold_db: -24.5,
                ratio: 3.5,
                range_db: -6.0,
                attack_ms: 1.5,
                release_ms: 250.5,
            }),
        };
        assert_eq!(s.band(0), band);
        let s = setting(
            EffectKind::Compressor,
            &[
                ("threshold_centi_db", (-1250).into()),
                ("makeup_centi_db", 350.into()),
                ("key_low_cut_centi_hz", 9000.into()),
            ],
        );
        let c = s.compression();
        assert_eq!(
            (c.threshold_db, c.makeup_db, c.key_low_cut_hz),
            (-12.5, 3.5, 90.0)
        );
        let s = setting(
            EffectKind::Delay,
            &[
                ("note", "free".into()),
                ("time_us", 333_500.into()),
                ("feedback", 500.into()),
                ("ping_pong", true.into()),
                ("duck_release_us", 90_000.into()),
            ],
        );
        let d = s.delay();
        assert_eq!((d.time, d.feedback), (DelayTime::Ms(333.5), 0.5));
        assert_eq!((d.ping_pong, d.duck_release_ms), (true, 90.0));
        assert_eq!(Setting::unpack(s.kind, &s.pack()), s);
        let s = setting(
            EffectKind::DrumGate,
            &[
                ("threshold_centi_db", (-4150).into()),
                ("hysteresis_centi_db", 350.into()),
                ("ratio", 2500.into()),
                ("most_centi_db", 1850.into()),
                ("attack_us", 250.into()),
                ("hold_us", 80_500.into()),
                ("release_us", 120_250.into()),
                ("key_low_cut_centi_hz", 8_050.into()),
                ("key_high_cut_centi_hz", 400_050.into()),
            ],
        );
        let gating = Gating {
            on: true,
            threshold_db: -41.5,
            hysteresis_db: 3.5,
            ratio: 2.5,
            most_db: 18.5,
            attack_ms: 0.25,
            hold_ms: 80.5,
            release_ms: 120.25,
            key_low_cut_hz: 80.5,
            key_high_cut_hz: 4000.5,
            listen: false,
        };
        assert_eq!(s.gating(), gating);
        let s = setting(
            EffectKind::TransientShaper,
            &[
                ("attack_centi_db", 650.into()),
                ("sustain_centi_db", (-350).into()),
                ("attack_us", 12_500.into()),
                ("sustain_us", 450_500.into()),
                ("output_centi_db", (-250).into()),
            ],
        );
        let shaping = Shaping {
            on: true,
            attack_db: 6.5,
            sustain_db: -3.5,
            attack_ms: 12.5,
            sustain_ms: 450.5,
            output_db: -2.5,
        };
        assert_eq!(s.shaping(), shaping);
        let s = setting(
            EffectKind::Amp,
            &[
                ("character", "lead".into()),
                ("gain", 7_500.into()),
                ("bass_centi_db", 150.into()),
                ("mid_centi_db", (-250).into()),
                ("treble_centi_db", 350.into()),
                ("output_centi_db", (-450).into()),
            ],
        );
        let amp = AmpSettings {
            on: true,
            kind: AmpKind::Lead,
            gain: 7.5,
            bass_db: 1.5,
            mid_db: -2.5,
            treble_db: 3.5,
            output_db: -4.5,
        };
        assert_eq!(s.amp(), amp);
        let s = setting(
            EffectKind::Phaser,
            &[
                ("rate_milli_hz", 1_250.into()),
                ("depth", 250.into()),
                ("width", 750.into()),
                ("feedback", 125.into()),
            ],
        );
        let m = s.modulation();
        assert_eq!((m.rate, m.depth), (ModRate::Hz(1.25), 0.25));
        assert_eq!((m.width, m.feedback, m.shape), (0.75, 0.125, 0.0));
        let s = setting(
            EffectKind::Tremolo,
            &[
                ("note", "eighth".into()),
                ("feel", "triplet".into()),
                ("shape", 875.into()),
            ],
        );
        let m = s.modulation();
        let rate = ModRate::Note(NoteLength::Eighth, NoteFeel::Triplet);
        assert_eq!((m.rate, m.feedback, m.shape), (rate, 0.0, 0.875));
        let s = setting(
            EffectKind::Gain,
            &[
                ("gain_centi_db", (-650).into()),
                ("trim_left_centi_db", 150.into()),
                ("trim_right_centi_db", (-250).into()),
                ("invert_right", true.into()),
            ],
        );
        let gain = GainSettings {
            on: true,
            gain_db: -6.5,
            trim_db: [1.5, -2.5],
            invert: [false, true],
        };
        assert_eq!(s.gain(), gain);
    }

    #[test]
    fn a_chain_keeps_what_stays_in_order_and_fades_the_rest() {
        let s = |kind| setting(kind, &[]);
        let list = |ids: &[Id]| -> Vec<(Id, Setting)> {
            let kinds = [EffectKind::Eq, EffectKind::Saturation, EffectKind::Reverb];
            ids.iter().map(|&i| (i, s(kinds[i as usize % 3]))).collect()
        };
        let next = |old: &[Stage], ids: &[Id], rest| merge(old, &list(ids), true, rest, RATE);
        let shape = |stages: &[Stage]| -> Vec<(Id, bool)> {
            stages.iter().map(|s| (s.id, s.live)).collect()
        };
        let (first, changed) = next(&[], &[0, 1, 2], false);
        assert!(changed);
        let (same, changed) = next(&first, &[0, 1, 2], false);
        assert!(!changed);
        assert!(Arc::ptr_eq(&same[1].effect, &first[1].effect));
        // Moved: a new one at the end, and the old one fades out.
        let (moved, changed) = next(&first, &[1, 2, 0], false);
        assert!(changed);
        assert_eq!(shape(&moved), [(0, false), (1, true), (2, true), (0, true)]);
        assert!(Arc::ptr_eq(&moved[2].effect, &first[2].effect));
        assert!(!Arc::ptr_eq(&moved[3].effect, &first[0].effect));
        // Taken out and put back before it had gone.
        let (out, changed) = next(&first, &[0, 2], false);
        assert!(!changed, "the same chain, with one switched off");
        assert_eq!(shape(&out), [(0, true), (1, false), (2, true)]);
        let (back, _) = next(&out, &[0, 1, 2], false);
        assert!(Arc::ptr_eq(&back[1].effect, &first[1].effect));
        // Gone once faded; one that works late once nothing sounds.
        let (none, _) = next(&first, &[], false);
        for stage in &none {
            stage.effect.idle.store(true, Ordering::Relaxed);
        }
        assert_eq!(shape(&next(&none, &[], false).0), [(1, false)]);
        assert!(next(&none, &[], true).0.is_empty());
        // There is a limit to what is kept.
        let mut stages = Vec::new();
        for i in 0..40 {
            stages = next(&stages, &[3 * i + 1], false).0;
        }
        assert_eq!(stages.len(), MAX_EFFECTS);
        assert_eq!(stages.iter().filter(|s| s.live).count(), 1);
    }
}
