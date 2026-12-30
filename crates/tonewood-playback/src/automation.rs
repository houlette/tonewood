//! Mix settings that change over the song (Spec Section 8.1): section mix
//! snapshots, curves, section adjustments and the song fade-out, turned from
//! musical positions into frames. Run off the audio thread, and again after an
//! edit.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{SampleRate, TempoMap};
use tonewood_project::model::{CurvePoint, FadeOut, Part, Target};
use tonewood_project::{Id, Song, Timeline};

use crate::envelope::{Envelope, Knot, Stretch};
use crate::mix::{direct_and_send, level, pan_sides, strip_gains, FADE_MS};
use crate::plan::STRIP;

/// How long a section change takes, ending on the section's first downbeat.
pub const SECTION_RAMP_MS: f64 = 50.0;

/// A control that can change over the song.
struct Kind {
    /// As in [`Target::control`].
    name: &'static str,
    range: [f64; 2],
    /// A switch: it changes in steps, and an adjustment sets it.
    switch: bool,
}

const LEVEL: Kind = Kind {
    name: "level",
    range: [-12_000.0, 1_200.0],
    switch: false,
};
const PAN: Kind = Kind {
    name: "pan",
    range: [-1000.0, 1000.0],
    switch: false,
};
const DISTANCE: Kind = Kind {
    name: "distance",
    range: [0.0, 1000.0],
    switch: false,
};
const MUTE: Kind = Kind {
    name: "mute",
    range: [0.0, 1.0],
    switch: true,
};
const BLEND: Kind = Kind {
    name: "blend",
    range: [0.0, 1000.0],
    switch: false,
};

const OF_PART: [&Kind; 4] = [&LEVEL, &PAN, &DISTANCE, &MUTE];
const OF_LANE: [&Kind; 1] = [&BLEND];

/// A Band Part whose level, pan, distance or mute changes over the song.
#[derive(Debug, PartialEq)]
pub(crate) struct StripCurves {
    level: Envelope,
    pan: Envelope,
    distance: Envelope,
    /// 0 is heard and 1 is muted.
    mute: Envelope,
    /// Not silenced by the solo of another part.
    audible: bool,
}

/// What a song changes while it plays.
#[derive(Debug, Default)]
pub(crate) struct Automation {
    /// Only the parts and lanes that have something to change.
    pub parts: HashMap<Id, StripCurves>,
    pub lanes: HashMap<Id, Envelope>,
    pub fade: Option<SongFade>,
}

impl StripCurves {
    /// Whether the part is ever silent by its own level or mute.
    pub fn can_be_silent(&self) -> bool {
        self.level.range()[0] <= LEVEL.range[0] || self.mute.range()[1] > 0.0
    }

    pub fn is_audible(&self) -> bool {
        self.audible
    }

    pub fn is_ever_distant(&self) -> bool {
        self.distance.range()[1] > 0.0
    }

    /// Writes the part's gains from `frame` on, as in [`strip_gains`].
    #[nonblocking]
    pub fn fill(&self, frame: i64, sides: &mut [&mut [f32]; STRIP]) {
        let frames = sides[0].len();
        let mut done = 0;
        while done < frames {
            let at = frame + done as i64;
            let (l, l_end) = self.level.at(at);
            let (p, p_end) = self.pan.at(at);
            let (d, d_end) = self.distance.at(at);
            let (m, m_end) = self.mute.at(at);
            let end = l_end.min(p_end).min(d_end).min(m_end);
            let left = frames - done;
            let n = usize::try_from(end.saturating_sub(at)).map_or(left, |n| n.min(left));
            let heard = |frame| {
                if self.audible {
                    level(l.value(frame)) * (1.0 - m.value(frame)) as f32
                } else {
                    0.0
                }
            };
            let mut fader = heard(at);
            let mut pan = pan_sides(p.value(at));
            let mut distance = direct_and_send(d.value(at));
            if l.is_flat() && p.is_flat() && d.is_flat() && m.is_flat() {
                let gains = strip_gains(fader, pan, distance);
                for (side, gain) in sides.iter_mut().zip(gains) {
                    side[done..done + n].fill(gain);
                }
            } else {
                for i in 0..n {
                    let now = at + i as i64;
                    if !(l.is_flat() && m.is_flat()) {
                        fader = heard(now);
                    }
                    if !p.is_flat() {
                        pan = pan_sides(p.value(now));
                    }
                    if !d.is_flat() {
                        distance = direct_and_send(d.value(now));
                    }
                    let gains = strip_gains(fader, pan, distance);
                    for (side, gain) in sides.iter_mut().zip(gains) {
                        side[done + i] = gain;
                    }
                }
            }
            done += n;
        }
    }

