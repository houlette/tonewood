//! The synth's waves, worked out once: every wave comes in versions with fewer
//! and fewer overtones, so that there is always one with none that would pass
//! half the sample rate and come back as a wrong note.

use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

use rtsan_standalone::nonblocking;

/// The shapes that each wave blends between, from position 0 to 1.
pub(crate) const SHAPES: usize = 4;
/// Points in a turn of the versions with the most overtones, and the most
/// there are. Those with fewer have fewer points, but always 32 for a turn of
/// their highest overtone, where 4096 is enough for that.
const MOST_POINTS: usize = 4096;
const MOST_OVERTONES: usize = 1024;
/// Versions for each octave.
const STEPS: f64 = 3.0;
/// The loudness of every shape, as RMS.
const RMS: f64 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SynthWave {
    /// Sine, triangle, saw, square.
    Analog,
    /// A square that gets narrower: 50, 35, 20 and 8% of the turn.
    Pulse,
    /// A saw through the resonances of a mouth: roughly oo, oh, ah and ee. They
    /// move with the note, unlike a voice's.
    Vocal,
    /// A sine, joined by more and more high overtones far apart.
    Glass,
}

impl SynthWave {
    pub const ALL: [Self; 4] = [Self::Analog, Self::Pulse, Self::Vocal, Self::Glass];

    /// The sine and cosine part of overtone `n`, where 1 is the note itself.
    fn overtone(self, shape: usize, n: usize) -> [f64; 2] {
        let nth = n as f64;
        let odd = n % 2 == 1;
        match self {
            Self::Analog => {
                let sine = match shape {
                    0 if n == 1 => 1.0,
                    1 if odd => (PI * nth / 2.0).sin() / (nth * nth),
                    2 => 1.0 / nth,
                    3 if odd => 1.0 / nth,
                    _ => 0.0,
                };
                [sine, 0.0]
            }
            Self::Pulse => {
                // A saw less the same saw a little later.
                let (sin, cos) = (TAU * nth * [0.5, 0.35, 0.2, 0.08][shape]).sin_cos();
                [(1.0 - cos) / nth, sin / nth]
            }
            Self::Vocal => {
                // Two resonances, for a note of about 130 Hz.
                let [first, second] = [[2.3, 6.7], [3.8, 6.9], [5.6, 8.4], [2.1, 17.6]][shape];
                let bump = |at: f64, wide: f64| 1.0 / (1.0 + ((nth - at) / wide).powi(2));
                [
                    (0.05 + bump(first, 0.8) + 0.7 * bump(second, 1.2)) / nth.sqrt(),
                    0.0,
                ]
            }
            Self::Glass => {
                let parts = [(1, 1.0), (4, 0.5), (9, 0.35), (15, 0.25)];
                let here = parts[..=shape].iter().find(|p| p.0 == n);
                [here.map_or(0.0, |p| p.1), 0.0]
            }
        }
    }
}

/// The versions of every wave with so many overtones.
struct Version {
    overtones: usize,
    /// Points are 2 to this.
    bits: u32,
    /// By wave, shape and point, with the last point also before the first and
    /// the first two after the last.
    points: Vec<f32>,
}

pub(crate) struct Tables {
    /// From the most overtones to one.
    versions: Vec<Version>,
}

impl Tables {
    /// Allocates and works them out the first time, which takes a moment.
    pub(crate) fn get() -> &'static Self {
        static TABLES: OnceLock<Tables> = OnceLock::new();
        TABLES.get_or_init(Self::new)
    }

    fn new() -> Self {
        let mut versions: Vec<Version> = Vec::new();
        for step in 0.. {
            let overtones = (MOST_OVERTONES as f64 * (-f64::from(step) / STEPS).exp2()) as usize;
            if overtones == 0 {
                break;
            }
            if versions.last().is_some_and(|v| v.overtones == overtones) {
                continue;
            }
            let points = (32 * overtones).next_power_of_two().min(MOST_POINTS);
            versions.push(Version {
                overtones,
                bits: points.trailing_zeros(),
                points: Vec::with_capacity(SynthWave::ALL.len() * SHAPES * (points + 3)),
            });
        }

        let sine: Vec<f64> = (0..MOST_POINTS)
            .map(|i| (TAU * i as f64 / MOST_POINTS as f64).sin())
            .collect();
        for wave in SynthWave::ALL {
            for shape in 0..SHAPES {
                let mut power = 0.0;
                for n in 1..=MOST_OVERTONES {
                    let [s, c] = wave.overtone(shape, n);
                    power += (s * s + c * c) / 2.0;
                }
                let gain = RMS / power.sqrt();
                let mut sum = vec![0.0; MOST_POINTS];
                let mut fewest = versions.len();
                for n in 1..=MOST_OVERTONES {
                    let [s, c] = wave.overtone(shape, n).map(|x| x * gain);
                    if s != 0.0 || c != 0.0 {
                        for (i, x) in sum.iter_mut().enumerate() {
                            let at = i * n;
                            *x += s * sine[at % MOST_POINTS]
                                + c * sine[(at + MOST_POINTS / 4) % MOST_POINTS];
                        }
                    }
                    if versions[fewest - 1].overtones == n {
                        fewest -= 1;
                        let version = &mut versions[fewest];
                        let points = 1 << version.bits;
                        let apart = MOST_POINTS / points;
                        version.points.extend(
                            (0..points + 3).map(|i| sum[(i + points - 1) % points * apart] as f32),
                        );
                    }
                }
            }
        }
        Self { versions }
    }

    /// The version with the most overtones that a note going through `step`
    /// turns a frame has room for: none past half the sample rate or, at the
    /// higher rates, 24 kHz. None if there is no room for the note.
    #[nonblocking]
    pub(crate) fn version(&self, step: f64, rate: f64) -> Option<usize> {
        let room = (24_000.0 / rate).min(0.5);
        self.versions
            .iter()
            .position(|v| v.overtones as f64 * step < room)
    }

    #[nonblocking]
    pub(crate) fn reader(&self, wave: SynthWave, version: usize) -> Reader<'_> {
        let v = &self.versions[version];
        let size = SHAPES * ((1 << v.bits) + 3);
        let from = wave as usize * size;
        Reader {
            points: &v.points[from..from + size],
            bits: v.bits,
        }
    }
}

/// One version of one wave.
#[derive(Clone, Copy)]
pub(crate) struct Reader<'a> {
    points: &'a [f32],
    bits: u32,
}

impl Reader<'_> {
    /// The wave at `phase`, of 2^32 to a turn, and a position from 0 to 1.
    #[inline]
    #[nonblocking]
    pub(crate) fn read(&self, phase: u32, position: f32) -> f32 {
        let at = position * (SHAPES - 1) as f32;
        let shape = (at as usize).min(SHAPES - 2);
        let mix = at - shape as f32;
        let i = (phase >> (32 - self.bits)) as usize;
        let t = (phase << self.bits) as f32 * (1.0 / 4_294_967_296.0);
        let row = (1 << self.bits) + 3;
        let from = shape * row + i;
        let (one, two) = (
            &self.points[from..from + 4],
            &self.points[from + row..from + row + 4],
        );
        let [a, b, c, d] = std::array::from_fn(|k| one[k] + mix * (two[k] - one[k]));
        let bend = 2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a);
        b + 0.5 * t * (c - a + t * bend)
    }
}
