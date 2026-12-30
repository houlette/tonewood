//! True-peak brickwall limiter for the end of the mastering chain (Spec
//! Section 8): keeps a stereo signal under a ceiling between its samples too.
//!
//! It looks ahead, so the gain is already down when a peak arrives:
//!
//! 1. How high each sample and the signal on either side of it get is found
//!    by oversampling, and gives the gain that sample needs. It is done twice:
//!    from four times as many samples as the true-peak meter uses, which sees
//!    further towards half the sample rate, and exactly as the meter does. The
//!    higher counts. Both sides share one gain, so the image stays put.
//! 2. The lowest gain needed is held for 12.5 ms, a half wave at 40 Hz, so
//!    that it does not wobble along with a bass note, and then let go with a
//!    time constant of 100 ms.
//! 3. That is averaged over the look-ahead, which turns steps into ramps
//!    without ever going above what a peak needs.
//!
//! Turning the gain while a peak passes bends the signal between samples a
//! little, by up to 0.7 dB for a steady tone near 20 kHz, so a second, shorter
//! pass catches what is left over.
//!
//! Music stays under the ceiling by a stricter measure than the standard's.
//! Noise right up to half the sample rate, which music does not have, stays
//! under by the meter's, but the stricter one can find it 0.4 dB over, and 0.7
//! for a full-scale square wave there that keeps slipping.
//!
//! Gains are whole numbers, so averages are exact: once nothing needs
//! limiting, the signal passes bit for bit, only delayed.

use rtsan_standalone::nonblocking;

use crate::sample_rate::SampleRate;
use crate::true_peak::{Interpolator, METER_TAPS};

/// The ceilings a limiter can be set to.
pub const MIN_CEILING_DBTP: f64 = -20.0;
pub const MAX_CEILING_DBTP: f64 = 0.0;

/// Aimed this far below the ceiling, for what the second pass leaves over and
/// the interpolator reads low close to half the sample rate.
const MARGIN_DB: f64 = 0.15;
const HOLD_SECS: f64 = 0.0125;
const RELEASE_SECS: f64 = 0.1;
/// Length of each of the two averages of a pass.
const SMOOTHING_SECS: [f64; 2] = [0.001, 0.0005];

/// A gain of 1.
const ONE: u64 = 1 << 32;
/// Letting go ends this close to where it is going (about 0.00001 dB).
const SNAP: u64 = ONE >> 20;
/// Original samples each point between two is made from.
const TAPS: usize = 128;
/// From a sample to the newest one its neighbourhood needs.
const LOOK: usize = TAPS / 2;
/// From the newest sample to the one the meter's interpolator is given, so that
/// both look between the same two samples.
const METER_LAG: usize = LOOK - METER_TAPS / 2;

/// The lowest of the last `len` values.
struct SlidingMin {
    /// Candidates, rising: each is lower than everything after it.
    queue: Box<[(u64, u64)]>,
    first: usize,
    count: usize,
    now: u64,
}

