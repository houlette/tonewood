//! The typed edit operations. Each one is applied to a copy of the song, which
//! is then validated, so a failing operation changes nothing.

use serde::{de::Error, Deserialize, Deserializer};
use tonewood_dsp::{ClearBand, StudioRoom};

use crate::effects::{EffectKind, Settings};
use crate::instruments::InstrumentKind;
use crate::model::*;
use crate::voices::Voice;

/// One edit. New objects receive ids from the song; see
/// [`Applied::created`](crate::Applied). The app sends them as JSON, such as
/// `{"set_tempo":{"milli_bpm":92000}}`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    SetTitle(String),
    SetKey {
        tonic: String,
        mode: String,
    },
    SetTempo {
        milli_bpm: u32,
    },
    SetTimeSignature {
        beats: u32,
        unit: u32,
    },
    SetStudioRoom(#[serde(deserialize_with = "room")] StudioRoom),
    /// The fret of the capo that chords are shown for; 0 is none.
    SetCapo(u32),

    /// Creates a section at `index` of an arrangement's order.
    AddSection {
        arrangement: Id,
        index: usize,
        name: String,
        length_ticks: i64,
        time_signature: Option<(u32, u32)>,
    },
    /// Lists an existing section (of another arrangement) in this one.
    PlaceSection {
        arrangement: Id,
        section: Id,
        index: usize,
    },
    RenameSection {
        section: Id,
        name: String,
    },
    SetSectionLength {
        section: Id,
        length_ticks: i64,
    },
    SetSectionTimeSignature {
        section: Id,
        time_signature: Option<(u32, u32)>,
    },
    MoveSection {
        arrangement: Id,
        section: Id,
        to_index: usize,
    },
    /// Replaces a section's tempo points; none returns it to the song tempo.
    SetSectionTempo {
        section: Id,
        points: Vec<TempoPoint>,
    },
    /// Replaces the signature changes inside a section.
    SetSectionSignatures {
        section: Id,
        changes: Vec<SignatureChange>,
    },
    /// Copies a section with its clips, words, adjustments, snapshot
    /// assignment and curves, right after the original.
    DuplicateSection {
        arrangement: Id,
        section: Id,
    },
    /// Removes a section from an arrangement with what that arrangement
    /// stored for it. Once no arrangement lists it, its clips and words go
    /// too; audio stays.
    DeleteSection {
        arrangement: Id,
        section: Id,
    },

    /// A copy of `copy_of`: same sections, its own order and mix changes.
    AddArrangement {
        name: String,
        copy_of: Id,
    },
    RenameArrangement {
        arrangement: Id,
        name: String,
    },
    DeleteArrangement {
        arrangement: Id,
    },
    SetActiveArrangement {
        arrangement: Id,
    },
    SetFadeOut {
        arrangement: Id,
        fade_out: Option<FadeOut>,
    },

    AddPart {
        name: String,
    },
    RemovePart {
        part: Id,
    },
    RenamePart {
        part: Id,
        name: String,
    },
    /// Sets all four badges.
    SetBadges {
        part: Id,
        tuning: Option<String>,
        capo: Option<u8>,
        pickup: Option<String>,
        mic: Option<String>,
    },
    SetMute {
        part: Id,
        mute: bool,
    },
    SetSolo {
        part: Id,
        solo: bool,
    },
    SetLevel {
        part: Id,
        centi_db: i32,
    },
    SetPan {
        part: Id,
        pan: i32,
    },
    SetDistance {
        part: Id,
        distance: i32,
    },
    /// Has a part step back for `key`, another part or a lane of one, or with
    /// `None` no longer.
    SetMakeRoom {
        part: Id,
        key: Id,
        #[serde(deserialize_with = "band")]
        band: ClearBand,
        amount: Option<i32>,
    },
    AddLane {
        part: Id,
        name: String,
    },
    RenameLane {
        lane: Id,
        name: String,
    },
    SetBlend {
        lane: Id,
        blend: i32,
    },
    /// Says which voice of a stack a lane is, or with `None` that it is none.
    SetLaneVoice {
        lane: Id,
        #[serde(deserialize_with = "voice")]
        voice: Option<Voice>,
    },
    /// Puts a lane somewhere within its part, or with `None` where its voice
    /// belongs.
    SetLanePan {
        lane: Id,
        pan: Option<i32>,
    },
    /// Turns the recordings of a lane upside down, or back.
    SetLaneTurnedOver {
        lane: Id,
        turned_over: bool,
    },
    /// Has the recordings of a lane heard this many frames later than their
    /// clips say, or earlier if negative.
    SetLaneShift {
        lane: Id,
        frames: i32,
    },
    RemoveLane {
        lane: Id,
    },

    /// Puts a new effect on a part or lane, at `index` of its chain or last.
    /// What `settings` does not name starts at the kind's own values; an EQ
    /// starts without bands and takes none here.
    AddEffect {
        owner: Id,
        #[serde(default)]
        index: Option<usize>,
        #[serde(deserialize_with = "effect_kind")]
        kind: EffectKind,
        #[serde(default)]
        settings: Settings,
    },
    /// Changes the settings named, of an effect or of one of its bands. The
    /// first band not there yet is made, switched on unless `settings` says
    /// otherwise.
    SetEffect {
        effect: Id,
        #[serde(default)]
        band: Option<usize>,
        settings: Settings,
    },
    SetEffectBypass {
        effect: Id,
        bypass: bool,
    },
    SetEffectBlend {
        effect: Id,
        blend: i32,
    },
    /// Moves an effect within its chain.
    MoveEffect {
        effect: Id,
        to_index: usize,
    },
    RemoveEffect {
        effect: Id,
    },

    /// Gives a part or lane an instrument, in place of any it has. What neither
    /// `settings` nor `preset` names starts at the kind's own values.
    SetInstrument {
        owner: Id,
        #[serde(deserialize_with = "instrument_kind")]
        kind: InstrumentKind,
        #[serde(default)]
        preset: Option<String>,
        #[serde(default)]
        settings: Settings,
    },
    /// Changes the settings named of the instrument there is.
    ChangeInstrument {
        owner: Id,
        settings: Settings,
    },
    RemoveInstrument {
        owner: Id,
    },

    /// Lists a file already in `Audio/`. Use
    /// [`Project::adopt_take`](crate::Project::adopt_take) for a new one.
    AddTake {
        file: String,
        name: String,
        frames: u64,
        sample_rate: u32,
        channels: u16,
    },
    RenameTake {
        take: Id,
        name: String,
    },
    /// Says where a take was played.
    SetTakeHome {
        take: Id,
        part: Id,
        at: Position,
        source_offset_frames: u64,
        length_frames: u64,
    },
    /// Says where all the pieces of a take lie.
    SetTakeHomes {
        take: Id,
        homes: Vec<Home>,
    },
    /// Drops a take no clip uses from the list. The file stays.
    RemoveTake {
        take: Id,
    },

    AddClip {
        part: Id,
        lane: Option<Id>,
        take: Id,
        at: Position,
        source_offset_frames: u64,
        length_frames: u64,
    },
    MoveClip {
        clip: Id,
        part: Id,
        lane: Option<Id>,
        at: Position,
    },
    TrimClip {
        clip: Id,
        at: Position,
        source_offset_frames: u64,
        length_frames: u64,
    },
    /// Ends a clip after its first `length_frames` and puts a copy at `at`,
    /// which plays on from `source_offset_frames` to where the clip ended. With
    /// `fade_frames` the first fades out and the copy fades in, for what is
    /// between them.
    SplitClip {
        clip: Id,
        length_frames: u64,
        at: Position,
        source_offset_frames: u64,
        #[serde(default)]
        fade_frames: u64,
    },
    SetClipFades {
        clip: Id,
        fade_in_frames: u64,
        fade_out_frames: u64,
    },
    SetClipGain {
        clip: Id,
        centi_db: i32,
    },
    RemoveClip {
        clip: Id,
    },

    AddNoteClip {
        part: Id,
        #[serde(default)]
        lane: Option<Id>,
        at: Position,
        length_ticks: i64,
        notes: Vec<Note>,
        #[serde(default)]
        controls: Vec<ControlChange>,
    },
    MoveNoteClip {
        note_clip: Id,
        part: Id,
        #[serde(default)]
        lane: Option<Id>,
        at: Position,
    },
    /// Replaces the length, the notes and the controller changes.
    SetNoteClip {
        note_clip: Id,
        length_ticks: i64,
        notes: Vec<Note>,
        #[serde(default)]
        controls: Vec<ControlChange>,
    },
    /// Ends a note clip after its first `tick` ticks and puts the rest at `at`.
    /// What is held there for long is held on in the rest, which starts with the
    /// pedals and wheels as they were.
    SplitNoteClip {
        note_clip: Id,
        tick: i64,
        at: Position,
    },
    RemoveNoteClip {
        note_clip: Id,
    },

    AddLine {
        kind: String,
        at: Position,
        text: String,
    },
    SetLine {
        line: Id,
        at: Position,
        text: String,
    },
    RemoveLine {
        line: Id,
    },

    AddSnapshot {
        name: String,
        values: Vec<SnapshotValue>,
    },
    SetSnapshot {
        snapshot: Id,
        name: String,
        values: Vec<SnapshotValue>,
    },
    RemoveSnapshot {
        snapshot: Id,
    },
    AssignSnapshot {
        arrangement: Id,
        section: Id,
        snapshot: Option<Id>,
    },
    /// Sets or, with `None`, clears a section adjustment.
    SetAdjustment {
        arrangement: Id,
        section: Id,
        target: Target,
        value: Option<i64>,
    },
    /// Replaces a curve's points; no points removes the curve.
    SetCurve {
        arrangement: Id,
        section: Option<Id>,
        target: Target,
        points: Vec<CurvePoint>,
    },
}

