//! Moving, copying and removing sections takes the right bars of every
//! recording along.

mod common;

use common::*;
use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_project::{homes_of, Id, Op, Project, Song, Stretch, Timeline, PPQ};

/// 10 ms at 48 kHz.
const FADE: i64 = 480;
const BAR: i64 = 4 * PPQ;

fn timeline(song: &Song) -> Timeline {
    Timeline::new(song, song.header.active_arrangement, SampleRate::Hz48000).expect("timeline")
}

fn arrangement(p: &Project) -> Id {
    p.song().header.active_arrangement
}

fn order(p: &Project) -> Vec<Id> {
    p.song()
        .arrangement(arrangement(p))
        .expect("it")
        .order
        .clone()
}

/// The frame of the take heard at `frame` with each clip's power there.
fn heard(song: &Song, timeline: &Timeline, frame: i64) -> Vec<(i64, f64)> {
    let ease = |x: f64| x * x * (3.0 - 2.0 * x);
    let clips = song.clips.iter().filter_map(|c| {
        let start = timeline.map().sample_of(timeline.tick_of(&c.at)?);
        let (gone, length) = (frame - start, c.length_frames as i64);
        if !(0..length).contains(&gone) {
            return None;
        }
        let mut power = 1.0;
        if gone < c.fade_in_frames as i64 {
            power *= ease(gone as f64 / c.fade_in_frames as f64);
        }
        if length - gone < c.fade_out_frames as i64 {
            power *= ease((length - gone) as f64 / c.fade_out_frames as f64);
        }
        Some((c.source_offset_frames as i64 + gone, power))
    });
    clips.filter(|c| c.1 > 0.0).collect()
}

/// A song that was recorded in one go, and then divided into sections of these
/// many bars. Another arrangement has them as well.
fn song(t: &Temp, milli_bpm: u32, bars: &[i64]) -> (Project, Id, Vec<Id>) {
    let mut p = Project::create(t.song(), "x").expect("create");
    p.apply("Tempo", &[Op::SetTempo { milli_bpm }]).expect("ok");
    let path = p.take_path("All").expect("free name");
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    let end = timeline(p.song()).map().sample_of(20 * BAR);
    write_bwf_wav(&path, &spec, &[&vec![0.1; end as usize]]).expect("wav");
    let part = p.song().parts[1].id;
    let take = p
        .place_take(&path, part, "All", "Recorded", 0, WAIT)
        .expect("placed");
    let mut ids = Vec::new();
    for (index, bars) in bars.iter().enumerate() {
        let edit = Op::AddSection {
            arrangement: arrangement(&p),
            index,
            name: format!("S{index}"),
            length_ticks: bars * BAR,
            time_signature: None,
        };
        ids.push(p.arrange("Section", &[edit]).expect("added").created[0]);
    }
    assert_eq!(p.song().clips.len(), 1, "naming bars cuts nothing");
    let copy_of = arrangement(&p);
    let name = "B".to_string();
    p.apply("B", &[Op::AddArrangement { name, copy_of }])
        .expect("arrangement");
    (p, take, ids)
}

