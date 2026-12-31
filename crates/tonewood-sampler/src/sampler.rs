//! From MIDI to voices: which regions play, which stop, and which make room.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_dsp::SampleRate;
use tonewood_kernel::MidiMessage;

use crate::instrument::Instrument;
use crate::interpolate::Filters;
use crate::region::{CcRange, RegionSpec, Trigger};
use crate::stream::{streams, DiskCounts, SampleStreamer, BYTES_PER_VOICE as RING_BYTES};
use crate::voice::{die_away, Cause, Surroundings, Voice, BYTES_PER_VOICE, TICK};

const MOST_VOICES: usize = 256;
const SUSTAIN: usize = 64;
/// How fast controllers and pitch bend take effect.
const GLIDE_SECS: f64 = 0.005;
/// How fast the end of something cut off dies away.
const TAIL_SECS: f64 = 0.001;
/// What a voice that has been let go counts for when one has to give way.
const RELEASED_COUNTS: f32 = 0.25;
/// Frames that [`render`] plays between two visits to the disk.
const OFFLINE_BLOCK: usize = 64;
/// Where chance starts.
const SEED: u64 = 0x9E37_79B9_7F4A_7C15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SamplerConfig {
    pub rate: SampleRate,
    /// Voices that play at once, from 1 to 256. When there are more, the
    /// quietest fades out, first of all those whose key is up.
    pub voices: usize,
    pub max_open_files: usize,
}

impl Default for SamplerConfig {
    fn default() -> Self {
        Self {
            rate: SampleRate::Hz48000,
            voices: 64,
            max_open_files: 64,
        }
    }
}

/// A MIDI message at a frame of the block. All channels are alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SamplerEvent {
    pub offset: u32,
    pub message: MidiMessage,
}

/// How a sampler is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SamplerStats {
    /// Sounding now, those that fade out included, and at most so far.
    pub voices: usize,
    pub most_voices: usize,
    /// Voices that made room for others.
    pub stolen: u64,
    /// Frames that the disk delivered too late, summed over all voices.
    pub missed_frames: u64,
    /// Samples that could not be read any further.
    pub disk_errors: u64,
    pub frames_read: u64,
    pub most_open_files: usize,
}

#[derive(Default)]
struct Counts {
    voices: AtomicUsize,
    most_voices: AtomicUsize,
    stolen: AtomicU64,
}

/// Reads a sampler's [`SamplerStats`] from any thread.
#[derive(Clone)]
pub struct StatsHandle {
    counts: Arc<Counts>,
    disk: Arc<DiskCounts>,
}

