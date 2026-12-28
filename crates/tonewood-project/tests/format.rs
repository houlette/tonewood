//! The file format: unknown fields survive, and songs written by version 1
//! keep opening.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use common::*;
use serde_json::{json, Value};
use tonewood_dsp::{ClearBand, StudioRoom};
use tonewood_project::model::FadeOut;
use tonewood_project::{Op, Position, Project, PPQ};

/// Gives every object a field this version does not know.
fn mark(value: &mut Value, next: &mut u32) {
    match value {
        Value::Object(map) => {
            map.values_mut().for_each(|v| mark(v, next));
            *next += 1;
            let extra = json!({
                "mark": *next,
                "nested": {"list": [1, -2, 0.1, 1e300, null, u64::MAX], "text": "\u{e9}"}
            });
            map.insert(format!("x_future_{next}"), extra);
        }
        Value::Array(list) => list.iter_mut().for_each(|v| mark(v, next)),
        _ => {}
    }
}

/// Every unknown field found, as "name=value".
fn marks(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if k.starts_with("x_future_") {
                    out.insert(format!("{k}={v}"));
                } else {
                    marks(v, out);
                }
            }
        }
        Value::Array(list) => list.iter().for_each(|v| marks(v, out)),
        _ => {}
    }
}

fn found(path: &std::path::Path) -> BTreeSet<String> {
    let value = serde_json::from_slice(&fs::read(path).expect("read")).expect("json");
    let mut out = BTreeSet::new();
    marks(&value, &mut out);
    out
}