impl SlidingMin {
    fn new(len: usize) -> Self {
        Self {
            queue: vec![(0, 0); len].into_boxed_slice(),
            first: 0,
            count: 0,
            now: 0,
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, value: u64) -> u64 {
        let len = self.queue.len();
        if self.count > 0 && self.queue[self.first].1 + len as u64 <= self.now {
            self.first = (self.first + 1) % len;
            self.count -= 1;
        }
        while self.count > 0 && self.queue[(self.first + self.count - 1) % len].0 >= value {
            self.count -= 1;
        }
        self.queue[(self.first + self.count) % len] = (value, self.now);
        self.count += 1;
        self.now += 1;
        self.queue[self.first].0
    }

    #[nonblocking]
    fn reset(&mut self) {
        self.first = 0;
        self.count = 0;
        self.now = 0;
    }
}

/// The sum of the last values, starting from a run of `idle`.
struct MovingSum {
    ring: Box<[u64]>,
    pos: usize,
    sum: u64,
    idle: u64,
}

impl MovingSum {
    fn new(len: usize, idle: u64) -> Self {
        Self {
            ring: vec![idle; len].into_boxed_slice(),
            pos: 0,
            sum: idle * len as u64,
            idle,
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, value: u64) -> u64 {
        self.sum = self.sum - self.ring[self.pos] + value;
        self.ring[self.pos] = value;
        self.pos = (self.pos + 1) % self.ring.len();
        self.sum
    }

    #[nonblocking]
    fn reset(&mut self) {
        self.ring.fill(self.idle);
        self.sum = self.idle * self.ring.len() as u64;
    }
}

/// One pass of look-ahead limiting.
struct Pass {
    between: [Interpolator<TAPS>; 2],
    /// As the true-peak meter reads it.
    metered: [Interpolator<METER_TAPS>; 2],
    /// How high the signal got just before the sample now looked at.
    before: f32,
    hold: SlidingMin,
    release: f64,
    held: u64,
    averages: [MovingSum; 2],
    /// Both averages of a gain of 1.
    unity: u64,
    audio: Box<[[f32; 2]]>,
    pos: usize,
}

impl Pass {
    fn new(rate: SampleRate, smoothing_secs: f64) -> Self {
        let sr = rate.as_f64();
        let len = (smoothing_secs * sr).round() as usize;
        let ramp = 2 * len - 1;
        let unity = ONE * (len * len) as u64;
        Self {
            between: [Interpolator::new(rate), Interpolator::new(rate)],
            metered: [Interpolator::new(rate), Interpolator::new(rate)],
            before: 0.0,
            // At least the ramp and the samples that shape the signal on
            // either side of a peak.
            hold: SlidingMin::new(((HOLD_SECS * sr).round() as usize).max(ramp + TAPS)),
            release: 1.0 - (-1.0 / (RELEASE_SECS * sr)).exp(),
            held: ONE,
            averages: [
                MovingSum::new(len, ONE),
                MovingSum::new(len, ONE * len as u64),
            ],
            unity,
            // `LOOK` to see a peak whole, the ramp down to it, and `LOOK` to
            // be down before its neighbours.
            audio: vec![[0.0; 2]; LOOK + (ramp - 1) + LOOK].into_boxed_slice(),
            pos: 0,
        }
    }

    fn latency(&self) -> usize {
        self.audio.len()
    }

    /// Returns the frame `latency` ago, limited, and its gain.
    #[inline]
    #[nonblocking]
    fn next(&mut self, frame: [f32; 2], target: f64) -> ([f32; 2], f64) {
        let len = self.audio.len();
        let ago = |frames: usize| {
            if self.pos >= frames {
                self.pos - frames
            } else {
                self.pos + len - frames
            }
        };
        let [l, r] = self.audio[ago(LOOK)];
        let lagging = self.audio[ago(METER_LAG)];
        let mut after = 0.0_f32;
        for side in 0..2 {
            after = after
                .max(self.between[side].next(frame[side]))
                .max(self.metered[side].next(lagging[side]));
        }
        let peak = f64::from(self.before.max(after).max(l.abs()).max(r.abs()));
        self.before = after;
        let needed = if peak > target {
            (target / peak * ONE as f64) as u64
        } else {
            ONE
        };

        let lowest = self.hold.next(needed);
        if lowest <= self.held || lowest - self.held <= SNAP {
            self.held = lowest;
        } else {
            // At least 1, or it would stop short of the end.
            self.held += ((lowest - self.held) as f64 * self.release) as u64 + 1;
        }
        let [first, second] = &mut self.averages;
        let sum = second.next(first.next(self.held));

        let out = std::mem::replace(&mut self.audio[self.pos], frame);
        self.pos = (self.pos + 1) % len;
        if sum == self.unity {
            return (out, 1.0);
        }
        let gain = sum as f64 / self.unity as f64;
        (out.map(|x| (f64::from(x) * gain) as f32), gain)
    }

