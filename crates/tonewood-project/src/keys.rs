//! Puts what was played on a keyboard into a song: frames become ticks, and
//! the part gets an instrument if it has none.

use tonewood_dsp::SampleRate;

use crate::instruments::InstrumentKind;
use crate::model::{ControlChange, Id, Note, Song};
use crate::ops::Op;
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
    let mut ops = Vec::new();
    if part.instrument.is_none() {
        ops.push(Op::SetInstrument {
            owner: part.id,
            kind: InstrumentKind::ElectricPiano,
            preset: None,
            settings: Settings::new(),
        });
    }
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
