//! Choosing which take is heard in a stretch of a part: punching in, and
//! building one performance out of several takes.
//!
//! What was there gives way only in that stretch, with an equal-power
//! crossfade on each side that is over by the time the stretch begins or ends,
//! so that a first note on the beat is not faded in. Where a take meets itself
//! the two become one clip again: the same sound crossfaded with itself would
//! swell.

use tonewood_dsp::SampleRate;

use crate::model::{Clip, Home, Id, Song};
use crate::ops::{perform, Op};
use crate::timeline::Timeline;

/// Length of a crossfade.
pub(crate) const FADE_SECONDS: f64 = 0.01;

/// From one transport frame up to another, at the takes' own rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stretch {
    pub from: u64,
    pub to: u64,
}

/// Part of a take on the timeline, in frames. Its first frame falls on a tick.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Span {
    pub(crate) start: i64,
    pub(crate) end: i64,
    /// Frame of the take at `start`.
    pub(crate) offset: i64,
}

impl Span {
    /// The frame of the take that would be heard at the song's start: the same
    /// for two clips of a take that go on from one another.
    pub(crate) fn origin(&self) -> i64 {
        self.offset - self.start
    }
}

/// The clips of a lane of a part, or those in none, as they lie in the active
/// arrangement.
pub(crate) struct Laid<'a> {
    pub(crate) timeline: Timeline,
    pub(crate) clips: Vec<(&'a Clip, Span)>,
    pub(crate) fade: i64,
}

fn frames(n: u64) -> Result<i64, String> {
    i64::try_from(n).map_err(|_| "that is too late in the song".to_string())
}

fn unsigned(n: i64) -> u64 {
    n.max(0).unsigned_abs()
}

impl<'a> Laid<'a> {
    fn new(song: &'a Song, part: Id, rate: SampleRate) -> Result<Self, String> {
        Self::in_lane(song, part, None, rate)
    }

    pub(crate) fn in_lane(
        song: &'a Song,
        part: Id,
        lane: Option<Id>,
        rate: SampleRate,
    ) -> Result<Self, String> {
        if song.part(part).is_none() {
            return Err(format!("no part {part}"));
        }
        let timeline = Timeline::new(song, song.header.active_arrangement, rate)?;
        let mut clips = Vec::new();
        for clip in &song.clips {
            if clip.part != part || clip.lane != lane {
                continue;
            }
            let Some(tick) = timeline.tick_of(&clip.at) else {
                continue;
            };
            let take = song.takes.iter().find(|t| t.id == clip.take);
            if take.is_some_and(|t| t.sample_rate != rate.as_hz()) {
                return Err("the part's recordings have different sample rates".to_string());
            }
            let start = timeline.map().sample_of(tick);
            let span = Span {
                start,
                end: start.saturating_add(frames(clip.length_frames)?),
                offset: frames(clip.source_offset_frames)?,
            };
            clips.push((clip, span));
        }
        Ok(Self {
            timeline,
            clips,
            fade: (FADE_SECONDS * f64::from(rate.as_hz())).round() as i64,
        })
    }

    /// The last tick by which a crossfade into `frame` can start, and its frame.
    pub(crate) fn cut(&self, frame: i64) -> (i64, i64) {
        let map = self.timeline.map();
        let tick = map.tick_at((frame - self.fade).max(0)).max(0);
        (tick, map.sample_of(tick))
    }