impl StatsHandle {
    pub fn read(&self) -> SamplerStats {
        let (c, d) = (&self.counts, &self.disk);
        SamplerStats {
            voices: c.voices.load(Ordering::Relaxed),
            most_voices: c.most_voices.load(Ordering::Relaxed),
            stolen: c.stolen.load(Ordering::Relaxed),
            missed_frames: d.missed_frames.load(Ordering::Relaxed),
            disk_errors: d.errors.load(Ordering::Relaxed),
            frames_read: d.frames_read.load(Ordering::Relaxed),
            most_open_files: d.most_open.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Key {
    down: bool,
    /// Up, but the pedal holds its notes.
    pedalled: bool,
    velocity: u8,
    since: u64,
}

/// Everything but the instrument.
struct State {
    voices: Vec<Voice>,
    /// How many may play; there are some more to fade out in.
    limit: usize,
    filters: Arc<Filters>,
    rate: f64,
    glide: f32,
    tail: f32,
    clock: u64,
    until_tick: usize,
    controllers: [u8; 128],
    bend: f32,
    keys: [Key; 128],
    last_switch: Option<u8>,
    /// How often each region would have played, for round robins.
    turns: Vec<u32>,
    event: u64,
    /// Voices started by the event at hand.
    started: usize,
    random: u64,
    /// What was cut off dies away here.
    cut: [f32; 2],
    counts: Arc<Counts>,
}

/// The audio thread's half of a sampler: plays an [`Instrument`].
///
/// Only `new` allocates. The same notes give the same audio bit for bit, at
/// any block size, as long as the disk keeps up. Drop it off the audio thread.
pub struct Sampler {
    instrument: Arc<Instrument>,
    state: State,
    disk: Arc<DiskCounts>,
}

#[nonblocking]
fn holds(range: &CcRange, value: u8) -> bool {
    (range.lo..=range.hi).contains(&value)
}

impl Sampler {
    pub fn new(instrument: Arc<Instrument>, config: SamplerConfig) -> (Self, SampleStreamer) {
        let limit = config.voices.clamp(1, MOST_VOICES);
        let pool = limit + (limit / 4).max(8);
        let disk = Arc::new(DiskCounts::default());
        let (audio, streamer) = streams(&instrument, pool, config.max_open_files, &disk);
        let rate = config.rate.as_f64();
        let state = State {
            voices: audio.into_iter().map(Voice::new).collect(),
            limit,
            filters: Filters::shared(),
            rate,
            glide: 1.0 - (-(TICK as f64) / (GLIDE_SECS * rate)).exp() as f32,
            tail: (-1.0 / (TAIL_SECS * rate)).exp() as f32,
            clock: 0,
            until_tick: 0,
            controllers: instrument.controllers,
            bend: 0.0,
            keys: [Key::default(); 128],
            last_switch: instrument.sw_default,
            turns: vec![0; instrument.regions.len()],
            event: 0,
            started: 0,
            random: SEED,
            cut: [0.0; 2],
            counts: Arc::new(Counts::default()),
        };
        let sampler = Self {
            instrument,
            state,
            disk,
        };
        (sampler, streamer)
    }

    pub fn stats(&self) -> StatsHandle {
        StatsHandle {
            counts: Arc::clone(&self.state.counts),
            disk: Arc::clone(&self.disk),
        }
    }

    /// What this sampler takes in memory besides the instrument.
    pub fn resident_bytes(&self) -> u64 {
        let state = &self.state;
        let voices = state.voices.len() * (RING_BYTES + BYTES_PER_VOICE);
        (voices + 4 * state.turns.len()) as u64
    }

    /// Silent and as new, but for chance and round robins: they go on as after
    /// `turn` key presses. Without a fade, so only for when nothing sounds.
    #[nonblocking]
    pub fn reset(&mut self, turn: u32) {
        let state = &mut self.state;
        for voice in state.voices.iter_mut().filter(|v| v.active) {
            voice.cut();
        }
        state.cut = [0.0; 2];
        state.clock = 0;
        state.until_tick = 0;
        state.controllers = self.instrument.controllers;
        state.bend = 0.0;
        state.keys = [Key::default(); 128];
        state.last_switch = self.instrument.sw_default;
        state.turns.fill(turn);
        state.event = 0;
        state.started = 0;
        // Never 0, as the lowest bit is set.
        state.random = SEED ^ (u64::from(turn) << 1).wrapping_mul(SEED);
    }

    /// Takes in a message before the next frame.
    #[nonblocking]
    pub fn tell(&mut self, message: MidiMessage) {
        self.state.message(&self.instrument, message);
    }

    /// Whether anything sounds.
    #[nonblocking]
    pub fn is_silent(&self) -> bool {
        self.state.cut == [0.0; 2] && self.state.voices.iter().all(|v| !v.active)
    }

    /// Renders both sides, replacing what is there. `events` are in order;
    /// those past the end of the block take effect at its end.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], events: &[SamplerEvent]) {
        let frames = left.len().min(right.len());
        left.fill(0.0);
        right.fill(0.0);
        let mut events = events.iter().peekable();
        let mut at = 0;
        while at < frames {
            while let Some(event) = events.next_if(|e| e.offset as usize <= at) {
                self.state.message(&self.instrument, event.message);
            }
            if self.state.until_tick == 0 {
                self.state.until_tick = TICK;
                self.state.tick(&self.instrument);
            }
            let next = events.peek().map_or(frames, |e| e.offset as usize);
            let n = (next.min(frames) - at).min(self.state.until_tick);
            self.state.render(
                &self.instrument,
                &mut left[at..at + n],
                &mut right[at..at + n],
            );
            at += n;
        }
        for event in events {
            self.state.message(&self.instrument, event.message);
        }
        let playing = self.state.voices.iter().filter(|v| v.active).count();
        self.state.counts.voices.store(playing, Ordering::Relaxed);
    }
}

impl State {
    /// Voices and what they need to know, apart.
    #[nonblocking]
    fn split<'a>(&'a mut self, instrument: &'a Instrument) -> (&'a mut [Voice], Surroundings<'a>) {
        let around = Surroundings {
            instrument,
            filters: &self.filters,
            controllers: &self.controllers,
            bend: self.bend,
            rate: self.rate,
            glide: self.glide,
            tail: self.tail,
        };
        (&mut self.voices, around)
    }

    #[nonblocking]
    fn tick(&mut self, instrument: &Instrument) {
        let (voices, around) = self.split(instrument);
        for voice in voices.iter_mut().filter(|v| v.active) {
            voice.tick(&around);
        }
    }

    #[nonblocking]
    fn render(&mut self, instrument: &Instrument, left: &mut [f32], right: &mut [f32]) {
        let (voices, around) = self.split(instrument);
        for voice in voices.iter_mut().filter(|v| v.active) {
            voice.render(left, right, &around);
        }
        if self.cut != [0.0; 2] {
            die_away(&mut self.cut, self.tail, left, right);
        }
        self.clock += left.len() as u64;
        self.until_tick -= left.len();
    }

    /// From 0 to just under 1. Always the same row of numbers.
    #[nonblocking]
    fn next_random(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 40) as f32 / (1 << 24) as f32
    }