    /// Writes 1 while the part is heard and 0 while it is silent, for what
    /// makes room for it. The last 10 dB above silence lead over.
    #[nonblocking]
    pub fn fill_heard(&self, frame: i64, out: &mut [f32]) {
        let bottom = LEVEL.range[0];
        self.level.fill(frame, out, |v| {
            ((v - bottom) / 1000.0).clamp(0.0, 1.0) as f32
        });
        for (x, frame) in out.iter_mut().zip(frame..) {
            *x *= (1.0 - self.mute.at(frame).0.value(frame)) as f32;
        }
    }
}

/// A curve in frames, cut where it jumps: each piece and where it takes over.
type Pieces = Vec<(i64, Rc<[Knot]>)>;

struct Reader<'a> {
    song: &'a Song,
    timeline: &'a Timeline,
    rate: SampleRate,
    /// Where the tempo may change abruptly, in order.
    tempo_ticks: Vec<i64>,
}

/// Splits `from..to` where a straight line over ticks is not one over frames
/// because the tempo moves, until no middle is off by more than a frame.
fn split(map: &TempoMap, from: (i64, Knot), to: (i64, Knot), depth: u32, out: &mut Vec<Knot>) {
    let middle = from.0 + (to.0 - from.0) / 2;
    if depth == 0 || middle == from.0 || from.1.value == to.1.value {
        return;
    }
    let share = (middle - from.0) as f64 / (to.0 - from.0) as f64;
    let frame = map.sample_of(middle);
    let straight = (to.1.frame - from.1.frame) as f64 * share;
    if ((frame - from.1.frame) as f64 - straight).abs() <= 1.0 {
        return;
    }
    let value = from.1.value + (to.1.value - from.1.value) * share;
    let knot = Knot { frame, value };
    split(map, from, (middle, knot), depth - 1, out);
    out.push(knot);
    split(map, (middle, knot), to, depth - 1, out);
}

impl<'a> Reader<'a> {
    fn new(song: &'a Song, timeline: &'a Timeline, rate: SampleRate) -> Self {
        let tempo_ticks = timeline.sections().iter().flat_map(|placed| {
            let points = song.section(placed.section).map(|s| s.tempo.as_slice());
            let points = points.unwrap_or_default().iter();
            std::iter::once(placed.start_tick).chain(points.map(|p| placed.start_tick + p.tick))
        });
        Self {
            song,
            timeline,
            rate,
            tempo_ticks: tempo_ticks.collect(),
        }
    }

    fn frames(&self, ms: f64) -> i64 {
        (self.rate.as_f64() * ms / 1000.0).round() as i64
    }

