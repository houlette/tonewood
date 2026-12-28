//! Section tempo and signatures in the song file, and the timeline built from
//! them.

mod common;

use std::fs;
use std::path::PathBuf;

use common::*;
use serde_json::Value;
use tonewood_dsp::SampleRate;
use tonewood_project::model::{SignatureChange, TempoPoint};
use tonewood_project::{Op, Position, Project, ProjectError, Song, Timeline, PPQ};

const BAR: i64 = 4 * PPQ;

fn point(tick: i64, milli_bpm: u32, bend: Option<i32>) -> TempoPoint {
    TempoPoint::new(tick, milli_bpm, bend)
}

fn set_tempo(section: u64, points: &[TempoPoint]) -> Op {
    Op::SetSectionTempo {
        section,
        points: points.to_vec(),
    }
}

fn set_signatures(section: u64, changes: &[SignatureChange]) -> Op {
    Op::SetSectionSignatures {
        section,
        changes: changes.to_vec(),
    }
}

fn timeline(song: &Song) -> Timeline {
    Timeline::new(song, song.header.active_arrangement, SampleRate::Hz48000).expect("timeline")
}

/// The verse gets a ritardando to its end and a 2/4 bar, the chorus a lift.
fn shape(p: &mut Project, verse: u64, chorus: u64) {
    p.apply(
        "shape",
        &[
            set_tempo(
                verse,
                &[
                    point(6 * BAR, 120_000, Some(-500)),
                    point(8 * BAR, 90_000, None),
                ],
            ),
            set_signatures(
                verse,
                &[
                    SignatureChange::new(2 * BAR, 2, 4),
                    SignatureChange::new(2 * BAR + 2 * PPQ, 4, 4),
                ],
            ),
            // A bend on the last point goes nowhere.
            set_tempo(chorus, &[point(0, 132_000, Some(0))]),
        ],
    )
    .expect("shape");
}

#[test]
fn a_timeline_places_sections_bars_and_positions() {
    let t = Temp::new("timeline");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    shape(&mut p, ids.verse, ids.chorus);
    let line = timeline(p.song());
    let starts: Vec<_> = line.sections().iter().map(|s| s.start_tick).collect();
    assert_eq!(starts, [0, 8 * BAR, 16 * BAR]);
    assert_eq!(line.section_starts(), starts);
    assert_eq!(line.end_tick(), 17 * BAR);
    let map = line.map();
    // Before the verse's first point its tempo applies, and it arrives at the
    // end of the section.
    assert_eq!(map.bpm_at(0), 120.0);
    assert!(map.bpm_at(8 * BAR - 1) < 90.1);
    assert_eq!(map.bpm_at(8 * BAR), 132.0);
    assert_eq!(map.bpm_at(12 * BAR), 132.0);
    // The turnaround has no points: the song tempo, not the chorus's.
    assert_eq!(map.bpm_at(16 * BAR - 1), 132.0);
    assert_eq!(map.bpm_at(16 * BAR), 120.0);
    // The 2/4 bar sits mid-section; later bars stay on their lines.
    let bar = |tick| (map.beat_at(tick).bar, map.beat_at(tick).beat);
    assert_eq!(bar(2 * BAR), (3, 1));
    assert_eq!(bar(2 * BAR + 2 * PPQ), (4, 1));
    // The verse's last bar is half a bar, and the chorus starts a new one.
    assert_eq!(bar(8 * BAR - 1), (9, 2));
    assert_eq!(bar(8 * BAR), (10, 1));
    assert_eq!(map.beat_at(16 * BAR).beats, 2);

    let at = |pos: Position| line.tick_of(&pos);
    assert_eq!(
        at(Position::in_section(ids.chorus, -PPQ)),
        Some(8 * BAR - PPQ)
    );
    assert_eq!(at(Position::in_song(5)), Some(5));
    assert_eq!(at(Position::in_section(ids.verse, -PPQ)), Some(-PPQ));
    assert_eq!(at(Position::in_section(9999, 0)), None);

    // Reordering takes each section's tempo with it.
    p.apply(
        "move",
        &[Op::MoveSection {
            arrangement: ids.arrangement,
            section: ids.chorus,
            to_index: 0,
        }],
    )
    .expect("move");
    let moved = timeline(p.song());
    assert_eq!(moved.map().bpm_at(0), 132.0);
    assert_eq!(moved.map().bpm_at(8 * BAR), 120.0);
    assert!(Timeline::new(p.song(), 9999, SampleRate::Hz48000).is_err());

    // No sections: the song's tempo throughout.
    let empty = Temp::new("empty_timeline");
    let q = Project::create(empty.song(), "y").expect("create");
    assert_eq!(timeline(q.song()).map().sample_of(BAR), 96_000);
}