    #[nonblocking]
    fn message(&mut self, instrument: &Instrument, message: MidiMessage) {
        match message {
            MidiMessage::NoteOn { key, velocity, .. } => {
                self.press(instrument, key.min(127), velocity.min(127));
            }
            MidiMessage::NoteOff { key, .. } => self.lift(instrument, key.min(127)),
            MidiMessage::ControlChange {
                controller, value, ..
            } => self.control(instrument, controller.min(127), value.min(127)),
            MidiMessage::PitchBend { value, .. } => {
                let away = f32::from(value.min(0x3FFF)) - 8_192.0;
                self.bend = if away > 0.0 {
                    away / 8_191.0
                } else {
                    away / 8_192.0
                };
            }
            MidiMessage::SystemReset => self.silence(),
            _ => {}
        }
    }

    #[nonblocking]
    fn begin_event(&mut self) -> f32 {
        self.event += 1;
        self.started = 0;
        self.next_random()
    }

    #[nonblocking]
    fn press(&mut self, instrument: &Instrument, key: u8, velocity: u8) {
        let k = usize::from(key);
        if instrument.switches[k] {
            self.last_switch = Some(key);
        }
        let others = self.keys.iter().enumerate().any(|(i, s)| i != k && s.down);
        self.keys[k] = Key {
            down: true,
            pedalled: false,
            velocity,
            since: self.clock,
        };
        let random = self.begin_event();
        for &i in instrument.on_press(key) {
            let spec = &instrument.regions[i as usize].spec;
            let now = match spec.trigger {
                Trigger::First => !others,
                Trigger::Legato => others,
                _ => true,
            };
            if now && self.takes_part(spec, i, velocity, random) {
                self.start(instrument, i, key, velocity, true, 0.0);
            }
        }
    }

