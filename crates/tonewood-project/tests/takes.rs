//! Takes placed where they were played.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_project::{Op, Position, Project, ProjectError, Timeline, PPQ};

/// A take of `frames` that began at transport frame `start`.
fn take(project: &Project, name: &str, start: u64, frames: usize) -> PathBuf {
    let path = project.take_path(name).expect("free name");
    let spec = WavSpec {
        time_reference: start,
        ..WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32)
    };
    write_bwf_wav(&path, &spec, &[&vec![0.1; frames]]).expect("wav");
    path
}

fn file_name(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).expect("name")
}

#[test]
fn a_take_is_placed_in_one_step() {
    let t = Temp::new("place");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let arrangement = p.song().header.active_arrangement;
    let timeline = Timeline::new(p.song(), arrangement, SampleRate::Hz48000).expect("timeline");
    let chorus = timeline.sections()[1];
    let before = p.song().clone();
    let steps = p.undo_steps();

    // From a bar line, between two ticks, and past the last section.
    let bar = timeline.map().sample_of(chorus.start_tick + 4 * PPQ) as u64;
    let end = timeline.map().sample_of(timeline.end_tick() + 7) as u64;
    for (start, at, skipped) in [
        (bar, Position::in_section(ids.chorus, 4 * PPQ), 0),
        (bar + 1, Position::in_section(ids.chorus, 4 * PPQ + 1), 1),
        (end, Position::in_song(timeline.end_tick() + 7), 0),
    ] {
        let path = take(&p, "Lead 1.5", start, 4_800);
        assert!(file_name(&path).starts_with("Lead 1.5"));
        let id = p
            .place_take(&path, ids.vocals, "Lead 1.5", "Recorded Lead", 200, WAIT)
            .expect("placed");
        let clip = p.song().clips.last().expect("clip").clone();
        assert_eq!((clip.take, clip.part, &clip.at), (id, ids.vocals, &at));
        // Where the clip starts is where that frame of the take was played.
        let tick = timeline.tick_of(&clip.at).expect("in the arrangement");
        let place = timeline.map().sample_of(tick) as u64;
        assert_eq!(clip.source_offset_frames, 200 + place - start);
        assert!((skipped == 0) == (place == start));
        assert_eq!(clip.source_offset_frames + clip.length_frames, 4_800);

        assert_eq!(p.undo_label(), Some("Recorded Lead"));
        assert_eq!(p.undo_steps(), steps + 1);
        p.undo().expect("undo").expect("a step");
        assert_eq!(*p.song(), before);
        assert!(path.is_file());
    }

    // Undone, they are offered again, never lost.
    drop(p);
    let p = Project::open(t.song()).expect("open");
    assert_eq!(p.report().unreferenced_audio.len(), 3);
}

#[test]
fn a_take_that_cannot_be_placed_changes_nothing() {
    let t = Temp::new("unplaced");
    let mut p = Project::create(t.song(), "x").expect("create");
    let part = p.song().parts[0].id;
    let before = p.song().clone();
    let path = take(&p, "Short", 0, 200);
    for (part, latency) in [(part, 200), (part, u64::MAX), (999, 0)] {
        let refused = p.place_take(&path, part, "Short", "Recorded", latency, WAIT);
        assert!(matches!(refused, Err(ProjectError::Invalid(_))));
    }
    assert_eq!(*p.song(), before);
    assert!(path.is_file());
    // A take is listed once.
    p.place_take(&path, part, "Short", "Recorded", 0, WAIT)
        .expect("placed");
    assert!(p
        .place_take(&path, part, "Short", "Recorded", 0, WAIT)
        .is_err());
    p.apply("Rename", &[Op::SetTitle("y".into())])
        .expect("edit");
    assert_ne!(p.take_path("Short").expect("path"), path);
}