#[test]
fn unknown_fields_at_every_level_survive_load_edit_and_save() {
    let t = Temp::new("unknown");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    p.close(WAIT).expect("close");

    let path = t.song().join("project.json");
    let mut json: Value = serde_json::from_slice(&fs::read(&path).expect("read")).expect("json");
    let mut count = 0;
    mark(&mut json, &mut count);
    assert!(count >= 30, "only {count} objects");
    fs::write(&path, serde_json::to_vec(&json).expect("encode")).expect("write");
    let original = found(&path);
    assert_eq!(original.len(), count as usize);

    let mut p = Project::open(t.song()).expect("open");
    let song = p.song().clone();
    let (a, v) = (ids.arrangement, ids.verse);
    let turnaround = song.sections[2].id;
    let adjustment = &song.adjustments[0];
    let curve = &song.curves[0];
    let snapshot = &song.mix_snapshots[0];
    let edits = [
        Op::SetTitle("new".into()),
        Op::SetKey {
            tonic: "A".into(),
            mode: "minor".into(),
        },
        Op::SetTimeSignature { beats: 3, unit: 4 },
        Op::SetStudioRoom(StudioRoom::Plate),
        Op::SetSectionTimeSignature {
            section: turnaround,
            time_signature: Some((6, 4)),
        },
        Op::RenameSection {
            section: v,
            name: "V".into(),
        },
        Op::RenameArrangement {
            arrangement: a,
            name: "Main".into(),
        },
        Op::SetFadeOut {
            arrangement: a,
            fade_out: Some(FadeOut {
                start_ticks_before_end: PPQ,
                end_ticks_before_end: 0,
                shape: "linear".into(),
                extra: Default::default(),
            }),
        },
        Op::SetBadges {
            part: ids.vocals,
            tuning: None,
            capo: Some(3),
            pickup: None,
            mic: None,
        },
        Op::SetLevel {
            part: ids.vocals,
            centi_db: -10,
        },
        Op::RenameLane {
            lane: ids.lead,
            name: "Double".into(),
        },
        Op::RenameTake {
            take: ids.take,
            name: "best".into(),
        },
        Op::MoveClip {
            clip: ids.clip,
            part: ids.vocals,
            lane: None,
            at: Position::in_song(0),
        },
        Op::SetLine {
            line: song.lines[0].id,
            at: Position::in_section(v, 1),
            text: "D".into(),
        },
        Op::SetAdjustment {
            arrangement: a,
            section: v,
            target: adjustment.target.clone(),
            value: Some(-1),
        },
        Op::SetCurve {
            arrangement: a,
            section: curve.section,
            target: curve.target.clone(),
            points: curve.points.clone(),
        },
        Op::SetSnapshot {
            snapshot: snapshot.id,
            name: "Wider".into(),
            values: snapshot.values.clone(),
        },
    ];
    p.apply("everything", &edits).expect("edits");
    p.checkpoint(WAIT).expect("save");
    assert_eq!(found(&path), original, "after editing");

    p.undo().expect("undo");
    assert_eq!(p.song(), &song, "undo restores unknown fields too");
    p.redo().expect("redo");
    // Copies carry them along.
    p.apply(
        "copy",
        &[Op::DuplicateSection {
            arrangement: a,
            section: v,
        }],
    )
    .expect("copy");
    drop(p);
    Project::open(t.song()).expect("reopen");
    assert_eq!(found(&path), original);
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Writes the fixture. Only for a deliberate new format version: the point of
/// the checked-in files is that they are old.
#[test]
#[ignore = "rewrites the checked-in fixture"]
fn write_the_golden_fixture() {
    let t = Temp::new("golden");
    let mut p = Project::create(t.song(), "Golden").expect("create");
    let ids = fill(&mut p, &t.0);
    p.checkpoint(WAIT).expect("checkpoint");
    // Left in the journal only: an edit, a drag and an undo.
    p.apply("Tempo changed", &[Op::SetTempo { milli_bpm: 92_500 }])
        .expect("tempo");
    for db in [-100, -200] {
        let level = Op::SetLevel {
            part: ids.vocals,
            centi_db: db,
        };
        p.drag("fader", "Vocals level changed", &[level])
            .expect("drag");
    }
    p.end_drag();
    p.apply("Title changed", &[Op::SetTitle("Undone".into())])
        .expect("title");
    p.undo().expect("undo");
    p.flush(WAIT).expect("saved");

    let out = fixtures().join("v1.songproj");
    copy_tree(&t.song(), &out);
    fs::remove_file(out.join(".lock")).expect("lock");
    let song = serde_json::to_string_pretty(p.song()).expect("json");
    fs::write(fixtures().join("v1-recovered.json"), song + "\n").expect("write");
}

#[test]
fn the_version_1_fixture_opens_with_its_journal_and_history() {
    let t = Temp::new("fixture");
    copy_tree(&fixtures().join("v1.songproj"), &t.song());
    let expected: Value =
        serde_json::from_slice(&fs::read(fixtures().join("v1-recovered.json")).expect("expected"))
            .expect("json");

    let mut p = Project::open(t.song()).expect("open");
    assert!(p.report().problems.is_empty(), "{:?}", p.report());
    assert!(p.report().missing_audio.is_empty());
    assert_eq!(p.report().recovered_edits, 5);
    assert_eq!(serde_json::to_value(p.song()).expect("json"), expected);
    assert_eq!(p.redo_label(), Some("Title changed"));
    assert_eq!(p.undo_label(), Some("Vocals level changed"));
    p.undo().expect("undo").expect("drag");
    assert_eq!(p.song().parts[0].level_centi_db, 0);
    p.undo().expect("undo").expect("tempo");
    assert_eq!(p.song().header.tempo_milli_bpm, 120_000);
    while p.undo().expect("undo").is_some() {}
    assert!(p.song().sections.is_empty());
    while p.redo().expect("redo").is_some() {}
    assert_eq!(p.song().header.title, "Undone");
}

#[test]
fn the_studio_room_is_stored_by_name_and_an_unknown_one_is_kept() {
    let t = Temp::new("room");
    let mut p = Project::create(t.song(), "x").expect("create");
    assert_eq!(p.song().studio_room(), Ok(StudioRoom::Barn));
    p.apply("Room", &[Op::SetStudioRoom(StudioRoom::Booth)])
        .expect("room");
    assert_eq!(p.song().studio_room(), Ok(StudioRoom::Booth));
    p.undo().expect("undo").expect("room");
    assert_eq!(p.song().header.studio_room, None);
    p.redo().expect("redo").expect("room");
    p.close(WAIT).expect("close");

    let path = t.song().join("project.json");
    let text = fs::read_to_string(&path).expect("read");
    assert!(text.contains(r#""studio_room": "booth""#), "{text}");
    fs::remove_dir_all(t.song().join("journal")).expect("journal");
    fs::write(&path, text.replace("booth", "cathedral")).expect("write");
    let mut p = Project::open(t.song()).expect("open");
    assert_eq!(p.song().studio_room(), Err("cathedral"));
    p.apply("Title", &[Op::SetTitle("y".into())])
        .expect("title");
    p.close(WAIT).expect("close");
    let text = fs::read_to_string(&path).expect("read");
    assert!(text.contains(r#""studio_room": "cathedral""#), "{text}");
}

#[test]
fn saving_the_version_1_fixture_does_not_reshape_it() {
    let t = Temp::new("stable");
    copy_tree(&fixtures().join("v1.songproj"), &t.song());
    fs::remove_dir_all(t.song().join("journal")).expect("journal");
    let path = t.song().join("project.json");
    let before = fs::read_to_string(&path).expect("read");
    Project::open(t.song())
        .expect("open")
        .close(WAIT)
        .expect("close");
    assert_eq!(fs::read_to_string(&path).expect("read"), before);
}

#[test]
fn making_room_is_stored_by_band_name_and_outlives_what_it_was_for() {
    let t = Temp::new("make-room");
    let mut p = Project::create(t.song(), "x").expect("create");
    let [vocals, guitars, drums] = [0, 1, 5].map(|i| p.song().parts[i].id);
    let add = Op::AddLane {
        part: vocals,
        name: "Lead".into(),
    };
    let lead = p.apply("Lane", &[add]).expect("lane").created[0];
    let room = |part, key, band, amount| Op::SetMakeRoom {
        part,
        key,
        band,
        amount,
    };
    for (part, key, amount) in [
        (guitars, lead, 601),
        (guitars, lead, -1),
        (guitars, 999, 100),
        (guitars, guitars, 100),
        (vocals, lead, 100),
    ] {
        p.apply("Bad", &[room(part, key, ClearBand::Vocal, Some(amount))])
            .expect_err("refused");
    }
    p.apply("Room", &[room(guitars, lead, ClearBand::Vocal, Some(350))])
        .expect("room");
    p.apply("More", &[room(guitars, lead, ClearBand::Vocal, Some(600))])
        .expect("changed in place");
    p.apply("Kick", &[room(guitars, drums, ClearBand::Kick, Some(200))])
        .expect("kick");
    let amounts = |p: &Project| -> Vec<i32> {
        let list = &p.song().parts[1].make_room;
        list.iter().map(|m| m.amount).collect()
    };
    assert_eq!(amounts(&p), [600, 200]);
    p.apply("Off", &[room(guitars, drums, ClearBand::Kick, None)])
        .expect("off");
    assert_eq!(amounts(&p), [600]);

    // Removing the lane takes the entry along, and undo brings it back.
    p.apply("Remove", &[Op::RemoveLane { lane: lead }])
        .expect("remove");
    assert!(amounts(&p).is_empty());
    p.undo().expect("undo").expect("lane");
    assert_eq!(amounts(&p), [600]);
    p.close(WAIT).expect("close");

    // An older version removes the lane and leaves the entry; a newer one has
    // bands of its own. Both open, and are kept.
    let path = t.song().join("project.json");
    let mut json: Value = serde_json::from_slice(&fs::read(&path).expect("read")).expect("json");
    let parts = &mut json["song"]["parts"];
    let want = json!([{ "for": lead, "band": "vocal", "amount": 600 }]);
    assert_eq!(parts[1]["make_room"], want);
    parts[0]["lanes"] = json!([]);
    parts[1]["make_room"][0]["band"] = json!("cymbals");
    parts[1]["make_room"][0]["later"] = json!(1);
    let kept = parts[1]["make_room"].clone();
    fs::remove_dir_all(t.song().join("journal")).expect("journal");
    fs::write(&path, json.to_string()).expect("write");
    let mut p = Project::open(t.song()).expect("open");
    assert_eq!(p.song().parts[1].make_room[0].known_band(), Err("cymbals"));
    p.apply("Title", &[Op::SetTitle("y".into())])
        .expect("title");
    p.close(WAIT).expect("close");
    let json: Value = serde_json::from_slice(&fs::read(&path).expect("read")).expect("json");
    assert_eq!(json["song"]["parts"][1]["make_room"], kept);
}