    fn knots(&self, start: i64, points: &[CurvePoint]) -> Rc<[Knot]> {
        // At most 4096 pieces: plenty for an hour-long bend, a limit for the absurd.
        const DEPTH: u32 = 12;
        let map = self.timeline.map();
        let knot = |tick: i64, value: f64| {
            let frame = map.sample_of(tick);
            (tick, Knot { frame, value })
        };
        let mut out: Vec<Knot> = Vec::new();
        let mut last: Option<(i64, Knot)> = None;
        for p in points {
            let to = knot(start + p.tick, p.value as f64);
            if let Some(from) = last {
                let first = self.tempo_ticks.partition_point(|&t| t <= from.0);
                let changes = self.tempo_ticks[first..].iter();
                let mut a = from;
                for &tick in changes.take_while(|&&t| t < to.0) {
                    if tick == a.0 {
                        continue;
                    }
                    let share = (tick - from.0) as f64 / (to.0 - from.0) as f64;
                    let b = knot(tick, from.1.value + (to.1.value - from.1.value) * share);
                    split(map, a, b, DEPTH, &mut out);
                    out.push(b.1);
                    a = b;
                }
                split(map, a, to, DEPTH, &mut out);
            }
            out.push(to.1);
            last = Some(to);
        }
        // Beyond the end of the map several ticks share a frame.
        out.dedup_by_key(|k| k.frame);
        out.into()
    }

    /// `points` counted from tick `start`. Several points on one tick are a
    /// jump from the first of them to the last.
    fn pieces(&self, start: i64, points: &[CurvePoint], switch: bool) -> Pieces {
        let mut pieces = Vec::new();
        let mut first = 0;
        for i in 1..=points.len() {
            let runs_on = |p: &CurvePoint| !switch && p.tick != points[i - 1].tick;
            if points.get(i).is_some_and(runs_on) {
                continue;
            }
            let from = match first {
                0 => i64::MIN,
                _ => self.timeline.map().sample_of(start + points[first].tick),
            };
            // Of several on one tick, those in between are never heard.
            let passed = |p: &CurvePoint| p.tick == points[first].tick && i - first == 1;
            if first == 0 || !points.get(i).is_some_and(passed) {
                pieces.push((from, self.knots(start, &points[first..i])));
            }
            first = i;
        }
        pieces
    }

    /// How a control of `owner` moves, or `None` if it stays at `base`.
    fn envelope(&self, owner: Id, kind: &Kind, base: i32) -> Option<Envelope> {
        let song = self.song;
        let arrangement = song.header.active_arrangement;
        let ours = |t: &Target| t.owner == Some(owner) && t.control == kind.name;
        let curves: Vec<_> = song
            .curves
            .iter()
            .filter(|c| c.arrangement == arrangement && ours(&c.target))
            .collect();
        let curve = |section: Option<Id>, start: i64| {
            let curve = curves.iter().find(|c| c.section == section)?;
            Some(self.pieces(start, &curve.points, kind.switch))
        };
        let across = curve(None, 0);
        let constant = |value: f64| -> Pieces {
            let knot = Knot { frame: 0, value };
            vec![(i64::MIN, Rc::from([knot]))]
        };
        let base = f64::from(base);
        let mut stretches: Vec<Stretch> = Vec::new();
        let mut add = |start: i64, end: i64, pieces: &Pieces, offset: f64| {
            for (i, (from, knots)) in pieces.iter().enumerate() {
                let until = pieces.get(i + 1).map_or(i64::MAX, |p| p.0);
                if until <= start || *from >= end {
                    continue;
                }
                let carries_on = stretches
                    .last()
                    .is_some_and(|s| s.offset == offset && s.knots == *knots);
                if !carries_on {
                    stretches.push(Stretch {
                        start: start.max(*from),
                        knots: Rc::clone(knots),
                        offset,
                    });
                }
            }
        };
        let sections = self.timeline.sections();
        let map = self.timeline.map();
        for (i, placed) in sections.iter().enumerate() {
            let id = placed.section;
            // The first one also has any pickup, the last whatever rings on.
            let start = match i {
                0 => i64::MIN,
                _ => map.sample_of(placed.start_tick),
            };
            let end = sections
                .get(i + 1)
                .map_or(i64::MAX, |next| map.sample_of(next.start_tick));
            let adjustment = song
                .adjustments
                .iter()
                .find(|a| a.arrangement == arrangement && a.section == id && ours(&a.target))
                .map(|a| a.value as f64);
            if let Some(value) = adjustment.filter(|_| kind.switch) {
                add(start, end, &constant(value), 0.0);
                continue;
            }
            let snapshot = || {
                let assigned = song
                    .snapshot_assignments
                    .iter()
                    .find(|a| a.arrangement == arrangement && a.section == id)?;
                let mut all = song.mix_snapshots.iter();
                let snapshot = all.find(|s| s.id == assigned.snapshot)?;
                let mut values = snapshot.values.iter();
                values.find(|v| ours(&v.target)).map(|v| v.value as f64)
            };
            let own = curve(Some(id), placed.start_tick);
            let offset = adjustment.unwrap_or(0.0);
            match own.as_ref().or(across.as_ref()) {
                Some(pieces) => add(start, end, pieces, offset),
                None => add(start, end, &constant(snapshot().unwrap_or(base)), offset),
            }
        }
        if sections.is_empty() {
            add(i64::MIN, i64::MAX, &across?, 0.0);
        }
        let ramp = if kind.switch {
            FADE_MS
        } else {
            SECTION_RAMP_MS
        };
        let envelope = Envelope::new(&stretches, kind.range, self.frames(ramp));
        (envelope.range() != [base; 2]).then_some(envelope)
    }