    /// Whether a region's conditions hold. A round robin counts on.
    #[nonblocking]
    fn takes_part(&mut self, spec: &RegionSpec, i: u32, velocity: u8, random: f32) -> bool {
        let [soft, loud] = spec.velocities;
        let [low, high] = spec.random;
        let holds = (soft..=loud).contains(&velocity)
            && random >= low
            && (random < high || high >= 1.0)
            && spec
                .cc_ranges
                .iter()
                .all(|r| holds(r, self.controllers[usize::from(r.cc)]))
            && spec
                .sw_last
                .map_or(true, |key| self.last_switch.map(i32::from) == Some(key));
        if !holds || spec.seq_length <= 1 {
            return holds;
        }
        let turn = &mut self.turns[i as usize];
        let this = *turn % spec.seq_length + 1;
        *turn = this;
        this == spec.seq_position
    }

    #[nonblocking]
    fn lift(&mut self, instrument: &Instrument, key: u8) {
        let k = usize::from(key);
        if !self.keys[k].down {
            return;
        }
        self.keys[k].down = false;
        let pedal = self.controllers[SUSTAIN] >= 64;
        self.keys[k].pedalled = pedal;
        self.let_go(instrument, key, |spec| !pedal || !spec.sustain_pedal);
        self.play_released(instrument, key, |spec| match spec.trigger {
            Trigger::ReleaseKey => true,
            _ => !pedal || !spec.sustain_pedal,
        });
    }

    /// The pedal is up: ends what it alone held.
    #[nonblocking]
    fn lift_pedal(&mut self, instrument: &Instrument) {
        for key in 0..128_u8 {
            let state = &mut self.keys[usize::from(key)];
            if std::mem::take(&mut state.pedalled) && !state.down {
                self.let_go(instrument, key, |spec| spec.sustain_pedal);
                self.play_released(instrument, key, |spec| {
                    spec.trigger == Trigger::Release && spec.sustain_pedal
                });
            }
        }
    }

    #[nonblocking]
    fn let_go(&mut self, instrument: &Instrument, key: u8, which: impl Fn(&RegionSpec) -> bool) {
        for voice in &mut self.voices {
            let spec = &instrument.regions[voice.cause.region as usize].spec;
            if voice.active && voice.cause.held && voice.cause.key == key && which(spec) {
                voice.release();
            }
        }
    }

    /// Plays the regions for the end of a note.
    #[nonblocking]
    fn play_released(
        &mut self,
        instrument: &Instrument,
        key: u8,
        which: impl Fn(&RegionSpec) -> bool,
    ) {
        if instrument.on_release(key).is_empty() {
            return;
        }
        let Key {
            velocity, since, ..
        } = self.keys[usize::from(key)];
        let held_secs = ((self.clock - since) as f64 / self.rate) as f32;
        let random = self.begin_event();
        for &i in instrument.on_release(key) {
            let spec = &instrument.regions[i as usize].spec;
            if which(spec) && self.takes_part(spec, i, velocity, random) {
                self.start(instrument, i, key, velocity, false, held_secs);
            }
        }
    }

    #[nonblocking]
    fn control(&mut self, instrument: &Instrument, controller: u8, value: u8) {
        let c = usize::from(controller);
        let before = std::mem::replace(&mut self.controllers[c], value);
        match controller {
            // All sound off; all notes off.
            120 => self.silence(),
            123..=127 => {
                for key in 0..128 {
                    self.lift(instrument, key);
                }
            }
            _ => {}
        }
        if c == SUSTAIN && before >= 64 && value < 64 {
            self.lift_pedal(instrument);
        }
        if instrument.on_controller.is_empty() {
            return;
        }
        let random = self.begin_event();
        for &i in &instrument.on_controller {
            let region = &instrument.regions[i as usize];
            let enters = region.spec.cc_triggers.iter();
            let mut enters = enters.filter(|r| r.cc == controller);
            if enters.any(|r| holds(r, value) && !holds(r, before))
                && self.takes_part(&region.spec, i, value, random)
            {
                let key = region.center.round().clamp(0.0, 127.0) as u8;
                self.start(instrument, i, key, value, false, 0.0);
            }
        }
    }

