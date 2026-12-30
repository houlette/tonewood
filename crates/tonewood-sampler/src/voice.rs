//! One sounding sample: where it reads from, how fast, and how loud.

use std::f32::consts::{FRAC_PI_2, SQRT_2};

use rtsan_standalone::nonblocking;

use crate::envelope::Envelope;
use crate::instrument::{Audio, Instrument, Region};
use crate::interpolate::{Filters, FASTEST, REACH};
use crate::region::{from_controllers, Fade, LoopMode, OffMode};
use crate::stream::VoiceStream;

/// Controllers and pitch bend move the sound this often, on a grid of the
/// sampler's own that does not depend on the size of the blocks.
pub(crate) const TICK: usize = 32;
/// Frames of the sample at hand, around those being played.
const BUFFER: usize = 2_048;
/// The most that is used up in one go, and what the filter needs after it.
const MOST_USED: usize = TICK * FASTEST as usize + REACH + 1;
const SCRATCH: usize = 256;
/// One frame of the sample per frame of the output.
const ONE: u64 = 1 << 32;
/// A choked or stolen voice is gone after this.
const FADE_SECS: f32 = 0.006;
/// Quieter than this (-120 dBFS) is over.
const SILENT: f32 = 1.0e-6;
const LOUDEST: f32 = 64.0;

/// What one voice takes in memory, without its ring.
pub(crate) const BYTES_PER_VOICE: usize = 4 * (2 * BUFFER + 2 * SCRATCH);

/// What played a voice.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cause {
    pub region: u32,
    pub key: u8,
    pub velocity: u8,
    /// Counts key presses and the like: voices of one do not choke each other.
    pub event: u64,
    /// Whether letting go of the key ends it.
    pub held: bool,
    /// How long the key was held, for `rt_decay`.
    pub held_secs: f32,
    /// From 0 to 1: for the level, the pitch and the start.
    pub random: [f32; 3],
}

/// What all voices share.
pub(crate) struct Surroundings<'a> {
    pub instrument: &'a Instrument,
    pub filters: &'a Filters,
    pub controllers: &'a [u8; 128],
    /// -1 to 1.
    pub bend: f32,
    pub rate: f64,
    /// How much of the way to a new setting is gone in one tick.
    pub glide: f32,
    /// What is left of a cut-off end after each frame.
    pub tail: f32,
}

pub(crate) struct Voice {
    pub active: bool,
    pub cause: Cause,
    /// When it started, by the sampler's clock.
    pub since: u64,
    /// The key and the pedal have let go of it.
    pub released: bool,
    /// Choked or stolen: it makes room by itself.
    pub fading: bool,
    /// About how loud it is.
    pub loudness: f32,
    peak: f32,

    stream: VoiceStream,
    wants_disk: bool,
    audio: Audio,
    channels: usize,
    loop_mode: LoopMode,
    /// The next frame of the file, while it comes from memory.
    file_at: u64,
    first: u64,
    /// A loop that is all in memory.
    memory_loop: Option<(u64, u64)>,
    from_disk: bool,
    /// Frames fetched so far, and there are in all. Loops count every turn.
    fetched: u64,
    total: u64,

    buffer: [Box<[f32]>; 2],
    filled: usize,
    /// The frame being played.
    at: usize,
    frac: u32,
    /// Which frame of the whole the buffer starts with.
    base: i64,
    scratch: Box<[f32]>,

    /// Frames until it starts.
    wait: u64,
    step: u64,
    filter: usize,
    cents: f32,
    bend: f32,
    envelope: Envelope,
    fade: f32,
    fade_step: f32,
    level: f32,
    gains: [f32; 2],
    goals: [f32; 2],
    steps: [f32; 2],
    moves: bool,
    last: [f32; 2],
    /// It has ended, and what it stopped at is dying away.
    ended: bool,
}

/// -100 to 100 to a gain for each side: equal power, and 1 in the middle.
#[nonblocking]
fn pan_gains(pan: f32) -> [f32; 2] {
    if pan == 0.0 {
        return [1.0; 2];
    }
    let (right, left) = ((pan.clamp(-100.0, 100.0) + 100.0) / 200.0 * FRAC_PI_2).sin_cos();
    [SQRT_2 * left, SQRT_2 * right]
}

#[nonblocking]
fn from_db(db: f32) -> f32 {
    // Always a number that can be multiplied with 0.
    10.0_f32.powf(db.clamp(-400.0, 400.0) / 20.0)
}

