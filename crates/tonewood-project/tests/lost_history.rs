//! A damaged or missing undo history: whatever survives must fit the song, and
//! undo must never get stuck.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::*;
use tonewood_project::{Op, Options, Position, Project, ProjectError, Song, PPQ};

const AFRESH: &str = "starts afresh";

fn history(bundle: &Path) -> PathBuf {
    bundle.join("journal/history.json")
}

fn level(p: &mut Project, part: usize, centi_db: i32) {
    let part = p.song().parts[part].id;
    let op = Op::SetLevel { part, centi_db };
    p.drag("fader", "Level changed", &[op]).expect("drag");
}

fn afresh_count(p: &Project) -> usize {
    let problems = &p.report().problems;
    problems.iter().filter(|x| x.contains(AFRESH)).count()
}

/// Undoes and redoes everything there is; neither may fail.
fn drain(p: &mut Project) {
    let song = p.song().clone();
    let steps = p.undo_steps();
    for _ in 0..steps {
        p.undo().expect("undo").expect("step");
    }
    assert_eq!(p.undo().expect("undo"), None);
    for _ in 0..steps {
        p.redo().expect("redo").expect("step");
    }
    assert_eq!(p.song(), &song);
    while p.redo().expect("redo").is_some() {}
}

/// X is in the saved history; Y, the undos and the redo only in the journal.
/// Without the history, redoing X must not bring back Y's step.
fn lose_history_under_undone_steps(merge_first: bool, damage: fn(&Path)) {
    let t = Temp::new("lost");
    let mut p = Project::create(t.song(), "x").expect("create");
    level(&mut p, 0, -100);
    p.checkpoint(WAIT).expect("checkpoint");
    if merge_first {
        level(&mut p, 0, -200);
    }
    p.apply("Y", &[Op::SetTitle("Y".into())]).expect("Y");
    p.undo().expect("undo Y");
    p.undo().expect("undo X");
    p.redo().expect("redo X");
    p.flush(WAIT).expect("saved");
    let song = p.song().clone();
    let crashed = t.0.join("Crashed.songproj");
    copy_tree(&t.song(), &crashed);
    damage(&history(&crashed));

    let mut p = Project::open(&crashed).expect("open");
    assert_eq!(p.song(), &song);
    assert_eq!(afresh_count(&p), 1, "{:?}", p.report());
    assert_eq!((p.undo_steps(), p.redo_steps()), (0, 0));
    drain(&mut p);
    p.apply("Z", &[Op::SetTitle("Z".into())]).expect("edit");
    p.undo().expect("undo").expect("step");
    assert_eq!(p.song(), &song);
    drop(p);
    let p = Project::open(&crashed).expect("reopen");
    assert!(p.report().problems.is_empty(), "{:?}", p.report());
}

#[test]
fn a_redo_without_its_history_does_not_revive_another_step() {
    for merge_first in [false, true] {
        lose_history_under_undone_steps(merge_first, |h| {
            fs::write(h, b"{ damaged").expect("damage");
        });
        lose_history_under_undone_steps(merge_first, |h| {
            fs::remove_file(h).expect("delete");
        });
    }
}

/// A history that is for this song, but whose top step is not the one the
/// journal's drag update extends.
#[test]
fn a_drag_update_does_not_join_another_step() {
    let t = Temp::new("merge");
    let mut p = Project::create(t.song(), "x").expect("create");
    level(&mut p, 0, -100);
    p.checkpoint(WAIT).expect("checkpoint");
    level(&mut p, 0, -200);
    p.flush(WAIT).expect("saved");
    let crashed = t.0.join("Crashed.songproj");
    copy_tree(&t.song(), &crashed);
    let text = fs::read_to_string(history(&crashed)).expect("read");
    assert!(text.contains("\"seq\":1,\"changes\""), "{text}");
    let other = text.replace("\"seq\":1,\"changes\"", "\"seq\":0,\"changes\"");
    fs::write(history(&crashed), other).expect("write");

    let mut p = Project::open(&crashed).expect("open");
    assert_eq!(afresh_count(&p), 1, "{:?}", p.report());
    assert_eq!(p.undo_steps(), 1);
    p.undo().expect("undo").expect("step");
    assert_eq!(p.song().parts[0].level_centi_db, -100);
}

