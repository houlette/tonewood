//! The channel's own reverb: a room, a plate, a hall or springs (Spec Section
//! 6.3). It is an effect of one part, unlike the acoustic space that all parts
//! share.
//!
//! The direct sound is never delayed or filtered, and while the reverb is off
//! or blended out the audio stays bit for bit as it was. Every setting may
//! change at any time without a click, and another kind takes over while the
//! one before rings out. All of it is timed by the frames processed, never by
//! the block size.

mod spring;
mod tank;

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, within, LowCut};
use crate::SampleRate;
use spring::Springs;
use tank::{Line, Ring, Tank};

/// Settings outside these are moved to the nearest one inside.
pub const REVERB_DECAY_SECS: [f64; 2] = [0.2, 10.0];
pub const REVERB_PREDELAY_MS: [f64; 2] = [0.0, 200.0];
pub const REVERB_DAMPING_HZ: [f64; 2] = [1000.0, 16_000.0];
pub const REVERB_LOW_CUT_HZ: [f64; 2] = [20.0, 1000.0];
pub const REVERB_BLEND: [f64; 2] = [0.0, 1.0];

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
/// Another predelay takes over within this time.
const PREDELAY_FADE_SECS: f64 = 0.02;
/// Limits what is fed, so that the tail stays finite whatever arrives.
const MAX_FEED: f64 = 16.0;

/// What the sound is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReverbKind {
    /// Clear reflections from close walls, and a short tail.
    Room,
    /// No separate reflections: dense almost at once.
    Plate,
    /// Late reflections, and a long tail that builds up slowly.
    Hall,
    /// The springs of a guitar amp: dark, with a "drip" on every attack.
    Spring,
}

impl ReverbKind {
    pub const ALL: [Self; 4] = [Self::Room, Self::Plate, Self::Hall, Self::Spring];

    /// Settings to begin with.
    pub fn starting_point(self) -> ReverbSettings {
        let (decay_secs, predelay_ms, damping_hz, low_cut_hz) = match self {
            Self::Room => (0.6, 0.0, 5000.0, 100.0),
            Self::Plate => (1.8, 10.0, 6000.0, 150.0),
            Self::Hall => (2.6, 20.0, 4000.0, 120.0),
            Self::Spring => (2.2, 0.0, 3000.0, 120.0),
        };
        ReverbSettings {
            on: true,
            kind: self,
            decay_secs,
            predelay_ms,
            damping_hz,
            low_cut_hz,
            blend: 0.25,
        }
    }
}

/// What a [`ChannelReverb`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReverbSettings {
    pub on: bool,
    pub kind: ReverbKind,
    /// How long low and middle notes take to fall by 60 dB.
    pub decay_secs: f64,
    /// How much later than the direct sound the reverb starts.
    pub predelay_ms: f64,
    /// Notes this high ring half as long, and those above it shorter still.
    pub damping_hz: f64,
    /// Keeps what is below this out of the reverb.
    pub low_cut_hz: f64,
    /// From 0, only the direct sound, to 1, only the reverb.
    pub blend: f64,
}

impl Default for ReverbSettings {
    fn default() -> Self {
        ReverbKind::Plate.starting_point()
    }
}

impl ReverbSettings {
    /// Seconds until the reverb of a sound has fallen by about 80 dB.
    pub fn tail_secs(&self) -> f64 {
        let c = self.sane();
        // Up to 0.15 s pass before a hall or a spring is at its loudest.
        c.predelay_ms / 1000.0 + 0.15 + c.decay_secs * 80.0 / 60.0
    }

    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            decay_secs: within(self.decay_secs, REVERB_DECAY_SECS, 1.0),
            predelay_ms: within(self.predelay_ms, REVERB_PREDELAY_MS, 0.0),
            damping_hz: within(self.damping_hz, REVERB_DAMPING_HZ, 5000.0),
            low_cut_hz: within(self.low_cut_hz, REVERB_LOW_CUT_HZ, 100.0),
            blend: within(self.blend, REVERB_BLEND, 0.0),
            ..self
        }
    }
}

const KINDS: usize = ReverbKind::ALL.len();