/// Where the gains go with the controllers as they are.
#[nonblocking]
fn goals(region: &Region, level: f32, cc: &[u8; 128]) -> [f32; 2] {
    let spec = &region.spec;
    let mut gain = level * spec.cc_fade(cc);
    if !spec.volume_cc.is_empty() {
        gain *= from_db(from_controllers(&spec.volume_cc, cc));
    }
    for a in &spec.amplitude_cc {
        gain *= a.amount / 100.0 * f32::from(cc[usize::from(a.cc)]) / 127.0;
    }
    let gain = gain.clamp(-LOUDEST, LOUDEST);
    pan_gains(spec.pan + from_controllers(&spec.pan_cc, cc)).map(|side| side * gain)
}

#[nonblocking]
fn bend_cents(region: &Region, bend: f32) -> f32 {
    if bend >= 0.0 {
        bend * region.spec.bend_up
    } else {
        -bend * region.spec.bend_down
    }
}

/// Adds what is left of a sound that was cut off at `last`. Returns whether it
/// is over.
#[nonblocking]
pub(crate) fn die_away(
    last: &mut [f32; 2],
    tail: f32,
    left: &mut [f32],
    right: &mut [f32],
) -> bool {
    for (l, r) in left.iter_mut().zip(right) {
        *last = last.map(|x| x * tail);
        // At this very frame, whatever the size of the block.
        if last.iter().all(|x| x.abs() < SILENT) {
            *last = [0.0; 2];
            return true;
        }
        *l += last[0];
        *r += last[1];
    }
    false
}

impl Voice {
    pub fn new(stream: VoiceStream) -> Self {
        let nothing = Audio {
            sample: 0,
            head: 0,
            start: 0,
            end: 0,
            head_end: 0,
            loop_points: None,
        };
        Self {
            active: false,
            cause: Cause {
                region: 0,
                key: 0,
                velocity: 0,
                event: 0,
                held: false,
                held_secs: 0.0,
                random: [0.0; 3],
            },
            since: 0,
            released: false,
            fading: false,
            loudness: 0.0,
            peak: 0.0,
            stream,
            wants_disk: false,
            audio: nothing,
            channels: 1,
            loop_mode: LoopMode::None,
            file_at: 0,
            first: 0,
            memory_loop: None,
            from_disk: false,
            fetched: 0,
            total: 0,
            buffer: [vec![0.0; BUFFER].into(), vec![0.0; BUFFER].into()],
            filled: 0,
            at: 0,
            frac: 0,
            base: 0,
            scratch: vec![0.0; 2 * SCRATCH].into(),
            wait: 0,
            step: ONE,
            filter: 0,
            cents: 0.0,
            bend: 0.0,
            envelope: Envelope::new(&crate::region::RegionSpec::default().envelope, 48_000.0),
            fade: 1.0,
            fade_step: 0.0,
            level: 0.0,
            gains: [0.0; 2],
            goals: [0.0; 2],
            steps: [0.0; 2],
            moves: false,
            last: [0.0; 2],
            ended: false,
        }
    }

    #[nonblocking]
    pub fn start(&mut self, cause: Cause, since: u64, around: &Surroundings) {
        let region = &around.instrument.regions[cause.region as usize];
        let spec = &region.spec;
        let Some(audio) = region.audio else { return };
        let info = &around.instrument.samples[audio.sample].info;
        let (key, velocity) = (cause.key, cause.velocity);
        let [random_level, random_pitch, random_start] = cause.random;

        self.active = true;
        self.cause = cause;
        self.since = since;
        self.released = !cause.held;
        self.fading = false;
        self.ended = false;
        self.last = [0.0; 2];
        self.peak = 0.0;

        self.audio = audio;
        self.channels = info.channels;
        self.loop_mode = region.loop_mode;
        let start = audio.start + (random_start * spec.offset_random as f32) as u64;
        self.file_at = start.min(audio.end - 1);
        self.first = self.file_at;
        self.memory_loop = audio
            .loop_points
            .filter(|(_, end)| *end <= audio.head_end && self.file_at < *end);
        let turns =
            self.memory_loop.is_some() || audio.loop_points.is_some_and(|l| l.1 > audio.head_end);
        self.total = if turns {
            u64::MAX
        } else {
            audio.end - self.file_at
        };
        self.fetched = 0;
        self.from_disk = false;
        // A loop in memory that ends with the note plays on after it.
        self.wants_disk = audio.head_end < audio.end
            && !(self.memory_loop.is_some() && region.loop_mode == LoopMode::Continuous);
        if self.wants_disk {
            self.stream.start(cause.region, info.channels);
        }

        // Silence before the first frame, for the filter.
        for side in &mut self.buffer {
            side[..REACH].fill(0.0);
        }
        self.filled = REACH;
        self.at = REACH;
        self.base = -(REACH as i64);
        self.frac = 0;

        self.wait = (f64::from(spec.delay_secs) * around.rate).round() as u64;
        self.envelope = Envelope::new(&spec.envelope, around.rate);
        (self.fade, self.fade_step) = (1.0, 0.0);

        let fade = |fades: [Fade; 2], value, power| Fade::gain(fades[0], fades[1], value, power);
        let db = spec.volume_db + spec.amp_random_db * random_level
            - spec.rt_decay * cause.held_secs
            + spec.amp_keytrack * (i32::from(key) - spec.amp_center) as f32;
        self.level = from_db(db) * spec.amplitude / 100.0
            * spec.velocity_gain(velocity)
            * fade(spec.velocity_fades, velocity, spec.velocity_fade_power)
            * fade(spec.key_fades, key, spec.key_fade_power);
        self.moves = !(spec.volume_cc.is_empty()
            && spec.amplitude_cc.is_empty()
            && spec.pan_cc.is_empty()
            && spec.cc_fades_in.is_empty()
            && spec.cc_fades_out.is_empty());
        self.gains = goals(region, self.level, around.controllers);
        self.goals = self.gains;
        self.steps = [0.0; 2];
        // Until it has been heard.
        self.loudness = self.gains[0].abs().max(self.gains[1].abs());

        self.cents = (f64::from(spec.keytrack) * (f64::from(key) - region.center)) as f32
            + spec.tune
            + 100.0 * spec.transpose as f32
            + spec.pitch_veltrack * f32::from(velocity) / 127.0
            + spec.pitch_random * (2.0 * random_pitch - 1.0);
        self.bend =
            bend_cents(region, around.bend) + from_controllers(&spec.tune_cc, around.controllers);
        self.set_speed(around);
    }

