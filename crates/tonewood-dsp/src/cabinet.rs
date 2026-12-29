//! Speaker cabinets from recordings of them (Spec Section 6.3): what a guitar
//! or bass amp needs to sound like one, made from a `.wav` impulse response.
//!
//! An impulse response is what a microphone in front of the speaker picks up
//! when a single click is played through it. Every sample of the guitar then
//! sets off its own copy of it. Its first 64 samples are added up one by one,
//! so that nothing is late, and the rest in blocks by way of their spectrum,
//! which is many times faster. The blocks are counted from the first frame on,
//! never by the size of those handed in.
//!
//! A [`CabinetIr`] is prepared away from the audio thread. A [`Cabinet`] takes
//! it over there and crossfades to it, and hands back the one it had, to be
//! freed elsewhere. Every setting may change at any time: values glide.

use std::f64::consts::{PI, TAU};
use std::fmt;
use std::path::Path;

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, within};
use crate::resample::resample;
use crate::spectrum::fft::{Complex, Fft};
use crate::wav::{read_bwf_wav, WavError};
use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const CAB_BLEND: [f64; 2] = [0.0, 1.0];
pub const CAB_OUTPUT_DB: [f64; 2] = [-24.0, 24.0];
/// Longer responses are faded out here. A cabinet is over long before.
pub const MAX_CAB_IR_SECS: f64 = 0.2;

const FADE_OUT_SECS: f64 = 0.01;
/// Between these, a cabinet lets through as much as goes in, on average.
const LEVEL_HZ: [f64; 2] = [80.0, 5000.0];
/// A response this much quieter than a full-scale click has nothing in it.
const NOTHING_DB: f64 = -100.0;

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
/// How long it takes to go from one cabinet to the next.
const CROSSFADE_SECS: f64 = 0.02;
const BLOCK: usize = 64;
const BINS: usize = BLOCK + 1;
/// Louder samples than this, +120 dBFS, count as this loud.
const LOUDEST: f32 = 1.0e6;
/// Quieter ones, -400 dBFS, are silence: dying away must not become slow.
const SILENCE: f32 = 1.0e-20;
const NEPERS_PER_DB: f64 = std::f64::consts::LN_10 / 20.0;

/// The spectrum of a block and the silence after it, or of two blocks: all real
/// parts, then all imaginary ones, which suits SIMD.
type Bins = [[f64; BINS]; 2];

#[nonblocking]
fn bins(data: &[Complex; 2 * BLOCK]) -> Bins {
    [0, 1].map(|part| std::array::from_fn(|k| data[k][part]))
}

/// Why a recording cannot serve as a cabinet.
#[derive(Debug)]
pub enum CabinetError {
    Wav(WavError),
    /// It has this many channels instead of one or two.
    Channels(usize),
    /// Its channels are not equally long, or some of it is not a number.
    Damaged,
    /// There is no sound in it.
    Silent,
}

impl fmt::Display for CabinetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wav(e) => e.fmt(f),
            Self::Channels(n) => write!(f, "{n} channels; a cabinet has 1 or 2"),
            Self::Damaged => write!(f, "the impulse response is damaged"),
            Self::Silent => write!(f, "there is no sound in the impulse response"),
        }
    }
}

impl std::error::Error for CabinetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Wav(e) => Some(e),
            _ => None,
        }
    }
}

/// One side of a response.
#[derive(Debug, Clone)]
struct Response {
    /// The first samples, last one first.
    head: [f64; BLOCK],
    /// The spectra of the blocks after it.
    tail: Box<[Bins]>,
}

/// An impulse response, ready for use at one sample rate. Making one takes
/// time and memory, so it does not belong on the audio thread.
#[derive(Debug, Clone)]
pub struct CabinetIr {
    rate: SampleRate,
    /// One for both sides, or left and right.
    responses: Box<[Response]>,
    frames: usize,
    level_db: f64,
    cut_off: bool,
    peak_frame: usize,
}

