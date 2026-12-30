//! Notes and instruments in the song: editing, limits, undo, and what other
//! versions leave behind.

mod common;

use std::fs;

use common::*;
use serde_json::{json, Value};
use tonewood_project::effects::Settings;
use tonewood_project::model::{ControlChange, Note, SUSTAIN_PEDAL};
use tonewood_project::{Id, InstrumentKind, Op, Position, Project, PPQ};

fn set(pairs: &[(&str, Value)]) -> Settings {
    let pairs = pairs.iter();
    pairs.map(|(k, v)| (k.to_string(), v.clone())).collect()
}

fn instrument(owner: Id, kind: InstrumentKind, settings: Settings) -> Op {
    Op::SetInstrument {
        owner,
        kind,
        preset: None,
        settings,
    }
}

fn notes(part: Id, lane: Option<Id>, at: Position) -> Op {
    Op::AddNoteClip {
        part,
        lane,
        at,
        length_ticks: 4 * PPQ,
        notes: vec![
            Note::new(PPQ, PPQ / 2, 64, 80),
            Note::new(0, 2 * PPQ, 60, 100),
        ],
        controls: vec![
            ControlChange::new(0, SUSTAIN_PEDAL, 127),
            ControlChange::new(PPQ, SUSTAIN_PEDAL, 0),
        ],
    }
}

fn read(t: &Temp) -> Value {
    let bytes = fs::read(t.song().join("project.json")).expect("read");
    serde_json::from_slice(&bytes).expect("json")
}

#[test]
fn a_song_without_notes_does_not_mention_them() {
    let t = Temp::new("notes-none");
    let mut p = Project::create(t.song(), "x").expect("create");
    fill(&mut p, &t.0);
    let vocals = p.song().parts[0].id;
    let before = p.song().clone();
    let clip = one(&mut p, notes(vocals, None, Position::in_song(0)));
    p.apply(
        "In and out",
        &[
            instrument(vocals, InstrumentKind::Synth, set(&[])),
            Op::RemoveInstrument { owner: vocals },
            Op::RemoveNoteClip { note_clip: clip },
        ],
    )
    .expect("apply");
    assert_eq!(p.song(), &before);
    p.close(WAIT).expect("close");
    let text = fs::read_to_string(t.song().join("project.json")).expect("read");
    assert!(!text.contains("note_clips") && !text.contains("instrument"));
    assert!(text.contains("\"format_version\": 1"));
}

#[test]
fn notes_and_instruments_are_edited_saved_and_undone() {
    let t = Temp::new("notes-edit");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let start = p.song().clone();
    let steps = p.undo_steps();
    let reed = set(&[("model", json!("reed"))]);
    p.apply(
        "Instruments",
        &[
            instrument(ids.lead, InstrumentKind::ElectricPiano, reed),
            Op::SetInstrument {
                owner: ids.vocals,
                kind: InstrumentKind::Synth,
                preset: Some("pad".into()),
                settings: set(&[("width", json!(100))]),
            },
            Op::ChangeInstrument {
                owner: ids.lead,
                settings: set(&[("bark", json!(900))]),
            },
        ],
    )
    .expect("instruments");
    let in_verse = Position::in_section(ids.verse, -PPQ);
    let clip = one(&mut p, notes(ids.vocals, Some(ids.lead), in_verse));
    p.apply(
        "Edit",
        &[
            Op::MoveNoteClip {
                note_clip: clip,
                part: ids.vocals,
                lane: None,
                at: Position::in_section(ids.chorus, 5),
            },
            Op::SetNoteClip {
                note_clip: clip,
                length_ticks: 7,
                notes: vec![Note::new(3, 1, 127, 127)],
                controls: Vec::new(),
            },
        ],
    )
    .expect("edit");

    let piano = p.song().instrument(ids.lead).expect("piano");
    // Everything is written out, so a later default cannot change the song.
    let all = InstrumentKind::ElectricPiano.params();
    assert_eq!(piano.settings.len(), all.len());
    assert_eq!(piano.settings["bark"], 900);
    assert_eq!(piano.settings["pan"], false, "as a reed starts");
    let pad = p.song().instrument(ids.vocals).expect("pad");
    assert_eq!(pad.settings["unison_voices"], 3, "from the preset");
    assert_eq!(pad.settings["width"], 100, "given, so over the preset");
    let moved = p.song().note_clip(clip).expect("clip");
    assert_eq!((moved.lane, moved.length_ticks), (None, 7));
    assert_eq!(moved.at.section, Some(ids.chorus));

    let end = p.song().clone();
    p.close(WAIT).expect("close");
    let mut p = Project::open(t.song()).expect("open");
    assert_eq!(p.song(), &end);
    for _ in steps..p.undo_steps() {
        p.undo().expect("undo").expect("step");
    }
    assert_eq!(p.song(), &start);
    while p.redo().expect("redo").is_some() {}
    assert_eq!(p.song(), &end);
}

