//! The Studio Room: the one acoustic space a song's Band Parts share (Spec
//! Section 3.4). It takes the stereo sum of what the parts send and returns
//! only the *wet* sound, so the direct sound is never delayed or coloured.
//!
//! The feed is filtered first: a 24 dB/octave high-pass at [`FEED_LOW_CUT_HZ`]
//! keeps mud out of the room, and a 12 dB/octave low-pass at
//! [`FEED_HIGH_CUT_HZ`] keeps sibilance out. A room is then a set of early
//! reflections and a late tail: two all-pass diffusers per side into an
//! eight-line feedback delay network with an orthogonal (Hadamard) matrix.
//! Every line has a loop gain below one, so the tail always decays, and state
//! below `FLUSH` is zeroed, so it reaches exact silence.

use rtsan_standalone::nonblocking;

use crate::sample_rate::SampleRate;
use crate::smoothing::OnePoleSmoother;

pub const FEED_LOW_CUT_HZ: f64 = 180.0;
pub const FEED_HIGH_CUT_HZ: f64 = 5_000.0;

const LINES: usize = 8;
const DIFFUSION: f32 = 0.6;
/// How long the feed takes to move from one room to another.
const SWITCH_MS: f32 = 5.0;
/// Feed limit; keeps the state finite whatever arrives.
const MAX_FEED: f32 = 16.0;
const FLUSH: f32 = 1.0e-18;
/// Reflections of the right side arrive this much later than their mirror
/// images from the left, so that a centred source is not a mono room.
const RIGHT_STRETCH: f64 = 1.07;

/// The rooms a song can be placed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StudioRoom {
    /// Wood Barn Studio: clear early reflections and a warm, open tail.
    #[default]
    Barn,
    /// Tight 70s Dry Booth: close reflections and hardly any tail.
    Booth,
    /// Warm Vocal Plate: no reflections, a dense tail at once.
    Plate,
}

impl StudioRoom {
    pub const ALL: [Self; 3] = [Self::Barn, Self::Booth, Self::Plate];

    /// The name stored in song files.
    pub fn name(self) -> &'static str {
        match self {
            Self::Barn => "barn",
            Self::Booth => "booth",
            Self::Plate => "plate",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.name() == name)
    }

    /// The name musicians see.
    pub fn title(self) -> &'static str {
        match self {
            Self::Barn => "Wood Barn Studio",
            Self::Booth => "Tight 70s Dry Booth",
            Self::Plate => "Warm Vocal Plate",
        }
    }

    /// Frames until a sound in the room has died away: by at least 90 dB.
    pub fn tail_frames(self, rate: SampleRate) -> usize {
        let design = self.design();
        let last = design.early.last().map_or(0.0, |e| e.0 * RIGHT_STRETCH);
        let seconds = 1.5 * design.rt60 + last.max(design.predelay) / 1000.0;
        (seconds * rate.as_f64()).ceil() as usize
    }

    fn design(self) -> &'static Design {
        match self {
            Self::Barn => &BARN,
            Self::Booth => &BOOTH,
            Self::Plate => &PLATE,
        }
    }
}

struct Design {
    /// Milliseconds, gain, and place from -1 (left) to 1 (right) of each
    /// reflection of a source on the left, in order of time.
    early: &'static [(f64, f64, f64)],
    /// Milliseconds before the tail starts to build up.
    predelay: f64,
    diffusers: [f64; 2],
    lines: [f64; LINES],
    /// Seconds for low and middle frequencies to fall by 60 dB.
    rt60: f64,
    /// Corner of the loss each pass through a line adds at high frequencies.
    damping_hz: f64,
    late: f64,
    /// Scales the whole room; see the loudness test.
    level: f64,
}

const BARN: Design = Design {
    early: &[
        (9.7, 0.62, -0.7),
        (14.3, 0.55, 0.6),
        (19.9, 0.47, -0.3),
        (25.1, 0.42, 0.9),
        (31.7, 0.36, -0.9),
        (38.9, 0.30, 0.2),
        (47.3, 0.25, 0.7),
        (56.9, 0.20, -0.5),
    ],
    predelay: 18.0,
    diffusers: [5.3, 8.9],
    lines: [29.7, 34.3, 38.9, 43.1, 48.7, 53.3, 59.9, 66.1],
    rt60: 1.3,
    damping_hz: 4_500.0,
    late: 0.32,
    level: 0.516,
};

