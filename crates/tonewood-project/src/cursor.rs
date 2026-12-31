//! What the one smart cursor does to recordings: moving, trimming, fading,
//! changing their level and splitting them.
//!
//! What a recording is moved or drawn out over gives way, as for a punch,
//! unless the two already played together. An edge inside a recording always
//! has a short fade, which is over by the time the sound is wanted. Pieces of
//! one that meet as they were recorded play as if never cut.

use std::collections::HashSet;

use serde::Deserialize;
use tonewood_dsp::SampleRate;

use crate::arrange::Work;
use crate::comp::{homes_of, Laid, Span, FADE_SECONDS};
use crate::model::{Clip, Home, Id, Song};
use crate::ops::Op;
use crate::timeline::Timeline;

type Checked<T> = Result<T, String>;

/// One movement of the cursor. Frames are those of the song.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// As far as it is from one frame to another, in musical time.
    Move {
        from: u64,
        to: u64,
    },
    /// Has it heard from this frame on, or up to it, as far as there is more.
    Start(u64),
    End(u64),
    /// How long it fades.
    FadeIn(u64),
    FadeOut(u64),
    /// The level of the first; the others change as much.
    Gain(i32),
    /// Two pieces, the second from this frame on, which sound as before.
    Split(u64),
    /// Its take stays in the song.
    Remove,
}

fn whole(n: i64) -> u64 {
    n.max(0).unsigned_abs()
}

/// The tick nearest to `frame`.
fn nearest(timeline: &Timeline, frame: i64) -> i64 {
    let map = timeline.map();
    let tick = map.tick_at(frame);
    let (before, after) = (map.sample_of(tick), map.sample_of(tick + 1));
    if after - frame < frame - before {
        tick + 1
    } else {
        tick
    }
}

/// Where two clips of a take go on from one another, in this order.
type Joint = (Id, Id);

struct Shaping {
    work: Work,
    /// Those that are shaped.
    clips: Vec<Id>,
}

impl Shaping {
    fn clip(&self, id: Id) -> Checked<Clip> {
        let clip = self.work.song.clips.iter().find(|c| c.id == id);
        clip.cloned().ok_or_else(|| format!("no clip {id}"))
    }

    fn rate(&self, clip: &Clip) -> Checked<SampleRate> {
        let take = self.work.song.takes.iter().find(|t| t.id == clip.take);
        SampleRate::try_from_hz(take.map_or(0, |t| t.sample_rate)).map_err(|e| e.to_string())
    }

