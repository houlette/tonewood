//! A reverb from a recording of a real space or device (Spec Section 6.3): a
//! church, a plate, a spring, whatever there is a `.wav` impulse response of.
//!
//! An impulse response is what a microphone picks up in a room after a single
//! click. Every sample of the audio then sets off its own copy of it. It is
//! added up without any delay: see `convolve.rs`.
//!
//! A [`ConvolutionIr`] is prepared away from the audio thread. A
//! [`ConvolutionReverb`] takes it over there and crossfades to it, and hands
//! back the one it had, to be freed elsewhere. Every setting may change at any
//! time: values glide.

use std::fmt;
use std::path::Path;

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, within, LowCut};
use crate::convolve::{Convolver, Response, WARM_UP};
use crate::impulse::{Impulse, Longest};
use crate::spectrum::fft::Fft;
use crate::wav::{read_bwf_wav, WavError};
use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const CONV_PREDELAY_MS: [f64; 2] = [0.0, 200.0];
pub const CONV_LOW_CUT_HZ: [f64; 2] = [20.0, 1000.0];
pub const CONV_BLEND: [f64; 2] = [0.0, 1.0];
/// Longer responses are faded out here.
pub const MAX_CONV_IR_SECS: f64 = 10.0;

const FADE_OUT_SECS: f64 = 0.5;
/// Between these, the reverb is as loud as what goes in, on average.
const LEVEL_HZ: [f64; 2] = [80.0, 5000.0];
/// A response this much quieter than a full-scale click has nothing in it.
const NOTHING_DB: f64 = -100.0;

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
/// Another predelay takes over within this time.
const PREDELAY_FADE_SECS: f64 = 0.02;
/// How long it takes to go from one response to the next.
const CROSSFADE_SECS: f64 = 0.05;
/// Louder samples than this, +120 dBFS, count as this loud.
const LOUDEST: f64 = 1.0e6;
/// Quieter ones, -400 dBFS, are silence, which costs next to nothing.
const SILENCE: f64 = 1.0e-20;

/// Why a recording cannot serve as a reverb.
#[derive(Debug)]
pub enum ConvolutionError {
    Wav(WavError),
    /// It has this many channels instead of one or two.
    Channels(usize),
    /// Its channels are not equally long, or some of it is not a number.
    Damaged,
    /// There is no sound in it.
    Silent,
}

impl fmt::Display for ConvolutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wav(e) => e.fmt(f),
            Self::Channels(n) => write!(f, "{n} channels; this takes 1 or 2"),
            Self::Damaged => write!(f, "the impulse response is damaged"),
            Self::Silent => write!(f, "there is no sound in the impulse response"),
        }
    }
}

impl std::error::Error for ConvolutionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Wav(e) => Some(e),
            _ => None,
        }
    }
}

/// An impulse response, ready for use at one sample rate. Making one takes
/// time and memory, so it does not belong on the audio thread.
#[derive(Debug, Clone)]
pub struct ConvolutionIr {
    rate: SampleRate,
    /// One for both sides, or left and right.
    responses: Box<[Response]>,
    frames: usize,
    level_db: f64,
    cut_off: bool,
    peak_frame: usize,
}

impl ConvolutionIr {
    /// Prepares a response recorded at `recorded_at` for use at `rate`.
    ///
    /// All are brought to the same level, so that a longer or louder recording
    /// does not make for a louder reverb.
    pub fn new(
        rate: SampleRate,
        recorded_at: SampleRate,
        channels: &[Vec<f32>],
    ) -> Result<Self, ConvolutionError> {
        if !(1..=2).contains(&channels.len()) {
            return Err(ConvolutionError::Channels(channels.len()));
        }
        let longest = Longest {
            secs: MAX_CONV_IR_SECS,
            fade_out_secs: FADE_OUT_SECS,
        };
        let Impulse {
            sides,
            frames,
            cut_off,
            peak_frame,
        } = Impulse::new(channels, recorded_at, rate, &longest).ok_or(ConvolutionError::Damaged)?;
        let level_db = level_db(&sides, rate);
        if level_db < NOTHING_DB || level_db.is_nan() {
            return Err(ConvolutionError::Silent);
        }
        Ok(Self {
            rate,
            responses: Response::prepare(&sides, 10.0_f64.powf(-level_db / 20.0)),
            frames,
            level_db,
            cut_off,
            peak_frame,
        })
    }

