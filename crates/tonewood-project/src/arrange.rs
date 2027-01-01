//! Moving, copying and removing whole sections, with the very bars of each
//! recording that lie in them.
//!
//! A clip belongs to the section it starts in and plays on past its end. So
//! before sections that followed one another are parted, what crosses from one
//! to the other is cut there. Where the cut ends meet again they play as if
//! never cut; where they do not, they are crossfaded just before the bar line,
//! so that nothing on the beat is faded in.
//!
//! Notes are cut too. Each goes with the section it is struck in, and one that
//! is held on into the next is struck again there, unless the two still meet.

use tonewood_dsp::SampleRate;

use crate::comp::{homes_of, FADE_SECONDS};
use crate::model::{Clip, Home, Id, NoteClip, Position, Song, PPQ, SUSTAIN_PEDAL};
use crate::ops::{perform, Op};
use crate::timeline::Timeline;

/// What starts this little before a bar line is a pickup to it, and what ends
/// this little after it rings out: neither is cut.
const NEAR: i64 = PPQ;

/// A key struck less than this before a bar line was meant to be on it.
pub(crate) const EARLY: i64 = PPQ / 8;

type Checked<T> = Result<T, String>;

/// A song being changed, and the edits that did it.
pub(crate) struct Work {
    pub(crate) song: Song,
    pub(crate) next_id: Id,
    pub(crate) ops: Vec<Op>,
}

impl Work {
    pub(crate) fn new(song: &Song, next_id: Id) -> Self {
        Self {
            song: song.clone(),
            next_id,
            ops: Vec::new(),
        }
    }

    pub(crate) fn run(&mut self, op: Op) -> Checked<()> {
        perform(&mut self.song, &op, &mut self.next_id, &mut Vec::new())?;
        self.ops.push(op);
        Ok(())
    }

    pub(crate) fn timeline(&self, hz: u32) -> Checked<Timeline> {
        let rate = SampleRate::try_from_hz(hz).map_err(|e| e.to_string())?;
        Timeline::new(&self.song, self.song.header.active_arrangement, rate)
    }

    /// Each section of the active arrangement and its length.
    fn order(&self) -> Vec<(Id, i64)> {
        order_of(&self.song)
    }

    fn rates(&self) -> Vec<u32> {
        let mut rates: Vec<u32> = self.song.takes.iter().map(|t| t.sample_rate).collect();
        rates.sort_unstable();
        rates.dedup();
        rates
    }

    /// Has each thing belong to the section it starts in, and nothing cross
    /// the bar lines at `cuts`, in rising order.
    fn anchor(&mut self, cuts: &[i64]) -> Checked<()> {
        for hz in self.rates() {
            let timeline = self.timeline(hz)?;
            let takes = self.song.takes.iter().filter(|t| t.sample_rate == hz);
            let takes: Vec<_> = takes.cloned().collect();
            let clips: Vec<Clip> = (self.song.clips.iter())
                .filter(|c| takes.iter().any(|t| t.id == c.take))
                .cloned()
                .collect();
            for clip in clips {
                let Some(tick) = timeline.tick_of(&clip.at) else {
                    continue;
                };
                let pieces = pieces(&timeline, &clip.at, tick, clip.length_frames, cuts);
                // From the last, as the clip itself stays the first.
                for (at, from) in pieces.iter().skip(1).rev() {
                    self.run(Op::SplitClip {
                        clip: clip.id,
                        length_frames: *from,
                        at: at.clone(),
                        source_offset_frames: clip.source_offset_frames + from,
                        fade_frames: 0,
                    })?;
                }
                if pieces[0].0 != clip.at {
                    self.run(Op::MoveClip {
                        clip: clip.id,
                        part: clip.part,
                        lane: clip.lane,
                        at: pieces[0].0.clone(),
                    })?;
                }
            }
            for take in takes {
                let mut homes = Vec::new();
                for home in take.homes() {
                    let Some(tick) = timeline.tick_of(&home.at) else {
                        homes.push(home.clone());
                        continue;
                    };
                    let pieces = pieces(&timeline, &home.at, tick, home.length_frames, cuts);
                    let ends = pieces.iter().skip(1).map(|p| p.1);
                    let ends = ends.chain([home.length_frames]);
                    for ((at, from), to) in pieces.iter().zip(ends) {
                        homes.push(Home {
                            at: at.clone(),
                            source_offset_frames: home.source_offset_frames + from,
                            length_frames: to - from,
                            ..home.clone()
                        });
                    }
                }
                self.set_homes(take.id, homes)?;
            }
        }
        let timeline = self.timeline(48_000)?;
        for line in self.song.lines.clone() {
            let at = timeline
                .tick_of(&line.at)
                .map(|t| own(&timeline, &line.at, t));
            if let Some(at) = at.filter(|at| *at != line.at) {
                self.run(Op::SetLine {
                    line: line.id,
                    at,
                    text: line.text,
                })?;
            }
        }
        for clip in self.song.note_clips.clone() {
            let Some(tick) = timeline.tick_of(&clip.at) else {
                continue;
            };
            let pieces = note_pieces(&timeline, &clip, tick, cuts);
            for (at, from) in pieces.iter().skip(1).rev() {
                self.run(Op::SplitNoteClip {
                    note_clip: clip.id,
                    tick: *from,
                    at: at.clone(),
                })?;
            }
            let at = pieces[0].0.clone();
            let lane = clip.lane.unwrap_or(clip.part);
            let plays = self.song.part_of(lane).is_some_and(|p| p.id == clip.part);
            if at != clip.at && plays {
                self.run(Op::MoveNoteClip {
                    note_clip: clip.id,
                    part: clip.part,
                    lane: clip.lane,
                    at,
                })?;
            }
        }
        Ok(())
    }

