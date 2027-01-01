//! Puts what was played on a keyboard into a song: frames become ticks, and
//! the part gets an instrument if it has none.

use tonewood_dsp::SampleRate;

use crate::arrange::{before, Work, EARLY};
use crate::comp::Stretch;
use crate::instruments::InstrumentKind;
use crate::model::{ControlChange, Id, Note, Part, Song};
use crate::ops::{Op, HELD_ON};
use crate::settings::Settings;
use crate::timeline::Timeline;

/// A key held down for some frames, counted from the start of what is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayedKey {
    pub start: u64,
    pub frames: u64,
    /// As in MIDI: 60 is middle C.
    pub key: u8,
    /// How hard, 1 to 127.
    pub velocity: u8,
}

/// A pedal or wheel moving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayedControl {
    pub frame: u64,
    pub controller: u8,
    pub value: u8,
}

/// Something played on a keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayedKeys {
    /// The part whose instrument plays it.
    pub part: Id,
    pub rate: SampleRate,
    /// Transport frame of what is kept, and how long it is.
    pub at: u64,
    pub frames: u64,
    pub keys: Vec<PlayedKey>,
    /// In order.
    pub controls: Vec<PlayedControl>,
}

/// The edits that add it. Nothing is moved onto the beat.
///
/// The clip starts with its first note, not with the silence kept before it:
/// that may reach into the section before, and a clip belongs to the section it
/// starts in.
pub(crate) fn add(song: &Song, played: &PlayedKeys) -> Result<Vec<Op>, String> {
    let part = song.part(played.part);
    let part = part.ok_or_else(|| format!("no part {}", played.part))?;
    let first = played.keys.iter().map(|k| k.start).min();
    let first = first.ok_or("no key was played")?.min(played.frames);
    let timeline = Timeline::new(song, song.header.active_arrangement, played.rate)?;
    let map = timeline.map();
    let at = i64::try_from(played.at).map_err(|_| "it starts too late")?;
    let start = map.tick_at(at.saturating_add_unsigned(first));
    let ticks = |frame: u64| {
        let frame = at.saturating_add_unsigned(frame.min(played.frames));
        // A pedal that was down before the first note is down as it starts.
        map.tick_at(frame).saturating_sub(start).max(0)
    };
    let length_ticks = ticks(played.frames).max(1);
    let notes = played
        .keys
        .iter()
        .map(|k| {
            let from = ticks(k.start).min(length_ticks - 1);
            let to = ticks(k.start.saturating_add(k.frames));
            Note::new(from, (to - from).max(1), k.key, k.velocity)
        })
        .collect();
    let controls = played
        .controls
        .iter()
        .map(|c| ControlChange::new(ticks(c.frame), c.controller, c.value))
        .collect();
    let mut ops: Vec<Op> = piano(part).into_iter().collect();
    ops.push(Op::AddNoteClip {
        part: part.id,
        lane: None,
        at: timeline.position_of(start),
        length_ticks,
        notes,
        controls,
    });
    Ok(ops)
}

/// What gives a part an instrument that has none.
fn piano(part: &Part) -> Option<Op> {
    part.instrument.is_none().then(|| Op::SetInstrument {
        owner: part.id,
        kind: InstrumentKind::ElectricPiano,
        preset: None,
        settings: Settings::new(),
    })
}

/// Frames as the ticks nearest after them, which for a bar line is its own.
fn ticks_of(timeline: &Timeline, stretch: Stretch) -> Result<(i64, i64), String> {
    let map = timeline.map();
    // Later than any song, and no trouble to count with.
    let last = 1 << 40;
    let tick = |frame: u64| {
        let frame = i64::try_from(frame.min(last)).map_err(|_| "that is too late")?;
        let tick = map.tick_at(frame);
        Ok::<i64, String>(tick + i64::from(map.sample_of(tick) < frame))
    };
    Ok((tick(stretch.from)?, tick(stretch.to)?))
}