    #[nonblocking]
    fn set_speed(&mut self, around: &Surroundings) {
        let info = &around.instrument.samples[self.audio.sample].info;
        let tuned = (f64::from(self.cents + self.bend) / 1200.0).exp2();
        let speed = tuned * f64::from(info.rate_hz) / around.rate;
        let speed = speed.clamp(1.0 / 1024.0, FASTEST);
        self.step = (speed * ONE as f64).round() as u64;
        self.filter = around.filters.index(speed);
    }

    /// Once every [`TICK`] frames of the sampler.
    #[nonblocking]
    pub fn tick(&mut self, around: &Surroundings) {
        let region = &around.instrument.regions[self.cause.region as usize];
        let near = |from: f32, to: f32, close: f32| {
            if (to - from).abs() < close {
                to
            } else {
                from + (to - from) * around.glide
            }
        };
        if self.moves {
            let goals = goals(region, self.level, around.controllers);
            self.gains = self.goals;
            for side in 0..2 {
                self.goals[side] = near(self.gains[side], goals[side], 1.0e-5);
                self.steps[side] = (self.goals[side] - self.gains[side]) / TICK as f32;
            }
        }
        let bend = bend_cents(region, around.bend)
            + from_controllers(&region.spec.tune_cc, around.controllers);
        if bend != self.bend {
            self.bend = near(self.bend, bend, 0.01);
            self.set_speed(around);
        }
        // A new voice first counts as loud as it is meant to be.
        if self.wait == 0 {
            self.loudness = self.peak.max(self.loudness * 0.98);
        }
        self.peak = 0.0;
    }

    /// The key, and the pedal, have let go.
    #[nonblocking]
    pub fn release(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        if self.loop_mode == LoopMode::OneShot {
            return;
        }
        self.envelope.release();
        if self.loop_mode != LoopMode::Sustain || self.total != u64::MAX {
            return;
        }
        let Audio { end, head_end, .. } = self.audio;
        if self.memory_loop.take().is_some() {
            self.total = self.fetched + (end - self.file_at);
        } else if let Some((first, loop_end)) = self.audio.loop_points {
            // The disk side turns until the first end of a turn from here on.
            let leaves = self.stream.leave_loop();
            let once = loop_end - head_end;
            let turns = leaves.saturating_sub(once).div_ceil(loop_end - first);
            let after = once + turns * (loop_end - first);
            self.total = (head_end - self.first) + after + (end - loop_end);
        }
    }

    /// Ends it as the region says: another one of its group plays.
    #[nonblocking]
    pub fn choke(&mut self, region: &Region, rate: f64) {
        match region.spec.off_mode {
            OffMode::Fast => self.fade_out(FADE_SECS, rate),
            OffMode::Time => self.fade_out(region.spec.off_secs.max(FADE_SECS), rate),
            OffMode::Normal => {
                self.released = true;
                self.envelope.release();
            }
        }
    }