const BOOTH: Design = Design {
    early: &[
        (2.9, 0.60, -0.6),
        (4.7, 0.52, 0.7),
        (6.1, 0.45, -0.2),
        (8.3, 0.36, 0.4),
        (10.9, 0.28, -0.8),
        (13.7, 0.20, 0.9),
    ],
    predelay: 6.0,
    diffusers: [2.3, 3.7],
    lines: [7.3, 8.9, 10.1, 11.3, 12.7, 14.3, 15.7, 17.9],
    rt60: 0.25,
    damping_hz: 3_500.0,
    late: 0.25,
    level: 0.429,
};

const PLATE: Design = Design {
    early: &[],
    predelay: 1.0,
    diffusers: [3.1, 7.3],
    lines: [13.1, 15.7, 18.1, 20.9, 23.9, 27.1, 31.3, 36.7],
    rt60: 1.6,
    damping_hz: 6_500.0,
    late: 0.32,
    level: 0.88,
};

#[inline]
#[nonblocking]
fn flush(v: f32) -> f32 {
    if v.abs() < FLUSH {
        0.0
    } else {
        v
    }
}

/// A second-order filter, transposed direct form II.
#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    state: [f64; 2],
}

impl Biquad {
    /// Low-pass, or high-pass, at `hz` with quality `q`.
    fn new(high_pass: bool, hz: f64, q: f64, rate: SampleRate) -> Self {
        let w = std::f64::consts::TAU * hz / rate.as_f64();
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        let (outer, middle) = if high_pass {
            ((1.0 + cos) / 2.0, -(1.0 + cos))
        } else {
            ((1.0 - cos) / 2.0, 1.0 - cos)
        };
        Self {
            b: [outer / a0, middle / a0, outer / a0],
            a: [-2.0 * cos / a0, (1.0 - alpha) / a0],
            state: [0.0; 2],
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f64) -> f64 {
        let flush = |v: f64| {
            if v.abs() < f64::from(FLUSH) {
                0.0
            } else {
                v
            }
        };
        let y = self.b[0] * x + self.state[0];
        self.state[0] = flush(self.b[1] * x - self.a[0] * y + self.state[1]);
        self.state[1] = flush(self.b[2] * x - self.a[1] * y);
        y
    }
}

/// What keeps mud and sibilance out of the room, for one side.
struct FeedFilter([Biquad; 3]);

impl FeedFilter {
    fn new(rate: SampleRate) -> Self {
        // The two qualities of a fourth-order Butterworth.
        Self([
            Biquad::new(true, FEED_LOW_CUT_HZ, 0.541_196_100_146_197, rate),
            Biquad::new(true, FEED_LOW_CUT_HZ, 1.306_562_964_876_377, rate),
            Biquad::new(
                false,
                FEED_HIGH_CUT_HZ,
                std::f64::consts::FRAC_1_SQRT_2,
                rate,
            ),
        ])
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f32) -> f32 {
        let x = if x.is_finite() {
            x.clamp(-MAX_FEED, MAX_FEED)
        } else {
            0.0
        };
        let y = self.0.iter_mut().fold(f64::from(x), |x, f| f.next(x));
        flush(y as f32)
    }

    #[nonblocking]
    fn clear(&mut self) {
        for f in &mut self.0 {
            f.state = [0.0; 2];
        }
    }
}

/// A delay line read before it is written.
struct Line {
    buf: Box<[f32]>,
    pos: usize,
}

impl Line {
    fn new(frames: usize) -> Self {
        Self {
            buf: vec![0.0; frames.max(1)].into_boxed_slice(),
            pos: 0,
        }
    }

    /// The oldest sample: as many frames old as the line is long.
    #[inline]
    #[nonblocking]
    fn oldest(&self) -> f32 {
        self.buf[self.pos]
    }

    #[inline]
    #[nonblocking]
    fn push(&mut self, x: f32) {
        self.buf[self.pos] = x;
        self.pos += 1;
        if self.pos == self.buf.len() {
            self.pos = 0;
        }
    }

    /// The sample pushed `age` pushes ago, from 1 to the line's length.
    #[inline]
    #[nonblocking]
    fn aged(&self, age: usize) -> f32 {
        let at = if self.pos >= age {
            self.pos - age
        } else {
            self.pos + self.buf.len() - age
        };
        self.buf[at]
    }