impl CabinetIr {
    /// Prepares a response recorded at `recorded_at` for use at `rate`.
    ///
    /// Recordings of cabinets differ a lot in level. All are brought to the
    /// same, so that comparing them is not a matter of loudness.
    pub fn new(
        rate: SampleRate,
        recorded_at: SampleRate,
        channels: &[Vec<f32>],
    ) -> Result<Self, CabinetError> {
        if !(1..=2).contains(&channels.len()) {
            return Err(CabinetError::Channels(channels.len()));
        }
        let long = channels[0].len();
        let sound = |c: &Vec<f32>| c.len() == long && c.iter().all(|x| x.is_finite());
        if !channels.iter().all(sound) {
            return Err(CabinetError::Damaged);
        }

        // More than is kept, so that converting the end has all it needs.
        let kept = long.min((1.5 * MAX_CAB_IR_SECS * recorded_at.as_f64()) as usize);
        let mut sides: Vec<Vec<f32>> = channels
            .iter()
            .map(|c| resample(&c[..kept], recorded_at, rate))
            .collect();
        let most = (MAX_CAB_IR_SECS * rate.as_f64()) as usize;
        let last = |c: &Vec<f32>| c.iter().rposition(|x| *x != 0.0).map_or(0, |i| i + 1);
        let sounding = sides.iter().map(last).max().unwrap_or(0);
        let frames = sounding.min(most);
        let cut_off = sounding > most;
        let fade = (FADE_OUT_SECS * rate.as_f64()) as usize;
        for side in &mut sides {
            side.truncate(frames);
            if cut_off {
                for (i, x) in side.iter_mut().rev().take(fade).enumerate() {
                    *x *= (0.5 - 0.5 * (PI * (i + 1) as f64 / fade as f64).cos()) as f32;
                }
            }
        }

        let level_db = level_db(&sides, rate);
        if level_db < NOTHING_DB || level_db.is_nan() {
            return Err(CabinetError::Silent);
        }
        let height = (-level_db * NEPERS_PER_DB).exp();
        let peak_frame = (0..frames)
            .rev()
            .max_by(|&a, &b| {
                let height = |i: usize| sides.iter().fold(0.0_f32, |p, s| p.max(s[i].abs()));
                height(a).total_cmp(&height(b))
            })
            .unwrap_or(0);
        let fft = Fft::new(2 * BLOCK);
        let responses = sides
            .iter()
            .map(|side| {
                let mut blocks = side.chunks(BLOCK);
                let mut head = [0.0; BLOCK];
                for (to, x) in head.iter_mut().rev().zip(blocks.next().unwrap_or(&[])) {
                    *to = f64::from(*x) * height;
                }
                let tail = blocks
                    .map(|block| {
                        let mut data = [[0.0; 2]; 2 * BLOCK];
                        for (to, x) in data.iter_mut().zip(block) {
                            // Going back from a spectrum multiplies by its size.
                            to[0] = f64::from(*x) * height / (2 * BLOCK) as f64;
                        }
                        fft.forward(&mut data);
                        bins(&data)
                    })
                    .collect();
                Response { head, tail }
            })
            .collect();
        Ok(Self {
            rate,
            responses,
            frames,
            level_db,
            cut_off,
            peak_frame,
        })
    }

    /// Reads and prepares a `.wav` file at any of the supported sample rates.
    pub fn from_wav(rate: SampleRate, path: impl AsRef<Path>) -> Result<Self, CabinetError> {
        let wav = read_bwf_wav(path).map_err(CabinetError::Wav)?;
        Self::new(rate, wav.spec.sample_rate, &wav.channels)
    }

    pub fn rate(&self) -> SampleRate {
        self.rate
    }

    /// Whether left and right have responses of their own.
    pub fn is_stereo(&self) -> bool {
        self.responses.len() == 2
    }

