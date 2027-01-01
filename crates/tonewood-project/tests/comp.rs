//! Which take is heard where: punching in, and one performance out of several.

mod common;

use std::path::PathBuf;

use common::*;
use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_project::{
    homes_of, without, Id, Op, Position, Project, ProjectError, Song, Stretch, Timeline, PPQ,
};

/// 10 ms at 48 kHz.
const FADE: u64 = 480;
/// Furthest a tick lies from any frame, here.
const TICK: u64 = 40;

fn record(p: &Project, name: &str, start: u64, frames: usize) -> PathBuf {
    let path = p.take_path(name).expect("free name");
    let spec = WavSpec {
        time_reference: start,
        ..WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32)
    };
    write_bwf_wav(&path, &spec, &[&vec![0.1; frames]]).expect("wav");
    path
}

fn timeline(song: &Song) -> Timeline {
    Timeline::new(song, song.header.active_arrangement, SampleRate::Hz48000).expect("timeline")
}

/// The takes heard at `frame` on `part`: each with the frame of it and its
/// power, as playback fades clips.
fn heard(song: &Song, timeline: &Timeline, part: Id, frame: u64) -> Vec<(Id, u64, f64)> {
    let ease = |x: f64| x * x * (3.0 - 2.0 * x);
    let mut found = Vec::new();
    for c in song.clips.iter().filter(|c| c.part == part) {
        let start = timeline.tick_of(&c.at).expect("placed");
        let start = timeline.map().sample_of(start) as u64;
        if !(start..start + c.length_frames).contains(&frame) {
            continue;
        }
        let gone = frame - start;
        let mut power = 1.0;
        if gone < c.fade_in_frames {
            power *= ease(gone as f64 / c.fade_in_frames as f64);
        }
        if c.length_frames - gone < c.fade_out_frames {
            power *= ease((c.length_frames - gone) as f64 / c.fade_out_frames as f64);
        }
        found.push((c.take, c.source_offset_frames + gone, power));
    }
    found
}

fn takes_heard(p: &Project, part: Id, frame: u64) -> Vec<Id> {
    let found = heard(p.song(), &timeline(p.song()), part, frame);
    let mut takes: Vec<Id> = found.iter().map(|&(take, ..)| take).collect();
    takes.sort_unstable();
    takes
}

/// A song with a tempo that changes, and a take over all of it.
fn song(t: &Temp) -> (Project, Id, Id) {
    let mut p = Project::create(t.song(), "x").expect("create");
    fill(&mut p, &t.0);
    let part = p.song().parts[1].id;
    p.apply("Tempo", &[Op::SetTempo { milli_bpm: 97_300 }])
        .expect("tempo");
    let path = record(&p, "First", 0, 1_000_000);
    let first = p
        .place_take(&path, part, "First", "Recorded", 100, WAIT)
        .expect("placed");
    (p, part, first)
}

#[test]
fn a_punch_replaces_only_its_stretch() {
    let t = Temp::new("punch");
    let (mut p, part, first) = song(&t);
    let before = p.song().clone();
    let steps = p.undo_steps();
    // Two bars of run-up, and on past the end.
    let stretch = Stretch {
        from: 300_000,
        to: 400_000,
    };
    let path = record(&p, "Second", 200_000, 300_000);
    let second = p
        .punch_take(&path, part, "Second", "Punched in", 100, stretch, WAIT)
        .expect("punched");
    assert_eq!(p.undo_steps(), steps + 1);
    assert_eq!(p.song().clips.iter().filter(|c| c.part == part).count(), 3);
    for (frame, takes) in [
        (0, vec![first]),
        (300_000 - FADE - TICK, vec![first]),
        // At full level when the stretch begins, and gone when it ends.
        (300_000 + TICK, vec![second]),
        (400_000 - FADE - TICK, vec![second]),
        (400_000 + TICK, vec![first]),
        (900_000, vec![first]),
    ] {
        assert_eq!(takes_heard(&p, part, frame), takes, "at {frame}");
    }
    // Every frame of a take is heard where it was played.
    let map = timeline(p.song());
    for frame in [299_900, 350_000, 399_900, 500_000] {
        for (take, at, _) in heard(p.song(), &map, part, frame) {
            let start = if take == first { 0 } else { 200_000 };
            assert_eq!(at + start, frame + 100);
        }
    }
    // The run-up is still there to be chosen.
    let home = homes_of(p.song(), second).remove(0);
    assert!(home.length_frames > 299_000);
    let run_up = Stretch {
        from: 250_000,
        to: 300_000,
    };
    p.choose_take("Chosen", second, run_up).expect("chosen");
    assert_eq!(takes_heard(&p, part, 260_000), [second]);
    // It goes on into the punch as one clip.
    assert_eq!(p.song().clips.iter().filter(|c| c.part == part).count(), 3);
    p.undo().expect("undo").expect("a step");
    p.undo().expect("undo").expect("a step");
    assert_eq!(*p.song(), before);
}