    #[inline]
    #[nonblocking]
    fn allpass(&mut self, x: f32) -> f32 {
        let held = self.oldest();
        let v = flush(x + DIFFUSION * held);
        self.push(v);
        held - DIFFUSION * v
    }
}

struct Reflection {
    age: usize,
    /// To the left and right.
    gains: [f32; 2],
}

struct Room {
    /// What came in, per side.
    feed: [Line; 2],
    early: [Box<[Reflection]>; 2],
    predelay: usize,
    diffusers: [[Line; 2]; 2],
    lines: [Line; LINES],
    decay: [f32; LINES],
    damping: f32,
    low: [f32; LINES],
    late: f32,
    /// Share of the feed that goes to this room.
    share: OnePoleSmoother,
    /// Frames since anything but zero was stored, up to `longest`; at
    /// `longest` all state is zero.
    quiet: usize,
    longest: usize,
}

impl Room {
    fn new(design: &Design, share: f32, rate: SampleRate) -> Self {
        let frames = |ms: f64| ((ms * rate.as_f64() / 1000.0).round() as usize).max(1);
        let early = [(1.0, 1.0), (RIGHT_STRETCH, -1.0)].map(|(stretch, side)| {
            design
                .early
                .iter()
                .map(|&(ms, gain, place)| {
                    let place = place * side;
                    let gain = gain * design.level;
                    Reflection {
                        age: frames(ms * stretch),
                        gains: [
                            (gain * ((1.0 - place) / 2.0).sqrt()) as f32,
                            (gain * ((1.0 + place) / 2.0).sqrt()) as f32,
                        ],
                    }
                })
                .collect::<Box<[Reflection]>>()
        });
        let predelay = frames(design.predelay);
        let feed = early
            .iter()
            .flat_map(|side| side.iter().map(|r| r.age))
            .fold(predelay, usize::max);
        let lines = design.lines.map(frames);
        let longest = lines.iter().copied().fold(feed, usize::max);
        Self {
            feed: [Line::new(feed), Line::new(feed)],
            early,
            predelay,
            // The two sides differ, which keeps them apart.
            diffusers: [1.0, 1.13].map(|s| design.diffusers.map(|ms| Line::new(frames(ms * s)))),
            decay: lines.map(|n| {
                let passes = design.rt60 * rate.as_f64() / n as f64;
                10.0_f64.powf(-3.0 / passes) as f32
            }),
            lines: lines.map(Line::new),
            damping: (1.0 - (-std::f64::consts::TAU * design.damping_hz / rate.as_f64()).exp())
                as f32,
            low: [0.0; LINES],
            late: (design.late * design.level) as f32,
            share: OnePoleSmoother::new(share, SWITCH_MS, rate),
            quiet: longest,
            longest,
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, input: [f32; 2]) -> [f32; 2] {
        let mut out = [0.0_f32; 2];
        let mut stored = 0.0_f32;
        let mut sides = [0.0_f32; 2];
        for side in 0..2 {
            let x = flush(input[side]);
            stored = stored.max(x.abs());
            let feed = &mut self.feed[side];
            for r in &*self.early[side] {
                let y = feed.aged(r.age);
                out[0] += y * r.gains[0];
                out[1] += y * r.gains[1];
            }
            let mut y = feed.aged(self.predelay);
            feed.push(x);
            for line in &mut self.diffusers[side] {
                y = line.allpass(y);
                stored = stored.max(y.abs());
            }
            sides[side] = y;
        }

        let mut v = [0.0_f32; LINES];
        for (i, v) in v.iter_mut().enumerate() {
            let y = self.lines[i].oldest();
            // Even lines sound on the left, odd ones on the right.
            let sign = if i & 2 == 0 { self.late } else { -self.late };
            out[i & 1] += sign * y;
            let low = flush(self.low[i] + self.damping * (y - self.low[i]));
            self.low[i] = low;
            stored = stored.max(low.abs());
            *v = low * self.decay[i];
        }
        for span in [1, 2, 4] {
            for i in 0..LINES {
                if i & span == 0 {
                    let (a, b) = (v[i], v[i + span]);
                    v[i] = a + b;
                    v[i + span] = a - b;
                }
            }
        }
        // Keeps the matrix orthogonal: 1 / sqrt(8).
        const SCALE: f32 = std::f32::consts::FRAC_1_SQRT_2 / 2.0;
        for (i, (line, v)) in self.lines.iter_mut().zip(v).enumerate() {
            let x = flush(sides[i & 1] + v * SCALE);
            stored = stored.max(x.abs());
            line.push(x);
        }
        self.quiet = if stored > 0.0 {
            0
        } else {
            (self.quiet + 1).min(self.longest)
        };
        out
    }

    #[nonblocking]
    fn clear(&mut self) {
        if self.quiet == self.longest {
            return;
        }
        let diffusers = self.diffusers.iter_mut().flatten();
        for line in self.feed.iter_mut().chain(diffusers).chain(&mut self.lines) {
            line.buf.fill(0.0);
        }
        self.low = [0.0; LINES];
        self.quiet = self.longest;
    }
}

/// Every [`StudioRoom`], of which one is fed at a time. Changing it moves the
/// feed over within a few milliseconds while the room before rings out, so it
/// does not click. Rooms that have fallen silent cost next to nothing. All
/// memory is allocated by [`Self::new`].
pub struct StudioRooms {
    filters: [FeedFilter; 2],
    rooms: [Room; StudioRoom::ALL.len()],
}

impl StudioRooms {
    pub fn new(room: StudioRoom, rate: SampleRate) -> Self {
        Self {
            filters: [FeedFilter::new(rate), FeedFilter::new(rate)],
            rooms: StudioRoom::ALL
                .map(|r| Room::new(r.design(), if r == room { 1.0 } else { 0.0 }, rate)),
        }
    }

