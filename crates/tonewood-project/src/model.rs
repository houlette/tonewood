//! The song as stored in `project.json`.
//!
//! Every object carries an `extra` map holding the fields this version does not
//! know, so they survive load, edit and save. Fields are written in
//! declaration order and unknown ones sorted after them, which keeps the file
//! deterministic. All quantities are integers:
//!
//! * musical time: ticks, [`PPQ`] per quarter note, relative to a section or,
//!   outside any section, to the song start;
//! * audio time: sample frames of the source file;
//! * levels and gains: hundredths of a dB; pan: `-1000..=1000`; distance and
//!   blend: `0..=1000`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tonewood_dsp::{ClearBand, StudioRoom};

#[cfg(doc)]
use crate::effects::EffectKind;
use crate::effects::Settings;
#[cfg(doc)]
use crate::instruments::InstrumentKind;
#[cfg(doc)]
use crate::voices::Voice;

/// Ticks per quarter note.
pub const PPQ: i64 = tonewood_dsp::TICKS_PER_QUARTER;

/// The newest `project.json` format this build reads and writes.
pub const FORMAT_VERSION: u32 = 1;

/// Stable identifier, unique within a song and never reused.
pub type Id = u64;

/// Fields written by a newer Tonewood that this one carries along untouched.
pub type Extra = BTreeMap<String, Value>;

/// The six Band Parts of a new song (Spec Section 1.1).
pub const DEFAULT_PARTS: [&str; 6] = [
    "Vocals",
    "Acoustic Guitars",
    "Electric Guitars",
    "Keys / Organ",
    "Bass",
    "Drums",
];
pub const MIN_PARTS: usize = 6;
pub const MAX_PARTS: usize = 8;

/// The most a part steps back to make room, in thousandths.
pub const MAX_MAKE_ROOM: i32 = 600;

/// The furthest a lane is moved against the others, in frames: 200 ms at 48 kHz.
pub const MAX_LANE_SHIFT: i32 = 9600;

fn is_false(b: &bool) -> bool {
    !b
}

fn is_zero(n: &i32) -> bool {
    *n == 0
}