#[test]
fn a_step_that_no_longer_fits_is_dropped_rather_than_blocking_undo() {
    for redo in [false, true] {
        let t = Temp::new("stuck");
        let mut p = Project::create(t.song(), "x").expect("create");
        for title in ["one", "two"] {
            p.apply(title, &[Op::SetTitle(title.into())]).expect("edit");
        }
        if redo {
            p.undo().expect("undo");
        }
        p.close(WAIT).expect("close");
        // The history still matches the song's digest; its steps do not fit.
        let text = fs::read_to_string(history(&t.song())).expect("read");
        // What the next step expects to find.
        let expected = if redo { "\"one\"" } else { "\"two\"" };
        fs::write(history(&t.song()), text.replace(expected, "\"six\"")).expect("write");

        let mut p = Project::open(t.song()).expect("open");
        let song = p.song().clone();
        let failed = if redo { p.redo() } else { p.undo() };
        assert!(
            matches!(failed, Err(ProjectError::HistoryLost)),
            "{failed:?}"
        );
        assert_eq!(p.song(), &song);
        assert_eq!((p.undo_steps(), p.redo_steps()), (0, 0));
        assert_eq!(p.undo().expect("not stuck"), None);
        p.apply("three", &[Op::SetTitle("three".into())])
            .expect("edit");
        p.undo().expect("undo").expect("step");
        assert_eq!(p.song(), &song);
        p.flush(WAIT).expect("saved");
        drop(p);
        let p = Project::open(t.song()).expect("reopen");
        assert!(p.report().problems.is_empty(), "{:?}", p.report());
    }
}

/// What undo and redo must produce, kept beside the song.
#[derive(Clone)]
struct Step {
    /// The song before the step, then before each drag update folded into it:
    /// a history that lost the start of a drag goes back to one of the latter.
    befores: Vec<Song>,
    after: Song,
}

#[derive(Default)]
struct Model {
    undo: Vec<Step>,
    redo: Vec<Step>,
}

/// Undoes everything on a copy, checking each state, redoes it all, and cuts
/// the model down to what survived.
fn check_survivors(model: &mut Model, bundle: &Path, copy: &Path, what: &str) {
    copy_tree(bundle, copy);
    let mut p = Project::open(copy).unwrap_or_else(|e| panic!("{what}: {e}"));
    let (steps, redoable) = (p.undo_steps(), p.redo_steps());
    assert!(steps <= model.undo.len(), "{what}: invented a step");
    assert!(redoable <= model.redo.len(), "{what}: invented a redo");
    model.undo.drain(..model.undo.len() - steps);
    model.redo.drain(..model.redo.len() - redoable);

    for i in (0..steps).rev() {
        p.undo().unwrap_or_else(|e| panic!("{what}: undo {e}"));
        let befores = &mut model.undo[i].befores;
        let at = befores.iter().position(|s| s == p.song());
        let at = at.unwrap_or_else(|| panic!("{what}: undo {i} gave an unknown song"));
        // Only the oldest survivor can be the tail of a drag.
        assert!(at == 0 || i == 0, "{what}: step {i} is partial");
        befores.drain(..at);
    }
    assert_eq!(p.undo().expect("undo"), None);
    for (i, step) in model.undo.iter().enumerate() {
        p.redo().unwrap_or_else(|e| panic!("{what}: redo {e}"));
        assert_eq!(p.song(), &step.after, "{what}: redo {i}");
    }
    for step in model.redo.iter().rev() {
        p.redo().unwrap_or_else(|e| panic!("{what}: redo {e}"));
        assert_eq!(p.song(), &step.after, "{what}: earlier redo");
    }
    assert_eq!(p.redo().expect("redo"), None);
}