    /// Writes what `feed` sounds like in `room` to `wet`, left and right. All
    /// four slices have the same length.
    #[nonblocking]
    pub fn process(&mut self, room: StudioRoom, feed: [&[f32]; 2], wet: [&mut [f32]; 2]) {
        const CHUNK: usize = 64;
        let [wet_left, wet_right] = wet;
        let inputs = feed[0].chunks(CHUNK).zip(feed[1].chunks(CHUNK));
        let outputs = wet_left.chunks_mut(CHUNK).zip(wet_right.chunks_mut(CHUNK));
        for ((left, right), (out_left, out_right)) in inputs.zip(outputs) {
            let mut filtered = [[0.0_f32; 2]; CHUNK];
            let mut sounding = false;
            for ((f, &l), &r) in filtered.iter_mut().zip(left).zip(right) {
                *f = [self.filters[0].next(l), self.filters[1].next(r)];
                sounding |= *f != [0.0; 2];
            }
            out_left.fill(0.0);
            out_right.fill(0.0);
            for (which, state) in StudioRoom::ALL.into_iter().zip(&mut self.rooms) {
                let target = if which == room { 1.0 } else { 0.0 };
                let fed = sounding && (target > 0.0 || state.share.current() > 0.0);
                let silent = state.quiet == state.longest && !fed;
                let outputs = out_left.iter_mut().zip(out_right.iter_mut());
                for ((l, r), f) in outputs.zip(&filtered) {
                    let share = state.share.next_value(target);
                    if !silent {
                        let y = state.next([f[0] * share, f[1] * share]);
                        *l += y[0];
                        *r += y[1];
                    }
                }
            }
        }
    }