#[test]
fn what_is_played_along_with_leaves_the_stretch_empty() {
    let t = Temp::new("without");
    let (p, part, first) = song(&t);
    let stretch = Stretch {
        from: 300_000,
        to: 400_000,
    };
    let left = without(p.song(), part, SampleRate::Hz48000, stretch).expect("song");
    let map = timeline(&left);
    let at = |frame| heard(&left, &map, part, frame);
    assert_eq!(at(299_000)[0].0, first);
    assert!(at(300_000 + TICK).is_empty() && at(399_000).is_empty());
    let back = at(400_000 + TICK)[0];
    assert_eq!((back.0, back.1), (first, 400_000 + TICK + 100));
    // Nothing else of the song is different.
    assert_eq!(left.takes, p.song().takes);
    assert_eq!(left.sections, p.song().sections);
}

#[test]
fn a_short_or_early_take_replaces_what_it_covers() {
    let t = Temp::new("short");
    let (mut p, part, first) = song(&t);
    let before = p.song().clone();
    let stretch = Stretch {
        from: 0,
        to: 400_000,
    };
    // Stopped in the middle of the stretch.
    let path = record(&p, "Short", 0, 200_100);
    let short = p
        .punch_take(&path, part, "Short", "Punched in", 100, stretch, WAIT)
        .expect("punched");
    assert_eq!(takes_heard(&p, part, FADE + 1), [short]);
    assert_eq!(takes_heard(&p, part, 199_000), [short]);
    assert_eq!(takes_heard(&p, part, 200_000 + TICK), [first]);
    p.undo().expect("undo").expect("a step");

    // Stopped during the run-up.
    let path = record(&p, "Early", 0, 100_000);
    let later = Stretch {
        from: 300_000,
        to: 400_000,
    };
    let refused = p.punch_take(&path, part, "Early", "Punched in", 100, later, WAIT);
    assert!(matches!(refused, Err(ProjectError::Invalid(_))));
    assert_eq!(*p.song(), before);
}

/// Whatever is chosen in whatever order, the part is one performance: one take
/// at a time, at full power also while one gives way to the next.
#[test]
fn any_choice_of_takes_is_one_seamless_performance() {
    let t = Temp::new("seamless");
    let (mut p, part, first) = song(&t);
    let mut takes = vec![first];
    for name in ["Second", "Third"] {
        let path = record(&p, name, 0, 1_000_000);
        let id = p
            .place_take(&path, part, name, "Recorded", 100, WAIT)
            .expect("placed");
        // Set aside.
        let clip = p.song().clips.last().expect("clip").id;
        p.apply("Aside", &[Op::RemoveClip { clip }]).expect("edit");
        takes.push(id);
    }
    let map = timeline(p.song());
    let beat = |n: usize| map.map().sample_of(n as i64 * PPQ) as u64;
    let last = (1..)
        .take_while(|&n| beat(n) < 990_000)
        .last()
        .expect("beats");
    // Which take the user last wanted in each beat; the last is never asked for.
    let mut wanted = vec![first; last + 1];
    let mut rng = Rng(7);
    for round in 0..60 {
        let from = rng.below(last - 1);
        let to = from + 1 + rng.below((last - from).min(8));
        let take = takes[rng.below(3)];
        let stretch = Stretch {
            from: beat(from),
            to: beat(to),
        };
        p.choose_take("Chosen", take, stretch).expect("chosen");
        wanted[from..to].fill(take);
        for (n, &take) in wanted.iter().enumerate().take(last) {
            for at in [beat(n) + TICK, (beat(n) + beat(n + 1)) / 2] {
                let found = heard(p.song(), &map, part, at);
                assert_eq!(found.len(), 1, "round {round}, beat {n}: {found:?}");
                assert_eq!((found[0].0, found[0].1), (take, at + 100), "beat {n}");
            }
        }
        for frame in (FADE..990_000 - FADE).step_by(97) {
            let power: f64 = heard(p.song(), &map, part, frame).iter().map(|h| h.2).sum();
            assert!(
                (power - 1.0).abs() < 1e-9,
                "round {round}, {frame}: {power}"
            );
        }
        let changes = wanted.windows(2).filter(|w| w[0] != w[1]).count();
        let clips = p.song().clips.iter().filter(|c| c.part == part).count();
        assert_eq!(clips, changes + 1, "round {round}");
    }
    let song = p.song().clone();
    while p.undo().expect("undo").is_some() {}
    while p.redo().expect("redo").is_some() {}
    assert_eq!(*p.song(), song);
}

#[test]
fn a_take_with_no_place_is_refused() {
    let t = Temp::new("no_place");
    let (mut p, part, first) = song(&t);
    let all = Stretch {
        from: 0,
        to: 400_000,
    };
    // One from before places were kept has that of its clip.
    let mut old = p.song().clone();
    old.takes.iter_mut().for_each(|t| t.home = None);
    let home = homes_of(&old, first).remove(0);
    assert_eq!((home.part, home.source_offset_frames), (part, 100));
    for take in [999, p.song().takes[0].id] {
        let clip = p.song().clips[0].id;
        let _ = p.apply("Aside", &[Op::RemoveClip { clip }]);
        assert!(p.choose_take("Chosen", take, all).is_err());
    }
    assert!(without(p.song(), 999, SampleRate::Hz48000, all).is_err());
}