    /// Has each clip but those `except`ed give way from frame `from` on, where
    /// something else fades in, until it is back from tick `back.0`, which is
    /// at frame `back.1`.
    pub(crate) fn make_way(&self, from: i64, back: (i64, i64), except: &[Id]) -> Vec<Op> {
        let mut edits = Vec::new();
        for &(clip, span) in &self.clips {
            let gone = back.1 + self.fade;
            if except.contains(&clip.id) || span.end <= from || span.start >= gone {
                continue;
            }
            // A crumb shorter than its fade is not worth keeping.
            let before = from - span.start >= self.fade;
            let after = span.end - back.1 > 2 * self.fade;
            let kept = span.end.min(from + self.fade) - span.start;
            let resumes = span.offset + back.1 - span.start;
            // It starts while the other fades out: nothing of it has to go.
            let late = span.start >= back.1;
            match (before, after) {
                _ if late => {}
                (true, true) => edits.push(Op::SplitClip {
                    clip: clip.id,
                    length_frames: unsigned(kept),
                    at: self.timeline.position_of(back.0),
                    source_offset_frames: unsigned(resumes),
                    fade_frames: unsigned(self.fade),
                }),
                (true, false) => {
                    edits.push(Op::TrimClip {
                        clip: clip.id,
                        at: clip.at.clone(),
                        source_offset_frames: clip.source_offset_frames,
                        length_frames: unsigned(kept),
                    });
                    edits.push(Op::SetClipFades {
                        clip: clip.id,
                        fade_in_frames: clip.fade_in_frames.min(unsigned(from - span.start)),
                        fade_out_frames: unsigned(span.start + kept - from),
                    });
                }
                (false, true) => {
                    let length = unsigned(span.end - back.1);
                    edits.push(Op::TrimClip {
                        clip: clip.id,
                        at: self.timeline.position_of(back.0),
                        source_offset_frames: unsigned(resumes),
                        length_frames: length,
                    });
                    let fade_in = unsigned(self.fade);
                    edits.push(Op::SetClipFades {
                        clip: clip.id,
                        fade_in_frames: fade_in,
                        fade_out_frames: clip.fade_out_frames.min(length - fade_in),
                    });
                }
                (false, false) => edits.push(Op::RemoveClip { clip: clip.id }),
            }
        }
        edits
    }
}

/// The edits that have `take`, lying as `home` says, heard on its part in
/// `stretch`, as far as it reaches. `next_id` is the id the first of them gives
/// out.
pub(crate) fn choose(
    song: &Song,
    take: Id,
    home: &Home,
    rate: SampleRate,
    stretch: Stretch,
    next_id: Id,
) -> Result<Vec<Op>, String> {
    let laid = Laid::new(song, home.part, rate)?;
    let map = laid.timeline.map();
    let tick = laid.timeline.tick_of(&home.at);
    let begins = map.sample_of(tick.ok_or("the take's section is not in this arrangement")?);
    let whole = Span {
        start: begins,
        end: begins.saturating_add(frames(home.length_frames)?),
        offset: frames(home.source_offset_frames)?,
    };
    let from = frames(stretch.from)?.max(whole.start);
    let to = frames(stretch.to)?.min(whole.end);
    // Long enough for both its fades, whatever the ticks do.
    if to - from < 4 * laid.fade {
        return Err("nothing of the take is in those bars".to_string());
    }

    let mut start = laid.cut(from);
    if start.1 < whole.start {
        start = (map.tick_at(whole.start), whole.start);
    }
    let mut at = laid.timeline.position_of(start.0);
    // Where what follows comes back.
    let back = laid.cut(to);
    let mut end = (back.1 + laid.fade).min(whole.end);
    let mut fades = [laid.fade, end - back.1];
    let mut gain = 0;

    // Where it already plays on either side, it goes on.
    let origin = whole.origin();
    let same = |clip: &Clip, span: &Span| clip.take == take && span.origin() == origin;
    let mut joined = Vec::new();
    let left = laid
        .clips
        .iter()
        .find(|(c, s)| same(c, s) && s.start <= start.1 && s.end > start.1);
    if let Some((clip, span)) = left {
        at = clip.at.clone();
        start.1 = span.start;
        fades[0] = frames(clip.fade_in_frames)?;
        gain = clip.gain_centi_db;
        joined.push(clip.id);
    }
    let right = laid.clips.iter().find(|(c, s)| {
        same(c, s) && s.start < end && s.end >= end && (left.is_none() || c.gain_centi_db == gain)
    });
    if let Some((clip, span)) = right {
        end = span.end;
        fades[1] = frames(clip.fade_out_frames)?;
        gain = clip.gain_centi_db;
        joined.push(clip.id);
    }

    let length = unsigned(end - start.1);
    let mut edits = vec![Op::AddClip {
        part: home.part,
        lane: None,
        take,
        at,
        source_offset_frames: unsigned(origin + start.1),
        length_frames: length,
    }];
    let fade_in = unsigned(fades[0]).min(length);
    edits.push(Op::SetClipFades {
        clip: next_id,
        fade_in_frames: fade_in,
        fade_out_frames: unsigned(fades[1]).min(length - fade_in),
    });
    if gain != 0 {
        edits.push(Op::SetClipGain {
            clip: next_id,
            centi_db: gain,
        });
    }
    // Others give way in the chosen stretch only, not all along a joined clip.
    edits.extend(laid.make_way(laid.cut(from).1.max(whole.start), back, &joined));
    joined.sort_unstable();
    joined.dedup();
    edits.extend(joined.into_iter().map(|clip| Op::RemoveClip { clip }));
    Ok(edits)
}

