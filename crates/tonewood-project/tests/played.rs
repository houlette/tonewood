//! Notes that were played go into the song where they were played, whatever the
//! tempo does.

mod common;

use common::*;
use tonewood_dsp::{Performance, PerformedControl, PerformedNote, SampleRate};
use tonewood_project::model::TempoPoint;
use tonewood_project::{Id, Op, Project, ProjectError, Timeline, PPQ};

const RATE: SampleRate = SampleRate::Hz48000;
const BAR: i64 = 4 * PPQ;
/// Frames in a tick at 120 beats a minute.
const TICK: i64 = 25;

fn note(frame: u64, frames: u64, key: u8) -> PerformedNote {
    PerformedNote {
        frame,
        frames,
        key,
        velocity: 90,
    }
}

fn played(notes: &[PerformedNote]) -> Performance {
    Performance {
        frames: notes.iter().map(|n| n.frame + n.frames).max().unwrap_or(0),
        notes: notes.to_vec(),
        controls: Vec::new(),
    }
}

fn place(p: &mut Project, part: Id, at: i64, what: &Performance) -> Result<Id, ProjectError> {
    p.place_notes(part, None, "Kept", RATE, at, what)
}

/// Section, tick and length of a clip, and tick and length of its notes.
fn laid(p: &Project, id: Id) -> (Option<Id>, i64, i64, Vec<(i64, i64)>) {
    let clip = p.song().note_clip(id).expect("clip");
    let notes = clip.notes.iter().map(|n| (n.tick, n.length_ticks));
    (
        clip.at.section,
        clip.at.tick,
        clip.length_ticks,
        notes.collect(),
    )
}

#[test]
fn a_performance_lies_where_it_was_played_and_is_one_step() {
    let t = Temp::new("played-place");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let before = p.song().clone();
    let steps = p.undo_steps();
    // The second beat of the verse's third bar, and into the fourth.
    let at = (2 * BAR + PPQ) * TICK;
    let mut what = played(&[note(0, 12_000, 60), note(24_010, 80_000, 64)]);
    what.frames = 110_000;
    what.controls = vec![PerformedControl {
        frame: 12,
        controller: 64,
        value: 127,
    }];
    let id = p
        .place_notes(ids.vocals, Some(ids.lead), "Kept", RATE, at, &what)
        .expect("placed");
    let clip = p.song().note_clip(id).expect("clip").clone();
    assert_eq!((clip.part, clip.lane), (ids.vocals, Some(ids.lead)));
    // From the start of the bar until the pedal comes up.
    assert_eq!(
        laid(&p, id),
        (
            Some(ids.verse),
            2 * BAR,
            PPQ + 4_400,
            vec![(PPQ, 480), (2 * PPQ, 3_200)]
        )
    );
    let pedal = &clip.controls[0];
    assert_eq!((pedal.tick, pedal.controller, pedal.value), (PPQ, 64, 127));
    assert_eq!((clip.notes[1].key, clip.notes[1].velocity), (64, 90));

    let after = p.song().clone();
    assert_eq!(p.undo_steps(), steps + 1);
    p.close(WAIT).expect("close");
    let mut p = Project::open(t.song()).expect("open");
    assert_eq!(p.song(), &after);
    p.undo().expect("undo").expect("step");
    assert_eq!(p.song(), &before);
}

#[test]
fn every_note_is_within_half_a_tick_of_where_it_was_played() {
    let t = Temp::new("played-tempo");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let points = vec![
        TempoPoint::new(0, 150_000, Some(400)),
        TempoPoint::new(6 * BAR, 60_000, None),
    ];
    let section = ids.verse;
    p.apply("Tempo", &[Op::SetSectionTempo { section, points }])
        .expect("tempo");
    let timeline = Timeline::new(p.song(), ids.arrangement, RATE).expect("timeline");
    let map = timeline.map();
    let at = 30_011;
    // Across the curve and well into the chorus.
    let notes: Vec<_> = (0..300_u64)
        .map(|i| note(i * 5_003 + i % 7, 1 + i * 37 % 9_000, (i % 128) as u8))
        .collect();
    let id = place(&mut p, ids.vocals, at, &played(&notes)).expect("placed");
    let (section, tick, _, laid) = laid(&p, id);
    assert_eq!((section, tick), (Some(ids.verse), 0));
    let close = |tick: i64, frame: i64| {
        let span = map.sample_of(tick + 1) - map.sample_of(tick - 1);
        (map.sample_of(tick) - frame).abs() * 4 <= span + 4
    };
    for (n, &(tick, length)) in notes.iter().zip(&laid) {
        let frame = at + n.frame as i64;
        assert!(close(tick, frame), "note at {frame}");
        let end = frame + n.frames as i64;
        assert!(length == 1 || close(tick + length, end), "end at {end}");
    }
}

#[test]
fn a_first_note_struck_early_belongs_to_the_section_it_leads_into() {
    let t = Temp::new("played-early");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let chorus = 8 * BAR;
    let two = played(&[note(0, 2_500, 60), note(24_000, 2_500, 62)]);
    let early = place(&mut p, ids.vocals, (chorus - 20) * TICK, &two).expect("placed");
    let length = PPQ + 100;
    assert_eq!(
        laid(&p, early),
        (Some(ids.chorus), -20, length, vec![(0, 100), (PPQ, 100)])
    );
    // Half a beat ahead it is a note of its own in the verse's last bar.
    let pickup = place(&mut p, ids.vocals, (chorus - PPQ / 2) * TICK, &two).expect("placed");
    let (section, tick, _, notes) = laid(&p, pickup);
    assert_eq!((section, tick), (Some(ids.verse), 7 * BAR));
    assert_eq!(notes[0].0, BAR - PPQ / 2);
    // On the first beat, and past the end of the song.
    let on = place(&mut p, ids.vocals, chorus * TICK, &two).expect("placed");
    assert_eq!(laid(&p, on).1, 0);
    let end = 17 * BAR;
    let past = place(&mut p, ids.vocals, (end + PPQ) * TICK, &two).expect("placed");
    assert_eq!(laid(&p, past).0, None);
}

#[test]
fn nothing_goes_before_the_start_of_the_song() {
    let t = Temp::new("played-start");
    let mut p = Project::create(t.song(), "x").expect("create");
    let part = p.song().parts[3].id;
    let what = played(&[
        note(0, 1_000, 40),
        note(500, 2_000, 41),
        note(2_500, 2_500, 42),
    ]);
    let id = place(&mut p, part, -1_000, &what).expect("placed");
    // The first was over; the second is cut.
    assert_eq!(laid(&p, id), (None, 0, 160, vec![(0, 60), (60, 100)]));

    let before = p.song().clone();
    for (part, at, what) in [
        (part, -5_000, &what),
        (part, 0, &played(&[])),
        (999, 0, &what),
        (part, i64::MAX, &what),
    ] {
        place(&mut p, part, at, what).expect_err("refused");
        assert_eq!(p.song(), &before);
    }
}