    /// Reads and prepares a `.wav` file at any of the supported sample rates.
    pub fn from_wav(rate: SampleRate, path: impl AsRef<Path>) -> Result<Self, ConvolutionError> {
        let wav = read_bwf_wav(path).map_err(ConvolutionError::Wav)?;
        Self::new(rate, wav.spec.sample_rate, &wav.channels)
    }

    pub fn rate(&self) -> SampleRate {
        self.rate
    }

    /// Whether left and right have responses of their own.
    pub fn is_stereo(&self) -> bool {
        self.responses.len() == 2
    }

    /// How long it is, in frames at [`Self::rate`]. The reverb of a sound is
    /// over this long after it, plus the predelay.
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// How loud the recording was. It was turned down by this much.
    pub fn level_db(&self) -> f64 {
        self.level_db
    }

    /// Whether it was longer than [`MAX_CONV_IR_SECS`].
    pub fn is_cut_off(&self) -> bool {
        self.cut_off
    }

    /// Where it is loudest. If that is not near the start, the recording
    /// begins with silence, by which the reverb is late.
    pub fn peak_frame(&self) -> usize {
        self.peak_frame
    }
}

/// The mean power that it lets through from [`LEVEL_HZ`], every octave alike.
/// Taken block by block, as the parts of a reverb add up by their power.
fn level_db(sides: &[Vec<f32>], rate: SampleRate) -> f64 {
    const BLOCK: usize = 8192;
    let fft = Fft::new(2 * BLOCK);
    let bin = |hz: f64| (hz * (2 * BLOCK) as f64 / rate.as_f64()).round() as usize;
    let bins = bin(LEVEL_HZ[0])..=bin(LEVEL_HZ[1]);
    let mut data = vec![[0.0; 2]; 2 * BLOCK];
    let mut power = 0.0;
    for block in sides.iter().flat_map(|side| side.chunks(BLOCK)) {
        data.fill([0.0; 2]);
        for (to, x) in data.iter_mut().zip(block) {
            to[0] = f64::from(*x);
        }
        fft.forward(&mut data);
        // An octave has twice as many bins as the one below.
        let share = |k: usize| (data[k][0].powi(2) + data[k][1].powi(2)) / k as f64;
        power += bins.clone().map(share).sum::<f64>();
    }
    let all: f64 = bins.map(|k| 1.0 / k as f64).sum();
    10.0 * (power / all / sides.len() as f64).log10()
}

/// What a [`ConvolutionReverb`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConvolutionSettings {
    pub on: bool,
    /// How much later than the direct sound the reverb starts.
    pub predelay_ms: f64,
    /// Keeps what is below this out of the reverb.
    pub low_cut_hz: f64,
    /// From 0, only the direct sound, to 1, only the reverb.
    pub blend: f64,
}

impl Default for ConvolutionSettings {
    fn default() -> Self {
        Self {
            on: true,
            predelay_ms: 0.0,
            low_cut_hz: 100.0,
            blend: 0.25,
        }
    }
}

impl ConvolutionSettings {
    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            predelay_ms: within(self.predelay_ms, CONV_PREDELAY_MS, 0.0),
            low_cut_hz: within(self.low_cut_hz, CONV_LOW_CUT_HZ, 100.0),
            blend: within(self.blend, CONV_BLEND, 0.0),
            ..self
        }
    }
}

/// What changes by gliding.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Values {
    /// 0 is off and 1 is on.
    on: f64,
    blend: f64,
    /// Base-2 logarithm of the low cut.
    low_cut: f64,
}

impl Values {
    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64) {
        for (value, to) in [
            (&mut self.on, to.on),
            (&mut self.blend, to.blend),
            (&mut self.low_cut, to.low_cut),
        ] {
            let left = to - *value;
            *value = if left.abs() < 1.0e-6 {
                to
            } else {
                to - left * keep
            };
        }
    }
}

/// Delays both sides. Another delay fades in over the one before; if it changes
/// again meanwhile, that waits for the fade to end.
struct Predelay {
    /// The last frames, in a ring.
    kept: Box<[[f64; 2]]>,
    next: usize,
    from: usize,
    to: usize,
    faded: usize,
    fade: usize,
}