#[test]
fn notes_go_with_their_section_and_hold_their_part() {
    let t = Temp::new("notes-owner");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let banjo = one(
        &mut p,
        Op::AddPart {
            name: "Banjo".into(),
        },
    );
    let lane = one(
        &mut p,
        Op::AddLane {
            part: banjo,
            name: "L".into(),
        },
    );
    let clip = one(
        &mut p,
        notes(banjo, Some(lane), Position::in_section(ids.verse, 0)),
    );
    p.apply("Lane", &[Op::RemoveLane { lane }])
        .expect_err("its notes are there");
    p.apply("Part", &[Op::RemovePart { part: banjo }])
        .expect_err("its notes are there");
    let arrangement = ids.arrangement;
    let section = ids.verse;
    let copy = p
        .apply(
            "Twice",
            &[Op::DuplicateSection {
                arrangement,
                section,
            }],
        )
        .expect("duplicate")
        .created[0];
    let there = |p: &Project| -> Vec<Option<Id>> {
        let clips = p.song().note_clips.iter();
        clips.map(|c| c.at.section).collect()
    };
    assert_eq!(there(&p), [Some(ids.verse), Some(copy)]);
    assert_ne!(p.song().note_clips[1].id, clip);
    p.apply(
        "Delete",
        &[Op::DeleteSection {
            arrangement,
            section,
        }],
    )
    .expect("delete");
    assert_eq!(there(&p), [Some(copy)]);
}

#[test]
fn what_makes_no_sense_is_refused() {
    let t = Temp::new("notes-bad");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let bass = p.song().parts[4].id;
    one_ok(&mut p, instrument(bass, InstrumentKind::Organ, set(&[])));
    let clip = one(&mut p, notes(bass, None, Position::in_song(0)));
    let before = p.document().clone();
    let change = |settings| Op::ChangeInstrument {
        owner: bass,
        settings,
    };
    let with = |note: Note, controls: &[ControlChange]| Op::SetNoteClip {
        note_clip: clip,
        length_ticks: PPQ,
        notes: vec![note],
        controls: controls.to_vec(),
    };
    let good = Note::new(0, 1, 60, 90);
    let at = Position::in_song;
    for op in [
        instrument(999, InstrumentKind::Synth, set(&[])),
        instrument(bass, InstrumentKind::Organ, set(&[("bark", json!(1))])),
        Op::SetInstrument {
            owner: bass,
            kind: InstrumentKind::Synth,
            preset: Some("tuba".into()),
            settings: set(&[]),
        },
        change(set(&[("upper", json!("88800000"))])),
        change(set(&[("upper", json!(888))])),
        change(set(&[("drive", json!(1001))])),
        change(set(&[("vibrato", json!("c4"))])),
        Op::ChangeInstrument {
            owner: ids.vocals,
            settings: set(&[]),
        },
        Op::RemoveInstrument { owner: ids.vocals },
        notes(999, None, at(0)),
        notes(bass, Some(ids.lead), at(0)),
        notes(bass, None, at(-1)),
        notes(bass, None, Position::in_section(999, 0)),
        with(Note::new(-1, 1, 60, 90), &[]),
        with(Note::new(0, 0, 60, 90), &[]),
        with(Note::new(0, 1, 128, 90), &[]),
        with(Note::new(0, 1, 60, 0), &[]),
        with(Note::new(0, 1, 60, 128), &[]),
        with(good.clone(), &[ControlChange::new(0, 128, 0)]),
        with(good.clone(), &[ControlChange::new(0, 64, 128)]),
        with(good.clone(), &[ControlChange::new(-1, 64, 1)]),
        with(good, &[5, 4].map(|tick| ControlChange::new(tick, 64, 1))),
        Op::RemoveNoteClip { note_clip: 999 },
    ] {
        p.apply("Bad", std::slice::from_ref(&op))
            .expect_err(&format!("{op:?}"));
        assert_eq!(p.document(), &before);
    }
}