/// Three passes and a bit over a stretch of 100 000 frames, played along to
/// from two bars before it.
#[test]
fn every_pass_of_a_loop_is_a_take() {
    let t = Temp::new("loop");
    let (mut p, part, first) = song(&t);
    let before = p.song().clone();
    let steps = p.undo_steps();
    let stretch = Stretch {
        from: 300_000,
        to: 400_000,
    };
    let start = 200_000;
    let (latency, played) = (100, 100_000 + 3 * 100_000);
    for (extra, passes) in [(0, 3), (40_000, 3), (60_000, 4)] {
        let path = record(&p, "Looped", start, latency + played + extra);
        let takes = p
            .loop_take(&path, part, "Looped", "Recorded", 100, stretch, WAIT)
            .expect("added");
        assert_eq!(takes.len(), passes, "{extra}");
        assert_eq!(p.undo_steps(), steps + 1);
        let song = p.song();
        let added: Vec<_> = takes.iter().map(|&t| song.take(t).unwrap()).collect();
        let names: Vec<&str> = added.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names[..3], ["Looped", "Looped, pass 2", "Looped, pass 3"]);
        assert!(added.windows(2).all(|t| t[0].file == t[1].file));

        // The last whole pass, over all of the stretch and nowhere else.
        assert_eq!(takes_heard(&p, part, 300_000 - FADE - TICK), [first]);
        for frame in [300_000 + TICK, 400_000 - TICK - FADE] {
            assert_eq!(takes_heard(&p, part, frame), [takes[2]], "at {frame}");
        }
        assert_eq!(takes_heard(&p, part, 400_000 + TICK), [first]);

        // Whichever is chosen, it is what was played at that place in its pass.
        let map = timeline(p.song());
        for (pass, &take) in takes.iter().enumerate().take(3) {
            p.choose_take("Chosen", take, stretch).expect("chosen");
            for frame in [300_000 - TICK, 300_000, 350_000, 399_000] {
                let found = heard(p.song(), &map, part, frame);
                let (_, at, _) = found
                    .iter()
                    .find(|f| f.0 == take)
                    .unwrap_or_else(|| panic!("pass {pass} at {frame}"));
                assert_eq!(at + start - 100, frame + pass as u64 * 100_000);
            }
        }
        // The run-up belongs to the first.
        let home = homes_of(p.song(), takes[0]).remove(0);
        assert!(home.source_offset_frames < 100 + TICK && home.length_frames > 199_000);
        for _ in 0..4 {
            p.undo().expect("undo");
        }
        assert_eq!(p.song(), &before);
    }

    // Stopped in the first pass: that much of it.
    let path = record(&p, "Short", start, 100 + 130_000);
    let takes = p
        .loop_take(&path, part, "Short", "Recorded", 100, stretch, WAIT)
        .expect("added");
    assert_eq!(takes.len(), 1);
    assert_eq!(takes_heard(&p, part, 320_000), takes);
    assert_eq!(takes_heard(&p, part, 340_000), [first]);
    p.undo().expect("undo");

    // And before it: nothing.
    let path = record(&p, "Early", start, 100 + 90_000);
    let refused = p.loop_take(&path, part, "Early", "Recorded", 100, stretch, WAIT);
    assert!(matches!(refused, Err(ProjectError::Invalid(_))));
    assert_eq!(p.song(), &before);

    // The file format holds it.
    let path = record(&p, "Kept", start, latency + played);
    p.loop_take(&path, part, "Kept", "Recorded", 100, stretch, WAIT)
        .expect("added");
    let song = p.song().clone();
    p.close(WAIT).expect("close");
    let p = Project::open(t.song()).expect("open");
    assert_eq!(p.song(), &song);
}

/// One from before its place was kept is found by its clip, in a lane too.
#[test]
fn a_take_that_was_moved_to_a_lane_still_has_its_place() {
    let t = Temp::new("lane-home");
    let mut p = Project::create(t.song(), "x").expect("create");
    fill(&mut p, &t.0);
    let mut song = p.song().clone();
    let clip = song.clips[0].clone();
    let lane = song.parts[0].lanes[0].id;
    song.takes.iter_mut().for_each(|t| t.home = None);
    song.clips.retain(|c| c.id == clip.id);
    (song.clips[0].part, song.clips[0].lane) = (song.parts[0].id, Some(lane));
    let homes = homes_of(&song, clip.take);
    assert_eq!(homes.len(), 1);
    assert_eq!(homes[0].at, clip.at);
    // Where it is in no lane counts first.
    let mut loose = song.clips[0].clone();
    (loose.id, loose.lane, loose.at) = (9_999, None, Position::in_song(77));
    song.clips.push(loose);
    assert_eq!(homes_of(&song, clip.take)[0].at.tick, 77);
}