    /// How long it is, in frames at [`Self::rate`].
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// How loud the recording was. It was turned down by this much.
    pub fn level_db(&self) -> f64 {
        self.level_db
    }

    /// Whether it was longer than [`MAX_CAB_IR_SECS`].
    pub fn is_cut_off(&self) -> bool {
        self.cut_off
    }

    /// Where it is loudest. If that is not near the start, the recording
    /// begins with silence, by which the cabinet is late.
    pub fn peak_frame(&self) -> usize {
        self.peak_frame
    }

    #[nonblocking]
    fn side(&self, side: usize) -> &Response {
        &self.responses[side % self.responses.len()]
    }
}

/// The mean power that it lets through from [`LEVEL_HZ`], every octave alike.
fn level_db(sides: &[Vec<f32>], rate: SampleRate) -> f64 {
    const POINTS: u32 = 144;
    let octaves = (LEVEL_HZ[1] / LEVEL_HZ[0]).log2();
    let mut power = 0.0;
    for point in 0..POINTS {
        let octave = octaves * (f64::from(point) + 0.5) / f64::from(POINTS);
        let (sin, cos) = (TAU * LEVEL_HZ[0] * octave.exp2() / rate.as_f64()).sin_cos();
        for side in sides {
            // The response at this frequency, from the last sample to the
            // first, each turned a bit further.
            let mut sum = [0.0; 2];
            for x in side.iter().rev() {
                sum = [
                    sum[0] * cos + sum[1] * sin + f64::from(*x),
                    sum[1] * cos - sum[0] * sin,
                ];
            }
            power += sum[0] * sum[0] + sum[1] * sum[1];
        }
    }
    10.0 * (power / f64::from(POINTS) / sides.len() as f64).log10()
}

/// What a [`Cabinet`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CabinetSettings {
    pub on: bool,
    /// How much of the cabinet there is: 0 is none, 1 nothing else.
    pub blend: f64,
    pub output_db: f64,
}

impl Default for CabinetSettings {
    fn default() -> Self {
        Self {
            on: true,
            blend: 1.0,
            output_db: 0.0,
        }
    }
}

impl CabinetSettings {
    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            blend: within(self.blend, CAB_BLEND, 0.0),
            output_db: within(self.output_db, CAB_OUTPUT_DB, 0.0),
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
    output_db: f64,
}

