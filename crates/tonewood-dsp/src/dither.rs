//! Rounds floating-point audio to 16 or 24 bits for a finished file (Spec
//! Section 3). The last thing done to the sound.
//!
//! * [`Dither::Tpdf`] adds noise of two LSB peak to peak with a triangular
//!   distribution before rounding. The error is then white, 4.8 dB above that
//!   of plain rounding, and no longer follows the signal.
//! * [`Dither::Shaped`] does the same and feeds the error back through the
//!   five-tap filter of Lipshitz, Vanderkooy and Wannamaker (1991), which
//!   moves the noise from where hearing is keenest to the top of the band.
//!   More noise in all, less of it audible. It is designed for 44.1 kHz; at
//!   48 kHz its curve sits 9% higher. It is refused at higher rates.
//! * [`Dither::None`] only rounds.
//!
//! **Digital silence stays digital silence.** Once every channel has been
//! exactly zero for [`SILENCE_FRAMES`] frames, and from the start of a file
//! that begins so, zeros are written instead of noise.
//!
//! The same seed gives the same file, whatever the block size.

use crate::sample_rate::SampleRate;

/// Frames of exact zeros after which the dither noise stops.
pub const SILENCE_FRAMES: u32 = 64;

const SHAPER: [f64; 5] = [2.033, -2.165, 1.959, -1.590, 0.6149];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dither {
    None,
    Tpdf,
    Shaped,
}

#[derive(Debug, Clone)]
struct Channel {
    random: u64,
    /// The latest error first.
    errors: [f64; 5],
}

/// SplitMix64.
fn next_random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Uniform in `0..1`.
fn uniform(state: &mut u64) -> f64 {
    (next_random(state) >> 11) as f64 / (1_u64 << 53) as f64
}

#[derive(Debug, Clone)]
pub struct Quantizer {
    bits: u16,
    dither: Dither,
    channels: Vec<Channel>,
    silent: u32,
    clipped: u64,
}

impl Quantizer {
    /// `bits` is 16 or 24. `None` for another, for no channels, or for shaped
    /// dither above 48 kHz.
    pub fn new(
        bits: u16,
        channels: usize,
        rate: SampleRate,
        dither: Dither,
        seed: u64,
    ) -> Option<Self> {
        let shaped_too_fast = dither == Dither::Shaped && rate.as_hz() > 48_000;
        if !matches!(bits, 16 | 24) || channels == 0 || shaped_too_fast {
            return None;
        }
        let mut seeds = seed;
        let channels = (0..channels)
            .map(|_| Channel {
                random: next_random(&mut seeds),
                errors: [0.0; 5],
            })
            .collect();
        Some(Self {
            bits,
            dither,
            channels,
            silent: SILENCE_FRAMES,
            clipped: 0,
        })
    }

    /// The integer that stands for 1.0. At 24 bits it is the one the rest of
    /// Tonewood uses.
    pub fn scale(bits: u16) -> f64 {
        if bits == 16 {
            32_768.0
        } else {
            8_388_607.0
        }
    }

    /// Samples that did not fit and were held at full scale.
    pub fn clipped(&self) -> u64 {
        self.clipped
    }

    /// Appends the integers for `interleaved`, whole frames of it, to `out`.
    /// Samples that are not numbers count as silence.
    pub fn process(&mut self, interleaved: &[f32], out: &mut Vec<i32>) {
        let scale = Self::scale(self.bits);
        let top = f64::from(1_i32 << (self.bits - 1));
        let (low, high) = (-top, top - 1.0);
        for frame in interleaved.chunks_exact(self.channels.len()) {
            let zero = frame.iter().all(|&x| x == 0.0 || !x.is_finite());
            self.silent = if zero {
                self.silent.saturating_add(1)
            } else {
                0
            };
            let blank = self.silent > SILENCE_FRAMES;
            for (channel, &x) in self.channels.iter_mut().zip(frame) {
                if blank {
                    channel.errors = [0.0; 5];
                    out.push(0);
                    continue;
                }
                let x = if x.is_finite() { f64::from(x) } else { 0.0 };
                // What is far outside clips anyway; this keeps it finite.
                let mut v = (x * scale).clamp(2.0 * low, 2.0 * top);
                if self.dither == Dither::Shaped {
                    let fed_back = SHAPER.iter().zip(&channel.errors);
                    v -= fed_back.map(|(h, e)| h * e).sum::<f64>();
                }
                let noise = match self.dither {
                    Dither::None => 0.0,
                    _ => uniform(&mut channel.random) - uniform(&mut channel.random),
                };
                let q = (v + noise).round();
                if self.dither == Dither::Shaped {
                    // Taken before clipping, so that the feedback stays small.
                    channel.errors.rotate_right(1);
                    channel.errors[0] = q - v;
                }
                if q < low || q > high {
                    self.clipped += 1;
                }
                out.push(q.clamp(low, high) as i32);
            }
        }
    }
}