    /// Everything off, without a click.
    #[nonblocking]
    fn silence(&mut self) {
        self.keys = [Key::default(); 128];
        for voice in self.voices.iter_mut().filter(|v| v.active) {
            voice.fade_fast(self.rate);
        }
    }

    #[nonblocking]
    fn start(
        &mut self,
        instrument: &Instrument,
        region: u32,
        key: u8,
        velocity: u8,
        held: bool,
        held_secs: f32,
    ) {
        let this = &instrument.regions[region as usize];
        for voice in self.voices.iter_mut().filter(|v| v.active) {
            let other = &instrument.regions[voice.cause.region as usize];
            if other.spec.off_by == Some(this.spec.group) && voice.cause.event != self.event {
                voice.choke(other, self.rate);
            }
        }
        // More than all voices for one key would only steal from each other.
        if this.audio.is_none() || self.started == self.limit {
            return;
        }
        self.started += 1;
        let random = [self.next_random(), self.next_random(), self.next_random()];
        let cause = Cause {
            region,
            key,
            velocity,
            event: self.event,
            held,
            held_secs,
            random,
        };
        self.make_room();
        let Some(free) = self.voices.iter().position(|v| !v.active) else {
            return;
        };
        let clock = self.clock;
        let (voices, around) = self.split(instrument);
        voices[free].start(cause, clock, &around);
        let playing = self.voices.iter().filter(|v| v.active).count();
        self.counts
            .most_voices
            .fetch_max(playing, Ordering::Relaxed);
    }

    /// Makes sure that one more voice can start.
    #[nonblocking]
    fn make_room(&mut self) {
        let playing = self.voices.iter().filter(|v| v.active && !v.fading).count();
        if playing >= self.limit {
            let counts = |v: &Voice| {
                if v.released {
                    v.loudness * RELEASED_COUNTS
                } else {
                    v.loudness
                }
            };
            let playing = self.voices.iter_mut().filter(|v| v.active && !v.fading);
            let least = playing.min_by(|a, b| {
                let by_level = counts(a).total_cmp(&counts(b));
                by_level.then(a.cause.event.cmp(&b.cause.event))
            });
            if let Some(voice) = least {
                voice.fade_fast(self.rate);
                self.counts.stolen.fetch_add(1, Ordering::Relaxed);
            }
        }
        if self.voices.iter().all(|v| v.active) {
            // No time left to fade: only its last frame does.
            let fading = self.voices.iter_mut().filter(|v| v.fading);
            if let Some(voice) = fading.min_by(|a, b| a.loudness.total_cmp(&b.loudness)) {
                let last = voice.cut();
                self.cut[0] += last[0];
                self.cut[1] += last[1];
            }
        }
    }
}

/// Renders offline, with the disk in step: nothing is ever late, and the
/// result is always the same. `events` are in order, at frames from the start.
pub fn render(
    sampler: &mut Sampler,
    streamer: &mut SampleStreamer,
    events: &[(u64, MidiMessage)],
    frames: usize,
) -> [Vec<f32>; 2] {
    let mut audio = [vec![0.0; frames], vec![0.0; frames]];
    let [left, right] = &mut audio;
    let mut events = events.iter().peekable();
    let mut here = Vec::new();
    let blocks = left.chunks_mut(OFFLINE_BLOCK);
    for (i, (left, right)) in blocks.zip(right.chunks_mut(OFFLINE_BLOCK)).enumerate() {
        let start = (i * OFFLINE_BLOCK) as u64;
        here.clear();
        while let Some((at, message)) = events.next_if(|e| e.0 < start + left.len() as u64) {
            here.push(SamplerEvent {
                offset: at.saturating_sub(start) as u32,
                message: *message,
            });
        }
        sampler.process(left, right, &here);
        streamer.fill();
    }
    audio
}