    #[nonblocking]
    fn reset(&mut self) {
        self.between.iter_mut().for_each(Interpolator::reset);
        self.metered.iter_mut().for_each(Interpolator::reset);
        self.before = 0.0;
        self.hold.reset();
        self.held = ONE;
        self.averages.iter_mut().for_each(MovingSum::reset);
        self.audio.fill([0.0; 2]);
        self.pos = 0;
    }
}

/// Keeps stereo audio under a true-peak ceiling. All memory is allocated by
/// [`Self::new`], and everything else may be called on the audio thread. The
/// result does not depend on the block size.
///
/// The output is [`Self::latency_frames`] late. A sample that is not a number,
/// or infinite, counts as silence.
pub struct TruePeakLimiter {
    passes: [Pass; 2],
    ceiling_db: f64,
    target: f64,
    lowest: f64,
}

impl TruePeakLimiter {
    /// The ceiling is kept between [`MIN_CEILING_DBTP`] and
    /// [`MAX_CEILING_DBTP`]; one that is not a number becomes the lowest.
    pub fn new(rate: SampleRate, ceiling_dbtp: f64) -> Self {
        let ceiling_db = if ceiling_dbtp.is_nan() {
            MIN_CEILING_DBTP
        } else {
            ceiling_dbtp.clamp(MIN_CEILING_DBTP, MAX_CEILING_DBTP)
        };
        Self {
            passes: SMOOTHING_SECS.map(|secs| Pass::new(rate, secs)),
            ceiling_db,
            target: 10.0_f64.powf((ceiling_db - MARGIN_DB) / 20.0),
            lowest: 1.0,
        }
    }

    pub fn ceiling_dbtp(&self) -> f64 {
        self.ceiling_db
    }

    /// Frames from a sample going in to it coming out.
    pub fn latency_frames(&self) -> usize {
        self.passes.iter().map(Pass::latency).sum()
    }

    /// Limits the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            let mut frame = [*l, *r].map(|x| if x.is_finite() { x } else { 0.0 });
            let mut total = 1.0;
            for pass in &mut self.passes {
                let (out, gain) = pass.next(frame, self.target);
                frame = out;
                total *= gain;
            }
            self.lowest = self.lowest.min(total);
            [*l, *r] = frame;
        }
    }

    /// The most the signal was turned down since this was last asked, or since
    /// the start, in dB: 0 or below.
    #[nonblocking]
    pub fn take_reduction_db(&mut self) -> f64 {
        20.0 * std::mem::replace(&mut self.lowest, 1.0).log10()
    }

    /// Forgets all audio.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.passes.iter_mut().for_each(Pass::reset);
        self.lowest = 1.0;
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::*;
    use crate::verify::linear_to_dbfs;
    use crate::LoudnessMeter;