    pub(crate) fn set_homes(&mut self, take: Id, homes: Vec<Home>) -> Checked<()> {
        let old = self.song.takes.iter().find(|t| t.id == take);
        if old.is_some_and(|t| t.homes().eq(&homes)) {
            return Ok(());
        }
        self.run(Op::SetTakeHomes { take, homes })
    }

    /// Puts what lies after the sections `by` ticks later.
    fn shift(&mut self, from: i64, by: i64) -> Checked<()> {
        // All else before `from` is in a section by now.
        let later = |at: &Position| {
            (at.section.is_none() && at.tick > from - NEAR).then(|| Position {
                tick: (at.tick + by).max(0),
                ..at.clone()
            })
        };
        for c in self.song.clips.clone() {
            if let Some(at) = later(&c.at) {
                self.run(Op::MoveClip {
                    clip: c.id,
                    part: c.part,
                    lane: c.lane,
                    at,
                })?;
            }
        }
        for c in self.song.note_clips.clone() {
            if let Some(at) = later(&c.at) {
                self.run(Op::MoveNoteClip {
                    note_clip: c.id,
                    part: c.part,
                    lane: c.lane,
                    at,
                })?;
            }
        }
        for l in self.song.lines.clone() {
            if let Some(at) = later(&l.at) {
                self.run(Op::SetLine {
                    line: l.id,
                    at,
                    text: l.text,
                })?;
            }
        }
        for t in self.song.takes.clone() {
            let moved = t.homes().map(|h| Home {
                at: later(&h.at).unwrap_or_else(|| h.at.clone()),
                ..h.clone()
            });
            self.set_homes(t.id, moved.collect())?;
        }
        Ok(())
    }

    /// Takes away what starts `from` ticks into `section` or later.
    fn clear(&mut self, section: Id, from: i64) -> Checked<()> {
        let gone = |at: &Position| at.section == Some(section) && at.tick >= from;
        let mut ops = Vec::new();
        let song = &self.song;
        let clips = song.clips.iter().filter(|c| gone(&c.at));
        ops.extend(clips.map(|c| Op::RemoveClip { clip: c.id }));
        // A first note may come a little early.
        let notes_gone = |at: &Position| at.section == Some(section) && at.tick > from - EARLY;
        let clips = song.note_clips.iter().filter(|c| notes_gone(&c.at));
        ops.extend(clips.map(|c| Op::RemoveNoteClip { note_clip: c.id }));
        let lines = song.lines.iter().filter(|l| gone(&l.at));
        ops.extend(lines.map(|l| Op::RemoveLine { line: l.id }));
        ops.into_iter().try_for_each(|op| self.run(op))?;
        for t in self.song.takes.clone() {
            let kept: Vec<Home> = t.homes().filter(|h| !gone(&h.at)).cloned().collect();
            // One with no place at all could not be found again.
            if !kept.is_empty() {
                self.set_homes(t.id, kept)?;
            }
        }
        Ok(())
    }