    #[nonblocking]
    pub fn fade_fast(&mut self, rate: f64) {
        self.fade_out(FADE_SECS, rate);
    }

    #[nonblocking]
    fn fade_out(&mut self, secs: f32, rate: f64) {
        self.fading = true;
        self.fade_step = self.fade_step.max(1.0 / (secs * rate as f32));
    }

    /// Stops at once, and returns the last frame for the sampler to fade out.
    #[nonblocking]
    pub fn cut(&mut self) -> [f32; 2] {
        self.active = false;
        if self.wants_disk {
            self.stream.stop();
        }
        std::mem::take(&mut self.last)
    }

    /// Adds the next frames of the sample to the buffer.
    #[nonblocking]
    fn fetch(&mut self, instrument: &Instrument, frames: usize) {
        let mut left = frames;
        while left > 0 {
            let to = self.filled;
            let more = usize::try_from(self.total - self.fetched).unwrap_or(usize::MAX);
            if more == 0 {
                for side in &mut self.buffer {
                    side[to..to + left].fill(0.0);
                }
                self.filled += left;
                return;
            }
            let mut n = left.min(more);
            let source: &[f32] = if self.from_disk {
                n = n.min(SCRATCH);
                let out = &mut self.scratch[..n * self.channels];
                self.stream.read(out);
                out
            } else {
                let stop = self.memory_loop.map_or(self.audio.head_end, |l| l.1);
                if self.file_at >= stop {
                    match self.memory_loop {
                        Some((first, _)) => self.file_at = first,
                        None => self.from_disk = true,
                    }
                    continue;
                }
                n = n.min((stop - self.file_at) as usize);
                let head = &instrument.heads[self.audio.head];
                debug_assert_eq!(head.sample, self.audio.sample);
                let from = (self.file_at - head.start) as usize * self.channels;
                self.file_at += n as u64;
                &head.audio[from..from + n * self.channels]
            };
            for (c, side) in self.buffer.iter_mut().enumerate().take(self.channels) {
                let audio = source[c..].iter().step_by(self.channels);
                for (out, x) in side[to..to + n].iter_mut().zip(audio) {
                    *out = *x;
                }
            }
            self.filled += n;
            self.fetched += n as u64;
            left -= n;
        }
    }

    /// Adds up to [`TICK`] frames to both sides.
    #[nonblocking]
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32], around: &Surroundings) {
        let frames = left.len().min(right.len());
        let waits = self.wait.min(frames as u64);
        self.wait -= waits;
        let mut next = waits as usize;
        if next == frames {
            if self.fading {
                self.ended = true;
                self.cut();
            }
            return;
        }

        if !self.ended {
            let filter = around.filters.get(self.filter);
            // Between no frames, and never will be.
            let direct = self.step == ONE && self.frac == 0;
            let used = u64::from(self.frac) + self.step * (frames - next - 1) as u64;
            let reach = if direct { 0 } else { filter.reach() };
            if self.at + MOST_USED > BUFFER {
                let done = self.at - REACH;
                for side in &mut self.buffer {
                    side.copy_within(done..self.filled, 0);
                }
                (self.at, self.filled) = (REACH, self.filled - done);
                self.base += done as i64;
            }
            let needed = self.at + (used >> 32) as usize + reach + 1;
            if needed > self.filled {
                self.fetch(around.instrument, needed - self.filled);
            }
            let end = i64::try_from(self.total).map_or(i64::MAX, |t| t - self.base);

            while next < frames {
                if self.at as i64 >= end || self.envelope.is_done() || self.fade <= 0.0 {
                    self.ended = true;
                    break;
                }
                let of = |audio: &[f32]| {
                    if direct {
                        audio[self.at]
                    } else {
                        filter.between(audio, self.at, self.frac)
                    }
                };
                let l = of(&self.buffer[0]);
                let r = if self.channels == 2 {
                    of(&self.buffer[1])
                } else {
                    l
                };
                let gain = self.envelope.next() * self.fade;
                self.fade -= self.fade_step;
                self.last = [l * (gain * self.gains[0]), r * (gain * self.gains[1])];
                self.gains[0] += self.steps[0];
                self.gains[1] += self.steps[1];
                left[next] += self.last[0];
                right[next] += self.last[1];
                self.peak = self.peak.max(self.last[0].abs()).max(self.last[1].abs());
                let moved = u64::from(self.frac) + self.step;
                self.frac = moved as u32;
                self.at += (moved >> 32) as usize;
                next += 1;
            }
        }
        if self.ended
            && die_away(
                &mut self.last,
                around.tail,
                &mut left[next..],
                &mut right[next..],
            )
        {
            self.cut();
        }
    }
}