impl Values {
    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64) {
        for (value, to) in [
            (&mut self.on, to.on),
            (&mut self.blend, to.blend),
            (&mut self.output_db, to.output_db),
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

/// The audio that has come in on one side.
#[derive(Debug, Clone)]
struct Side {
    /// The last two blocks. Held twice over so that they are always in one
    /// piece.
    recent: [f64; 4 * BLOCK],
    /// The spectra of each block with the one before it, in a ring.
    spectra: Box<[Bins]>,
    /// What the tails of both cabinets, the one heard and the one coming in,
    /// add to the frames of the current block.
    tails: [[f64; BLOCK]; 2],
}

/// Plays audio through a [`CabinetIr`]. It allocates nothing once made, and
/// all else may be called on the audio thread. Until the first response is
/// loaded, it is as if switched off.
///
/// Nothing is late. Switched off or at a blend of 0, the audio stays bit for
/// bit, except that a sample that is not a number, or infinite, counts as
/// silence.
pub struct Cabinet {
    rate: SampleRate,
    settings: CabinetSettings,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    glide: f64,
    moving: bool,
    output: f64,

    /// The one that is heard, and the one that is coming in.
    irs: [Option<Box<CabinetIr>>; 2],
    /// How much of the second there is, and how fast that grows.
    fade: f64,
    fade_step: f64,
    retired: Option<Box<CabinetIr>>,

    fft: Fft,
    sides: [Side; 2],
    /// Where in `recent` the next frame goes. Its remainder is where in the
    /// block it is.
    at: usize,
    /// Which of the spectra is the latest, and how many there are yet.
    newest: usize,
    filled: usize,
}

impl Cabinet {
    pub fn new(rate: SampleRate, settings: CabinetSettings) -> Self {
        let sr = rate.as_f64();
        let blocks = (MAX_CAB_IR_SECS * sr) as usize / BLOCK;
        let side = Side {
            recent: [0.0; 4 * BLOCK],
            spectra: vec![[[0.0; BINS]; 2]; blocks].into(),
            tails: [[0.0; BLOCK]; 2],
        };
        let values = Values {
            on: 0.0,
            blend: 0.0,
            output_db: 0.0,
        };
        let mut new = Self {
            rate,
            settings,
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr),
            moving: false,
            output: 1.0,
            irs: [None, None],
            fade: 0.0,
            fade_step: 1.0 / (CROSSFADE_SECS * sr),
            retired: None,
            fft: Fft::new(2 * BLOCK),
            sides: [side.clone(), side],
            at: 0,
            newest: 0,
            filled: 0,
        };
        new.set(settings);
        new.settle();
        new
    }

    /// Always 0. Silence at the start of a response is not counted.
    #[nonblocking]
    pub fn latency_frames(&self) -> usize {
        0
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: CabinetSettings) {
        self.settings = settings.sane();
        self.retarget();
    }

    #[nonblocking]
    fn retarget(&mut self) {
        self.target = Values {
            on: f64::from(self.settings.on && self.irs[0].is_some()),
            blend: self.settings.blend,
            output_db: self.settings.output_db,
        };
        self.moving = true;
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> CabinetSettings {
        self.settings
    }

    /// Goes over to another cabinet from the next frame on.
    ///
    /// Gives it back if it is for another sample rate, if the last change is
    /// still under way (20 ms), or if [`Self::take_retired`] has not been
    /// called since: try again later.
    #[nonblocking]
    pub fn load(&mut self, ir: Box<CabinetIr>) -> Result<(), Box<CabinetIr>> {
        if ir.rate != self.rate || self.irs[1].is_some() || self.retired.is_some() {
            return Err(ir);
        }
        if self.is_asleep() {
            self.retired = self.irs[0].replace(ir);
            self.retarget();
        } else {
            self.irs[1] = Some(ir);
            self.fade = 0.0;
            // What has come in so far goes on sounding in it.
            self.add_up_tail(1);
        }
        Ok(())
    }

    /// The cabinet that is no longer needed, if there is one. Free it away
    /// from the audio thread.
    #[nonblocking]
    pub fn take_retired(&mut self) -> Option<Box<CabinetIr>> {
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
        self.output = (self.values.output_db * NEPERS_PER_DB).exp();
    }

    #[nonblocking]
    fn glide(&mut self) {
        if self.is_asleep() {
            // Nothing is heard of it, so it can start from anywhere.
            let on = self.target.on;
            self.target.on = 0.0;
            self.settle();
            self.target.on = on;
            if on == 0.0 {
                return;
            }
        }
        self.lead.approach(&self.target, self.glide);
        self.values.approach(&self.lead, self.glide);
        self.output = (self.values.output_db * NEPERS_PER_DB).exp();
        self.moving = self.lead != self.target || self.values != self.target;
        if self.is_asleep() {
            self.forget();
        }
    }

    /// Ends a change of cabinets.
    #[nonblocking]
    fn arrive(&mut self) {
        if let Some(ir) = self.irs[1].take() {
            // There is room: `load` saw to it.
            self.retired = self.irs[0].replace(ir);
            for side in &mut self.sides {
                side.tails[0] = side.tails[1];
            }
        }
        self.fade = 0.0;
    }

    /// Forgets all audio.
    #[nonblocking]
    fn forget(&mut self) {
        self.arrive();
        for side in &mut self.sides {
            side.recent = [0.0; 4 * BLOCK];
            side.tails = [[0.0; BLOCK]; 2];
        }
        self.at = 0;
        self.filled = 0;
    }

    /// Works out what the blocks before the current one add to it.
    #[nonblocking]
    fn add_up_tail(&mut self, which: usize) {
        let Some(ir) = &self.irs[which] else {
            return;
        };
        for (i, side) in self.sides.iter_mut().enumerate() {
            let [mut re, mut im] = [[0.0; BINS]; 2];
            let (newer, older) = side.spectra.split_at(self.newest + 1);
            let latest_first = newer.iter().rev().chain(older.iter().rev());
            let blocks = latest_first.take(self.filled);
            for ([xr, xi], [hr, hi]) in blocks.zip(&ir.side(i).tail) {
                for k in 0..BINS {
                    re[k] += xr[k] * hr[k] - xi[k] * hi[k];
                    im[k] += xr[k] * hi[k] + xi[k] * hr[k];
                }
            }
            // Backwards is forwards with the mirror image. The other half of
            // the spectrum is the mirror image anyway.
            let mut data = [[0.0; 2]; 2 * BLOCK];
            data[0] = [re[0], 0.0];
            for k in 1..BINS {
                data[2 * BLOCK - k] = [re[k], im[k]];
                data[k] = [re[k], -im[k]];
            }
            self.fft.forward(&mut data);
            for (to, x) in side.tails[which].iter_mut().zip(&data[BLOCK..]) {
                *to = x[0];
            }
        }
    }

    /// Takes the block that has just come in into account from now on.
    #[nonblocking]
    fn end_block(&mut self) {
        let blocks = self.sides[0].spectra.len();
        self.newest = (self.newest + 1) % blocks;
        self.filled = (self.filled + 1).min(blocks);
        for side in &mut self.sides {
            let recent = &side.recent[self.at..self.at + 2 * BLOCK];
            let mut data = [[0.0; 2]; 2 * BLOCK];
            for (to, x) in data.iter_mut().zip(recent) {
                to[0] = *x;
            }
            self.fft.forward(&mut data);
            side.spectra[self.newest] = bins(&data);
        }
        self.add_up_tail(0);
        self.add_up_tail(1);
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
            let at = self.at;
            // The last block's worth of frames, this one included, ends here.
            let end = at + 2 * BLOCK + 1;
            for (i, x) in [l, r].into_iter().enumerate() {
                let side = &mut self.sides[i];
                let new = if x.abs() < SILENCE { 0.0 } else { *x };
                let new = f64::from(new.clamp(-LOUDEST, LOUDEST));
                side.recent[at] = new;
                side.recent[at + 2 * BLOCK] = new;
                let recent = &side.recent[end - BLOCK..end];
                let heard = [0, 1].map(|which| {
                    self.irs[which].as_ref().map_or(0.0, |ir| {
                        dot(recent, &ir.side(i).head) + side.tails[which][at % BLOCK]
                    })
                });
                let cab = heard[0] + self.fade * (heard[1] - heard[0]);
                let dry = f64::from(*x);
                let wet = (dry + self.values.blend * (cab - dry)) * self.output;
                let most = f64::from(f32::MAX);
                *x = (dry + self.values.on * (wet - dry)).clamp(-most, most) as f32;
            }
            self.at = (at + 1) % (2 * BLOCK);
            if self.at % BLOCK == 0 {
                self.end_block();
            }
            if self.irs[1].is_some() {
                self.fade += self.fade_step;
                if self.fade >= 1.0 {
                    self.arrive();
                }
            }
        }
    }

    /// Forgets all audio, and settles at the current settings and the cabinet
    /// loaded last.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.forget();
        self.settle();
    }
}

/// The sum of the products, eight at a time so that the compiler can turn it
/// into SIMD.
#[inline]
#[nonblocking]
fn dot(a: &[f64], b: &[f64; BLOCK]) -> f64 {
    let mut sums = [0.0; 8];
    for (a, b) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        for ((sum, a), b) in sums.iter_mut().zip(a).zip(b) {
            *sum += a * b;
        }
    }
    sums.iter().sum()
}