struct Ids<'a> {
    next: &'a mut Id,
    created: &'a mut Vec<Id>,
}

impl Ids<'_> {
    fn mint(&mut self) -> Id {
        let id = self.hidden();
        self.created.push(id);
        id
    }

    /// An id for a copy that the caller did not ask for by itself.
    fn hidden(&mut self) -> Id {
        let id = *self.next;
        *self.next += 1;
        id
    }
}

macro_rules! finder {
    ($fn:ident, $field:ident, $ty:ty, $what:literal) => {
        fn $fn(song: &mut Song, id: Id) -> Result<&mut $ty, String> {
            song.$field
                .iter_mut()
                .find(|x| x.id == id)
                .ok_or_else(|| format!(concat!("no ", $what, " {}"), id))
        }
    };
}
finder!(part, parts, Part, "band part");
finder!(section, sections, Section, "section");
finder!(arrangement, arrangements, Arrangement, "arrangement");
finder!(take, takes, Take, "take");
finder!(clip, clips, Clip, "clip");
finder!(note_clip, note_clips, NoteClip, "note clip");
finder!(line, lines, Line, "line");
finder!(snapshot, mix_snapshots, MixSnapshot, "mix snapshot");

fn lane(song: &mut Song, id: Id) -> Result<&mut Lane, String> {
    song.parts
        .iter_mut()
        .flat_map(|p| p.lanes.iter_mut())
        .find(|l| l.id == id)
        .ok_or_else(|| format!("no lane {id}"))
}

