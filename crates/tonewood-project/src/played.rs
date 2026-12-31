//! Putting notes that were played, timed in frames, into the song, where they
//! are in ticks and follow the tempo.

use tonewood_dsp::{Performance, SampleRate, TempoMap};

use crate::error::ProjectError;
use crate::model::{ControlChange, Id, Note, Position, Song, PPQ};
use crate::ops::Op;
use crate::project::Project;
use crate::timeline::Timeline;

/// A first note at most this long before a section is that section's, struck a
/// little early.
const EARLY_TICKS: i64 = PPQ / 8;

/// The tick whose frame is nearest.
fn nearest(map: &TempoMap, frame: i64) -> i64 {
    let tick = map.tick_at(frame);
    let before = frame - map.sample_of(tick);
    let after = map.sample_of(tick + 1) - frame;
    tick + i64::from(after < before)
}

/// Where in its section, or the next, something that starts at `first` goes,
/// and the tick of that: from the start of its bar.
fn place(timeline: &Timeline, first: i64) -> (Position, i64) {
    let early = timeline
        .sections()
        .iter()
        .find(|s| (1..=EARLY_TICKS).contains(&(s.start_tick - first)));
    if let Some(next) = early {
        return (
            Position::in_section(next.section, first - next.start_tick),
            first,
        );
    }
    let bar = timeline.map().beat_at(first).bar_tick.max(0);
    (timeline.position_of(bar), bar)
}

fn clip(
    song: &Song,
    part: Id,
    lane: Option<Id>,
    rate: SampleRate,
    at: i64,
    played: &Performance,
) -> Result<Op, String> {
    let timeline = Timeline::new(song, song.header.active_arrangement, rate)?;
    // Nothing is before the start of the song.
    let tick = |frame: u64| {
        let frame = at.saturating_add(i64::try_from(frame).unwrap_or(i64::MAX));
        nearest(timeline.map(), frame.max(0))
    };
    let heard = played.notes.iter().filter(|n| {
        let end = i64::try_from(n.frame.saturating_add(n.frames)).unwrap_or(i64::MAX);
        at.saturating_add(end) > 0
    });
    let mut notes: Vec<Note> = heard
        .map(|n| {
            let start = tick(n.frame);
            let end = tick(n.frame.saturating_add(n.frames)).max(start + 1);
            Note::new(start, end - start, n.key, n.velocity)
        })
        .collect();
    let first = notes.iter().map(|n| n.tick).min();
    let first = first.ok_or("there are no notes in it")?;
    let (position, start) = place(&timeline, first);
    let ends = notes.iter().map(|n| n.tick + n.length_ticks);
    let end = ends.fold(tick(played.frames), i64::max);
    for note in &mut notes {
        note.tick -= start;
    }
    let controls = played.controls.iter().map(|c| {
        let tick = (tick(c.frame) - start).max(0);
        ControlChange::new(tick, c.controller, c.value)
    });
    Ok(Op::AddNoteClip {
        part,
        lane,
        at: position,
        length_ticks: end - start,
        controls: controls.collect(),
        notes,
    })
}

impl Project {
    /// Puts notes that were played on `part`, or on its `lane`, as one undo
    /// step named `label`. The performance starts at transport frame `at`, at
    /// `rate`, in the active arrangement. `at` may be negative; what ended
    /// before the song starts is left out. Each note goes on the tick nearest
    /// to where it was played: nothing is quantized. The clip starts with a
    /// bar, or, if its first note was struck a little ahead of a section,
    /// belongs to that section. Returns its id.
    ///
    /// Without an instrument on the part or lane the notes are kept but not
    /// heard.
    pub fn place_notes(
        &mut self,
        part: Id,
        lane: Option<Id>,
        label: &str,
        rate: SampleRate,
        at: i64,
        played: &Performance,
    ) -> Result<Id, ProjectError> {
        let op = clip(self.song(), part, lane, rate, at, played).map_err(ProjectError::Invalid)?;
        let created = self.apply(label, &[op])?.created;
        let id = created.first().copied();
        id.ok_or_else(|| ProjectError::Invalid("no notes were added".into()))
    }
}