/// Root of `project.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub format_version: u32,
    /// Sequence number of the last journal record folded into this file.
    pub journal_seq: u64,
    /// Next id to hand out. Not rolled back by undo.
    pub next_id: Id,
    pub song: Song,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Song-wide settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub title: String,
    pub key: Key,
    /// Thousandths of a quarter note per minute, whatever the time signature.
    /// Sections with tempo points of their own do not use it.
    pub tempo_milli_bpm: u32,
    pub time_signature: TimeSignature,
    pub active_arrangement: Id,
    /// The room every Band Part is heard in, by [`StudioRoom::name`]. Absent
    /// is the first one. A newer Tonewood may have rooms this one does not
    /// know; see [`Song::studio_room`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub studio_room: Option<String>,
    /// The fret of the capo that chords are shown for; they are kept as they
    /// sound. Absent is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capo: Option<u32>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Everything undo can change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Song {
    #[serde(flatten)]
    pub header: Header,
    #[serde(default)]
    pub parts: Vec<Part>,
    #[serde(default)]
    pub sections: Vec<Section>,
    #[serde(default)]
    pub arrangements: Vec<Arrangement>,
    #[serde(default)]
    pub takes: Vec<Take>,
    #[serde(default)]
    pub clips: Vec<Clip>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub note_clips: Vec<NoteClip>,
    #[serde(default)]
    pub lines: Vec<Line>,
    #[serde(default)]
    pub mix_snapshots: Vec<MixSnapshot>,
    #[serde(default)]
    pub snapshot_assignments: Vec<SnapshotAssignment>,
    #[serde(default)]
    pub adjustments: Vec<Adjustment>,
    #[serde(default)]
    pub curves: Vec<Curve>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Key {
    /// `C`, `F#`, `Bb`, ...
    pub tonic: String,
    /// `major`, `minor`, `dorian`, ...
    pub mode: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeSignature {
    pub beats: u32,
    pub unit: u32,
    #[serde(flatten)]
    pub extra: Extra,
}

impl TimeSignature {
    pub fn new(beats: u32, unit: u32) -> Self {
        Self {
            beats,
            unit,
            extra: Extra::new(),
        }
    }

    /// Length of one bar. Meaningful for valid signatures only.
    pub fn bar_ticks(&self) -> i64 {
        PPQ * 4 * i64::from(self.beats) / i64::from(self.unit.max(1))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Badges {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tuning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capo: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pickup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mic: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A Band Part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub badges: Badges,
    #[serde(default, skip_serializing_if = "is_false")]
    pub mute: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub solo: bool,
    /// -12000 is silence.
    pub level_centi_db: i32,
    /// Constant power, unity at the centre: left `sqrt(1 - pan / 1000)`, right
    /// `sqrt(1 + pan / 1000)`, applied to each side of the part's stereo sum.
    pub pan: i32,
    /// From 0, close and dry, to 1000, at the back of the studio room.
    pub distance: i32,
    /// What this part steps back for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub make_room: Vec<MakeRoom>,
    /// What plays its notes that are in no lane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<Instrument>,
    /// What the sum of its lanes goes through, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub lanes: Vec<Lane>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// "+ Make Room For...": while another sound is heard in a band, the part is
/// turned down in that band.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MakeRoom {
    /// The part, or the lane of one, that room is made for. A version without
    /// this field may have removed it, so it need not exist; the entry then
    /// does nothing.
    #[serde(rename = "for")]
    pub key: Id,
    /// By [`ClearBand::name`]. A newer Tonewood may have bands this one does
    /// not know; see [`Self::known_band`].
    pub band: String,
    /// How much of the band goes, `0..=600` thousandths of its amplitude.
    pub amount: i32,
    #[serde(flatten)]
    pub extra: Extra,
}

impl MakeRoom {
    /// The band, or the name of one this version does not know.
    pub fn known_band(&self) -> Result<ClearBand, &str> {
        ClearBand::from_name(&self.band).ok_or(&self.band)
    }
}

/// A sub-lane or source inside a part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lane {
    pub id: Id,
    pub name: String,
    /// Share of this source in the part's blend, as a linear gain of
    /// `blend / 500`: 500 is unity, 0 silent and 1000 is +6 dB. A two-source
    /// slider such as DI/amp sets `a` and `1000 - a`.
    pub blend: i32,
    /// What it is in a stack of voices, by [`Voice::name`]. A newer Tonewood
    /// may have voices this one does not know; see [`Self::known_voice`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    /// Where it is within its part, in the units of the part's. Absent, its
    /// voice decides; see [`Part::lane_pans`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan: Option<i32>,
    /// Whether its recordings are heard upside down, pulling where they push.
    #[serde(default, skip_serializing_if = "is_false")]
    pub turned_over: bool,
    /// How much later its recordings are heard than their clips say, or
    /// earlier if negative, in frames. For a microphone further away.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub shift_frames: i32,
    /// What plays its notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<Instrument>,
    /// What it goes through, in order, before its blend.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// One effect of a lane or part. See [`crate::effects`] for the settings of
/// each kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub id: Id,
    /// By [`EffectKind::name`]. A newer Tonewood may have kinds this one does
    /// not know; see [`Self::known_kind`].
    pub kind: String,
    /// Switched off, but still in its place.
    #[serde(default, skip_serializing_if = "is_false")]
    pub bypass: bool,
    /// From 0, only what goes in, to 1000, only what the effect makes of it.
    pub blend: i32,
    /// Whole numbers, names and switches.
    #[serde(default, skip_serializing_if = "Settings::is_empty")]
    pub settings: Settings,
    /// The settings of each band, for an effect that has bands.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bands: Vec<Settings>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// What plays the notes of a lane or part. See [`crate::instruments`] for the
/// settings of each kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Instrument {
    /// By [`InstrumentKind::name`]. A newer Tonewood may have kinds this one
    /// does not know; see [`Self::known_kind`].
    pub kind: String,
    #[serde(default, skip_serializing_if = "Settings::is_empty")]
    pub settings: Settings,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A named song section. Its clips and words name it by id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub id: Id,
    pub name: String,
    pub length_ticks: i64,
    /// Overrides the song's time signature (a single 2/4 bar, say).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_signature: Option<TimeSignature>,
    /// The section's own tempo, in tick order. With none it plays at the song
    /// tempo. Before the first point that point's tempo applies, after the
    /// last it holds; the next section never takes it over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tempo: Vec<TempoPoint>,
    /// Signature changes inside the section, in tick order, each on a bar line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signatures: Vec<SignatureChange>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The tempo from a tick of a section on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TempoPoint {
    /// From 0 to the section's length; a point at the length is where a curve
    /// arrives as the section ends.
    pub tick: i64,
    /// Thousandths of a quarter note per minute.
    pub milli_bpm: u32,
    /// Absent holds this tempo until the next point. Otherwise the tempo moves
    /// to the next point's: 0 in a straight line, `-1000..=1000` leaving it
    /// late or early. Ignored on the last point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bend: Option<i32>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl TempoPoint {
    pub fn new(tick: i64, milli_bpm: u32, bend: Option<i32>) -> Self {
        Self {
            tick,
            milli_bpm,
            bend,
            extra: Extra::new(),
        }
    }
}

/// A new time signature from a bar line inside a section on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignatureChange {
    pub tick: i64,
    pub beats: u32,
    pub unit: u32,
    #[serde(flatten)]
    pub extra: Extra,
}

impl SignatureChange {
    pub fn new(tick: i64, beats: u32, unit: u32) -> Self {
        Self {
            tick,
            beats,
            unit,
            extra: Extra::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Arrangement {
    pub id: Id,
    pub name: String,
    /// Section ids in playing order, each at most once.
    #[serde(default)]
    pub order: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_out: Option<FadeOut>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The song fade-out, measured back from the end of the arrangement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FadeOut {
    pub start_ticks_before_end: i64,
    pub end_ticks_before_end: i64,
    /// `linear` or `exponential`; any other plays as `linear`.
    pub shape: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A recording in the audio pool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Take {
    pub id: Id,
    /// Bundle-relative, always `Audio/<name>`.
    pub file: String,
    pub name: String,
    pub frames: u64,
    pub sample_rate: u32,
    pub channels: u16,
    /// Where it was played. It stays when no clip of the take is left, so that
    /// the take can still be chosen there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<Home>,
    /// Where the rest of it lies, once the sections it was played over no
    /// longer follow one another, and in copies of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_homes: Vec<Home>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Take {
    pub fn homes(&self) -> impl Iterator<Item = &Home> {
        self.home.iter().chain(&self.more_homes)
    }
}

/// Where a take lies as a whole. Like a note clip, it may name a part or a
/// section that is gone, and then the take has no place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Home {
    pub part: Id,
    pub at: Position,
    /// Frame of the take at `at`.
    pub source_offset_frames: u64,
    pub length_frames: u64,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Musical position: ticks from the start of `section`, or of the song.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Position {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<Id>,
    pub tick: i64,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Position {
    pub fn in_section(section: Id, tick: i64) -> Self {
        Self {
            section: Some(section),
            tick,
            extra: Extra::new(),
        }
    }

    pub fn in_song(tick: i64) -> Self {
        Self {
            section: None,
            tick,
            extra: Extra::new(),
        }
    }
}

/// Part of a take placed on the timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: Id,
    pub part: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<Id>,
    pub take: Id,
    pub at: Position,
    pub source_offset_frames: u64,
    pub length_frames: u64,
    pub fade_in_frames: u64,
    pub fade_out_frames: u64,
    pub gain_centi_db: i32,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Notes placed on the timeline, for the instrument of its lane or, without a
/// lane, of its part. They follow the tempo.
///
/// A version without this list may have removed the part, lane or section it
/// names, so none of them need exist; the clip then plays nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteClip {
    pub id: Id,
    pub part: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<Id>,
    pub at: Position,
    /// Nothing starts at or after this, and what still sounds is let go.
    pub length_ticks: i64,
    /// In any order.
    #[serde(default)]
    pub notes: Vec<Note>,
    /// In the order of their ticks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<ControlChange>,
    /// Which part of a clip that was cut this is. Absent on a whole one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piece: Option<Piece>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// What a piece of a note clip was cut from. Pieces that lie as they did before
/// the cut play as if it had never been made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    /// The id of the clip that was whole. It need not exist any more.
    pub of: Id,
    /// Where in that one this piece starts.
    pub tick: i64,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A key held down.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// From the start of its clip.
    pub tick: i64,
    pub length_ticks: i64,
    /// As in MIDI: 60 is middle C.
    pub key: u8,
    /// How hard, 1 to 127.
    pub velocity: u8,
    /// Whether it is the rest of a note that was cut, held on from the piece
    /// before. Where that piece does not come before it, it is struck anew.
    #[serde(default, skip_serializing_if = "is_false")]
    pub tied: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Note {
    pub fn new(tick: i64, length_ticks: i64, key: u8, velocity: u8) -> Self {
        Self {
            tick,
            length_ticks,
            key,
            velocity,
            tied: false,
            extra: Extra::new(),
        }
    }
}

impl NoteClip {
    /// Where in the clip a note that starts at `tick` ends, at the latest with
    /// the clip.
    pub fn end_of(&self, note: &Note) -> i64 {
        let end = note.tick.saturating_add(note.length_ticks);
        end.min(self.length_ticks)
    }

    /// Whether it goes on from `before`, which lies `ticks` earlier, as it did
    /// when they were one clip.
    pub fn continues(&self, before: &Self, ticks: i64) -> bool {
        let (Some(a), Some(b)) = (&before.piece, &self.piece) else {
            return false;
        };
        (before.part, before.lane, a.of) == (self.part, self.lane, b.of)
            && b.tick - a.tick == ticks
            && before.length_ticks == ticks
    }
}

/// The sustain pedal, the modulation wheel.
pub const SUSTAIN_PEDAL: u8 = 64;
pub const MODULATION_WHEEL: u8 = 1;

/// A pedal, wheel or knob moving, as a MIDI controller.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlChange {
    /// From the start of its clip.
    pub tick: i64,
    /// Its MIDI number, such as [`SUSTAIN_PEDAL`].
    pub controller: u8,
    /// 0 to 127. A pedal is down from 64 up.
    pub value: u8,
    #[serde(flatten)]
    pub extra: Extra,
}

impl ControlChange {
    pub fn new(tick: i64, controller: u8, value: u8) -> Self {
        Self {
            tick,
            controller,
            value,
            extra: Extra::new(),
        }
    }
}

/// A chord symbol or a lyric.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub id: Id,
    /// `chord` or `lyric`.
    pub kind: String,
    pub at: Position,
    pub text: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// What a mix value applies to: a part, a lane, or (no owner) the master.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<Id>,
    /// Of a part `level`, `pan`, `distance` or `mute` (1 is muted), of a lane
    /// `blend`, in the units of the fields of the same names. Playback leaves
    /// out any other and says so.
    pub control: String,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Target {
    pub fn new(owner: Option<Id>, control: &str) -> Self {
        Self {
            owner,
            control: control.to_string(),
            extra: Extra::new(),
        }
    }

    /// Same control of the same owner, whatever the unknown fields say.
    pub fn same(&self, other: &Self) -> bool {
        self.owner == other.owner && self.control == other.control
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotValue {
    pub target: Target,
    pub value: i64,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Values that replace the song's own in the sections it is assigned to (Spec
/// Section 8.1). A control it does not list keeps the song's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixSnapshot {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub values: Vec<SnapshotValue>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The snapshot used for a section in one arrangement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotAssignment {
    pub id: Id,
    pub arrangement: Id,
    pub section: Id,
    pub snapshot: Id,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A section adjustment in one arrangement: added to whatever the control is at
/// there, or for a switch the setting itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Adjustment {
    pub id: Id,
    pub arrangement: Id,
    pub section: Id,
    pub target: Target,
    pub value: i64,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub tick: i64,
    pub value: i64,
    #[serde(flatten)]
    pub extra: Extra,
}

/// An automation curve in one arrangement, relative to a section or to the song
/// start: straight lines between its points, which are in tick order. Several on
/// one tick are a jump.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    pub id: Id,
    pub arrangement: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<Id>,
    pub target: Target,
    pub points: Vec<CurvePoint>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Document {
    /// An empty song: six parts and one arrangement, "A".
    pub fn new(title: &str) -> Self {
        let parts: Vec<Part> = (1..)
            .zip(DEFAULT_PARTS)
            .map(|(id, name)| Part::new(id, name))
            .collect();
        let arrangement = parts.len() as Id + 1;
        Self {
            format_version: FORMAT_VERSION,
            journal_seq: 0,
            next_id: arrangement + 1,
            song: Song {
                header: Header {
                    title: title.to_string(),
                    key: Key {
                        tonic: "C".to_string(),
                        mode: "major".to_string(),
                        extra: Extra::new(),
                    },
                    tempo_milli_bpm: 120_000,
                    time_signature: TimeSignature::new(4, 4),
                    active_arrangement: arrangement,
                    studio_room: None,
                    capo: None,
                    extra: Extra::new(),
                },
                parts,
                sections: Vec::new(),
                arrangements: vec![Arrangement {
                    id: arrangement,
                    name: "A".to_string(),
                    order: Vec::new(),
                    fade_out: None,
                    extra: Extra::new(),
                }],
                takes: Vec::new(),
                clips: Vec::new(),
                note_clips: Vec::new(),
                lines: Vec::new(),
                mix_snapshots: Vec::new(),
                snapshot_assignments: Vec::new(),
                adjustments: Vec::new(),
                curves: Vec::new(),
            },
            extra: Extra::new(),
        }
    }
}

impl Part {
    pub(crate) fn new(id: Id, name: &str) -> Self {
        Self {
            id,
            name: name.to_string(),
            badges: Badges::default(),
            mute: false,
            solo: false,
            level_centi_db: 0,
            pan: 0,
            distance: 0,
            make_room: Vec::new(),
            instrument: None,
            effects: Vec::new(),
            lanes: Vec::new(),
            extra: Extra::new(),
        }
    }
}

impl Song {
    /// The studio room, or the name of one this version does not know.
    pub fn studio_room(&self) -> Result<StudioRoom, &str> {
        match &self.header.studio_room {
            None => Ok(StudioRoom::default()),
            Some(name) => StudioRoom::from_name(name).ok_or(name),
        }
    }

    pub fn part(&self, id: Id) -> Option<&Part> {
        self.parts.iter().find(|p| p.id == id)
    }

    /// The part that is `id` or has it as a lane.
    pub fn part_of(&self, id: Id) -> Option<&Part> {
        let holds = |p: &&Part| p.id == id || p.lanes.iter().any(|l| l.id == id);
        self.parts.iter().find(holds)
    }

    /// Every chain of effects with the part or lane it is on: each part's
    /// own, then those of its lanes.
    pub fn effect_chains(&self) -> impl Iterator<Item = (Id, &Vec<Effect>)> {
        self.parts.iter().flat_map(|p| {
            let lanes = p.lanes.iter().map(|l| (l.id, &l.effects));
            std::iter::once((p.id, &p.effects)).chain(lanes)
        })
    }

    pub fn effect(&self, id: Id) -> Option<&Effect> {
        let mut all = self.effect_chains().flat_map(|(_, chain)| chain);
        all.find(|e| e.id == id)
    }

    /// Every instrument with the part or lane it is on, in song order.
    pub fn instruments(&self) -> impl Iterator<Item = (Id, &Instrument)> {
        self.parts.iter().flat_map(|p| {
            let lanes = p.lanes.iter().map(|l| (l.id, &l.instrument));
            let all = std::iter::once((p.id, &p.instrument)).chain(lanes);
            all.filter_map(|(owner, i)| Some((owner, i.as_ref()?)))
        })
    }

    /// The instrument of the part or lane `owner` itself.
    pub fn instrument(&self, owner: Id) -> Option<&Instrument> {
        let mut all = self.instruments();
        all.find(|(id, _)| *id == owner).map(|(_, i)| i)
    }

    pub fn note_clip(&self, id: Id) -> Option<&NoteClip> {
        self.note_clips.iter().find(|c| c.id == id)
    }

    pub fn section(&self, id: Id) -> Option<&Section> {
        self.sections.iter().find(|s| s.id == id)
    }

    pub fn arrangement(&self, id: Id) -> Option<&Arrangement> {
        self.arrangements.iter().find(|a| a.id == id)
    }

    pub fn take(&self, id: Id) -> Option<&Take> {
        self.takes.iter().find(|t| t.id == id)
    }

    pub fn clip(&self, id: Id) -> Option<&Clip> {
        self.clips.iter().find(|c| c.id == id)
    }
}