    fn strip(&self, part: &Part, audible: bool) -> Option<StripCurves> {
        let base = [
            part.level_centi_db,
            part.pan,
            part.distance,
            part.mute.into(),
        ];
        let mut found = [None, None, None, None];
        for ((found, kind), base) in found.iter_mut().zip(OF_PART).zip(base) {
            *found = self.envelope(part.id, kind, base);
        }
        if found.iter().all(Option::is_none) {
            return None;
        }
        let [level, pan, distance, mute] = found;
        let or_base =
            |e: Option<Envelope>, base: i32| e.unwrap_or_else(|| Envelope::constant(base.into()));
        Some(StripCurves {
            level: or_base(level, base[0]),
            pan: or_base(pan, base[1]),
            distance: or_base(distance, base[2]),
            mute: or_base(mute, base[3]),
            audible,
        })
    }
}

impl Automation {
    /// What the active arrangement of a valid song changes as it plays.
    pub fn of(song: &Song, rate: SampleRate) -> Result<Self, String> {
        let arrangement = song.header.active_arrangement;
        let timeline = Timeline::new(song, arrangement, rate)?;
        let reader = Reader::new(song, &timeline, rate);
        let any_solo = song.parts.iter().any(|p| p.solo);
        let strips = song.parts.iter().filter_map(|part| {
            let strip = reader.strip(part, part.solo || !any_solo)?;
            Some((part.id, strip))
        });
        let lanes = song.parts.iter().flat_map(|p| &p.lanes);
        let lanes = lanes.filter_map(|l| Some((l.id, reader.envelope(l.id, &BLEND, l.blend)?)));
        let fade = song
            .arrangement(arrangement)
            .and_then(|a| a.fade_out.as_ref())
            .and_then(|f| SongFade::of(f, &timeline, reader.frames(FADE_MS)));
        Ok(Self {
            parts: strips.collect(),
            lanes: lanes.collect(),
            fade,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FadeShape {
    Linear,
    Exponential,
}

impl FadeShape {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "linear" => Some(Self::Linear),
            "exponential" => Some(Self::Exponential),
            _ => None,
        }
    }
}

/// The song fade-out, in frames. It belongs after everything else done to the
/// mix; see [`PlayerConfig::song_fade`](crate::PlayerConfig::song_fade).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SongFade {
    start: i64,
    end: i64,
    shape: FadeShape,
}

impl SongFade {
    /// `None` for an arrangement without sections, which has no end to count
    /// back from.
    fn of(fade: &FadeOut, timeline: &Timeline, shortest: i64) -> Option<Self> {
        if timeline.sections().is_empty() {
            return None;
        }
        let frame = |before_end: i64| {
            let tick = timeline.end_tick().saturating_sub(before_end);
            timeline.map().sample_of(tick)
        };
        let end = frame(fade.end_ticks_before_end);
        Some(Self {
            start: frame(fade.start_ticks_before_end).min(end - shortest),
            end,
            shape: FadeShape::from_name(&fade.shape).unwrap_or(FadeShape::Linear),
        })
    }