impl Predelay {
    fn new(rate: SampleRate) -> Self {
        let fade = (PREDELAY_FADE_SECS * rate.as_f64()) as usize;
        Self {
            // Not 0, so that the memory is there from the start on.
            kept: vec![[1.0; 2]; frames_in(CONV_PREDELAY_MS[1], rate) + 1].into(),
            next: 0,
            from: 0,
            to: 0,
            faded: fade,
            fade,
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, input: [f64; 2], frames: usize) -> [f64; 2] {
        if self.faded == self.fade && self.to != frames {
            self.from = self.to;
            self.to = frames;
            self.faded = 0;
        }
        let len = self.kept.len();
        self.kept[self.next] = input;
        let aged = |age: usize| self.kept[(self.next + len - age) % len];
        let mut out = aged(self.to);
        if self.faded < self.fade {
            let share = self.faded as f64 / self.fade as f64;
            for (out, from) in out.iter_mut().zip(aged(self.from)) {
                *out = from + (*out - from) * share;
            }
            self.faded += 1;
        }
        self.next = (self.next + 1) % len;
        out
    }

    #[nonblocking]
    fn forget(&mut self, frames: usize) {
        self.kept.fill([0.0; 2]);
        self.from = frames;
        self.to = frames;
        self.faded = self.fade;
    }
}

#[nonblocking]
fn frames_in(ms: f64, rate: SampleRate) -> usize {
    (ms * rate.as_f64() / 1000.0).round() as usize
}

/// Plays audio through a [`ConvolutionIr`]. It allocates nothing once made, and
/// all else may be called on the audio thread. Until the first response is
/// loaded, it is as if switched off.
///
/// The direct sound is never delayed or filtered, and the reverb is not late
/// either. Switched off or at a blend of 0, the audio stays bit for bit, except
/// that a sample that is not a number, or infinite, counts as silence.
/// Switching it off fades it out and forgets the tail.
pub struct ConvolutionReverb {
    rate: SampleRate,
    settings: ConvolutionSettings,
    predelay_frames: usize,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    glide: f64,
    moving: bool,

    /// The one that is heard is `irs[heard]`. The other is coming in, if it is
    /// there.
    irs: [Option<Box<ConvolutionIr>>; 2],
    heard: usize,
    /// How many frames the other has to wait until it has caught up.
    wait: usize,
    /// How much of the other there is, and how fast that grows.
    fade: f64,
    fade_step: f64,
    retired: Option<Box<ConvolutionIr>>,

    low_cut: LowCut,
    predelay: Predelay,
    convolver: Convolver,
}

impl ConvolutionReverb {
    pub fn new(rate: SampleRate, settings: ConvolutionSettings) -> Self {
        let sr = rate.as_f64();
        let values = Values {
            on: 0.0,
            blend: 0.0,
            low_cut: 0.0,
        };
        let mut new = Self {
            rate,
            settings,
            predelay_frames: 0,
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr),
            moving: false,
            irs: [None, None],
            heard: 0,
            wait: 0,
            fade: 0.0,
            fade_step: 1.0 / (CROSSFADE_SECS * sr),
            retired: None,
            low_cut: LowCut::new(0.0, sr),
            predelay: Predelay::new(rate),
            convolver: Convolver::new((MAX_CONV_IR_SECS * sr) as usize),
        };
        new.set(settings);
        new.reset();
        new
    }

    /// Always 0. Silence at the start of a response is not counted.
    #[nonblocking]
    pub fn latency_frames(&self) -> usize {
        0
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: ConvolutionSettings) {
        self.settings = settings.sane();
        self.predelay_frames = frames_in(self.settings.predelay_ms, self.rate);
        self.retarget();
    }