/// Checks that every section sounds as the one it was, at `was[id]` ticks.
fn check(p: &Project, was: &[(Id, i64)], what: &str) {
    let song = p.song();
    let now = timeline(song);
    let original = |tick: i64| {
        // One tempo throughout, so that this is where it was recorded.
        now.map().sample_of(tick)
    };
    let sections = now.sections();
    for (i, placed) in sections.iter().enumerate() {
        let from = was.iter().find(|w| w.0 == placed.section).expect("known").1;
        let start = now.map().sample_of(placed.start_tick);
        let end = now.map().sample_of(placed.start_tick + placed.length_ticks);
        let shift = original(from) - start;
        assert!(
            i > 0 || heard(song, &now, -1).is_empty(),
            "{what}: before the song"
        );
        let next = sections.get(i + 1);
        let joined = next.is_some_and(|n| {
            was.iter()
                .any(|w| (w.0, w.1) == (n.section, from + placed.length_ticks))
        });
        // From its first frame, as nothing is faded in on the beat.
        for frame in [
            start,
            start + 1,
            start + FADE + 9,
            (start + end) / 2,
            end - FADE - 9,
        ] {
            let found = heard(song, &now, frame);
            let full: Vec<_> = found.iter().filter(|h| h.1 > 0.97).collect();
            assert_eq!(full.len(), 1, "{what}: {found:?} at {frame} in section {i}");
            let off = full[0].0 - frame - shift;
            assert!(off.abs() <= 2, "{what}: off by {off} in section {i}");
        }
        for frame in end - FADE - 9..end + FADE + 9 {
            if next.is_none() {
                break;
            }
            let power: f64 = heard(song, &now, frame).iter().map(|h| h.1).sum();
            // Before its first frame a recording has nothing to fade in.
            let first = next.is_some_and(|n| was.contains(&(n.section, 0)));
            let least = match (joined, first) {
                (true, _) => 0.999,
                (_, true) => 0.0,
                _ => 0.4,
            };
            assert!((least..1.6).contains(&power), "{what}: power {power}");
            assert!(!joined || power < 1.001, "{what}: swells to {power}");
        }
    }
}

fn starts(p: &Project) -> Vec<(Id, i64)> {
    let laid = timeline(p.song());
    laid.sections()
        .iter()
        .map(|s| (s.section, s.start_tick))
        .collect()
}

#[test]
fn a_moved_section_takes_its_bars_along_and_back() {
    let t = Temp::new("move");
    let (mut p, take, ids) = song(&t, 120_000, &[4, 4, 8, 2]);
    let was = starts(&p);
    let before = p.song().clone();
    let steps = p.undo_steps();
    let swap = |p: &mut Project, section, to_index| {
        let edit = Op::MoveSection {
            arrangement: arrangement(p),
            section,
            to_index,
        };
        p.arrange("Moved", &[edit]).expect("moved");
    };
    swap(&mut p, ids[1], 2);
    assert_eq!(order(&p), [ids[0], ids[2], ids[1], ids[3]]);
    check(&p, &was, "moved");
    assert_eq!(p.song().clips.len(), 4);
    // What rings past the last section stays with it.
    let now = timeline(p.song());
    let rings = now.map().sample_of(19 * BAR);
    assert_eq!(heard(p.song(), &now, rings), [(rings, 1.0)]);
    // The take can still be chosen, and is where it was.
    let (from, to) = (now.map().sample_of(4 * BAR), now.map().sample_of(6 * BAR));
    let stretch = Stretch {
        from: from as u64,
        to: to as u64,
    };
    let chosen = p.song().clone();
    p.choose_take("Chose", take, stretch).expect("chosen");
    check(&p, &was, "chosen");
    p.undo().expect("undone");
    assert_eq!(*p.song(), chosen);

    swap(&mut p, ids[1], 1);
    check(&p, &was, "moved back");
    assert_eq!(p.undo_steps(), steps + 2, "one step each");
    p.undo().expect("undone");
    p.undo().expect("undone");
    assert_eq!(*p.song(), before);
}

