//! The edit API: what operations do, refuse and group.

mod common;

use common::*;
use tonewood_project::{Op, Position, Project, ProjectError, SaveStatus, PPQ};

#[test]
fn a_new_song_has_the_six_parts_and_one_arrangement() {
    let t = Temp::new("new");
    let mut p = Project::create(t.song(), "River").expect("create");
    assert_eq!(p.status(), SaveStatus::Saved);
    let names: Vec<_> = p.song().parts.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, tonewood_project::model::DEFAULT_PARTS);
    assert_eq!(p.song().arrangements.len(), 1);
    assert!(t.song().join("Audio").is_dir());
    // Six to eight parts.
    for name in ["Banjo", "Fiddle"] {
        p.apply("Part added", &[Op::AddPart { name: name.into() }])
            .expect("seventh and eighth");
    }
    let ninth = p.apply("Part added", &[Op::AddPart { name: "x".into() }]);
    assert!(matches!(ninth, Err(ProjectError::Invalid(_))));
    assert!(matches!(
        Project::create(t.song(), "again"),
        Err(ProjectError::Invalid(_))
    ));
    assert!(Project::create(t.0.join("no-extension"), "x").is_err());
}

#[test]
fn operations_apply_all_or_nothing() {
    let t = Temp::new("atomic");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let before = p.document().clone();
    let steps = p.undo_steps();
    let bad = [
        Op::SetTempo { milli_bpm: 0 },
        Op::SetKey {
            tonic: String::new(),
            mode: "major".into(),
        },
        Op::SetLevel {
            part: 9999,
            centi_db: 0,
        },
        Op::SetPan {
            part: ids.vocals,
            pan: 1001,
        },
        Op::RemoveClip { clip: ids.take },
        Op::RemoveTake { take: ids.take },
        Op::RemoveLane { lane: ids.lead },
        Op::RemovePart { part: ids.vocals },
        Op::TrimClip {
            clip: ids.clip,
            at: Position::in_section(ids.verse, 0),
            source_offset_frames: u64::MAX,
            length_frames: 2,
        },
        Op::AddTake {
            file: "Audio/../../x.wav".into(),
            name: "x".into(),
            frames: 1,
            sample_rate: 48_000,
            channels: 1,
        },
        Op::MoveSection {
            arrangement: ids.arrangement,
            section: ids.verse,
            to_index: 3,
        },
        Op::DeleteArrangement {
            arrangement: ids.arrangement,
        },
    ];
    for op in bad {
        // A good operation first: it must be rolled back too.
        let ops = [Op::SetTitle("changed".into()), op.clone()];
        let result = p.apply("bad", &ops);
        assert!(
            matches!(result, Err(ProjectError::Invalid(_))),
            "{op:?}: {result:?}"
        );
        assert_eq!(p.document(), &before, "{op:?}");
        assert_eq!(p.undo_steps(), steps);
    }
    // Nothing changes, so there is nothing to undo.
    let same = p.apply("same", &[Op::SetTitle("x".into())]).expect("noop");
    assert_eq!(same.seq, before.journal_seq);
    assert_eq!(p.undo_steps(), steps);
}

#[test]
fn sections_carry_their_content_when_moved_copied_and_deleted() {
    let t = Temp::new("sections");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let a = ids.arrangement;
    let content = |p: &Project, s| {
        let song = p.song();
        (
            song.clips
                .iter()
                .filter(|x| x.at.section == Some(s))
                .count(),
            song.lines
                .iter()
                .filter(|x| x.at.section == Some(s))
                .count(),
            song.adjustments.iter().filter(|x| x.section == s).count(),
            song.curves.iter().filter(|x| x.section == Some(s)).count(),
            song.snapshot_assignments
                .iter()
                .filter(|x| x.section == s)
                .count(),
        )
    };
    let original = content(&p, ids.verse);
    assert_eq!(original, (1, 1, 1, 1, 0));

    // A/B: the copy shares sections and takes but owns its order and mix.
    let b = one(
        &mut p,
        Op::AddArrangement {
            name: "B".into(),
            copy_of: a,
        },
    );
    p.apply(
        "Verse moved",
        &[Op::MoveSection {
            arrangement: b,
            section: ids.verse,
            to_index: 2,
        }],
    )
    .expect("move");
    assert_eq!(p.song().arrangement(a).unwrap().order[0], ids.verse);
    assert_eq!(p.song().arrangement(b).unwrap().order[2], ids.verse);
    assert_eq!(content(&p, ids.verse), (1, 1, 2, 2, 0));
    assert_eq!(p.song().takes.len(), 1);

    let copy = one(
        &mut p,
        Op::DuplicateSection {
            arrangement: a,
            section: ids.verse,
        },
    );
    assert_eq!(p.song().arrangement(a).unwrap().order[1], copy);
    assert!(!p.song().arrangement(b).unwrap().order.contains(&copy));
    assert_eq!(content(&p, copy), original);

    // Gone from A only: B still has it, with its clips.
    let delete = |arrangement| Op::DeleteSection {
        arrangement,
        section: ids.verse,
    };
    p.apply("Verse deleted", &[delete(a)]).expect("delete");
    assert_eq!(content(&p, ids.verse), (1, 1, 1, 1, 0));
    // Gone from the last arrangement listing it.
    p.apply("Verse deleted", &[delete(b)]).expect("delete");
    assert_eq!(content(&p, ids.verse), (0, 0, 0, 0, 0));
    assert!(p.song().section(ids.verse).is_none());
    assert_eq!(p.song().takes.len(), 1, "audio stays listed");
    assert_eq!(content(&p, copy), original, "the copy is independent");

    for _ in 0..2 {
        p.undo().expect("undo").expect("step");
    }
    assert_eq!(content(&p, ids.verse), (1, 1, 2, 2, 0));
    let chorus_copy = one(
        &mut p,
        Op::DuplicateSection {
            arrangement: a,
            section: ids.chorus,
        },
    );
    assert_eq!(content(&p, chorus_copy), (0, 0, 0, 0, 1));
    p.apply("B deleted", &[Op::DeleteArrangement { arrangement: b }])
        .expect("delete B");
    assert!(p.song().adjustments.iter().all(|x| x.arrangement == a));
}

