//! The level of a voice over time: SFZ's `ampeg_` opcodes.

use rtsan_standalone::nonblocking;

use crate::region::EnvelopeTimes;

/// No release is shorter: the end of a note does not click.
const SHORTEST_RELEASE_SECS: f64 = 0.01;
/// Decay and release fall by this power of e, 78 dB, in the time they are
/// given.
const FALL: f64 = 9.0;
/// -80 dB of where a voice was is silence.
const SILENT: f64 = 1.0e-4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Frames left.
    Delay(u64),
    Attack,
    Hold(u64),
    Decay,
    Sustain,
    Release,
    Done,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Envelope {
    stage: Stage,
    level: f64,
    start: f64,
    /// Added per frame.
    attack: f64,
    hold: u64,
    /// Multiplied with, per frame.
    decay: f64,
    sustain: f64,
    release: f64,
}

#[nonblocking]
fn falling(secs: f64, rate: f64) -> f64 {
    (-FALL / (secs * rate).max(1.0)).exp()
}

impl Envelope {
    #[nonblocking]
    pub fn new(times: &EnvelopeTimes, rate: f64) -> Self {
        let frames = |secs: f32| (f64::from(secs) * rate).round() as u64;
        let attack = frames(times.attack);
        let release = f64::from(times.release).max(SHORTEST_RELEASE_SECS);
        Self {
            stage: match frames(times.delay) {
                0 => Stage::Attack,
                delay => Stage::Delay(delay),
            },
            level: 0.0,
            start: f64::from(times.start),
            attack: (1.0 - f64::from(times.start)) / attack as f64,
            hold: frames(times.hold),
            decay: falling(f64::from(times.decay), rate),
            sustain: f64::from(times.sustain),
            release: falling(release, rate),
        }
        .started()
    }

    #[nonblocking]
    fn started(mut self) -> Self {
        if self.stage == Stage::Attack {
            self.begin_attack();
        }
        self
    }

    #[nonblocking]
    fn begin_attack(&mut self) {
        self.stage = Stage::Attack;
        self.level = self.start;
        if !self.attack.is_finite() || self.level >= 1.0 {
            self.begin_hold();
        }
    }

    #[nonblocking]
    fn begin_hold(&mut self) {
        self.level = 1.0;
        self.stage = match self.hold {
            0 if self.sustain >= 1.0 => Stage::Sustain,
            0 => Stage::Decay,
            hold => Stage::Hold(hold),
        };
    }

    #[nonblocking]
    pub fn release(&mut self) {
        if self.stage != Stage::Done {
            self.stage = Stage::Release;
        }
    }

    #[nonblocking]
    pub fn is_done(&self) -> bool {
        self.stage == Stage::Done
    }

    /// The level of the next frame.
    #[inline]
    #[nonblocking]
    pub fn next(&mut self) -> f32 {
        let level = self.level;
        match self.stage {
            Stage::Sustain | Stage::Done => {}
            Stage::Delay(left) => {
                if left <= 1 {
                    self.begin_attack();
                } else {
                    self.stage = Stage::Delay(left - 1);
                }
            }
            Stage::Attack => {
                self.level += self.attack;
                if self.level >= 1.0 {
                    self.begin_hold();
                }
            }
            Stage::Hold(left) => {
                if left > 1 {
                    self.stage = Stage::Hold(left - 1);
                } else if self.sustain >= 1.0 {
                    self.stage = Stage::Sustain;
                } else {
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                self.level = self.sustain + (self.level - self.sustain) * self.decay;
                if self.level - self.sustain < SILENT {
                    self.level = self.sustain;
                    self.stage = Stage::Sustain;
                    if self.sustain <= 0.0 {
                        self.stage = Stage::Done;
                    }
                }
            }
            Stage::Release => {
                self.level *= self.release;
                if self.level < SILENT {
                    self.level = 0.0;
                    self.stage = Stage::Done;
                }
            }
        }
        level as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 1_000.0;

    fn run(envelope: &mut Envelope, frames: usize) -> Vec<f32> {
        (0..frames).map(|_| envelope.next()).collect()
    }

    #[test]
    fn stages_take_their_time() {
        let times = EnvelopeTimes {
            delay: 0.01,
            start: 0.0,
            attack: 0.1,
            hold: 0.05,
            decay: 0.2,
            sustain: 0.5,
            release: 0.1,
        };
        let mut envelope = Envelope::new(&times, RATE);
        let out = run(&mut envelope, 500);
        assert!(out[..10].iter().all(|x| *x == 0.0));
        assert!((out[60] - 0.5).abs() < 0.02, "{}", out[60]);
        assert!(out[111..160].iter().all(|x| *x == 1.0));
        assert!((out[161 + 200] - 0.5).abs() < 0.001, "{}", out[361]);
        assert_eq!(out[499], 0.5);
        envelope.release();
        let out = run(&mut envelope, 110);
        assert!(out[50] < 0.01 && envelope.is_done());
    }

    #[test]
    fn nothing_set_is_full_level_at_once() {
        let times = EnvelopeTimes {
            delay: 0.0,
            start: 0.0,
            attack: 0.0,
            hold: 0.0,
            decay: 0.0,
            sustain: 1.0,
            release: 0.0,
        };
        let mut envelope = Envelope::new(&times, RATE);
        assert!(run(&mut envelope, 100).iter().all(|x| *x == 1.0));
        envelope.release();
        // Ten milliseconds at the least.
        assert!(run(&mut envelope, 9).iter().all(|x| *x > 0.0));
        run(&mut envelope, 3);
        assert!(envelope.is_done());
    }
}