    #[nonblocking]
    fn retarget(&mut self) {
        self.target = Values {
            on: f64::from(self.settings.on && self.irs[self.heard].is_some()),
            blend: self.settings.blend,
            low_cut: self.settings.low_cut_hz.log2(),
        };
        self.moving = true;
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> ConvolutionSettings {
        self.settings
    }

    /// Goes over to another response. It first has to catch up with what has
    /// come in so far, for about a third of a second, and then fades in with
    /// all of its tail.
    ///
    /// Gives it back if it is for another sample rate, if the last change is
    /// still under way, or if [`Self::take_retired`] has not been called since:
    /// try again later.
    #[nonblocking]
    pub fn load(&mut self, ir: Box<ConvolutionIr>) -> Result<(), Box<ConvolutionIr>> {
        let other = 1 - self.heard;
        if ir.rate != self.rate || self.irs[other].is_some() || self.retired.is_some() {
            return Err(ir);
        }
        if self.is_asleep() {
            self.retired = self.irs[self.heard].replace(ir);
            self.retarget();
        } else {
            self.irs[other] = Some(ir);
            self.wait = WARM_UP;
            self.fade = 0.0;
        }
        Ok(())
    }

    /// The response that is no longer needed, if there is one. Free it away
    /// from the audio thread.
    #[nonblocking]
    pub fn take_retired(&mut self) -> Option<Box<ConvolutionIr>> {
        self.retired.take()
    }

    /// Whether nothing is, or was just, heard of it.
    #[nonblocking]
    fn is_asleep(&self) -> bool {
        self.lead.on == 0.0 && self.values.on == 0.0
    }

    #[nonblocking]
    fn settle(&mut self) {
        self.lead = self.target;
        self.values = self.target;
        self.moving = false;
        self.low_cut.tune(self.values.low_cut, self.rate.as_f64());
    }

    #[nonblocking]
    fn glide(&mut self) {
        if self.is_asleep() {
            // Nothing is heard of it, so it can start from anywhere.
            let on = self.target.on;
            self.target.on = 0.0;
            self.settle();
            self.target.on = on;
            self.predelay.to = self.predelay_frames;
            if on == 0.0 {
                return;
            }
        }
        let low_cut = self.values.low_cut;
        self.lead.approach(&self.target, self.glide);
        self.values.approach(&self.lead, self.glide);
        if self.values.low_cut != low_cut {
            self.low_cut.tune(self.values.low_cut, self.rate.as_f64());
        }
        self.moving = self.lead != self.target || self.values != self.target;
        if self.is_asleep() {
            self.forget();
        }
    }

    /// Ends a change of responses.
    #[nonblocking]
    fn arrive(&mut self) {
        let other = 1 - self.heard;
        if self.irs[other].is_some() {
            // There is room: `load` saw to it.
            self.retired = self.irs[self.heard].take();
            self.heard = other;
        }
        self.wait = 0;
        self.fade = 0.0;
    }

    /// Forgets all audio.
    #[nonblocking]
    fn forget(&mut self) {
        self.arrive();
        self.low_cut = LowCut::new(self.values.low_cut, self.rate.as_f64());
        self.predelay.forget(self.predelay_frames);
        self.convolver.forget();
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
            if self.moving {
                self.glide();
            }
            if self.is_asleep() {
                continue;
            }

            let mut feed = [0.0; 2];
            for (side, x) in [*l, *r].into_iter().enumerate() {
                let x = f64::from(x).clamp(-LOUDEST, LOUDEST);
                let x = self.low_cut.next(side, x);
                feed[side] = if x.abs() < SILENCE { 0.0 } else { x };
            }
            let feed = self.predelay.next(feed, self.predelay_frames);
            let pair = [0, 1].map(|i| self.irs[i].as_ref().map(|ir| &ir.responses[..]));
            let out = self.convolver.next(feed, pair);

            let (now, soon) = (out[self.heard], out[1 - self.heard]);
            for (side, x) in [l, r].into_iter().enumerate() {
                let wet = now[side] + self.fade * (soon[side] - now[side]);
                let dry = f64::from(*x);
                let share = self.values.on * self.values.blend;
                let most = f64::from(f32::MAX);
                *x = (dry + share * (wet - dry)).clamp(-most, most) as f32;
            }
            if self.wait > 0 {
                self.wait -= 1;
            } else if self.irs[1 - self.heard].is_some() {
                self.fade += self.fade_step;
                if self.fade >= 1.0 {
                    self.arrive();
                }
            }
        }
    }

    /// Forgets all audio, and settles at the current settings and the response
    /// loaded last.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.arrive();
        self.retarget();
        self.settle();
        self.forget();
    }
}
