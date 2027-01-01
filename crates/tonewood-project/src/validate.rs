//! The invariants every stored song satisfies, checked after each edit and on
//! load.

use std::collections::{HashMap, HashSet};

use tonewood_dsp::{MAX_BEND, MAX_BPM, MIN_BPM};

use crate::effects::MAX_EFFECTS;
use crate::model::*;

/// Positions and lengths stay within this, so later arithmetic cannot overflow.
const MAX_TICK: i64 = 1 << 40;
const MAX_FRAMES: u64 = 1 << 48;
const MAX_TEXT: usize = 4096;

type Check = Result<(), String>;

fn ensure(ok: bool, reason: impl FnOnce() -> String) -> Check {
    if ok {
        Ok(())
    } else {
        Err(reason())
    }
}

fn name(what: &str, value: &str) -> Check {
    ensure(!value.trim().is_empty(), || format!("{what} needs a name"))?;
    text(what, value)
}

fn text(what: &str, value: &str) -> Check {
    ensure(value.len() <= MAX_TEXT, || format!("{what} is too long"))
}

fn range(what: &str, value: i64, low: i64, high: i64) -> Check {
    ensure((low..=high).contains(&value), || {
        format!("{what} must be from {low} to {high}, not {value}")
    })
}

fn signature(ts: &TimeSignature) -> Check {
    range("beats per bar", ts.beats.into(), 1, 32)?;
    ensure([1, 2, 4, 8, 16, 32].contains(&ts.unit), || {
        format!("{} is not a beat unit", ts.unit)
    })
}

fn tempo(what: &str, milli_bpm: u32) -> Check {
    let (low, high) = ((MIN_BPM * 1000.0) as i64, (MAX_BPM * 1000.0) as i64);
    range(what, milli_bpm.into(), low, high)
}

/// Bar lines are counted from the section's start and each change before.
/// Errors name the section, as any edit to it or to the song's signature can
/// cause them.
fn section_map(s: &Section, song_signature: &TimeSignature) -> Check {
    let at = |what: &str, tick: i64| format!("section {:?}: the {what} at tick {tick}", s.name);
    let mut previous = None;
    for p in &s.tempo {
        let what = || at("tempo point", p.tick);
        ensure((0..=s.length_ticks).contains(&p.tick), || {
            format!("{} is outside the section; move or remove it first", what())
        })?;
        ensure(previous < Some(p.tick), || {
            format!("{} is out of order or twice there", what())
        })?;
        previous = Some(p.tick);
        tempo("tempo (milli-BPM)", p.milli_bpm)?;
        let bend = i64::from(p.bend.unwrap_or(0));
        range("curve bend", bend, (-MAX_BEND).into(), MAX_BEND.into())?;
    }
    let first = s.time_signature.as_ref().unwrap_or(song_signature);
    let (mut start, mut bar) = (0, first.bar_ticks());
    for c in &s.signatures {
        let what = || at("signature change", c.tick);
        ensure(c.tick > 0 && c.tick < s.length_ticks, || {
            format!(
                "{} is not inside the section; move or remove it first",
                what()
            )
        })?;
        ensure(c.tick > start, || {
            format!("{} is out of order or twice there", what())
        })?;
        ensure((c.tick - start) % bar == 0, || {
            format!(
                "{} would not be on a bar line; move or remove it first",
                what()
            )
        })?;
        let new = TimeSignature::new(c.beats, c.unit);
        signature(&new)?;
        (start, bar) = (c.tick, new.bar_ticks());
    }
    Ok(())
}

/// `Audio/<plain file name>`: no absolute paths, `..`, or nested folders.
pub(crate) fn audio_name(file: &str) -> Option<&str> {
    let name = file.strip_prefix("Audio/")?;
    let plain = !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
        && name.len() <= 255;
    plain.then_some(name)
}