    /// Joins cut ends that meet and fades those that do not.
    fn heal(&mut self) -> Checked<()> {
        for hz in self.rates() {
            self.heal_at(hz)?;
        }
        Ok(())
    }

    fn heal_at(&mut self, hz: u32) -> Checked<()> {
        let timeline = self.timeline(hz)?;
        let map = timeline.map();
        let fade = (FADE_SECONDS * f64::from(hz)).round() as i64;
        let mut lines: Vec<i64> = timeline.section_starts();
        lines.push(timeline.end_tick());
        let lines: Vec<(i64, i64)> = lines.into_iter().map(|t| (t, map.sample_of(t))).collect();
        let near = |frame: i64| {
            let line = lines.iter().find(|l| (l.1 - frame).abs() <= 2 * fade);
            line.copied()
        };
        struct Laid {
            clip: Clip,
            start: i64,
            end: i64,
        }
        let mut laid = Vec::new();
        for clip in &self.song.clips {
            let take = self.song.takes.iter().find(|t| t.id == clip.take);
            let tick = timeline.tick_of(&clip.at);
            if let (Some(tick), true) = (tick, take.is_some_and(|t| t.sample_rate == hz)) {
                let start = map.sample_of(tick);
                laid.push(Laid {
                    end: start + clip.length_frames as i64,
                    start,
                    clip: clip.clone(),
                });
            }
        }
        // `b` goes on from `a`, but for what rounding does.
        let meets = |a: &Laid, b: &Laid| {
            let origin = |x: &Laid| x.clip.source_offset_frames as i64 - x.start;
            (a.clip.part, a.clip.lane, a.clip.take, a.clip.gain_centi_db)
                == (b.clip.part, b.clip.lane, b.clip.take, b.clip.gain_centi_db)
                && (origin(a) - origin(b)).abs() <= 2
                && b.start > a.start
                && b.end > a.end
                && (-2..=3 * fade).contains(&(a.end - b.start))
                && near(b.start).is_some()
        };
        let mut ops = Vec::new();
        for this in &laid {
            let clip = &this.clip;
            let take = self.song.takes.iter().find(|t| t.id == clip.take);
            let frames = take.map_or(0, |t| t.frames as i64);
            let (mut at, mut start, mut end) = (clip.at.clone(), this.start, this.end);
            let mut offset = clip.source_offset_frames as i64;
            let mut fades = [clip.fade_in_frames as i64, clip.fade_out_frames as i64];

            if laid.iter().any(|other| meets(other, this)) {
                fades[0] = 0;
            } else if let Some((0, 0)) = near(start) {
                // Nothing comes before the song, which starts on its first bar
                // line: a fade up to there goes. A recording's own start stays.
                let first = timeline.sections().first().filter(|_| start < 0);
                if let Some(first) = first.filter(|_| offset > 0 && fades[0] <= 2 - start) {
                    at = Position::in_section(first.section, 0);
                    (offset, start) = (offset - start, 0);
                    fades[0] = 0;
                }
            } else if let Some((tick, line)) = near(start).filter(|_| fades[0] == 0 && offset > 0) {
                if start > line - fade / 2 {
                    // On the last tick by which the fade can start.
                    let early = map.tick_at(line - fade);
                    let first = map.sample_of(early);
                    let more = start - first;
                    if (0..=offset).contains(&more) {
                        if let Some(p) = timeline.sections().iter().find(|p| p.start_tick == tick) {
                            at = Position::in_section(p.section, early - tick);
                            (start, offset) = (first, offset - more);
                        }
                    }
                }
                fades[0] = if start < line { line - start } else { fade };
            }
            if let Some(next) = laid.iter().find(|other| meets(this, other)) {
                end = next.start;
                fades[1] = 0;
            } else if let Some((_, line)) = near(end).filter(|_| fades[1] == 0) {
                // Where the recording itself ends there is nothing to fade.
                let last = start + frames - offset;
                if last > end && line > start {
                    end = line.min(last);
                    fades[1] = fade;
                }
            }
            let length = end - start;
            fades[0] = fades[0].min(length);
            fades[1] = fades[1].min(length - fades[0]);
            let whole = |n: i64| n.max(0) as u64;
            if (&at, whole(offset), whole(length))
                != (&clip.at, clip.source_offset_frames, clip.length_frames)
            {
                ops.push(Op::TrimClip {
                    clip: clip.id,
                    at,
                    source_offset_frames: whole(offset),
                    length_frames: whole(length),
                });
            }
            if fades.map(whole) != [clip.fade_in_frames, clip.fade_out_frames] {
                ops.push(Op::SetClipFades {
                    clip: clip.id,
                    fade_in_frames: whole(fades[0]),
                    fade_out_frames: whole(fades[1]),
                });
            }
        }
        ops.into_iter().try_for_each(|op| self.run(op))
    }