#[test]
fn drags_and_transactions_are_single_named_steps() {
    let t = Temp::new("drag");
    let mut p = Project::create(t.song(), "x").expect("create");
    let bass = p.song().parts[4].id;
    let level = |centi_db| Op::SetLevel {
        part: bass,
        centi_db,
    };
    for db in 1..=100 {
        p.drag("bass fader", "Bass level changed", &[level(-db)])
            .expect("drag");
    }
    p.end_drag();
    p.drag("bass fader", "Bass level changed", &[level(-500)])
        .expect("second drag");
    assert_eq!(p.undo_steps(), 2);
    assert_eq!(p.undo_label(), Some("Bass level changed"));
    p.apply(
        "Capo and title",
        &[Op::SetTitle("y".into()), Op::SetTempo { milli_bpm: 90_000 }],
    )
    .expect("two operations");
    assert_eq!(p.undo_steps(), 3);
    p.undo().expect("undo");
    assert_eq!(p.redo_label(), Some("Capo and title"));
    assert_eq!(p.song().header.title, "x");
    p.undo().expect("undo");
    assert_eq!(p.song().part(bass).unwrap().level_centi_db, -100);
    p.undo().expect("undo");
    assert_eq!(p.song().part(bass).unwrap().level_centi_db, 0);
    assert_eq!(p.undo().expect("nothing left"), None);
    // The same drags come back as the same steps after a restart.
    drop(p);
    let mut p = Project::open(t.song()).expect("open");
    assert_eq!((p.undo_steps(), p.redo_steps()), (0, 3));
    p.redo().expect("redo");
    assert_eq!(p.song().part(bass).unwrap().level_centi_db, -100);
}

#[test]
fn history_is_bounded_and_undo_keeps_audio() {
    let t = Temp::new("bounded");
    let options = tonewood_project::Options {
        history_limit: 5,
        ..Default::default()
    };
    let mut p = Project::create_with(t.song(), "x", options.clone()).expect("create");
    let ids = fill(&mut p, &t.0);
    assert_eq!(p.undo_steps(), 5);
    drop(p);
    let mut p = Project::open_with(t.song(), options).expect("open");
    while p.undo().expect("undo").is_some() {}
    let file = p
        .song()
        .take(ids.take)
        .expect("older than the limit")
        .file
        .clone();
    p.apply(
        "Take removed",
        &[
            Op::RemoveClip { clip: ids.clip },
            Op::RemoveTake { take: ids.take },
        ],
    )
    .expect("remove");
    p.undo().expect("undo");
    p.redo().expect("redo");
    assert!(t.song().join(&file).is_file());
}

#[test]
fn a_small_edit_is_a_small_diff() {
    let t = Temp::new("diff");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let read = || std::fs::read_to_string(t.song().join("project.json")).expect("read");
    p.checkpoint(WAIT).expect("checkpoint");
    let before = read();
    p.apply(
        "Vocals level changed",
        &[Op::SetLevel {
            part: ids.vocals,
            centi_db: -150,
        }],
    )
    .expect("level");
    p.checkpoint(WAIT).expect("checkpoint");
    let after = read();
    let changed: Vec<_> = before
        .lines()
        .zip(after.lines())
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(before.lines().count(), after.lines().count());
    assert_eq!(changed.len(), 2, "journal_seq and the level: {changed:?}");
    assert!(before.ends_with('\n'));
    let _ = PPQ;
}