/// Where each pass of a recording lies that was made while `stretch` was
/// repeated. Its first `latency` frames are to be left out, and the next was
/// heard at transport frame `start`; `frames` is all of it. The first pass has
/// the run-up too, and each a little of what came before and after it, for the
/// crossfades. A last pass that was broken off in its first half is left out,
/// unless it is the only one.
pub(crate) fn passes(
    song: &Song,
    part: Id,
    rate: SampleRate,
    stretch: Stretch,
    [start, latency, frames]: [u64; 3],
) -> Result<Vec<Home>, String> {
    let laid = Laid::new(song, part, rate)?;
    let map = laid.timeline.map();
    let (from, to) = (self::frames(stretch.from)?, self::frames(stretch.to)?);
    let (start, latency) = (self::frames(start)?, self::frames(latency)?);
    let length = to.saturating_sub(from);
    if length < 4 * laid.fade || start > from {
        return Err("the bars to repeat are too short".to_string());
    }
    // As the transport counts, which goes on past the end of the loop.
    let end = start.saturating_add(self::frames(frames)?.saturating_sub(latency));
    let mut homes = Vec::new();
    for pass in 0_i64.. {
        let later = pass.saturating_mul(length);
        let begins = from.saturating_add(later);
        let least = if pass == 0 { 0 } else { length / 2 };
        if end.saturating_sub(begins) <= least {
            break;
        }
        let mut tick = match pass {
            0 => map.tick_at(start),
            _ => laid.cut(from).0,
        };
        if pass == 0 && map.sample_of(tick) < start {
            tick += 1;
        }
        let first = map.sample_of(tick).saturating_add(later);
        let last = (begins + length + 2 * laid.fade).min(end);
        homes.push(Home {
            part,
            at: laid.timeline.position_of(tick),
            source_offset_frames: unsigned(latency + first - start),
            length_frames: unsigned(last - first),
            extra: Default::default(),
        });
    }
    if homes.is_empty() {
        return Err("nothing of the take is in those bars".to_string());
    }
    Ok(homes)
}

/// The song with nothing of `part`'s own recordings in `stretch`: what to play
/// along with while that is recorded anew.
pub fn without(song: &Song, part: Id, rate: SampleRate, stretch: Stretch) -> Result<Song, String> {
    let laid = Laid::new(song, part, rate)?;
    let from = laid.cut(frames(stretch.from)?).1;
    let edits = laid.make_way(from, laid.cut(frames(stretch.to)?), &[]);
    let mut left = song.clone();
    // Far from any the song has given out.
    let mut next = Id::MAX / 2;
    for edit in &edits {
        perform(&mut left, edit, &mut next, &mut Vec::new())?;
    }
    Ok(left)
}

/// Where all of a take lies: where it was played, in pieces if its sections
/// were parted since, or for one from before that was kept, where a clip of it
/// is. Empty if that is not known.
pub fn homes_of(song: &Song, take: Id) -> Vec<Home> {
    let Some(take) = song.takes.iter().find(|t| t.id == take) else {
        return Vec::new();
    };
    if take.home.is_some() {
        return take.homes().cloned().collect();
    }
    // In a lane only if it is nowhere else.
    let clips = song.clips.iter().filter(|c| c.take == take.id);
    let clip = clips.min_by_key(|c| c.lane.is_some());
    let home = clip.map(|clip| Home {
        part: clip.part,
        at: clip.at.clone(),
        source_offset_frames: clip.source_offset_frames,
        length_frames: take.frames.saturating_sub(clip.source_offset_frames),
        extra: Default::default(),
    });
    home.into_iter().collect()
}

/// As [`choose`] for all the pieces of `take`; refused if none is there.
pub(crate) fn choose_all(
    song: &Song,
    take: Id,
    rate: SampleRate,
    stretch: Stretch,
    mut next_id: Id,
) -> Result<Vec<Op>, String> {
    let mut song = song.clone();
    let mut edits = Vec::new();
    let mut refused = Some("it is not known where the take was played".to_string());
    for home in homes_of(&song, take) {
        match choose(&song, take, &home, rate, stretch, next_id) {
            Ok(more) => {
                for edit in &more {
                    perform(&mut song, edit, &mut next_id, &mut Vec::new())?;
                }
                edits.extend(more);
                refused = None;
            }
            Err(problem) => {
                refused = refused.map(|_| problem);
            }
        }
    }
    refused.map_or(Ok(edits), Err)
}