    fn arrange(&mut self, edit: &Op) -> Checked<()> {
        let before = self.order();
        let mut after = self.song.clone();
        perform(&mut after, edit, &mut self.next_id.clone(), &mut Vec::new())?;
        let after = order_of(&after);
        let end: i64 = before.iter().map(|s| s.1).sum();
        let new_end: i64 = after.iter().map(|s| s.1).sum();
        let last = before.last().map(|s| s.0);

        let mut cuts = Vec::new();
        let mut tick = 0;
        for (i, &(id, length)) in before.iter().enumerate() {
            let next = before.get(i + 1).map(|s| s.0);
            let place = after.iter().position(|s| s.0 == id);
            let follower = place.and_then(|p| after.get(p + 1)).map(|s| s.0);
            let copied = matches!(edit, Op::DuplicateSection { section, .. }
                if *section == id || Some(*section) == next);
            let resized = place.is_some_and(|p| after[p].1 != length);
            if let Some(p) = place.filter(|&p| after[p].1 < length && next.is_some()) {
                cuts.push(tick + after[p].1);
            }
            tick += length;
            if place.is_none() || follower != next || copied || (resized && next.is_some()) {
                cuts.push(tick);
            }
        }
        // What was recorded past the last section becomes part of a new one.
        let grown = match edit {
            Op::AddSection { index, .. } => *index == before.len(),
            Op::SetSectionLength { section, .. } => last == Some(*section),
            _ => before.is_empty() || after.is_empty(),
        };
        if grown {
            cuts.clear();
        }
        if !cuts.is_empty() {
            // Where a take from before that was kept lies is seen from its
            // clip, which is about to be cut.
            for t in self.song.takes.clone() {
                if t.home.is_none() {
                    self.set_homes(t.id, homes_of(&self.song, t.id))?;
                }
            }
        }
        self.anchor(&cuts)?;
        if let Op::SetSectionLength {
            section,
            length_ticks,
        } = edit
        {
            let old = before.iter().find(|s| s.0 == *section);
            if !grown && old.is_some_and(|s| s.1 > *length_ticks) {
                self.clear(*section, *length_ticks)?;
            }
        }
        if let Op::DeleteSection { section, .. } = edit {
            self.forget(*section)?;
        }
        let new_id = self.next_id;
        self.run(edit.clone())?;
        if let Op::DuplicateSection { section, .. } = edit {
            self.copy_homes(*section, new_id)?;
        }
        if !grown && end != new_end {
            self.shift(end, new_end - end)?;
        }
        self.anchor(&[])?;
        self.heal()
    }

    /// Takes are no longer at home in a section that goes for good.
    fn forget(&mut self, section: Id) -> Checked<()> {
        let active = self.song.header.active_arrangement;
        let mut others = self.song.arrangements.iter().filter(|a| a.id != active);
        if others.any(|a| a.order.contains(&section)) {
            return Ok(());
        }
        for t in self.song.takes.clone() {
            let kept = t.homes().filter(|h| h.at.section != Some(section));
            let kept: Vec<Home> = kept.cloned().collect();
            if !kept.is_empty() {
                self.set_homes(t.id, kept)?;
            }
        }
        Ok(())
    }

    /// Whatever was played in a section can be chosen in its copy as well.
    fn copy_homes(&mut self, from: Id, to: Id) -> Checked<()> {
        for t in self.song.takes.clone() {
            let mut homes: Vec<Home> = t.homes().cloned().collect();
            let copies = t.homes().filter(|h| h.at.section == Some(from));
            homes.extend(copies.map(|h| Home {
                at: Position::in_section(to, h.at.tick),
                ..h.clone()
            }));
            self.set_homes(t.id, homes)?;
        }
        Ok(())
    }
}

