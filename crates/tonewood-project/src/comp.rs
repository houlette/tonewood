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
const FADE_SECONDS: f64 = 0.01;

/// From one transport frame up to another, at the takes' own rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stretch {
    pub from: u64,
    pub to: u64,
}

/// Part of a take on the timeline, in frames. Its first frame falls on a tick.
#[derive(Debug, Clone, Copy)]
struct Span {
    start: i64,
    end: i64,
    /// Frame of the take at `start`.
    offset: i64,
}

impl Span {
    /// The frame of the take that would be heard at the song's start: the same
    /// for two clips of a take that go on from one another.
    fn origin(&self) -> i64 {
        self.offset - self.start
    }
}

/// A part's own clips, those in no lane, as they lie in the active arrangement.
struct Laid<'a> {
    timeline: Timeline,
    clips: Vec<(&'a Clip, Span)>,
    fade: i64,
}

fn frames(n: u64) -> Result<i64, String> {
    i64::try_from(n).map_err(|_| "that is too late in the song".to_string())
}

fn unsigned(n: i64) -> u64 {
    n.max(0).unsigned_abs()
}

impl<'a> Laid<'a> {
    fn new(song: &'a Song, part: Id, rate: SampleRate) -> Result<Self, String> {
        if song.part(part).is_none() {
            return Err(format!("no part {part}"));
        }
        let timeline = Timeline::new(song, song.header.active_arrangement, rate)?;
        let mut clips = Vec::new();
        for clip in &song.clips {
            if clip.part != part || clip.lane.is_some() {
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
    fn cut(&self, frame: i64) -> (i64, i64) {
        let map = self.timeline.map();
        let tick = map.tick_at((frame - self.fade).max(0)).max(0);
        (tick, map.sample_of(tick))
    }

    /// Has each clip but those `except`ed give way from frame `from` on, where
    /// something else fades in, until it is back from tick `back.0`, which is
    /// at frame `back.1`.
    fn make_way(&self, from: i64, back: (i64, i64), except: &[Id]) -> Vec<Op> {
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

/// Where all of a take lies: where it was played, or for one from before that
/// was kept, where a clip of it is.
pub fn home_of(song: &Song, take: Id) -> Option<Home> {
    let take = song.takes.iter().find(|t| t.id == take)?;
    if let Some(home) = &take.home {
        return Some(home.clone());
    }
    let clip = song
        .clips
        .iter()
        .find(|c| c.take == take.id && c.lane.is_none())?;
    Some(Home {
        part: clip.part,
        at: clip.at.clone(),
        source_offset_frames: clip.source_offset_frames,
        length_frames: take.frames.saturating_sub(clip.source_offset_frames),
        extra: Default::default(),
    })
}