#[test]
fn any_order_of_edits_keeps_what_each_section_is() {
    for seed in 1..=12 {
        let t = Temp::new("any");
        let mut rng = Rng(seed * 7919);
        let tempo = [120_000, 97_300, 143_210][seed as usize % 3];
        let (mut p, take, _) = song(&t, tempo, &[4, 2, 8, 3]);
        let mut was = starts(&p);
        let other = p.song().arrangements[1].id;
        let first = arrangement(&p);
        for step in 0..14 {
            let order = order(&p);
            let section = rng.pick(&order).expect("one");
            let arrangement = arrangement(&p);
            let edit = match rng.below(6) {
                0 if order.len() < 9 => Op::DuplicateSection {
                    arrangement,
                    section,
                },
                1 if order.len() > 2 => Op::DeleteSection {
                    arrangement,
                    section,
                },
                2 => Op::SetActiveArrangement {
                    arrangement: if arrangement == first { other } else { first },
                },
                _ => Op::MoveSection {
                    arrangement,
                    section,
                    to_index: rng.below(order.len()),
                },
            };
            let what = format!("seed {seed}, step {step}, {edit:?}");
            let done = p
                .arrange("Changed", std::slice::from_ref(&edit))
                .expect(&what);
            if let Op::DuplicateSection { section, .. } = edit {
                let now = self::order(&p);
                let copy = now[now.iter().position(|&s| s == section).expect("it") + 1];
                assert!(done.created.contains(&copy), "{what}");
                let from = was.iter().find(|w| w.0 == section).expect("known").1;
                was.push((copy, from));
            }
            check(&p, &was, &what);
        }
        // Every piece of the take lies where it is heard.
        let now = timeline(p.song());
        for home in homes_of(p.song(), take) {
            let Some(tick) = now.tick_of(&home.at) else {
                continue;
            };
            let middle = home.length_frames as i64 / 2;
            let found = heard(p.song(), &now, now.map().sample_of(tick) + middle);
            let there = home.source_offset_frames as i64 + middle;
            assert!(
                found.iter().any(|h| (h.0 - there).abs() <= 2),
                "seed {seed}"
            );
        }
        while p.undo().expect("undo").is_some() {}
        assert!(p.song().takes.is_empty());
    }
}

#[test]
fn what_starts_just_before_a_bar_line_or_rings_past_it_is_not_cut() {
    let t = Temp::new("near");
    let (mut p, take, ids) = song(&t, 120_000, &[4, 4]);
    let part = p.song().parts[2].id;
    let beat = 24_000;
    let mut add = |tick: i64, length_frames| {
        let edit = Op::AddClip {
            part,
            lane: None,
            take,
            at: timeline(p.song()).position_of(tick),
            source_offset_frames: 0,
            length_frames,
        };
        p.apply("Clip", &[edit]).expect("added").created[0]
    };
    let pickup = add(4 * BAR - PPQ / 2, 4 * beat);
    let ringing = add(4 * BAR - 2 * PPQ, 2 * beat + beat / 2);
    let edit = Op::MoveSection {
        arrangement: arrangement(&p),
        section: ids[1],
        to_index: 0,
    };
    p.arrange("Moved", &[edit]).expect("moved");
    let at = |id| {
        let clip = p.song().clips.iter().find(|c| c.id == id).expect("whole");
        (clip.at.section, clip.at.tick, clip.length_frames)
    };
    assert_eq!(at(pickup), (Some(ids[1]), -PPQ / 2, 4 * beat));
    assert_eq!(
        at(ringing),
        (Some(ids[0]), 4 * BAR - 2 * PPQ, 2 * beat + beat / 2)
    );
}

#[test]
fn a_shorter_or_longer_section_moves_what_follows() {
    let t = Temp::new("length");
    let (mut p, _, ids) = song(&t, 120_000, &[4, 4, 4]);
    let was = starts(&p);
    let set = |p: &mut Project, section, bars: i64| {
        let edit = Op::SetSectionLength {
            section,
            length_ticks: bars * BAR,
        };
        p.arrange("Length", &[edit]).expect("set");
    };
    set(&mut p, ids[1], 2);
    check(&p, &was, "shorter");
    set(&mut p, ids[1], 6);
    // The bars that were added are silent.
    let now = timeline(p.song());
    assert!(heard(p.song(), &now, now.map().sample_of(8 * BAR)).is_empty());
    let last = now.map().sample_of(10 * BAR + 9);
    assert_eq!(
        heard(p.song(), &now, last)[0].0,
        now.map().sample_of(8 * BAR + 9)
    );
    // The last one only takes in what was there, or lets go of it.
    let clips = p.song().clips.len();
    set(&mut p, ids[2], 8);
    set(&mut p, ids[2], 2);
    assert_eq!(p.song().clips.len(), clips);
}