/// What changes by gliding.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Values {
    /// 0 is off and 1 is on.
    amount: f64,
    blend: f64,
    /// Base-2 logarithms of the decay and the two frequencies.
    decay: f64,
    damping: f64,
    low_cut: f64,
    /// How much of the feed each kind gets.
    shares: [f64; KINDS],
}

impl Values {
    #[nonblocking]
    fn of(c: &ReverbSettings) -> Self {
        Self {
            amount: f64::from(c.on),
            blend: c.blend,
            decay: c.decay_secs.log2(),
            damping: c.damping_hz.log2(),
            low_cut: c.low_cut_hz.log2(),
            shares: ReverbKind::ALL.map(|kind| f64::from(kind == c.kind)),
        }
    }

    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64) {
        let pairs = [
            (&mut self.amount, to.amount),
            (&mut self.blend, to.blend),
            (&mut self.decay, to.decay),
            (&mut self.damping, to.damping),
            (&mut self.low_cut, to.low_cut),
        ];
        let shares = self.shares.iter_mut().zip(to.shares);
        for (value, to) in pairs.into_iter().chain(shares) {
            let left = to - *value;
            *value = if left.abs() < 1.0e-6 {
                to
            } else {
                to - left * keep
            };
        }
    }

    #[nonblocking]
    fn ring(&self) -> Ring {
        Ring {
            decay_secs: self.decay.exp2(),
            damping_hz: self.damping.exp2(),
        }
    }
}

/// Delays the feed of both sides. Another delay fades in over the one before;
/// if it changes again meanwhile, that waits for the fade to end.
struct Predelay {
    lines: [Line; 2],
    from: usize,
    to: usize,
    faded: usize,
    fade: usize,
}

impl Predelay {
    fn new(frames: usize, rate: SampleRate) -> Self {
        let most = predelay_frames(REVERB_PREDELAY_MS[1], rate);
        let fade = (PREDELAY_FADE_SECS * rate.as_f64()) as usize;
        Self {
            lines: [Line::new(most), Line::new(most)],
            from: frames,
            to: frames,
            faded: fade,
            fade,
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, input: [f32; 2], frames: usize) -> [f32; 2] {
        if self.faded == self.fade && self.to != frames {
            self.from = self.to;
            self.to = frames;
            self.faded = 0;
        }
        let mut out = [0.0; 2];
        let share = self.faded as f32 / self.fade as f32;
        for ((line, x), out) in self.lines.iter_mut().zip(input).zip(&mut out) {
            let at = |age: usize| if age == 0 { x } else { line.aged(age) };
            let to = at(self.to);
            *out = if self.faded == self.fade {
                to
            } else {
                let from = at(self.from);
                from + (to - from) * share
            };
            line.push(x);
        }
        self.faded = (self.faded + 1).min(self.fade);
        out
    }

    #[nonblocking]
    fn clear(&mut self, frames: usize) {
        for line in &mut self.lines {
            line.clear();
        }
        self.from = frames;
        self.to = frames;
        self.faded = self.fade;
    }
}

#[nonblocking]
fn predelay_frames(ms: f64, rate: SampleRate) -> usize {
    (ms * rate.as_f64() / 1000.0).round() as usize
}

enum Body {
    Tank(Box<Tank>),
    Springs(Box<Springs>),
}

/// One kind of reverb, which costs nothing once it has fallen silent.
struct Space {
    body: Body,
    /// Frames for which nothing has sounded inside, up to `longest`.
    quiet: usize,
    longest: usize,
}

impl Space {
    fn new(kind: ReverbKind, rate: SampleRate) -> Self {
        let body = match kind {
            ReverbKind::Room => Body::Tank(Box::new(Tank::new(&tank::ROOM, rate))),
            ReverbKind::Plate => Body::Tank(Box::new(Tank::new(&tank::PLATE, rate))),
            ReverbKind::Hall => Body::Tank(Box::new(Tank::new(&tank::HALL, rate))),
            ReverbKind::Spring => Body::Springs(Box::new(Springs::new(rate))),
        };
        let longest = match &body {
            Body::Tank(tank) => tank.longest(),
            Body::Springs(springs) => springs.longest(),
        };
        Self {
            body,
            quiet: longest,
            longest,
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, input: [f32; 2], ring: Ring) -> [f32; 2] {
        if self.quiet == self.longest && input == [0.0; 2] {
            return [0.0; 2];
        }
        let (out, sounds) = match &mut self.body {
            Body::Tank(tank) => tank.next(input, ring),
            Body::Springs(springs) => springs.next(input, ring),
        };
        self.quiet = if sounds || input != [0.0; 2] {
            0
        } else {
            self.quiet + 1
        };
        out
    }

    #[nonblocking]
    fn clear(&mut self) {
        if self.quiet == self.longest {
            return;
        }
        match &mut self.body {
            Body::Tank(tank) => tank.clear(),
            Body::Springs(springs) => springs.clear(),
        }
        self.quiet = self.longest;
    }
}

/// The reverb. All memory is allocated by [`Self::new`], and everything else
/// may be called on the audio thread.
///
/// Switching it off fades it out and forgets the tail, and switching it on
/// starts with silence. A sample that is not a number, or infinite, counts as
/// silence.
pub struct ChannelReverb {
    rate: SampleRate,
    settings: ReverbSettings,
    predelay_frames: usize,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    ring: Ring,
    glide: f64,
    low_cut: LowCut,
    predelay: Predelay,
    spaces: [Space; KINDS],
    /// Nothing is stored anywhere.
    empty: bool,
}

impl ChannelReverb {
    pub fn new(rate: SampleRate, settings: ReverbSettings) -> Self {
        let settings = settings.sane();
        let values = Values::of(&settings);
        let frames = predelay_frames(settings.predelay_ms, rate);
        Self {
            rate,
            settings,
            predelay_frames: frames,
            target: values,
            lead: values,
            values,
            ring: values.ring(),
            glide: keep(GLIDE_SECS, rate.as_f64()),
            low_cut: LowCut::new(values.low_cut, rate.as_f64()),
            predelay: Predelay::new(frames, rate),
            spaces: ReverbKind::ALL.map(|kind| Space::new(kind, rate)),
            empty: true,
        }
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: ReverbSettings) {
        self.settings = settings.sane();
        self.target = Values::of(&self.settings);
        self.predelay_frames = predelay_frames(self.settings.predelay_ms, self.rate);
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> ReverbSettings {
        self.settings
    }

    /// Processes the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            for x in [&mut *l, &mut *r] {
                if !x.is_finite() {
                    *x = 0.0;
                }
            }
            if self.values != self.target {
                self.glide();
            }
            if self.values.amount == 0.0 {
                self.clear();
                continue;
            }
            self.empty = false;