#[test]
fn undo_fits_the_song_however_the_history_was_lost() {
    let (mut losses, mut partial_or_short) = (0, 0);
    for seed in 1..=16_u64 {
        let t = Temp::new("lostrandom");
        let options = Options {
            checkpoint_records: 2 + seed % 9,
            ..Options::default()
        };
        let mut rng = Rng(seed);
        let mut bundle = t.song();
        let mut p = Project::create_with(&bundle, "x", options.clone()).expect("create");
        let mut model = Model::default();
        let mut dragging = false;
        for i in 0..150 {
            let what = format!("seed {seed} at {i}");
            let before = p.song().clone();
            match rng.below(20) {
                0..=3 => {
                    if p.undo().expect(&what).is_some() {
                        let step = model.undo.pop().expect("modelled");
                        assert!(step.befores.contains(p.song()), "{what}");
                        model.redo.push(step);
                    }
                    dragging = false;
                }
                4..=6 => {
                    if p.redo().expect(&what).is_some() {
                        let step = model.redo.pop().expect("modelled");
                        assert_eq!(p.song(), &step.after, "{what}");
                        model.undo.push(step);
                    }
                    dragging = false;
                }
                7 => {
                    p.end_drag();
                    dragging = false;
                }
                8..=12 => {
                    let part = rng.below(2);
                    level(&mut p, part, -(rng.below(5000) as i32));
                    if p.song() != &before {
                        if dragging && model.redo.is_empty() && !model.undo.is_empty() {
                            let step = model.undo.last_mut().expect("step");
                            step.befores.push(before);
                            step.after = p.song().clone();
                        } else {
                            model.undo.push(Step {
                                befores: vec![before],
                                after: p.song().clone(),
                            });
                        }
                        model.redo.clear();
                        dragging = true;
                    }
                }
                13..=17 => {
                    let op = Op::AddLine {
                        kind: "lyric".into(),
                        at: Position::in_song(rng.below(64) as i64 * PPQ),
                        text: format!("{i}"),
                    };
                    p.apply("Lyric added", &[op]).expect(&what);
                    model.undo.push(Step {
                        befores: vec![before],
                        after: p.song().clone(),
                    });
                    model.redo.clear();
                    dragging = false;
                }
                _ => {
                    // Die here, lose the history, start again.
                    p.flush(WAIT).expect("saved");
                    let next = t.0.join(format!("{i}.songproj"));
                    copy_tree(&bundle, &next);
                    drop(p);
                    let file = history(&next);
                    match rng.below(3) {
                        // There may be none, after an earlier loss.
                        0 => drop(fs::remove_file(&file)),
                        1 => fs::write(&file, b"nonsense").expect("damage"),
                        _ => {
                            let bytes = fs::read(&file).unwrap_or_default();
                            fs::write(&file, &bytes[..rng.below(bytes.len()).min(bytes.len())])
                                .expect("cut");
                        }
                    }
                    let song = before;
                    bundle = next;
                    p = Project::open_with(&bundle, options.clone()).expect(&what);
                    assert_eq!(p.song(), &song, "{what}");
                    assert!(afresh_count(&p) <= 1, "{what}: {:?}", p.report());
                    let had = model.undo.len();
                    let copy = t.0.join("Check.songproj");
                    check_survivors(&mut model, &bundle, &copy, &what);
                    losses += 1;
                    partial_or_short += usize::from(model.undo.len() < had);
                    dragging = false;
                }
            }
        }
        p.flush(WAIT).expect("saved");
        check_survivors(
            &mut model,
            &bundle,
            &t.0.join("Check.songproj"),
            &format!("seed {seed} end"),
        );
    }
    eprintln!("{losses} losses, {partial_or_short} shortened the history");
    assert!(losses > 100 && partial_or_short > 50);
}