/// The effects of the part or lane `owner`.
fn chain(song: &mut Song, owner: Id) -> Result<&mut Vec<Effect>, String> {
    for p in &mut song.parts {
        if p.id == owner {
            return Ok(&mut p.effects);
        }
        if let Some(l) = p.lanes.iter_mut().find(|l| l.id == owner) {
            return Ok(&mut l.effects);
        }
    }
    Err(format!("no band part or lane {owner}"))
}

/// The place for the instrument of the part or lane `owner`.
fn instrument(song: &mut Song, owner: Id) -> Result<&mut Option<Instrument>, String> {
    for p in &mut song.parts {
        if p.id == owner {
            return Ok(&mut p.instrument);
        }
        if let Some(l) = p.lanes.iter_mut().find(|l| l.id == owner) {
            return Ok(&mut l.instrument);
        }
    }
    Err(format!("no band part or lane {owner}"))
}

/// Refuses a place for notes that is not there. Validation lets one pass, as a
/// version that does not know them can leave them behind.
fn check_place(song: &Song, part: Id, lane: Option<Id>, at: &Position) -> Result<(), String> {
    let found = song.part(part);
    let found = found.ok_or_else(|| format!("no band part {part}"))?;
    if let Some(lane) = lane.filter(|id| found.lanes.iter().all(|l| l.id != *id)) {
        return Err(format!("lane {lane} is not in band part {part}"));
    }
    match at.section {
        Some(s) if song.section(s).is_none() => Err(format!("no section {s}")),
        _ => Ok(()),
    }
}

/// The chain that effect `id` is in, and its place there.
fn chain_of(song: &mut Song, id: Id) -> Result<(&mut Vec<Effect>, usize), String> {
    let place = song.effect_chains().find_map(|(owner, chain)| {
        let at = chain.iter().position(|e| e.id == id)?;
        Some((owner, at))
    });
    let (owner, at) = place.ok_or_else(|| format!("no effect {id}"))?;
    Ok((chain(song, owner)?, at))
}

fn effect(song: &mut Song, id: Id) -> Result<&mut Effect, String> {
    chain_of(song, id).map(|(chain, at)| &mut chain[at])
}

fn set_effect(e: &mut Effect, band: Option<usize>, new: Settings) -> Result<(), String> {
    let kind = e
        .known_kind()
        .map_err(|name| format!("this version has no effect {name:?}"))?;
    kind.check_new(&new)?;
    let settings = match (band, kind.bands()) {
        (None, 0) => &mut e.settings,
        (Some(_), 0) => return Err(format!("{} has no bands", kind.name())),
        (None, _) => return Err(format!("say which band of the {}", kind.name())),
        (Some(at), most) if at < most => {
            check_index(at, e.bands.len())?;
            if at == e.bands.len() {
                let on = Settings::from([("on".to_string(), true.into())]);
                e.bands.push(kind.starting_settings(&on));
            }
            &mut e.bands[at]
        }
        (Some(_), most) => return Err(format!("{} has at most {most} bands", kind.name())),
    };
    settings.extend(new);
    Ok(())
}

fn remove<T>(list: &mut Vec<T>, found: impl Fn(&T) -> bool, what: &str) -> Result<(), String> {
    let at = list
        .iter()
        .position(found)
        .ok_or_else(|| format!("no such {what}"))?;
    list.remove(at);
    Ok(())
}

fn index_in(order: &[Id], section: Id) -> Result<usize, String> {
    order
        .iter()
        .position(|&s| s == section)
        .ok_or_else(|| format!("section {section} is not in this arrangement"))
}

/// By [`StudioRoom::name`], as in song files.
fn room<'de, D: Deserializer<'de>>(from: D) -> Result<StudioRoom, D::Error> {
    let name = String::deserialize(from)?;
    StudioRoom::from_name(&name).ok_or_else(|| D::Error::custom(format!("no room {name:?}")))
}

/// By [`ClearBand::name`], as in song files.
fn band<'de, D: Deserializer<'de>>(from: D) -> Result<ClearBand, D::Error> {
    let name = String::deserialize(from)?;
    ClearBand::from_name(&name).ok_or_else(|| D::Error::custom(format!("no band {name:?}")))
}