            let amount = self.values.amount;
            let mut feed = [0.0_f32; 2];
            for (side, x) in [*l, *r].into_iter().enumerate() {
                let x = f64::from(x).clamp(-MAX_FEED, MAX_FEED) * amount;
                feed[side] = tank::flush(self.low_cut.next(side, x) as f32);
            }
            let feed = self.predelay.next(feed, self.predelay_frames);
            let mut wet = [0.0_f32; 2];
            for (space, share) in self.spaces.iter_mut().zip(self.values.shares) {
                let y = space.next(feed.map(|x| x * share as f32), self.ring);
                wet[0] += y[0];
                wet[1] += y[1];
            }

            let blend = self.values.blend * amount;
            if blend == 0.0 {
                continue;
            }
            for (x, wet) in [l, r].into_iter().zip(wet) {
                *x = (f64::from(*x) * (1.0 - blend) + f64::from(wet) * blend) as f32;
            }
        }
    }

    #[nonblocking]
    fn glide(&mut self) {
        let before = self.values;
        self.lead.approach(&self.target, self.glide);
        self.values.approach(&self.lead, self.glide);
        if self.values.low_cut != before.low_cut {
            self.low_cut.tune(self.values.low_cut, self.rate.as_f64());
        }
        if (self.values.decay, self.values.damping) != (before.decay, before.damping) {
            self.ring = self.values.ring();
        }
    }

    #[nonblocking]
    fn clear(&mut self) {
        if self.empty {
            return;
        }
        self.empty = true;
        self.low_cut = LowCut::new(self.values.low_cut, self.rate.as_f64());
        self.predelay.clear(self.predelay_frames);
        for space in &mut self.spaces {
            space.clear();
        }
    }

    /// Forgets all audio and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.lead = self.target;
        self.values = self.target;
        self.ring = self.values.ring();
        // Retunes the filter and takes over the predelay as well.
        self.empty = false;
        self.clear();
    }
}