    /// The first frame of complete silence.
    pub fn end(&self) -> i64 {
        self.end
    }

    /// The gain at `frame` of the song: exactly 1 up to the start of the fade
    /// and exactly 0 from its end on.
    #[nonblocking]
    pub fn gain_at(&self, frame: i64) -> f32 {
        if frame <= self.start {
            return 1.0;
        }
        if frame >= self.end {
            return 0.0;
        }
        let x = (frame - self.start) as f64 / (self.end - self.start) as f64;
        let gain = match self.shape {
            FadeShape::Linear => 1.0 - x,
            // Even in dB, 60 of them, less the thousandth that would be left.
            FadeShape::Exponential => (10.0_f64.powf(-3.0 * x) - 0.001) / 0.999,
        };
        gain as f32
    }
}

/// What the active arrangement would change that this version cannot, in plain
/// words.
pub(crate) fn notes(song: &Song) -> Vec<String> {
    let arrangement = song.header.active_arrangement;
    let owner = |id: Option<Id>| match id {
        None => "the master".to_string(),
        Some(id) => {
            let mut lanes = song.parts.iter().flat_map(|p| &p.lanes);
            let part = song.part(id).map(|p| &p.name);
            let name = part.or_else(|| lanes.find(|l| l.id == id).map(|l| &l.name));
            name.map_or_else(|| id.to_string(), |n| format!("{n:?}"))
        }
    };
    let known = |t: &Target| {
        let Some(id) = t.owner else { return false };
        let kinds = match song.part(id) {
            Some(_) => &OF_PART[..],
            None => &OF_LANE[..],
        };
        kinds.iter().any(|k| k.name == t.control)
    };
    let assigned = song
        .snapshot_assignments
        .iter()
        .filter(|a| a.arrangement == arrangement)
        .filter_map(|a| song.mix_snapshots.iter().find(|s| s.id == a.snapshot))
        .flat_map(|s| s.values.iter().map(|v| ("mix snapshot", &v.target)));
    let adjustments = song
        .adjustments
        .iter()
        .filter(|a| a.arrangement == arrangement)
        .map(|a| ("section adjustment", &a.target));
    let curves = || {
        let curves = song.curves.iter();
        curves.filter(|c| c.arrangement == arrangement)
    };
    let unknown: BTreeSet<String> = assigned
        .chain(adjustments)
        .chain(curves().map(|c| ("curve", &c.target)))
        .filter(|(_, t)| !known(t))
        .map(|(what, t)| {
            format!(
                "this version cannot change {:?} of {} during a song; its {what} is not applied",
                t.control,
                owner(t.owner)
            )
        })
        .collect();
    let odd: BTreeSet<String> = curves()
        .filter(|c| known(&c.target))
        .filter(|c| !c.extra.is_empty() || c.points.iter().any(|p| !p.extra.is_empty()))
        .map(|c| {
            format!(
                "a curve for {:?} of {} has settings this version does not know; it is played \
                 without them",
                c.target.control,
                owner(c.target.owner)
            )
        })
        .collect();
    let mut notes: Vec<String> = unknown.into_iter().chain(odd).collect();
    let playing = song.arrangement(arrangement);
    if let Some((a, fade)) = playing.and_then(|a| Some((a, a.fade_out.as_ref()?))) {
        if a.order.is_empty() {
            notes.push("the song fade-out is not applied: the arrangement has no sections".into());
        } else if FadeShape::from_name(&fade.shape).is_none() {
            notes.push(format!(
                "this version has no fade-out shape {:?}; a straight one is used instead",
                fade.shape
            ));
        }
    }
    notes
}
