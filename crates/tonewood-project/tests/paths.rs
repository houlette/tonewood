//! Hostile bundles: paths that leave the bundle, links, pipes and newer
//! formats. Nothing outside the bundle is read or written, and nothing that is
//! refused is changed.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use common::*;
use tonewood_project::{inspect, Project, ProjectError};

fn made(t: &Temp) -> Ids {
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    p.close(WAIT).expect("close");
    ids
}

fn refused(bundle: &Path) -> ProjectError {
    let before = snapshot(bundle);
    let error = match Project::open(bundle) {
        Ok(_) => panic!("opened {}", bundle.display()),
        Err(e) => e,
    };
    assert!(inspect(bundle).is_err());
    let mut after = snapshot(bundle);
    // Only the lock file may appear.
    after.retain(|(p, _)| !p.ends_with(".lock") || before.iter().any(|(b, _)| b == p));
    assert_eq!(after, before, "{error}");
    error
}

#[test]
fn take_paths_must_stay_inside_audio() {
    let t = Temp::new("paths");
    made(&t);
    let project = t.song().join("project.json");
    let good = fs::read_to_string(&project).expect("read");
    let file = "\"Audio/take one.wav\"";
    assert!(good.contains(file));
    for bad in [
        "\"/etc/passwd\"",
        "\"../take.wav\"",
        "\"Audio/../../take.wav\"",
        "\"Audio/sub/take.wav\"",
        "\"Audio\\\\..\\\\x.wav\"",
        "\"Audio/..\"",
        "\"\"",
    ] {
        fs::write(&project, good.replace(file, bad)).expect("write");
        let error = refused(&t.song());
        assert!(matches!(error, ProjectError::Corrupt(_)), "{bad}: {error}");
    }
}

#[test]
fn links_out_of_the_bundle_are_refused() {
    let t = Temp::new("links");
    made(&t);
    let outside = t.0.join("outside");
    fs::create_dir(&outside).expect("outside");
    for name in [
        "Audio",
        "journal",
        "project.json",
        "journal/edits.log",
        "journal/history.json",
        ".lock",
    ] {
        let work = t.0.join("Hostile.songproj");
        copy_tree(&t.song(), &work);
        let inside = work.join(name);
        let target = outside.join(name.replace('/', "-"));
        let _ = fs::remove_dir_all(&target);
        let _ = fs::remove_file(&target);
        fs::rename(&inside, &target).expect("move out");
        symlink(&target, &inside).expect("link");
        let outside_before = snapshot(&outside);
        let result = Project::open(&work);
        assert!(result.is_err(), "{name} was followed");
        assert_eq!(snapshot(&outside), outside_before, "{name}");
        let _ = fs::remove_dir_all(&target);
        let _ = fs::remove_file(&target);
    }
}

#[test]
fn a_linked_recording_is_missing_and_a_link_is_not_a_take() {
    let t = Temp::new("linkedtake");
    made(&t);
    let pooled = t.song().join("Audio/take one.wav");
    let outside = t.0.join("outside.wav");
    fs::rename(&pooled, &outside).expect("move out");
    symlink(&outside, &pooled).expect("link");
    let mut p = Project::open(t.song()).expect("open");
    assert_eq!(p.report().missing_audio, ["Audio/take one.wav"]);
    let link = t.0.join("link.wav");
    symlink(&outside, &link).expect("link");
    assert!(p.adopt_take(&link, "x", WAIT).is_err());
    fs::write(t.0.join("not-audio.wav"), b"hello").expect("write");
    assert!(p.adopt_take(t.0.join("not-audio.wav"), "x", WAIT).is_err());
}

#[test]
fn a_pipe_in_place_of_a_file_does_not_hang() {
    let t = Temp::new("pipe");
    made(&t);
    for name in ["project.json", "journal/edits.log", "journal/history.json"] {
        let work = t.0.join("Pipe.songproj");
        copy_tree(&t.song(), &work);
        fs::remove_file(work.join(name)).expect("remove");
        let made = Command::new("mkfifo").arg(work.join(name)).status();
        assert!(made.expect("mkfifo").success());
        assert!(
            matches!(Project::open(&work), Err(ProjectError::NotABundle(_))),
            "{name}"
        );
    }
}

#[test]
fn not_a_song() {
    let t = Temp::new("not");
    for path in [t.0.join("missing.songproj"), t.0.clone()] {
        assert!(Project::open(&path).is_err());
        assert!(inspect(&path).is_err());
    }
    fs::write(t.0.join("file.songproj"), b"x").expect("write");
    assert!(Project::open(t.0.join("file.songproj")).is_err());
    made(&t);
    for bad in [
        &b""[..],
        b"{",
        b"[1]",
        b"{\"format_version\":0}",
        b"\xff\xfe",
    ] {
        fs::write(t.song().join("project.json"), bad).expect("write");
        assert!(matches!(refused(&t.song()), ProjectError::Corrupt(_)));
    }
}

#[test]
fn a_newer_format_is_refused_and_not_changed() {
    let t = Temp::new("newer");
    made(&t);
    fs::remove_file(t.song().join(".lock")).expect("lock");
    let project = t.song().join("project.json");
    let good = fs::read_to_string(&project).expect("read");
    let newer = good.replace("\"format_version\": 1", "\"format_version\": 2");
    // A newer song need not look anything like this one.
    for text in [newer.as_str(), "{\"format_version\": 7, \"tracks\": 1}"] {
        fs::write(&project, text).expect("write");
        let before = snapshot(&t.song());
        let error = refused(&t.song());
        assert!(matches!(error, ProjectError::NewerFormat(_)), "{error}");
        assert!(error.to_string().contains("newer Tonewood"), "{error}");
        assert_eq!(snapshot(&t.song()), before, "not even a lock file");
    }
    fs::write(&project, &good).expect("restore");

    let log = t.song().join("journal/edits.log");
    let journal = fs::read_to_string(&log).expect("read");
    fs::write(&log, journal.replacen("journal 1", "journal 2", 1)).expect("write");
    assert!(matches!(refused(&t.song()), ProjectError::NewerFormat(2)));
    fs::write(&log, &journal).expect("restore");

    let history = t.song().join("journal/history.json");
    let text = fs::read_to_string(&history).expect("read");
    fs::write(&history, text.replacen("\"version\":1", "\"version\":3", 1)).expect("write");
    assert!(matches!(refused(&t.song()), ProjectError::NewerFormat(3)));
}