    fn lane(&self, clip: &Clip) -> Checked<Laid<'_>> {
        Laid::in_lane(&self.work.song, clip.part, clip.lane, self.rate(clip)?)
    }

    fn span(laid: &Laid<'_>, id: Id) -> Checked<Span> {
        let mut clips = laid.clips.iter();
        let found = clips.find(|c| c.0.id == id).map(|c| c.1);
        found.ok_or_else(|| "it is not in this arrangement".to_string())
    }

    /// The lanes with something shaped in them, each by one of its clips.
    fn lanes(&self) -> Checked<Vec<Clip>> {
        let mut seen = HashSet::new();
        let mut lanes = Vec::new();
        for &id in &self.clips {
            let clip = self.clip(id)?;
            if seen.insert((clip.part, clip.lane)) {
                lanes.push(clip);
            }
        }
        Ok(lanes)
    }

    /// Pieces that meet as they were recorded, to within what the ticks and a
    /// crossfade do, at one level.
    fn meeting(laid: &Laid<'_>) -> Vec<Joint> {
        let near = -2..=3 * laid.fade;
        let mut joints = Vec::new();
        for &(a, first) in &laid.clips {
            for &(b, second) in &laid.clips {
                let goes_on = a.id != b.id
                    && a.take == b.take
                    && a.gain_centi_db == b.gain_centi_db
                    && (first.origin() - second.origin()).abs() <= 2
                    && second.start > first.start
                    && second.end > first.end
                    && near.contains(&(first.end - second.start));
                if goes_on {
                    joints.push((a.id, b.id));
                }
            }
        }
        joints
    }

    /// Those that play as one now.
    fn joints(&self, lane: &Clip) -> Checked<Vec<Joint>> {
        let laid = self.lane(lane)?;
        let plain = |&(a, b): &Joint| {
            let of = |id| laid.clips.iter().find(|c| c.0.id == id);
            of(a).is_some_and(|a| a.0.fade_out_frames == 0)
                && of(b).is_some_and(|b| b.0.fade_in_frames == 0)
        };
        Ok(Self::meeting(&laid).into_iter().filter(plain).collect())
    }

    fn trim(&mut self, clip: &Clip, tick: i64, new: Span, fades: [i64; 2]) -> Checked<()> {
        let hz = self.rate(clip)?.as_hz();
        let timeline = self.work.timeline(hz)?;
        let length = new.end - new.start;
        let [fade_in, fade_out] = fit(fades, length, (FADE_SECONDS * f64::from(hz)).round() as i64);
        // Left as it is written if it is there already.
        let same = timeline.tick_of(&clip.at) == Some(tick);
        let at = match same {
            true => clip.at.clone(),
            false => timeline.position_of(tick),
        };
        self.work.run(Op::TrimClip {
            clip: clip.id,
            at,
            source_offset_frames: whole(new.offset),
            length_frames: whole(length),
        })?;
        self.work.run(Op::SetClipFades {
            clip: clip.id,
            fade_in_frames: whole(fade_in),
            fade_out_frames: whole(fade_out),
        })
    }

    /// Has `clip` begin early enough to be faded in by `frame`.
    fn begin(&mut self, clip: &Clip, frame: i64, fade_in: i64) -> Checked<()> {
        let laid = self.lane(clip)?;
        let old = Self::span(&laid, clip.id)?;
        let map = laid.timeline.map();
        let now = laid.timeline.tick_of(&clip.at).unwrap_or(0);
        let first = old.start - old.offset;
        let (mut tick, mut start) = laid.cut(frame);
        if start < first {
            // The recording's own start.
            tick = map.tick_at(first);
            tick += i64::from(map.sample_of(tick) < first);
            // Where it was already, perhaps before the song.
            tick = tick.max(now.min(0));
            start = map.sample_of(tick);
        }
        let offset = old.offset + start - old.start;
        let fade = laid.fade;
        ensure_length(old.end - start, fade)?;
        let new = Span {
            start,
            offset,
            ..old
        };
        // Up to where it is wanted, or if there is no room before that, into it.
        let least = match frame - start {
            _ if offset == 0 => 0,
            early if early < fade / 2 => fade,
            early => early.min(2 * fade),
        };
        let fades = [fade_in.max(least), clip.fade_out_frames as i64];
        self.trim(clip, tick, new, fades)
    }

    fn end(&mut self, clip: &Clip, frame: i64, fade_out: i64) -> Checked<()> {
        let laid = self.lane(clip)?;
        let old = Self::span(&laid, clip.id)?;
        let tick = laid.timeline.tick_of(&clip.at).unwrap_or(0);
        let last = old.start - old.offset + self.frames(clip);
        let end = frame.min(last);
        let fade = laid.fade;
        ensure_length(end - old.start, fade)?;
        let least = if end < last { fade } else { 0 };
        let fades = [clip.fade_in_frames as i64, fade_out.max(least)];
        self.trim(clip, tick, Span { end, ..old }, fades)
    }

    /// Of all of its take.
    fn frames(&self, clip: &Clip) -> i64 {
        let take = self.work.song.takes.iter().find(|t| t.id == clip.take);
        take.map_or(0, |t| t.frames as i64)
    }

    /// Moves each by as many ticks, and where its take is at home along with
    /// the only clip that is heard from there.
    fn shift(&mut self, by: i64) -> Checked<()> {
        let mut first = i64::MAX;
        for id in &self.clips {
            let clip = self.clip(*id)?;
            let timeline = self.work.timeline(self.rate(&clip)?.as_hz())?;
            let tick = timeline.tick_of(&clip.at);
            first = first.min(tick.ok_or("it is not in this arrangement")?);
        }
        // Not to before the song.
        let by = by.max((-first).min(0));
        if by == 0 {
            return Err("there is nothing before the song".to_string());
        }
        for id in self.clips.clone() {
            let clip = self.clip(id)?;
            let timeline = self.work.timeline(self.rate(&clip)?.as_hz())?;
            let tick = timeline.tick_of(&clip.at).unwrap_or(0);
            self.move_home(&clip, &timeline, tick, by)?;
            self.work.run(Op::MoveClip {
                clip: id,
                part: clip.part,
                lane: clip.lane,
                at: timeline.position_of(tick + by),
            })?;
        }
        Ok(())
    }

    fn move_home(&mut self, clip: &Clip, timeline: &Timeline, tick: i64, by: i64) -> Checked<()> {
        let map = timeline.map();
        let origin = |tick: i64, offset: u64| offset as i64 - map.sample_of(tick);
        let here = origin(tick, clip.source_offset_frames);
        let mut homes = homes_of(&self.work.song, clip.take);
        let others = self.work.song.clips.iter().any(|c| {
            c.id != clip.id
                && c.take == clip.take
                && timeline
                    .tick_of(&c.at)
                    .is_some_and(|t| (origin(t, c.source_offset_frames) - here).abs() <= 2)
        });
        let mut own: Vec<&mut Home> = homes
            .iter_mut()
            .filter(|h| {
                h.part == clip.part
                    && timeline
                        .tick_of(&h.at)
                        .is_some_and(|t| (origin(t, h.source_offset_frames) - here).abs() <= 2)
            })
            .collect();
        // A home in pieces belongs to its sections.
        if let ([home], false) = (&mut own[..], others) {
            let to = timeline.tick_of(&home.at).unwrap_or(0) + by;
            // What would be before the song could not be found there.
            let skipped = map.sample_of(0) - map.sample_of(to.min(0));
            if (whole(skipped)) < home.length_frames {
                home.at = timeline.position_of(to.max(0));
                home.source_offset_frames += whole(skipped);
                home.length_frames -= whole(skipped);
            }
        }
        if homes.is_empty() {
            return Ok(());
        }
        self.work.set_homes(clip.take, homes)
    }

    /// What `id` is newly laid over gives way to it. `old` is where it was.
    fn cover(&mut self, id: Id, old: Span) -> Checked<()> {
        let clip = self.clip(id)?;
        let laid = self.lane(&clip)?;
        let new = Self::span(&laid, id)?;
        let shared = |a: &Span, b: &Span| a.end.min(b.end) - a.start.max(b.start);
        // Clips it does not come over, and those that play along with it.
        let mut left: Vec<Id> = self.clips.clone();
        let (mut before, mut after) = (false, false);
        for (other, span) in &laid.clips {
            let (was, is) = (shared(&old, span), shared(&new, span));
            if is <= was.max(0) || was > 2 * laid.fade {
                left.push(other.id);
            } else if !left.contains(&other.id) {
                before |= span.start < new.start;
                after |= span.end > new.end;
            }
        }
        let back = laid.cut(new.end);
        let fade = laid.fade;
        for edit in laid.make_way(new.start, back, &left) {
            self.work.run(edit)?;
        }
        // It crossfades with what is left of them.
        let mut fades = [clip.fade_in_frames as i64, clip.fade_out_frames as i64];
        if before {
            fades[0] = fades[0].max(fade);
        }
        if after {
            fades[1] = fades[1].max(new.end - back.1);
        }
        let length = new.end - new.start;
        fades = fit(fades, length, fade);
        if fades.map(whole) != [clip.fade_in_frames, clip.fade_out_frames] {
            self.work.run(Op::SetClipFades {
                clip: id,
                fade_in_frames: whole(fades[0]),
                fade_out_frames: whole(fades[1]),
            })?;
        }
        Ok(())
    }

    /// Pieces that meet and have no longer fades there than an edge has anyway.
    fn joinable(&self, lane: &Clip) -> Checked<Vec<Joint>> {
        let laid = self.lane(lane)?;
        let fade = laid.fade as u64;
        let mut joined = Vec::new();
        for (a, b) in Self::meeting(&laid) {
            let (first, second) = (self.clip(a)?, self.clip(b)?);
            let short = |frames: u64| frames <= 2 * fade;
            // Longer ones were asked for.
            if short(first.fade_out_frames) && short(second.fade_in_frames) {
                joined.push((a, b));
            }
        }
        Ok(joined)
    }

    fn join(&mut self, lane: &Clip) -> Checked<()> {
        for (a, b) in self.joinable(lane)? {
            let (first, second) = (self.clip(a)?, self.clip(b)?);
            let laid = self.lane(lane)?;
            let (one, two) = (Self::span(&laid, a)?, Self::span(&laid, b)?);
            if one.end != two.start {
                self.work.run(Op::TrimClip {
                    clip: a,
                    at: first.at.clone(),
                    source_offset_frames: first.source_offset_frames,
                    length_frames: whole(two.start - one.start),
                })?;
            }
            if (first.fade_out_frames, second.fade_in_frames) != (0, 0) {
                let length = whole(two.start - one.start);
                self.work.run(Op::SetClipFades {
                    clip: a,
                    fade_in_frames: first.fade_in_frames.min(length),
                    fade_out_frames: 0,
                })?;
                self.work.run(Op::SetClipFades {
                    clip: b,
                    fade_in_frames: 0,
                    fade_out_frames: second.fade_out_frames,
                })?;
            }
        }
        Ok(())
    }

    /// Fades the ends of pieces that were joined and are not any more.
    fn part(&mut self, lane: &Clip, before: &[Joint]) -> Checked<()> {
        let still = self.joinable(lane)?;
        for &(a, b) in before.iter().filter(|j| !still.contains(j)) {
            // Either may be gone.
            if let Ok(clip) = self.clip(a) {
                if clip.fade_out_frames == 0 {
                    let span = Self::span(&self.lane(&clip)?, a)?;
                    self.end(&clip, span.end, 0)?;
                }
            }
            if let Ok(clip) = self.clip(b) {
                if clip.fade_in_frames == 0 {
                    let span = Self::span(&self.lane(&clip)?, b)?;
                    self.begin(&clip, span.start, 0)?;
                }
            }
        }
        Ok(())
    }

    fn split(&mut self, frame: impl Fn(SampleRate) -> Checked<i64>) -> Checked<()> {
        let mut any = false;
        for id in self.clips.clone() {
            let clip = self.clip(id)?;
            let laid = self.lane(&clip)?;
            let span = Self::span(&laid, id)?;
            let tick = nearest(&laid.timeline, frame(self.rate(&clip)?)?);
            let cut = laid.timeline.map().sample_of(tick);
            let least = 2 * laid.fade;
            let from = span.start + least.max(clip.fade_in_frames as i64);
            let to = span.end - least.max(clip.fade_out_frames as i64);
            if !(from..=to).contains(&cut) {
                continue;
            }
            any = true;
            let before = whole(cut - span.start);
            let at = laid.timeline.position_of(tick);
            self.work.run(Op::SplitClip {
                clip: id,
                length_frames: before,
                at,
                source_offset_frames: clip.source_offset_frames + before,
                fade_frames: 0,
            })?;
        }
        any.then_some(())
            .ok_or_else(|| "it does not play there, or fades".to_string())
    }
}