/// The edits that have what was `played` take the place of the notes its part
/// has of its own in `stretch`, as far as it was played. Its frames count from
/// `lead` frames before `played.at`, for what was struck a little early.
///
/// It may have been played along to around the stretch. A key struck just before
/// either end was meant for what comes after it, and one held well into the
/// stretch is struck again at its start, as where a section is cut.
pub(crate) fn replace(
    song: &Song,
    played: &PlayedKeys,
    lead: u64,
    stretch: Stretch,
    next_id: Id,
) -> Result<Vec<Op>, String> {
    let part = song.part(played.part);
    let part = part.ok_or_else(|| format!("no part {}", played.part))?;
    let timeline = Timeline::new(song, song.header.active_arrangement, played.rate)?;
    let end = played.at.saturating_add(played.frames.saturating_sub(lead));
    let goes_on = end > stretch.to;
    let (from, to) = ticks_of(
        &timeline,
        Stretch {
            from: stretch.from.max(played.at),
            to: stretch.to.min(end),
        },
    )?;
    if to <= from {
        return Err("nothing was played in those bars".to_string());
    }
    let map = timeline.map();
    let at = i64::try_from(played.at).map_err(|_| "it starts too late")?;
    let tick = |frame: u64| {
        let frame = frame.min(played.frames);
        map.tick_at(
            at.saturating_add_unsigned(frame)
                .saturating_sub_unsigned(lead),
        )
    };
    // From the start of the song, for now.
    let mut notes: Vec<Note> = Vec::new();
    for key in &played.keys {
        let (on, off) = (tick(key.start), tick(key.start.saturating_add(key.frames)));
        let on = match on {
            _ if on >= to || goes_on && on > to - EARLY => continue,
            _ if on > from - EARLY => on.max(0),
            _ if off >= from + HELD_ON => from,
            _ => continue,
        };
        let length = (off.min(to) - on).max(1);
        notes.push(Note::new(on, length, key.key, key.velocity));
    }
    let first = notes.iter().map(|n| n.tick).min();
    let start = first.ok_or("no key was played")?;
    notes.iter_mut().for_each(|n| n.tick -= start);
    let mut controls: Vec<ControlChange> = Vec::new();
    for c in &played.controls {
        let tick = tick(c.frame);
        if tick >= to {
            break;
        }
        // A pedal or wheel starts as it was then.
        let tick = (tick - start).max(0);
        if tick == 0 {
            controls.retain(|earlier| earlier.controller != c.controller);
        }
        controls.push(ControlChange::new(tick, c.controller, c.value));
    }
    controls.retain(|c| c.tick > 0 || c.value > 0);

    let mut work = Work::new(song, next_id);
    clear(&mut work, &timeline, part.id, from, to)?;
    if let Some(piano) = piano(part) {
        work.run(piano)?;
    }
    work.run(Op::AddNoteClip {
        part: part.id,
        lane: None,
        // With the section it was played for, if it came a little early.
        at: if start < from {
            before(&timeline, from, start)
        } else {
            timeline.position_of(start)
        },
        length_ticks: to - start,
        notes,
        controls,
    })?;
    Ok(work.ops)
}

/// Takes away the notes that `part` has in none of its lanes from tick `from`
/// up to `to`.
fn clear(work: &mut Work, timeline: &Timeline, part: Id, from: i64, to: i64) -> Result<(), String> {
    for clip in work.song.note_clips.clone() {
        let Some(tick) = timeline.tick_of(&clip.at) else {
            continue;
        };
        let end = tick.saturating_add(clip.length_ticks);
        if clip.part != part || clip.lane.is_some() || end <= from || tick > to - EARLY {
            continue;
        }
        // Just before a key that was struck a little early.
        let cut = |line: i64| {
            let notes = clip.notes.iter().map(|n| tick + n.tick);
            let early = notes.filter(|t| (line - EARLY + 1..line).contains(t));
            early.min().unwrap_or(line)
        };
        let (from, back) = (cut(from), cut(to));
        let keeps = |work: &Work, id: Id| {
            let clip = work.song.note_clips.iter().find(|c| c.id == id);
            clip.is_some_and(|c| !c.notes.is_empty())
        };
        // From the last, as the clip itself stays the first.
        if end > back {
            let rest = work.next_id;
            work.run(Op::SplitNoteClip {
                note_clip: clip.id,
                tick: back - tick,
                at: before(timeline, to, back),
            })?;
            if !keeps(work, rest) {
                work.run(Op::RemoveNoteClip { note_clip: rest })?;
            }
        }
        let mut gone = clip.id;
        if tick < from {
            gone = work.next_id;
            work.run(Op::SplitNoteClip {
                note_clip: clip.id,
                tick: from - tick,
                at: timeline.position_of(from),
            })?;
            if !keeps(work, clip.id) {
                work.run(Op::RemoveNoteClip { note_clip: clip.id })?;
            }
        }
        work.run(Op::RemoveNoteClip { note_clip: gone })?;
    }
    Ok(())
}

/// The song with none of the notes that `part` has of its own in `stretch`: what
/// to play along with while they are played anew.
pub fn without_notes(
    song: &Song,
    part: Id,
    rate: SampleRate,
    stretch: Stretch,
) -> Result<Song, String> {
    if song.part(part).is_none() {
        return Err(format!("no part {part}"));
    }
    let timeline = Timeline::new(song, song.header.active_arrangement, rate)?;
    let (from, to) = ticks_of(&timeline, stretch)?;
    // Far from any the song has given out.
    let mut work = Work::new(song, Id::MAX / 2);
    clear(&mut work, &timeline, part, from, to)?;
    Ok(work.song)
}