pub(crate) fn validate(song: &Song) -> Check {
    let h = &song.header;
    text("the title", &h.title)?;
    name("the key", &h.key.tonic)?;
    name("the mode", &h.key.mode)?;
    tempo("tempo (milli-BPM)", h.tempo_milli_bpm)?;
    range("capo", h.capo.unwrap_or(0).into(), 0, 24)?;
    signature(&h.time_signature)?;
    if let Some(room) = &h.studio_room {
        name("the studio room", room)?;
    }

    let mut ids = HashSet::new();
    let mut unique = |id: Id| ensure(ids.insert(id), || format!("id {id} is used twice"));

    ensure((MIN_PARTS..=MAX_PARTS).contains(&song.parts.len()), || {
        format!("a song has {MIN_PARTS} to {MAX_PARTS} band parts")
    })?;
    for (_, chain) in song.effect_chains() {
        ensure(chain.len() <= MAX_EFFECTS, || {
            format!("a band part or lane has at most {MAX_EFFECTS} effects")
        })?;
        for e in chain {
            unique(e.id)?;
            name("an effect", &e.kind)?;
            range("effect blend", e.blend.into(), 0, 1000)?;
            e.check()?;
        }
    }
    for (_, i) in song.instruments() {
        name("an instrument", &i.kind)?;
        i.check()?;
    }
    // Lane id to the part holding it.
    let mut lanes = HashMap::new();
    let mut parts = HashSet::new();
    for p in &song.parts {
        unique(p.id)?;
        parts.insert(p.id);
        name("a band part", &p.name)?;
        for badge in [&p.badges.tuning, &p.badges.pickup, &p.badges.mic]
            .into_iter()
            .flatten()
        {
            text("a badge", badge)?;
        }
        range("capo", p.badges.capo.unwrap_or(0).into(), 0, 24)?;
        range("level", p.level_centi_db.into(), -12_000, 1_200)?;
        range("pan", p.pan.into(), -1000, 1000)?;
        range("distance", p.distance.into(), 0, 1000)?;
        // What room is made for is not looked up: see `MakeRoom::key`.
        let mut room = HashSet::new();
        for m in &p.make_room {
            name("the band to make room in", &m.band)?;
            range("make room", m.amount.into(), 0, MAX_MAKE_ROOM.into())?;
            ensure(room.insert((m.key, m.band.as_str())), || {
                format!("{:?} makes room for {} twice", p.name, m.key)
            })?;
        }
        for lane in &p.lanes {
            unique(lane.id)?;
            lanes.insert(lane.id, p.id);
            name("a lane", &lane.name)?;
            range("blend", lane.blend.into(), 0, 1000)?;
            range("pan", lane.pan.unwrap_or(0).into(), -1000, 1000)?;
            let most = i64::from(MAX_LANE_SHIFT);
            range("a lane's shift", lane.shift_frames.into(), -most, most)?;
            if let Some(voice) = &lane.voice {
                name("a voice", voice)?;
            }
        }
    }

    let mut sections = HashSet::new();
    for s in &song.sections {
        unique(s.id)?;
        sections.insert(s.id);
        name("a section", &s.name)?;
        range("section length", s.length_ticks, 1, MAX_TICK)?;
        if let Some(ts) = &s.time_signature {
            signature(ts)?;
        }
        section_map(s, &h.time_signature)?;
    }

    ensure(!song.arrangements.is_empty(), || {
        "a song needs an arrangement".to_string()
    })?;
    let mut orders: HashMap<Id, HashSet<Id>> = HashMap::new();
    let mut used = HashSet::new();
    for a in &song.arrangements {
        unique(a.id)?;
        name("an arrangement", &a.name)?;
        let order = orders.entry(a.id).or_default();
        for &s in &a.order {
            ensure(sections.contains(&s), || format!("no section {s}"))?;
            ensure(order.insert(s), || format!("section {s} is listed twice"))?;
            used.insert(s);
        }
        if let Some(f) = &a.fade_out {
            range("fade end", f.end_ticks_before_end, 0, MAX_TICK)?;
            range(
                "fade start",
                f.start_ticks_before_end,
                f.end_ticks_before_end,
                MAX_TICK,
            )?;
            name("a fade shape", &f.shape)?;
        }
    }
    ensure(used.len() == sections.len(), || {
        "a section is in no arrangement".to_string()
    })?;
    ensure(orders.contains_key(&h.active_arrangement), || {
        "the active arrangement does not exist".to_string()
    })?;

    let position = |p: &Position| -> Check {
        match p.section {
            Some(s) => {
                ensure(sections.contains(&s), || format!("no section {s}"))?;
                // Negative ticks are pickups into the section.
                range("position", p.tick, -MAX_TICK, MAX_TICK)
            }
            None => range("position", p.tick, 0, MAX_TICK),
        }
    };

    let mut takes = HashMap::new();
    let mut files = HashMap::new();
    for t in &song.takes {
        unique(t.id)?;
        takes.insert(t.id, t.frames);
        ensure(audio_name(&t.file).is_some(), || {
            format!("{:?} is not a file in Audio/", t.file)
        })?;
        // Takes made in one go share a file.
        let format = (t.frames, t.sample_rate, t.channels);
        ensure(
            *files.entry(t.file.as_str()).or_insert(format) == format,
            || format!("the takes in {} do not agree on what it is", t.file),
        )?;
        text("a take name", &t.name)?;
        ensure(t.frames <= MAX_FRAMES, || "a take is too long".to_string())?;
        range("sample rate", t.sample_rate.into(), 8_000, 768_000)?;
        range("channels", t.channels.into(), 1, 64)?;
        for home in t.homes() {
            let low = if home.at.section.is_some() {
                -MAX_TICK
            } else {
                0
            };
            range("position", home.at.tick, low, MAX_TICK)?;
            ensure(
                home.source_offset_frames
                    .checked_add(home.length_frames)
                    .is_some_and(|end| end <= t.frames),
                || "a take's place reaches past its end".to_string(),
            )?;
        }
    }

    for c in &song.clips {
        unique(c.id)?;
        ensure(parts.contains(&c.part), || {
            format!("no band part {}", c.part)
        })?;
        if let Some(lane) = c.lane {
            ensure(lanes.get(&lane) == Some(&c.part), || {
                format!("lane {lane} is not in band part {}", c.part)
            })?;
        }
        let frames = *takes
            .get(&c.take)
            .ok_or_else(|| format!("no take {}", c.take))?;
        position(&c.at)?;
        ensure(c.length_frames > 0, || "a clip cannot be empty".to_string())?;
        ensure(
            c.source_offset_frames
                .checked_add(c.length_frames)
                .is_some_and(|end| end <= frames),
            || "a clip reaches past the end of its take".to_string(),
        )?;
        ensure(
            c.fade_in_frames
                .checked_add(c.fade_out_frames)
                .is_some_and(|fades| fades <= c.length_frames),
            || "the fades are longer than the clip".to_string(),
        )?;
        range("clip gain", c.gain_centi_db.into(), -12_000, 4_800)?;
    }

    // What a note clip names is not looked up: see `NoteClip`.
    for c in &song.note_clips {
        unique(c.id)?;
        let low = if c.at.section.is_some() { -MAX_TICK } else { 0 };
        range("position", c.at.tick, low, MAX_TICK)?;
        range("note clip length", c.length_ticks, 1, MAX_TICK)?;
        if let Some(piece) = &c.piece {
            range("place of a piece", piece.tick, 0, MAX_TICK)?;
        }
        for n in &c.notes {
            range("note position", n.tick, 0, MAX_TICK)?;
            range("note length", n.length_ticks, 1, MAX_TICK)?;
            range("key", n.key.into(), 0, 127)?;
            range("velocity", n.velocity.into(), 1, 127)?;
        }
        for x in &c.controls {
            range("controller position", x.tick, 0, MAX_TICK)?;
            range("controller", x.controller.into(), 0, 127)?;
            range("controller value", x.value.into(), 0, 127)?;
        }
        ensure(
            c.controls.windows(2).all(|w| w[0].tick <= w[1].tick),
            || "controller changes are out of order".to_string(),
        )?;
    }

    for l in &song.lines {
        unique(l.id)?;
        ensure(l.kind == "chord" || l.kind == "lyric", || {
            format!("{:?} is neither chord nor lyric", l.kind)
        })?;
        position(&l.at)?;
        text("a line", &l.text)?;
    }

    let target = |t: &Target| -> Check {
        name("a control", &t.control)?;
        match t.owner {
            Some(id) => ensure(parts.contains(&id) || lanes.contains_key(&id), || {
                format!("no band part or lane {id}")
            }),
            None => Ok(()),
        }
    };
    let placed = |arrangement: Id, section: Option<Id>| -> Check {
        let order = orders
            .get(&arrangement)
            .ok_or_else(|| format!("no arrangement {arrangement}"))?;
        match section {
            Some(s) => ensure(order.contains(&s), || {
                format!("section {s} is not in arrangement {arrangement}")
            }),
            None => Ok(()),
        }
    };

    let mut snapshots = HashSet::new();
    for s in &song.mix_snapshots {
        unique(s.id)?;
        snapshots.insert(s.id);
        name("a mix snapshot", &s.name)?;
        for v in &s.values {
            target(&v.target)?;
        }
    }
    let mut assigned = HashSet::new();
    for a in &song.snapshot_assignments {
        unique(a.id)?;
        placed(a.arrangement, Some(a.section))?;
        ensure(snapshots.contains(&a.snapshot), || {
            format!("no mix snapshot {}", a.snapshot)
        })?;
        ensure(assigned.insert((a.arrangement, a.section)), || {
            "a section has two mix snapshots".to_string()
        })?;
    }
    for a in &song.adjustments {
        unique(a.id)?;
        placed(a.arrangement, Some(a.section))?;
        target(&a.target)?;
    }
    for c in &song.curves {
        unique(c.id)?;
        placed(c.arrangement, c.section)?;
        target(&c.target)?;
        ensure(!c.points.is_empty(), || "a curve has no points".to_string())?;
        ensure(c.points.windows(2).all(|w| w[0].tick <= w[1].tick), || {
            "curve points are out of order".to_string()
        })?;
        for p in &c.points {
            let low = if c.section.is_some() { -MAX_TICK } else { 0 };
            range("curve position", p.tick, low, MAX_TICK)?;
        }
    }
    Ok(())
}