    fn random(state: &mut u64) -> f64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 11) as f64 / (1_u64 << 53) as f64 * 2.0 - 1.0
    }

    /// Limits `audio`, taking the delay out again.
    fn limit(limiter: &mut TruePeakLimiter, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
        let late = limiter.latency_frames();
        let mut sides = [left, right].map(|x| [x, &vec![0.0; late][..]].concat());
        let [l, r] = &mut sides;
        limiter.process(l, r);
        sides.map(|x| x[late..].to_vec())
    }

    /// A true peak found another way than the limiter's: 16 points between
    /// samples from 256 of them, flat to 98% of half the sample rate.
    fn exact_peak(audio: &[f32]) -> f64 {
        const HALF: usize = 128;
        let mut peak = audio.iter().fold(0.0_f64, |p, x| p.max(f64::from(x.abs())));
        let padded = [&[0.0; HALF][..], audio, &[0.0; HALF][..]].concat();
        for p in 1..16 {
            let between = f64::from(p) / 16.0;
            let weights: Vec<f32> = (0..2 * HALF)
                .map(|i| {
                    let d = i as f64 - (HALF as f64 - 1.0) - between;
                    let window = (PI * d / (2.0 * HALF as f64)).cos().powi(2);
                    (window * (PI * d).sin() / (PI * d)) as f32
                })
                .collect();
            for near in padded.windows(2 * HALF) {
                let mut sums = [0.0_f32; 8];
                for (x, w) in near.chunks_exact(8).zip(weights.chunks_exact(8)) {
                    for ((sum, x), w) in sums.iter_mut().zip(x).zip(w) {
                        *sum += x * w;
                    }
                }
                peak = peak.max(f64::from(sums.iter().sum::<f32>().abs()));
            }
        }
        linear_to_dbfs(peak)
    }

    fn noise(frames: usize, gain: f64) -> Vec<f32> {
        let mut state = 99;
        (0..frames)
            .map(|_| (gain * random(&mut state)) as f32)
            .collect()
    }

    fn tone(frames: usize, rate: SampleRate, hz: f64, gain: f64) -> Vec<f32> {
        let step = 2.0 * PI * hz / rate.as_f64();
        (0..frames)
            .map(|i| (gain * (step * i as f64 + PI / 4.0).sin()) as f32)
            .collect()
    }

    /// The meter's reading and the stricter one, of the louder side.
    fn peaks(rate: SampleRate, [left, right]: &[Vec<f32>; 2]) -> (f64, f64) {
        let mut meter = LoudnessMeter::new(rate);
        meter.process(left, right);
        let exact = exact_peak(left).max(exact_peak(right));
        (meter.finish().true_peak, exact)
    }

    /// Something like a band: decaying hits over a bass note and a chord, with
    /// some air.
    fn band(frames: usize, rate: SampleRate, gain: f64) -> Vec<f32> {
        let sr = rate.as_f64();
        let mut state = 5;
        let mut air = 0.0;
        (0..frames)
            .map(|i| {
                let t = i as f64 / sr;
                let hit = (t * 6.0).fract() / 6.0;
                let sine = |hz: f64| (2.0 * PI * hz * t).sin();
                air += 0.3 * (random(&mut state) - air);
                let chord = sine(220.0) + sine(277.2) + sine(329.6) + sine(3_520.0) * 0.3;
                let kick = (2.0 * PI * 60.0 * hit).sin() * (-hit * 20.0).exp();
                let snare = air * (-hit * 40.0).exp();
                (gain * (0.3 * sine(55.0) + 0.1 * chord + 0.6 * kick + 1.2 * snare)) as f32
            })
            .collect()
    }

    #[test]
    fn peaks_between_samples_stay_under_the_ceiling() {
        let frames = 9_000;
        let mut worst = (f64::MIN, f64::MIN);
        for rate in SampleRate::ALL {
            for (ceiling, over_db) in [(-1.0, 6.0), (-1.0, 18.0), (-0.3, 3.0)] {
                let gain = 10.0_f64.powf(over_db / 20.0);
                let mut bursts = tone(frames, rate, 15_000.0, gain);
                for (i, x) in bursts.iter_mut().enumerate() {
                    *x *= f32::from(i / 700 % 2 == 0);
                }
                let mut clicks = vec![0.0; frames];
                clicks
                    .iter_mut()
                    .step_by(331)
                    .for_each(|x| *x = gain as f32);
                let mut limiter = TruePeakLimiter::new(rate, ceiling);
                for (what, audio) in [
                    ("band", band(frames, rate, gain)),
                    // Every sample of it is 3 dB under its crest.
                    ("quarter", tone(frames, rate, rate.as_f64() / 4.0, gain)),
                    ("20 kHz", tone(frames, rate, 20_000.0, gain)),
                    ("50 Hz", tone(frames, rate, 50.0, gain)),
                    ("bursts", bursts),
                    ("clicks", clicks),
                ] {
                    limiter.reset();
                    let (meter, exact) = peaks(rate, &limit(&mut limiter, &audio, &audio));
                    let what = format!("{what} +{over_db} at {rate:?}");
                    assert!(meter <= ceiling, "{what}: {meter} dBTP");
                    assert!(exact <= ceiling, "{what}: {exact} dBTP, strictly");
                    worst.0 = worst.0.max(exact - ceiling);
                }
                // As hard as it gets: energy right up to half the rate.
                let harsh = noise(frames, gain);
                let signs = harsh.iter().map(|x| gain as f32 * x.signum()).collect();
                for audio in [harsh, signs] {
                    limiter.reset();
                    let (meter, exact) = peaks(rate, &limit(&mut limiter, &audio, &audio));
                    assert!(meter <= ceiling, "noise +{over_db}: {meter} dBTP");
                    assert!(exact <= ceiling + 0.3, "noise +{over_db}: {exact} dBTP");
                    worst.1 = worst.1.max(exact - ceiling);
                }
            }
        }
        println!("closest: music {:.3} dB, noise {:.3} dB", worst.0, worst.1);
    }

    /// The meter and the limiter must agree on sound close to half the sample
    /// rate, where interpolators of different lengths do not.
    #[test]
    fn bright_noise_stays_under_by_the_meter() {
        for rate in SampleRate::ALL {
            let mut limiter = TruePeakLimiter::new(rate, -1.0);
            for seed in 1..=6_u64 {
                for over_db in [3.0, 9.0, 18.0] {
                    let gain = 10.0_f64.powf(over_db / 20.0);
                    let mut state = seed * 0x9e37_79b9;
                    let white: Vec<f64> = (0..8_002).map(|_| gain * random(&mut state)).collect();
                    // Differences lean towards the highs, more so each time.
                    let rising: Vec<f64> = white.windows(2).map(|w| (w[1] - w[0]) / 2.0).collect();
                    let steep: Vec<f64> = rising.windows(2).map(|w| (w[1] - w[0]) / 2.0).collect();
                    let sides = [[&white, &rising], [&rising, &steep], [&steep, &white]];
                    for (i, sides) in sides.into_iter().enumerate() {
                        let [l, r] = sides
                            .map(|x| x.iter().take(8_000).map(|&x| x as f32).collect::<Vec<_>>());
                        limiter.reset();
                        let [l, r] = limit(&mut limiter, &l, &r);
                        let mut meter = LoudnessMeter::new(rate);
                        meter.process(&l, &r);
                        let peak = meter.finish().true_peak;
                        assert!(
                            peak <= -1.0,
                            "{i}, seed {seed}, +{over_db} at {rate:?}: {peak} dBTP"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn under_the_ceiling_nothing_changes_but_the_time() {
        for rate in SampleRate::ALL {
            let mut limiter = TruePeakLimiter::new(rate, -1.0);
            // Peaks between samples included.
            let quiet = noise(30_000, 0.4);
            assert!(limit(&mut limiter, &quiet, &quiet) == [quiet.clone(), quiet]);
            assert_eq!(limiter.take_reduction_db(), 0.0);
        }
    }

    #[test]
    fn it_lets_go_completely_after_a_peak() {
        let rate = SampleRate::Hz48000;
        let mut audio = noise(120_000, 0.4);
        audio[1_000] = 4.0;
        let mut limiter = TruePeakLimiter::new(rate, -1.0);
        let [out, _] = limit(&mut limiter, &audio, &audio);
        // Down in time, and not before the look-ahead.
        assert!(out[..500] == audio[..500]);
        assert!(f64::from(out[1_000]) < 0.9);
        assert!((-14.0..-13.0).contains(&limiter.take_reduction_db()));
        assert_eq!(limiter.take_reduction_db(), 0.0, "asking starts afresh");
        // Still on its way after 100 ms, and exactly back within 2 s.
        assert_ne!(out[5_800], audio[5_800]);
        assert!(out[97_000..] == audio[97_000..]);
    }

    #[test]
    fn both_sides_are_turned_down_alike() {
        let rate = SampleRate::Hz48000;
        let loud = tone(20_000, rate, 300.0, 2.0);
        let soft: Vec<f32> = loud.iter().map(|x| x * 0.25).collect();
        let [l, r] = limit(&mut TruePeakLimiter::new(rate, -1.0), &loud, &soft);
        for (l, r) in l.iter().zip(&r) {
            assert!((l * 0.25 - r).abs() < 1.0e-7);
        }
    }

    #[test]
    fn a_held_bass_note_is_only_turned_down() {
        // Anything but the note itself is distortion.
        let rate = SampleRate::Hz48000;
        for hz in [41.2, 55.0, 110.0] {
            let audio = tone(96_000, rate, hz, 2.0);
            let [out, _] = limit(&mut TruePeakLimiter::new(rate, -1.0), &audio, &audio);
            // Whole cycles, once it has settled.
            let cycles = (hz * 0.9_f64).floor();
            let frames = (cycles / hz * rate.as_f64()).round() as usize;
            let part = &out[48_000..48_000 + frames];
            let step = 2.0 * PI * hz / rate.as_f64();
            let (mut a, mut b, mut all) = (0.0, 0.0, 0.0);
            for (i, &x) in part.iter().enumerate() {
                let (sin, cos) = (step * i as f64).sin_cos();
                let x = f64::from(x);
                a += x * sin;
                b += x * cos;
                all += x * x;
            }
            let note = 2.0 * (a * a + b * b) / frames as f64;
            let rest = 10.0 * ((all - note).max(0.0) / all).max(1e-20).log10();
            assert!(rest < -60.0, "{hz} Hz: distortion at {rest} dB");
        }
    }

    #[test]
    fn block_size_does_not_matter_and_reset_starts_afresh() {
        let rate = SampleRate::Hz44100;
        let audio = noise(20_000, 3.0);
        let mut limiter = TruePeakLimiter::new(rate, -1.0);
        let mut whole = [audio.clone(), audio.clone()];
        let [l, r] = &mut whole;
        limiter.process(l, r);
        for block in [1, 64, 441, 5_000] {
            limiter.reset();
            let mut parts = [audio.clone(), audio.clone()];
            let [l, r] = &mut parts;
            for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
                limiter.process(l, r);
            }
            assert!(parts == whole, "blocks of {block}");
        }
    }

    #[test]
    fn it_survives_anything() {
        let rate = SampleRate::Hz48000;
        let mut limiter = TruePeakLimiter::new(rate, -1.0);
        let mut state = 7;
        let mut audio: Vec<f32> = (0..20_000)
            .map(|_| f32::from_bits((random(&mut state) * 2.0e9) as i64 as u32))
            .collect();
        audio[50] = f32::NAN;
        audio[60] = f32::INFINITY;
        audio[70] = f32::MAX;
        audio[71] = f32::MIN;
        let sides = limit(&mut limiter, &audio, &audio);
        let ceiling = 10.0_f32.powf(-1.0 / 20.0);
        assert!(sides[0].iter().all(|x| x.abs() <= ceiling));
        // And plays on as if nothing had happened.
        let quiet = noise(200_000, 0.4);
        let [out, _] = limit(&mut limiter, &quiet, &quiet);
        assert!(out[150_000..] == quiet[150_000..]);
    }

    /// `cargo test --release -p tonewood-dsp limiter -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn time_per_second_of_audio() {
        let rate = SampleRate::Hz48000;
        let mut limiter = TruePeakLimiter::new(rate, -1.0);
        let mut audio = [noise(480_000, 3.0), noise(480_000, 3.0)];
        let start = std::time::Instant::now();
        let [l, r] = &mut audio;
        limiter.process(l, r);
        let share = start.elapsed().as_secs_f64() / 10.0;
        println!(
            "{:.2}% of one core, {} frames late",
            share * 100.0,
            limiter.latency_frames()
        );
    }

    #[test]
    fn the_ceiling_is_kept_in_range() {
        let at = |db| TruePeakLimiter::new(SampleRate::Hz48000, db).ceiling_dbtp();
        assert_eq!(at(-1.0), -1.0);
        assert_eq!(at(6.0), MAX_CEILING_DBTP);
        assert_eq!(at(-90.0), MIN_CEILING_DBTP);
        assert_eq!(at(f64::NAN), MIN_CEILING_DBTP);
    }
}