#[test]
fn tempo_and_signatures_are_copied_undone_and_reopened() {
    let t = Temp::new("tempo_undo");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let plain = p.song().clone();
    shape(&mut p, ids.verse, ids.chorus);
    let copy = one(
        &mut p,
        Op::DuplicateSection {
            arrangement: ids.arrangement,
            section: ids.verse,
        },
    );
    let section = |p: &Project, id| p.song().section(id).expect("section").clone();
    assert_eq!(section(&p, copy).tempo, section(&p, ids.verse).tempo);
    assert_eq!(section(&p, copy).signatures.len(), 2);
    // The copy is edited on its own.
    p.apply("copy", &[set_tempo(copy, &[])]).expect("clear");
    assert_eq!(section(&p, ids.verse).tempo.len(), 2);
    let end = p.song().clone();
    p.flush(WAIT).expect("saved");
    drop(p);

    // From the journal alone, then from project.json.
    let mut p = Project::open(t.song()).expect("reopen");
    assert_eq!(p.song(), &end);
    p.close(WAIT).expect("close");
    p = Project::open(t.song()).expect("reopen");
    assert_eq!(p.song(), &end);
    for _ in 0..3 {
        p.undo().expect("undo").expect("a step");
    }
    assert_eq!(p.song(), &plain);
    drop(p);
    let mut p = Project::open(t.song()).expect("reopen");
    while p.redo().expect("redo").is_some() {}
    assert_eq!(p.song(), &end);
}

#[test]
fn edits_that_would_strand_a_point_are_refused() {
    let t = Temp::new("tempo_refuse");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    shape(&mut p, ids.verse, ids.chorus);
    let v = ids.verse;
    let before = p.document().clone();
    let change = SignatureChange::new;
    let refused = [
        (set_tempo(v, &[point(-1, 100_000, None)]), "outside"),
        (
            set_tempo(v, &[point(8 * BAR + 1, 100_000, None)]),
            "outside",
        ),
        (
            set_tempo(v, &[point(5, 100_000, None), point(5, 90_000, None)]),
            "out of order",
        ),
        (
            set_tempo(v, &[point(9, 100_000, None), point(5, 90_000, None)]),
            "out of order",
        ),
        (set_tempo(v, &[point(0, 19_999, None)]), "tempo"),
        (set_tempo(v, &[point(0, 400_001, None)]), "tempo"),
        (set_tempo(v, &[point(0, 100_000, Some(1001))]), "bend"),
        (set_signatures(v, &[change(0, 2, 4)]), "not inside"),
        (set_signatures(v, &[change(8 * BAR, 2, 4)]), "not inside"),
        (set_signatures(v, &[change(BAR + 1, 2, 4)]), "bar line"),
        (
            set_signatures(v, &[change(BAR, 2, 4), change(BAR, 3, 4)]),
            "out of order",
        ),
        // On a line of 4/4 but not of the 3/4 before it.
        (
            set_signatures(v, &[change(BAR, 3, 4), change(2 * BAR, 4, 4)]),
            "bar line",
        ),
        (set_signatures(v, &[change(BAR, 4, 3)]), "beat unit"),
        // Shortening past the ritardando's end, or past a signature change.
        (
            Op::SetSectionLength {
                section: v,
                length_ticks: 8 * BAR - 1,
            },
            "outside",
        ),
        // The changes are no longer on bar lines of the new signature.
        (
            Op::SetSectionTimeSignature {
                section: v,
                time_signature: Some((3, 4)),
            },
            "bar line",
        ),
        (Op::SetTimeSignature { beats: 7, unit: 8 }, "bar line"),
        (set_tempo(9999, &[]), "no section"),
    ];
    for (op, reason) in refused {
        match p.apply("bad", std::slice::from_ref(&op)) {
            Err(ProjectError::Invalid(why)) => assert!(why.contains(reason), "{op:?}: {why}"),
            other => panic!("{op:?}: {other:?}"),
        }
        assert_eq!(p.document(), &before, "{op:?}");
    }
    // Once the points are out of the way, the same shortening works.
    let shorter = Op::SetSectionLength {
        section: v,
        length_ticks: 4 * BAR,
    };
    p.apply("shorter", &[set_tempo(v, &[]), shorter])
        .expect("after clearing");
}

#[test]
fn new_fields_are_optional_and_keep_what_they_do_not_know() {
    let t = Temp::new("tempo_format");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v1.songproj");
    copy_tree(&fixture, &t.song());
    let path = t.song().join("project.json");
    Project::open(t.song())
        .expect("open")
        .close(WAIT)
        .expect("close");
    let plain = fs::read_to_string(&path).expect("read");
    assert!(!plain.contains("\"tempo\"") && !plain.contains("\"signatures\""));

    let mut p = Project::open(t.song()).expect("open");
    let verse = p.song().sections[0].id;
    p.apply(
        "shape",
        &[
            set_tempo(
                verse,
                &[point(0, 100_000, None), point(BAR, 90_000, Some(0))],
            ),
            set_signatures(verse, &[SignatureChange::new(BAR, 6, 4)]),
        ],
    )
    .expect("shape");
    p.close(WAIT).expect("close");

    let mut json: Value = serde_json::from_slice(&fs::read(&path).expect("read")).expect("json");
    let section = &mut json["song"]["sections"][0];
    assert_eq!(
        section["tempo"][0],
        serde_json::json!({"tick": 0, "milli_bpm": 100_000})
    );
    section["tempo"][1]["x_new"] = 1.into();
    section["signatures"][0]["x_new"] = 2.into();
    fs::write(&path, serde_json::to_vec(&json).expect("encode")).expect("write");

    let mut p = Project::open(t.song()).expect("open");
    // Replacing the lists keeps the unknown fields of points still there.
    p.apply(
        "again",
        &[
            set_tempo(verse, &[point(BAR, 80_000, None)]),
            set_signatures(verse, &[SignatureChange::new(BAR, 2, 4)]),
        ],
    )
    .expect("again");
    let section = p.song().section(verse).expect("verse");
    assert_eq!(section.tempo[0].extra["x_new"], 1);
    assert_eq!(section.signatures[0].extra["x_new"], 2);
}