/// The largest id in use.
pub(crate) fn max_id(song: &Song) -> Id {
    let mut ids: Vec<Id> = Vec::new();
    ids.extend(song.parts.iter().map(|x| x.id));
    ids.extend(song.parts.iter().flat_map(|p| p.lanes.iter().map(|x| x.id)));
    ids.extend(
        song.effect_chains()
            .flat_map(|(_, c)| c.iter().map(|x| x.id)),
    );
    ids.extend(song.sections.iter().map(|x| x.id));
    ids.extend(song.arrangements.iter().map(|x| x.id));
    ids.extend(song.takes.iter().map(|x| x.id));
    ids.extend(song.clips.iter().map(|x| x.id));
    ids.extend(song.note_clips.iter().map(|x| x.id));
    ids.extend(song.lines.iter().map(|x| x.id));
    ids.extend(song.mix_snapshots.iter().map(|x| x.id));
    ids.extend(song.snapshot_assignments.iter().map(|x| x.id));
    ids.extend(song.adjustments.iter().map(|x| x.id));
    ids.extend(song.curves.iter().map(|x| x.id));
    ids.into_iter().max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_paths_stay_inside_the_pool() {
        assert_eq!(audio_name("Audio/Take 1.wav"), Some("Take 1.wav"));
        for bad in [
            "",
            "Audio",
            "Audio/",
            "Audio/..",
            "Audio/../x.wav",
            "Audio/a/b.wav",
            "Audio/a\\b.wav",
            "Audio/.hidden.wav",
            "Audio/a\0.wav",
            "/etc/passwd",
            "../Audio/x.wav",
            "audio/x.wav",
        ] {
            assert_eq!(audio_name(bad), None, "{bad:?}");
        }
    }
}