/// Both fades in a clip of `length`, which leave each other `least`.
fn fit([fade_in, fade_out]: [i64; 2], length: i64, least: i64) -> [i64; 2] {
    let fade_in = fade_in.min(length - fade_out.min(least));
    [fade_in, fade_out.min(length - fade_in)]
}

fn ensure_length(frames: i64, fade: i64) -> Checked<()> {
    (frames >= 4 * fade)
        .then_some(())
        .ok_or_else(|| "too little of it would be left".to_string())
}

/// The edits that give `clips` a new `shape`, with frames counted at `rate`.
/// `next_id` is the id the first of them gives out.
pub(crate) fn shape(
    song: &Song,
    clips: &[Id],
    shape: Shape,
    rate: SampleRate,
    next_id: Id,
) -> Checked<Vec<Op>> {
    let mut clips = clips.to_vec();
    let mut seen = HashSet::new();
    clips.retain(|c| seen.insert(*c));
    if clips.is_empty() {
        return Err("no recording".to_string());
    }
    let mut it = Shaping {
        work: Work {
            song: song.clone(),
            next_id,
            ops: Vec::new(),
        },
        clips: clips.clone(),
    };
    let at = |frame: u64, to: SampleRate| -> Checked<i64> {
        let scaled = u128::from(frame) * u128::from(to.as_hz());
        let hz = u128::from(rate.as_hz());
        i64::try_from((scaled + hz / 2) / hz).map_err(|_| "that is too late in the song".into())
    };
    let lanes = it.lanes()?;
    let joints = lanes.iter().map(|l| it.joints(l));
    let joints = joints.collect::<Checked<Vec<_>>>()?;
    let mut old = Vec::new();
    for &id in &clips {
        old.push((id, Shaping::span(&it.lane(&it.clip(id)?)?, id)?));
    }

    let mut covers = false;
    match shape {
        Shape::Move { from, to } => {
            let timeline = it.work.timeline(rate.as_hz())?;
            let tick = |frame| Ok::<_, String>(nearest(&timeline, at(frame, rate)?));
            let by = tick(to)? - tick(from)?;
            if by == 0 {
                return Err("it would stay where it is".to_string());
            }
            it.shift(by)?;
            covers = true;
        }
        Shape::Start(frame) | Shape::End(frame) => {
            for &id in &clips {
                let clip = it.clip(id)?;
                let frame = at(frame, it.rate(&clip)?)?;
                match shape {
                    Shape::Start(_) => it.begin(&clip, frame, clip.fade_in_frames as i64)?,
                    _ => it.end(&clip, frame, clip.fade_out_frames as i64)?,
                }
            }
            covers = true;
        }
        Shape::FadeIn(frames) | Shape::FadeOut(frames) => {
            for &id in &clips {
                let clip = it.clip(id)?;
                let fade = it.lane(&clip)?.fade as u64;
                let frames = whole(at(frames, it.rate(&clip)?)?);
                let end = clip.source_offset_frames + clip.length_frames;
                let inside = match shape {
                    Shape::FadeIn(_) => clip.source_offset_frames > 0,
                    _ => end < whole(it.frames(&clip)),
                };
                let frames = frames.max(if inside { fade } else { 0 });
                let mut fades = [clip.fade_in_frames, clip.fade_out_frames];
                let (this, other) = match shape {
                    Shape::FadeIn(_) => (0, 1),
                    _ => (1, 0),
                };
                fades[this] = frames.min(clip.length_frames - fades[other]);
                it.work.run(Op::SetClipFades {
                    clip: id,
                    fade_in_frames: fades[0],
                    fade_out_frames: fades[1],
                })?;
            }
        }
        Shape::Gain(centi_db) => {
            let by = centi_db.saturating_sub(it.clip(clips[0])?.gain_centi_db);
            for &clip in &clips {
                let gain = it.clip(clip)?.gain_centi_db.saturating_add(by);
                let centi_db = gain.clamp(-12_000, 4_800);
                it.work.run(Op::SetClipGain { clip, centi_db })?;
            }
        }
        Shape::Split(frame) => {
            it.split(|to| at(frame, to))?;
            return Ok(it.work.ops);
        }
        Shape::Remove => {
            for &clip in &clips {
                // Where one from before that was kept lies is seen from it.
                let take = it.clip(clip)?.take;
                let homes = homes_of(&it.work.song, take);
                if !homes.is_empty() {
                    it.work.set_homes(take, homes)?;
                }
            }
            for &clip in &clips {
                it.work.run(Op::RemoveClip { clip })?;
            }
        }
    }
    for (lane, before) in lanes.iter().zip(&joints) {
        it.part(lane, before)?;
    }
    if covers {
        for (id, span) in old {
            it.cover(id, span)?;
        }
        // One of two that were joined may have given way.
        for (lane, before) in lanes.iter().zip(&joints) {
            it.part(lane, before)?;
        }
    }
    for lane in &lanes {
        it.join(lane)?;
    }
    Ok(it.work.ops)
}