    /// Silences every room at once and feeds only `room` from here on; for
    /// when nothing is sounding.
    #[nonblocking]
    pub fn clear(&mut self, room: StudioRoom) {
        for filter in &mut self.filters {
            filter.clear();
        }
        for (which, state) in StudioRoom::ALL.into_iter().zip(&mut self.rooms) {
            state.clear();
            let share = if which == room { 1.0 } else { 0.0 };
            state.share.set_target_immediate(share);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(rooms: &mut StudioRooms, room: StudioRoom, feed: [&[f32]; 2]) -> [Vec<f32>; 2] {
        let mut out = [vec![0.0; feed[0].len()], vec![0.0; feed[0].len()]];
        let [l, r] = &mut out;
        rooms.process(room, feed, [l, r]);
        out
    }

    /// The room alone, without the feed filters, hit in the centre.
    fn bare_response(room: StudioRoom, rate: SampleRate, frames: usize) -> Vec<[f32; 2]> {
        let mut state = Room::new(room.design(), 1.0, rate);
        (0..frames)
            .map(|i| state.next(if i == 0 { [1.0; 2] } else { [0.0; 2] }))
            .collect()
    }

    fn energy(response: &[[f32; 2]]) -> [f64; 2] {
        [0, 1].map(|s| response.iter().map(|x| f64::from(x[s]).powi(2)).sum())
    }

    fn db(power: f64) -> f64 {
        10.0 * power.log10()
    }

    #[test]
    fn names_are_stable_and_unique() {
        let names = StudioRoom::ALL.map(StudioRoom::name);
        assert_eq!(names, ["barn", "booth", "plate"]);
        for room in StudioRoom::ALL {
            assert_eq!(StudioRoom::from_name(room.name()), Some(room));
        }
        assert_eq!(StudioRoom::from_name("Barn"), None);
    }

    #[test]
    fn each_room_has_its_loudness_and_decay_at_every_rate() {
        for (room, loudness, rt60) in [
            (StudioRoom::Barn, -3.0, 1.3),
            (StudioRoom::Booth, -6.0, 0.25),
            (StudioRoom::Plate, -3.0, 1.6),
        ] {
            for rate in SampleRate::ALL {
                let second = rate.as_hz() as usize;
                let tail = room.tail_frames(rate);
                let response = bare_response(room, rate, tail + second / 10);
                let [l, r] = energy(&response).map(db);
                println!("{room:?} {rate:?}: {l:.2} {r:.2} dB");
                assert!((l - loudness).abs() < 1.0, "{room:?} {rate:?}: left {l}");
                assert!((r - loudness).abs() < 1.0, "{room:?} {rate:?}: right {r}");
                // Backwards integration from -5 to -35 dB below the start of
                // the tail; damping makes it shorter than the low-frequency
                // figure, never longer.
                let start = second * 60 / 1000;
                let whole: f64 = energy(&response[start..]).iter().sum();
                let mut left = whole;
                let mut at = [None; 2];
                for (i, x) in response[start..].iter().enumerate() {
                    left -= x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
                    for (at, level) in at.iter_mut().zip([-5.0, -35.0]) {
                        if at.is_none() && left < whole * 10.0_f64.powf(level / 10.0) {
                            *at = Some(i);
                        }
                    }
                }
                let measured = 2.0 * (at[1].unwrap() - at[0].unwrap()) as f64 / rate.as_f64();
                println!("  decay {measured:.2} s");
                assert!(
                    measured < rt60 * 1.1 && measured > rt60 * 0.35,
                    "{room:?} {rate:?}: {measured} s"
                );
                let late = energy(&response[tail..]).iter().sum::<f64>();
                assert!(db(late / whole) < -80.0, "{room:?} {rate:?}: tail cut off");
            }
        }
    }

    #[test]
    fn mud_and_sibilance_stay_out_of_the_feed() {
        let rate = SampleRate::Hz48000;
        let level = |hz: f64| {
            let mut filter = FeedFilter::new(rate);
            let wave = |i: usize| (std::f64::consts::TAU * hz * i as f64 / 48_000.0).sin();
            let out: Vec<f64> = (0..96_000)
                .map(|i| f64::from(filter.next(wave(i) as f32)))
                .collect();
            db(out[48_000..].iter().map(|x| 2.0 * x * x).sum::<f64>() / 48_000.0)
        };
        for hz in [500.0, 1000.0, 2000.0] {
            assert!(level(hz).abs() < 0.2, "{hz} Hz: {}", level(hz));
        }
        assert!((level(FEED_LOW_CUT_HZ) + 3.0).abs() < 0.1);
        assert!((level(FEED_HIGH_CUT_HZ) + 3.0).abs() < 0.1);
        assert!(level(90.0) < -23.0, "{}", level(90.0));
        assert!(level(45.0) < -47.0, "{}", level(45.0));
        assert!(level(8_000.0) < -8.0, "{}", level(8_000.0));
        assert!(level(12_000.0) < -17.0, "{}", level(12_000.0));
    }

    #[test]
    fn bounded_under_full_scale_and_decays_to_exact_silence() {
        for rate in [SampleRate::Hz44100, SampleRate::Hz96000] {
            for room in StudioRoom::ALL {
                let mut rooms = StudioRooms::new(room, rate);
                let second = rate.as_hz() as usize;
                let square: Vec<f32> = (0..2 * second)
                    .map(|i| if (i / 50) % 2 == 0 { 1.0 } else { -1.0 })
                    .collect();
                let out = run(&mut rooms, room, [&square, &square]);
                let peak = out.iter().flatten().fold(0.0_f32, |p, x| p.max(x.abs()));
                assert!(peak > 0.05 && peak < 6.0, "{room:?}: peak {peak}");
                let silence = vec![0.0; 14 * second];
                let out = run(&mut rooms, room, [&silence, &silence]);
                assert!(out.iter().flatten().all(|&x| x == 0.0 || x.is_normal()));
                assert!(out
                    .iter()
                    .all(|s| s[13 * second..].iter().all(|&x| x == 0.0)));
                for state in &rooms.rooms {
                    assert_eq!(state.quiet, state.longest, "{room:?} never went quiet");
                    assert!(state.lines.iter().all(|l| l.buf.iter().all(|&x| x == 0.0)));
                    assert!(state.feed.iter().all(|l| l.buf.iter().all(|&x| x == 0.0)));
                    let diffusers = state.diffusers.iter().flatten();
                    assert!(diffusers.flat_map(|l| l.buf.iter()).all(|&x| x == 0.0));
                }
            }
        }
    }

    #[test]
    fn a_source_on_one_side_is_reflected_mostly_from_there_at_first() {
        for room in [StudioRoom::Barn, StudioRoom::Booth] {
            let rate = SampleRate::Hz48000;
            let mut state = Room::new(room.design(), 1.0, rate);
            let mut hit = |x: [f32; 2]| state.next(x);
            let mut first = hit([1.0, 0.0]);
            while first == [0.0; 2] {
                first = hit([0.0; 2]);
            }
            assert!(first[0] > 1.5 * first[1], "{room:?}: {first:?}");
        }
    }

    #[test]
    fn non_finite_input_does_not_poison_the_tail() {
        let mut rooms = StudioRooms::new(StudioRoom::Barn, SampleRate::Hz48000);
        let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX];
        run(&mut rooms, StudioRoom::Barn, [&bad, &bad]);
        let out = run(&mut rooms, StudioRoom::Barn, [&[0.0; 48_000]; 2]);
        assert!(out.iter().flatten().all(|x| x.is_finite()));
    }

    #[test]
    fn changing_the_room_does_not_click_and_clearing_leaves_nothing() {
        let rate = SampleRate::Hz48000;
        let tone: Vec<f32> = (0..48_000)
            .map(|i| (std::f64::consts::TAU * 440.0 * i as f64 / 48_000.0).sin() as f32)
            .collect();
        let step = |out: &[Vec<f32>; 2]| {
            out.iter()
                .flat_map(|s| s.windows(2).map(|w| (w[1] - w[0]).abs()))
                .fold(0.0_f32, f32::max)
        };
        let mut rooms = StudioRooms::new(StudioRoom::Barn, rate);
        let mut steady = 0.0_f32;
        for room in StudioRoom::ALL {
            let mut alone = StudioRooms::new(room, rate);
            steady = steady.max(step(&run(&mut alone, room, [&tone, &tone])));
        }
        let mut out = [Vec::new(), Vec::new()];
        for (i, block) in tone.chunks(8_000).enumerate() {
            let got = run(&mut rooms, StudioRoom::ALL[i % 3], [block, block]);
            for (out, got) in out.iter_mut().zip(got) {
                out.extend(got);
            }
        }
        // Two rooms may ring at once, so twice the steepest of one.
        assert!(step(&out) < 2.0 * steady, "{} {steady}", step(&out));

        rooms.clear(StudioRoom::Plate);
        let after = run(&mut rooms, StudioRoom::Plate, [&tone, &tone]);
        let mut fresh = StudioRooms::new(StudioRoom::Plate, rate);
        assert_eq!(
            after,
            run(&mut fresh, StudioRoom::Plate, [&tone, &tone]),
            "something was left in the room"
        );
    }

    #[test]
    fn block_size_does_not_matter() {
        let hit: Vec<f32> = (0..30_000)
            .map(|i| if i % 9_000 == 100 { 0.8 } else { 0.0 })
            .collect();
        for room in StudioRoom::ALL {
            let mut rooms = StudioRooms::new(room, SampleRate::Hz48000);
            let whole = run(&mut rooms, room, [&hit, &hit]);
            for block in [1, 63, 1000] {
                let mut rooms = StudioRooms::new(room, SampleRate::Hz48000);
                let mut out = [Vec::new(), Vec::new()];
                for part in hit.chunks(block) {
                    let got = run(&mut rooms, room, [part, part]);
                    for (out, got) in out.iter_mut().zip(got) {
                        out.extend(got);
                    }
                }
                assert!(out == whole, "{room:?} in blocks of {block}");
            }
        }
    }
}