/// By [`Voice::name`], as in song files, or null.
fn voice<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Voice>, D::Error> {
    let Some(name) = Option::<String>::deserialize(from)? else {
        return Ok(None);
    };
    let voice = Voice::from_name(&name);
    voice
        .map(Some)
        .ok_or_else(|| D::Error::custom(format!("no voice {name:?}")))
}

/// By [`EffectKind::name`], as in song files.
fn effect_kind<'de, D: Deserializer<'de>>(from: D) -> Result<EffectKind, D::Error> {
    let name = String::deserialize(from)?;
    EffectKind::from_name(&name).ok_or_else(|| D::Error::custom(format!("no effect {name:?}")))
}

/// By [`InstrumentKind::name`], as in song files.
fn instrument_kind<'de, D: Deserializer<'de>>(from: D) -> Result<InstrumentKind, D::Error> {
    let name = String::deserialize(from)?;
    let kind = InstrumentKind::from_name(&name);
    kind.ok_or_else(|| D::Error::custom(format!("no instrument {name:?}")))
}

fn check_index(index: usize, len: usize) -> Result<(), String> {
    if index <= len {
        Ok(())
    } else {
        Err(format!("position {index} is past the end"))
    }
}

/// Carries the fields of a newer version over to the value replacing theirs.
fn keep_extra(old: Option<&Extra>, new: Option<&mut Extra>) {
    if let (Some(old), Some(new)) = (old, new) {
        for (key, value) in old {
            new.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
}

/// Forgets what was stored about removed parts or lanes.
fn drop_targets(song: &mut Song, gone: &[Id]) {
    let hit = |t: &Target| t.owner.is_some_and(|o| gone.contains(&o));
    song.adjustments.retain(|a| !hit(&a.target));
    song.curves.retain(|c| !hit(&c.target));
    for s in &mut song.mix_snapshots {
        s.values.retain(|v| !hit(&v.target));
    }
    for p in &mut song.parts {
        p.make_room.retain(|m| !gone.contains(&m.key));
    }
}

fn duplicate_section(song: &mut Song, arr: Id, from: Id, ids: &mut Ids) -> Result<(), String> {
    let at = index_in(&arrangement(song, arr)?.order, from)?;
    let mut copy = section(song, from)?.clone();
    copy.id = ids.mint();
    let to = copy.id;
    song.sections.push(copy);
    arrangement(song, arr)?.order.insert(at + 1, to);

    macro_rules! copy_rows {
        ($list:ident, $test:expr, $set:expr) => {{
            let test = $test;
            let set = $set;
            let mut copies: Vec<_> = song.$list.iter().filter(|x| test(x)).cloned().collect();
            for c in &mut copies {
                c.id = ids.hidden();
                set(c);
            }
            song.$list.append(&mut copies);
        }};
    }
    copy_rows!(
        clips,
        |x: &&Clip| x.at.section == Some(from),
        |x: &mut Clip| x.at.section = Some(to)
    );
    copy_rows!(
        note_clips,
        |x: &&NoteClip| x.at.section == Some(from),
        |x: &mut NoteClip| x.at.section = Some(to)
    );
    copy_rows!(
        lines,
        |x: &&Line| x.at.section == Some(from),
        |x: &mut Line| x.at.section = Some(to)
    );
    copy_rows!(
        snapshot_assignments,
        |x: &&SnapshotAssignment| x.arrangement == arr && x.section == from,
        |x: &mut SnapshotAssignment| x.section = to
    );
    copy_rows!(
        adjustments,
        |x: &&Adjustment| x.arrangement == arr && x.section == from,
        |x: &mut Adjustment| x.section = to
    );
    copy_rows!(
        curves,
        |x: &&Curve| x.arrangement == arr && x.section == Some(from),
        |x: &mut Curve| x.section = Some(to)
    );
    Ok(())
}

/// A note that goes on for at least this long after a cut is held on in the
/// piece after it. Less is only the end of one, not worth striking again.
pub(crate) const HELD_ON: i64 = PPQ;

/// Leaves `first` its first `tick` ticks and returns the rest. Its notes keep
/// their lengths, as they last that long where the two meet again.
fn split_notes(first: &mut NoteClip, tick: i64, at: Position, id: Id) -> Result<NoteClip, String> {
    if !(1..first.length_ticks).contains(&tick) {
        return Err("a note clip can only be split inside it".to_string());
    }
    let whole = first.piece.get_or_insert_with(|| Piece {
        of: first.id,
        tick: 0,
        extra: Extra::new(),
    });
    let piece = Piece {
        tick: whole.tick + tick,
        ..whole.clone()
    };
    let mut notes = Vec::new();
    for note in &first.notes {
        if note.tick >= tick {
            notes.push(Note {
                tick: note.tick - tick,
                ..note.clone()
            });
        } else if first.end_of(note) >= tick + HELD_ON {
            notes.push(Note {
                tick: 0,
                length_ticks: note.tick.saturating_add(note.length_ticks) - tick,
                tied: true,
                ..note.clone()
            });
        }
    }
    let (before, after): (Vec<_>, Vec<_>) = std::mem::take(&mut first.controls)
        .into_iter()
        .partition(|c| c.tick < tick);
    let mut controls: Vec<ControlChange> = Vec::new();
    for control in before.iter().rev() {
        let same = |c: &ControlChange| c.controller == control.controller;
        if !controls.iter().any(same) && !after.iter().any(|c| c.tick == tick && same(c)) {
            controls.push(ControlChange {
                tick: 0,
                ..control.clone()
            });
        }
    }
    controls.extend(after.into_iter().map(|c| ControlChange {
        tick: c.tick - tick,
        ..c
    }));
    let second = NoteClip {
        id,
        at,
        length_ticks: first.length_ticks - tick,
        notes,
        controls,
        piece: Some(piece),
        ..first.clone()
    };
    first.length_ticks = tick;
    first.notes.retain(|n| n.tick < tick);
    first.controls = before;
    Ok(second)
}

/// Removes what `arr` stored for `sec`, then the section itself if unlisted.
fn forget_section(song: &mut Song, arr: Id, sec: Id) {
    song.snapshot_assignments
        .retain(|x| !(x.arrangement == arr && x.section == sec));
    song.adjustments
        .retain(|x| !(x.arrangement == arr && x.section == sec));
    song.curves
        .retain(|x| !(x.arrangement == arr && x.section == Some(sec)));
    if song.arrangements.iter().all(|a| !a.order.contains(&sec)) {
        song.sections.retain(|s| s.id != sec);
        song.clips.retain(|c| c.at.section != Some(sec));
        song.note_clips.retain(|c| c.at.section != Some(sec));
        song.lines.retain(|l| l.at.section != Some(sec));
    }
}

/// Performs `op` on `song`. The caller validates the result and discards
/// `song` on any error.
pub(crate) fn perform(
    song: &mut Song,
    op: &Op,
    next_id: &mut Id,
    created: &mut Vec<Id>,
) -> Result<(), String> {
    let mut ids = Ids {
        next: next_id,
        created,
    };
    let signature = |ts: Option<(u32, u32)>| ts.map(|(b, u)| TimeSignature::new(b, u));
    match op.clone() {
        Op::SetTitle(title) => song.header.title = title,
        Op::SetStudioRoom(room) => song.header.studio_room = Some(room.name().to_string()),
        Op::SetCapo(fret) => song.header.capo = (fret > 0).then_some(fret),
        Op::SetKey { tonic, mode } => {
            song.header.key.tonic = tonic;
            song.header.key.mode = mode;
        }
        Op::SetTempo { milli_bpm } => song.header.tempo_milli_bpm = milli_bpm,
        Op::SetTimeSignature { beats, unit } => {
            song.header.time_signature.beats = beats;
            song.header.time_signature.unit = unit;
        }
        Op::AddSection {
            arrangement: a,
            index,
            name,
            length_ticks,
            time_signature,
        } => {
            let id = ids.mint();
            let order = &mut arrangement(song, a)?.order;
            check_index(index, order.len())?;
            order.insert(index, id);
            song.sections.push(Section {
                id,
                name,
                length_ticks,
                time_signature: signature(time_signature),
                tempo: Vec::new(),
                signatures: Vec::new(),
                extra: Extra::new(),
            });
        }
        Op::PlaceSection {
            arrangement: a,
            section: s,
            index,
        } => {
            section(song, s)?;
            let order = &mut arrangement(song, a)?.order;
            check_index(index, order.len())?;
            order.insert(index, s);
        }
        Op::RenameSection { section: s, name } => section(song, s)?.name = name,
        Op::SetSectionLength {
            section: s,
            length_ticks,
        } => section(song, s)?.length_ticks = length_ticks,
        Op::SetSectionTimeSignature {
            section: s,
            time_signature,
        } => {
            let old = &mut section(song, s)?.time_signature;
            let mut new = signature(time_signature);
            keep_extra(
                old.as_ref().map(|t| &t.extra),
                new.as_mut().map(|t| &mut t.extra),
            );
            *old = new;
        }
        Op::SetSectionTempo {
            section: s,
            mut points,
        } => {
            let old = &mut section(song, s)?.tempo;
            for new in &mut points {
                let before = old.iter().find(|p| p.tick == new.tick);
                keep_extra(before.map(|p| &p.extra), Some(&mut new.extra));
            }
            *old = points;
        }
        Op::SetSectionSignatures {
            section: s,
            mut changes,
        } => {
            let old = &mut section(song, s)?.signatures;
            for new in &mut changes {
                let before = old.iter().find(|c| c.tick == new.tick);
                keep_extra(before.map(|c| &c.extra), Some(&mut new.extra));
            }
            *old = changes;
        }
        Op::MoveSection {
            arrangement: a,
            section: s,
            to_index,
        } => {
            let order = &mut arrangement(song, a)?.order;
            let from = index_in(order, s)?;
            order.remove(from);
            check_index(to_index, order.len())?;
            order.insert(to_index, s);
        }
        Op::DuplicateSection {
            arrangement: a,
            section: s,
        } => duplicate_section(song, a, s, &mut ids)?,
        Op::DeleteSection {
            arrangement: a,
            section: s,
        } => {
            let order = &mut arrangement(song, a)?.order;
            let at = index_in(order, s)?;
            order.remove(at);
            forget_section(song, a, s);
        }
        Op::AddArrangement { name, copy_of } => {
            let mut new = arrangement(song, copy_of)?.clone();
            new.id = ids.mint();
            new.name = name;
            let to = new.id;
            song.arrangements.push(new);
            macro_rules! copy_rows {
                ($list:ident) => {{
                    let mut copies: Vec<_> = song
                        .$list
                        .iter()
                        .filter(|x| x.arrangement == copy_of)
                        .cloned()
                        .collect();
                    for c in &mut copies {
                        c.id = ids.hidden();
                        c.arrangement = to;
                    }
                    song.$list.append(&mut copies);
                }};
            }
            copy_rows!(snapshot_assignments);
            copy_rows!(adjustments);
            copy_rows!(curves);
        }
        Op::RenameArrangement {
            arrangement: a,
            name,
        } => arrangement(song, a)?.name = name,
        Op::DeleteArrangement { arrangement: a } => {
            let order = arrangement(song, a)?.order.clone();
            remove(&mut song.arrangements, |x| x.id == a, "arrangement")?;
            for s in order {
                forget_section(song, a, s);
            }
            song.curves.retain(|c| c.arrangement != a);
            if song.header.active_arrangement == a {
                if let Some(first) = song.arrangements.first() {
                    song.header.active_arrangement = first.id;
                }
            }
        }
        Op::SetActiveArrangement { arrangement: a } => song.header.active_arrangement = a,
        Op::SetFadeOut {
            arrangement: a,
            mut fade_out,
        } => {
            let old = &mut arrangement(song, a)?.fade_out;
            keep_extra(
                old.as_ref().map(|f| &f.extra),
                fade_out.as_mut().map(|f| &mut f.extra),
            );
            *old = fade_out;
        }

        Op::AddPart { name } => {
            let id = ids.mint();
            song.parts.push(Part::new(id, &name));
        }
        Op::RemovePart { part: p } => {
            let notes = song.note_clips.iter().any(|c| c.part == p);
            if notes || song.clips.iter().any(|c| c.part == p) {
                return Err("move or remove the band part's clips first".to_string());
            }
            let mut gone: Vec<Id> = part(song, p)?.lanes.iter().map(|l| l.id).collect();
            gone.push(p);
            remove(&mut song.parts, |x| x.id == p, "band part")?;
            drop_targets(song, &gone);
        }
        Op::RenamePart { part: p, name } => part(song, p)?.name = name,
        Op::SetBadges {
            part: p,
            tuning,
            capo,
            pickup,
            mic,
        } => {
            let badges = &mut part(song, p)?.badges;
            badges.tuning = tuning;
            badges.capo = capo;
            badges.pickup = pickup;
            badges.mic = mic;
        }
        Op::SetMute { part: p, mute } => part(song, p)?.mute = mute,
        Op::SetSolo { part: p, solo } => part(song, p)?.solo = solo,
        Op::SetLevel { part: p, centi_db } => part(song, p)?.level_centi_db = centi_db,
        Op::SetPan { part: p, pan } => part(song, p)?.pan = pan,
        Op::SetDistance { part: p, distance } => part(song, p)?.distance = distance,
        Op::SetMakeRoom {
            part: p,
            key,
            band,
            amount,
        } => {
            let owner = song.part_of(key).map(|x| x.id);
            let list = &mut part(song, p)?.make_room;
            let at = list
                .iter()
                .position(|m| m.key == key && m.band == band.name());
            match (at, amount) {
                (Some(i), None) => {
                    list.remove(i);
                }
                (None, None) => {}
                (_, Some(_)) if owner.is_none() => {
                    return Err(format!("no band part or lane {key}"));
                }
                (_, Some(_)) if owner == Some(p) => {
                    return Err("a band part cannot make room for itself".to_string());
                }
                (Some(i), Some(amount)) => list[i].amount = amount,
                (None, Some(amount)) => list.push(MakeRoom {
                    key,
                    band: band.name().to_string(),
                    amount,
                    extra: Extra::new(),
                }),
            }
        }
        Op::AddLane { part: p, name } => {
            let id = ids.mint();
            part(song, p)?.lanes.push(Lane {
                id,
                name,
                blend: 500,
                voice: None,
                pan: None,
                turned_over: false,
                shift_frames: 0,
                instrument: None,
                effects: Vec::new(),
                extra: Extra::new(),
            });
        }
        Op::RenameLane { lane: l, name } => lane(song, l)?.name = name,
        Op::SetBlend { lane: l, blend } => lane(song, l)?.blend = blend,
        Op::SetLaneVoice { lane: l, voice } => {
            lane(song, l)?.voice = voice.map(|v| v.name().to_string());
        }
        Op::SetLanePan { lane: l, pan } => lane(song, l)?.pan = pan,
        Op::SetLaneTurnedOver {
            lane: l,
            turned_over,
        } => lane(song, l)?.turned_over = turned_over,
        Op::SetLaneShift { lane: l, frames } => lane(song, l)?.shift_frames = frames,
        Op::RemoveLane { lane: l } => {
            let notes = song.note_clips.iter().any(|c| c.lane == Some(l));
            if notes || song.clips.iter().any(|c| c.lane == Some(l)) {
                return Err("move or remove the lane's clips first".to_string());
            }
            lane(song, l)?;
            for p in &mut song.parts {
                p.lanes.retain(|x| x.id != l);
            }
            drop_targets(song, &[l]);
        }

        Op::AddEffect {
            owner,
            index,
            kind,
            settings,
        } => {
            let list = chain(song, owner)?;
            let index = index.unwrap_or(list.len());
            check_index(index, list.len())?;
            let mut new = Effect {
                id: ids.mint(),
                kind: kind.name().to_string(),
                bypass: false,
                blend: kind.starting_blend(),
                settings: Settings::new(),
                bands: Vec::new(),
                extra: Extra::new(),
            };
            if kind.bands() == 0 {
                kind.check_new(&settings)?;
                new.settings = kind.starting_settings(&settings);
            } else if !settings.is_empty() {
                return Err(format!("{} is set band by band", kind.name()));
            }
            list.insert(index, new);
        }
        Op::SetEffect {
            effect: e,
            band,
            settings,
        } => set_effect(effect(song, e)?, band, settings)?,
        Op::SetEffectBypass { effect: e, bypass } => effect(song, e)?.bypass = bypass,
        Op::SetEffectBlend { effect: e, blend } => effect(song, e)?.blend = blend,
        Op::MoveEffect {
            effect: e,
            to_index,
        } => {
            let (list, at) = chain_of(song, e)?;
            let moved = list.remove(at);
            check_index(to_index, list.len())?;
            list.insert(to_index, moved);
        }
        Op::RemoveEffect { effect: e } => {
            let (list, at) = chain_of(song, e)?;
            list.remove(at);
        }

        Op::SetInstrument {
            owner,
            kind,
            preset,
            settings,
        } => {
            kind.check_new(&settings)?;
            *instrument(song, owner)? = Some(Instrument {
                kind: kind.name().to_string(),
                settings: kind.starting_settings(preset.as_deref(), &settings)?,
                extra: Extra::new(),
            });
        }
        Op::ChangeInstrument { owner, settings } => {
            let there = instrument(song, owner)?.as_mut();
            let there = there.ok_or_else(|| format!("{owner} has no instrument"))?;
            let kind = there
                .known_kind()
                .map_err(|name| format!("this version has no instrument {name:?}"))?;
            kind.check_new(&settings)?;
            there.settings.extend(settings);
        }
        Op::RemoveInstrument { owner } => {
            let gone = instrument(song, owner)?.take();
            gone.ok_or_else(|| format!("{owner} has no instrument"))?;
        }

        Op::AddTake {
            file,
            name,
            frames,
            sample_rate,
            channels,
        } => song.takes.push(Take {
            id: ids.mint(),
            file,
            name,
            frames,
            sample_rate,
            channels,
            home: None,
            more_homes: Vec::new(),
            extra: Extra::new(),
        }),
        Op::SetTakeHome {
            take: t,
            part,
            at,
            source_offset_frames,
            length_frames,
        } => {
            let take = take(song, t)?;
            take.more_homes.clear();
            take.home = Some(Home {
                part,
                at,
                source_offset_frames,
                length_frames,
                extra: Extra::new(),
            });
        }
        Op::SetTakeHomes { take: t, homes } => {
            let mut homes = homes.into_iter();
            let take = take(song, t)?;
            take.home = homes.next();
            take.more_homes = homes.collect();
        }
        Op::RenameTake { take: t, name } => take(song, t)?.name = name,
        Op::RemoveTake { take: t } => {
            if song.clips.iter().any(|c| c.take == t) {
                return Err("a clip still uses this take".to_string());
            }
            remove(&mut song.takes, |x| x.id == t, "take")?;
        }

        Op::AddClip {
            part,
            lane,
            take,
            at,
            source_offset_frames,
            length_frames,
        } => song.clips.push(Clip {
            id: ids.mint(),
            part,
            lane,
            take,
            at,
            source_offset_frames,
            length_frames,
            fade_in_frames: 0,
            fade_out_frames: 0,
            gain_centi_db: 0,
            extra: Extra::new(),
        }),
        Op::MoveClip {
            clip: c,
            part,
            lane,
            at,
        } => {
            let c = clip(song, c)?;
            c.part = part;
            c.lane = lane;
            c.at.section = at.section;
            c.at.tick = at.tick;
        }
        Op::TrimClip {
            clip: c,
            at,
            source_offset_frames,
            length_frames,
        } => {
            let c = clip(song, c)?;
            c.at.section = at.section;
            c.at.tick = at.tick;
            c.source_offset_frames = source_offset_frames;
            c.length_frames = length_frames;
            c.fade_in_frames = c.fade_in_frames.min(length_frames);
            c.fade_out_frames = c.fade_out_frames.min(length_frames - c.fade_in_frames);
        }
        Op::SplitClip {
            clip: c,
            length_frames,
            at,
            source_offset_frames,
            fade_frames,
        } => {
            let first = clip(song, c)?;
            let mut second = first.clone();
            let end = first.source_offset_frames + first.length_frames;
            if length_frames > first.length_frames
                || !(first.source_offset_frames..end).contains(&source_offset_frames)
            {
                return Err("a clip can only be split inside it".to_string());
            }
            first.length_frames = length_frames;
            first.fade_out_frames = fade_frames.min(length_frames);
            first.fade_in_frames = first
                .fade_in_frames
                .min(length_frames - first.fade_out_frames);
            second.id = ids.mint();
            second.at = at;
            second.source_offset_frames = source_offset_frames;
            second.length_frames = end - source_offset_frames;
            second.fade_in_frames = fade_frames.min(second.length_frames);
            second.fade_out_frames = second
                .fade_out_frames
                .min(second.length_frames - second.fade_in_frames);
            song.clips.push(second);
        }
        Op::SetClipFades {
            clip: c,
            fade_in_frames,
            fade_out_frames,
        } => {
            let c = clip(song, c)?;
            c.fade_in_frames = fade_in_frames;
            c.fade_out_frames = fade_out_frames;
        }
        Op::SetClipGain { clip: c, centi_db } => clip(song, c)?.gain_centi_db = centi_db,
        Op::RemoveClip { clip: c } => remove(&mut song.clips, |x| x.id == c, "clip")?,

        Op::AddNoteClip {
            part,
            lane,
            at,
            length_ticks,
            notes,
            controls,
        } => {
            check_place(song, part, lane, &at)?;
            song.note_clips.push(NoteClip {
                id: ids.mint(),
                part,
                lane,
                at,
                length_ticks,
                notes,
                controls,
                piece: None,
                extra: Extra::new(),
            });
        }
        Op::MoveNoteClip {
            note_clip: c,
            part,
            lane,
            at,
        } => {
            check_place(song, part, lane, &at)?;
            let c = note_clip(song, c)?;
            c.part = part;
            c.lane = lane;
            c.at.section = at.section;
            c.at.tick = at.tick;
        }
        Op::SetNoteClip {
            note_clip: c,
            length_ticks,
            notes,
            controls,
        } => {
            let c = note_clip(song, c)?;
            c.length_ticks = length_ticks;
            c.notes = notes;
            c.controls = controls;
        }
        Op::SplitNoteClip {
            note_clip: c,
            tick,
            at,
        } => {
            // Its part may be gone, but it stays in that.
            if let Some(id) = at.section {
                section(song, id)?;
            }
            note_clip(song, c)?;
            let id = ids.mint();
            let second = split_notes(note_clip(song, c)?, tick, at, id)?;
            song.note_clips.push(second);
        }
        Op::RemoveNoteClip { note_clip: c } => {
            remove(&mut song.note_clips, |x| x.id == c, "note clip")?;
        }

        Op::AddLine { kind, at, text } => song.lines.push(Line {
            id: ids.mint(),
            kind,
            at,
            text,
            extra: Extra::new(),
        }),
        Op::SetLine { line: l, at, text } => {
            let l = line(song, l)?;
            l.at.section = at.section;
            l.at.tick = at.tick;
            l.text = text;
        }
        Op::RemoveLine { line: l } => remove(&mut song.lines, |x| x.id == l, "line")?,

        Op::AddSnapshot { name, values } => song.mix_snapshots.push(MixSnapshot {
            id: ids.mint(),
            name,
            values,
            extra: Extra::new(),
        }),
        Op::SetSnapshot {
            snapshot: s,
            name,
            values,
        } => {
            let s = snapshot(song, s)?;
            s.name = name;
            s.values = values;
        }
        Op::RemoveSnapshot { snapshot: s } => {
            remove(&mut song.mix_snapshots, |x| x.id == s, "mix snapshot")?;
            song.snapshot_assignments.retain(|a| a.snapshot != s);
        }
        Op::AssignSnapshot {
            arrangement: a,
            section: sec,
            snapshot: snap,
        } => {
            let at = song
                .snapshot_assignments
                .iter()
                .position(|x| x.arrangement == a && x.section == sec);
            match (at, snap) {
                (Some(i), Some(s)) => song.snapshot_assignments[i].snapshot = s,
                (Some(i), None) => {
                    song.snapshot_assignments.remove(i);
                }
                (None, Some(s)) => song.snapshot_assignments.push(SnapshotAssignment {
                    id: ids.mint(),
                    arrangement: a,
                    section: sec,
                    snapshot: s,
                    extra: Extra::new(),
                }),
                (None, None) => {}
            }
        }
        Op::SetAdjustment {
            arrangement: a,
            section: sec,
            target,
            value,
        } => {
            let at = song
                .adjustments
                .iter()
                .position(|x| x.arrangement == a && x.section == sec && x.target.same(&target));
            match (at, value) {
                (Some(i), Some(v)) => song.adjustments[i].value = v,
                (Some(i), None) => {
                    song.adjustments.remove(i);
                }
                (None, Some(value)) => song.adjustments.push(Adjustment {
                    id: ids.mint(),
                    arrangement: a,
                    section: sec,
                    target,
                    value,
                    extra: Extra::new(),
                }),
                (None, None) => {}
            }
        }
        Op::SetCurve {
            arrangement: a,
            section: sec,
            target,
            points,
        } => {
            let at = song
                .curves
                .iter()
                .position(|x| x.arrangement == a && x.section == sec && x.target.same(&target));
            match (at, points.is_empty()) {
                (Some(i), false) => song.curves[i].points = points,
                (Some(i), true) => {
                    song.curves.remove(i);
                }
                (None, false) => song.curves.push(Curve {
                    id: ids.mint(),
                    arrangement: a,
                    section: sec,
                    target,
                    points,
                    extra: Extra::new(),
                }),
                (None, true) => {}
            }
        }
    }
    Ok(())
}