fn one_ok(p: &mut Project, op: Op) {
    p.apply("op", &[op]).expect("apply");
}

/// The app sends operations as JSON.
#[test]
fn operations_are_read_from_json() {
    let op: Op = serde_json::from_value(json!({"set_instrument": {
        "owner": 1, "kind": "organ", "settings": {"upper": "888800000"}
    }}))
    .expect("set");
    let bars = set(&[("upper", json!("888800000"))]);
    assert_eq!(op, instrument(1, InstrumentKind::Organ, bars));
    let op: Op = serde_json::from_value(json!({"add_note_clip": {
        "part": 2, "at": {"tick": 0}, "length_ticks": 960,
        "notes": [{"tick": 0, "length_ticks": 480, "key": 60, "velocity": 90}]
    }}))
    .expect("add");
    let expected = Op::AddNoteClip {
        part: 2,
        lane: None,
        at: Position::in_song(0),
        length_ticks: 960,
        notes: vec![Note::new(0, 480, 60, 90)],
        controls: Vec::new(),
    };
    assert_eq!(op, expected);
    let unknown = json!({"set_instrument": {"owner": 1, "kind": "kazoo"}});
    serde_json::from_value::<Op>(unknown).expect_err("no such instrument");
}

/// One without notes removes parts and sections from under them; a newer one
/// has more kinds and fields.
#[test]
fn what_other_versions_leave_is_opened_and_kept() {
    let t = Temp::new("notes-other");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    p.apply(
        "Notes",
        &[
            instrument(ids.vocals, InstrumentKind::Organ, set(&[])),
            notes(
                ids.vocals,
                Some(ids.lead),
                Position::in_section(ids.verse, 0),
            ),
            notes(ids.vocals, None, Position::in_song(0)),
        ],
    )
    .expect("notes");
    p.close(WAIT).expect("close");
    let mut song = read(&t);
    let clips = &mut song["song"]["note_clips"];
    clips[0]["part"] = json!(9_000);
    clips[0]["lane"] = json!(9_001);
    clips[0]["at"]["section"] = json!(9_002);
    clips[1]["notes"][0]["chance"] = json!(500);
    clips[1]["loop"] = json!({"every": 960});
    let lane = &mut song["song"]["parts"][0]["lanes"][0];
    lane["instrument"] = json!({"kind": "kazoo", "settings": {"buzz": 1.5}});
    song["song"]["parts"][0]["instrument"]["settings"]["vibrato"] = json!("c4");
    let kept = song["song"].clone();
    fs::remove_dir_all(t.song().join("journal")).expect("journal");
    fs::write(t.song().join("project.json"), song.to_string()).expect("write");

    let mut p = Project::open(t.song()).expect("open");
    let organ = p.song().instrument(ids.vocals).expect("organ");
    assert_eq!(organ.unknown_settings(), ["vibrato = \"c4\""]);
    assert!(organ.sound().is_some());
    let kazoo = p.song().instrument(ids.lead).expect("kazoo");
    assert_eq!(kazoo.known_kind(), Err("kazoo"));
    assert_eq!(kazoo.sound(), None);
    let change = Op::ChangeInstrument {
        owner: ids.lead,
        settings: set(&[]),
    };
    p.apply("Change", &[change]).expect_err("not known");
    one_ok(&mut p, Op::SetTitle("y".into()));
    p.close(WAIT).expect("close");
    let now = read(&t)["song"].clone();
    assert_eq!(now["note_clips"], kept["note_clips"]);
    assert_eq!(now["parts"], kept["parts"]);
}