fn order_of(song: &Song) -> Vec<(Id, i64)> {
    let active = song.arrangement(song.header.active_arrangement);
    let order = active.map_or(&[][..], |a| &a.order);
    let length = |id| song.section(id).map(|s| (id, s.length_ticks));
    order.iter().filter_map(|&id| length(id)).collect()
}

/// `tick` as counted from the section that `line` is in, or starts.
pub(crate) fn before(timeline: &Timeline, line: i64, tick: i64) -> Position {
    let mut at = timeline.position_of(line);
    at.tick += tick - line;
    at
}

/// Where something at `tick` belongs: a pickup stays one.
fn own(timeline: &Timeline, at: &Position, tick: i64) -> Position {
    let pickup = at.section.is_some() && (-NEAR..0).contains(&at.tick);
    match timeline.sections().first() {
        _ if pickup => at.clone(),
        Some(first) if tick < 0 => Position::in_section(first.section, tick),
        None => at.clone(),
        _ => {
            let new = timeline.position_of(tick);
            // Keeps what a newer version may have written there.
            if (new.section, new.tick) == (at.section, at.tick) {
                at.clone()
            } else {
                new
            }
        }
    }
}

/// Where each piece of a recording starts that is cut at `cuts`, and the frames
/// before it. The first is at `tick`.
fn pieces(
    timeline: &Timeline,
    at: &Position,
    tick: i64,
    frames: u64,
    cuts: &[i64],
) -> Vec<(Position, u64)> {
    let map = timeline.map();
    let start = map.sample_of(tick);
    let end = start.saturating_add(i64::try_from(frames).unwrap_or(i64::MAX));
    let mut pieces = vec![(own(timeline, at, tick), 0)];
    for &cut in cuts {
        if tick >= cut || end <= map.sample_of(cut + NEAR) {
            continue;
        }
        if tick > cut - NEAR {
            pieces[0].0 = before(timeline, cut, tick);
        } else {
            pieces.push((
                before(timeline, cut, cut),
                (map.sample_of(cut) - start) as u64,
            ));
        }
    }
    pieces
}

/// As [`pieces`], for notes, with the ticks before each piece. A cut is made
/// just before the bar line where a note of the next bar was struck early, and
/// none where the clip only rings out.
fn note_pieces(
    timeline: &Timeline,
    clip: &NoteClip,
    tick: i64,
    cuts: &[i64],
) -> Vec<(Position, i64)> {
    let mut pieces = vec![(own(timeline, &clip.at, tick), 0)];
    for &cut in cuts.iter().filter(|&&cut| tick < cut) {
        if tick > cut - NEAR {
            pieces[0].0 = before(timeline, cut, tick);
            continue;
        }
        // All of this counts from the start of the clip.
        let line = cut - tick;
        let starts = (clip.notes.iter().map(|n| n.tick))
            .filter(|t| (line - EARLY + 1..clip.length_ticks).contains(t));
        let first = starts.min();
        if first.is_none() && sounds_until(clip, line) <= line + NEAR {
            continue;
        }
        let from = first.map_or(line, |f| f.min(line));
        pieces.push((before(timeline, cut, tick + from), from));
    }
    pieces
}

/// Until when what was played before `line` is held, by a key or the pedal.
fn sounds_until(clip: &NoteClip, line: i64) -> i64 {
    let keys = clip.notes.iter().filter(|n| n.tick < line);
    let keys = keys.map(|n| clip.end_of(n)).max().unwrap_or(0);
    let mut pedal = (clip.controls.iter())
        .filter(|c| c.controller == SUSTAIN_PEDAL && c.tick < clip.length_ticks);
    let down = pedal.clone().take_while(|c| c.tick < line).last();
    if down.map_or(true, |c| c.value < 64) {
        return keys;
    }
    let up = pedal.find(|c| c.tick >= line && c.value < 64);
    keys.max(up.map_or(clip.length_ticks, |c| c.tick))
}

/// The edits that do `edits`, each of which may change which sections follow
/// one another in the active arrangement or how long they are, and have all
/// that lies in them go along. `next_id` is the id the first of them gives out.
pub(crate) fn arrange(song: &Song, edits: &[Op], next_id: Id) -> Result<Vec<Op>, String> {
    let mut work = Work::new(song, next_id);
    edits.iter().try_for_each(|edit| work.arrange(edit))?;
    Ok(work.ops)
}
