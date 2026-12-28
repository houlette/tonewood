//! Time per saved edit and per checkpoint for a realistically full song.
//! `cargo test --release -p tonewood-project --test timing -- --ignored --nocapture`

mod common;

use std::time::{Duration, Instant};

use common::*;
use tonewood_project::model::CurvePoint;
use tonewood_project::{Op, Position, Project, Target, PPQ};

fn percentiles(label: &str, mut times: Vec<Duration>) {
    times.sort();
    let at = |p: usize| times[(times.len() - 1) * p / 100].as_secs_f64() * 1000.0;
    println!(
        "{label:<28} median {:7.3} ms  p95 {:7.3} ms  max {:7.3} ms",
        at(50),
        at(95),
        at(100)
    );
}

#[test]
#[ignore = "a measurement, not a check"]
fn time_edits_and_checkpoints() {
    let t = Temp::new("timing");
    let mut p = Project::create(t.song(), "Full").expect("create");
    let ids = fill(&mut p, &t.0);
    // 12 sections, 200 clips, 400 lines, 60 curves of 20 points.
    for n in 0..9 {
        let op = Op::DuplicateSection {
            arrangement: ids.arrangement,
            section: ids.verse,
        };
        p.apply(&format!("dup {n}"), &[op]).expect("section");
    }
    let sections: Vec<_> = p.song().sections.iter().map(|s| s.id).collect();
    let parts: Vec<_> = p.song().parts.iter().map(|x| x.id).collect();
    for i in 0..400 {
        let section = sections[i % sections.len()];
        let mut ops = vec![Op::AddLine {
            kind: "lyric".into(),
            at: Position::in_section(section, i as i64 % 32 * PPQ),
            text: "a line of lyric of the usual length".into(),
        }];
        if i < 190 {
            ops.push(Op::AddClip {
                part: parts[i % parts.len()],
                lane: None,
                take: ids.take,
                at: Position::in_section(section, 0),
                source_offset_frames: 0,
                length_frames: 4000,
            });
        }
        if i < 60 {
            ops.push(Op::SetCurve {
                arrangement: ids.arrangement,
                section: Some(section),
                target: Target::new(Some(parts[i % parts.len()]), "pan"),
                points: (0..20)
                    .map(|n| CurvePoint {
                        tick: n * PPQ,
                        value: n,
                        extra: Default::default(),
                    })
                    .collect(),
            });
        }
        p.apply("fill", &ops).expect("fill");
    }
    p.checkpoint(WAIT).expect("checkpoint");
    let size = |name| std::fs::metadata(t.song().join(name)).map_or(0, |m| m.len());
    println!(
        "project.json {} KiB, history {} KiB, {} undo steps",
        size("project.json") / 1024,
        size("journal/history.json") / 1024,
        p.undo_steps()
    );

    let (mut accepted, mut saved) = (Vec::new(), Vec::new());
    for i in 0..300 {
        let op = Op::SetLevel {
            part: ids.vocals,
            centi_db: -i,
        };
        let start = Instant::now();
        let edit = p.apply("Vocals level changed", &[op]).expect("edit");
        accepted.push(start.elapsed());
        p.wait_saved(edit.seq, WAIT).expect("saved");
        saved.push(start.elapsed());
    }
    percentiles("edit accepted (apply)", accepted);
    percentiles("edit saved (journal synced)", saved);
    let checkpoints = (0..30)
        .map(|_| {
            let start = Instant::now();
            p.checkpoint(WAIT).expect("checkpoint");
            start.elapsed()
        })
        .collect();
    percentiles("checkpoint", checkpoints);
    let path = t.song();
    drop(p);
    let opens = (0..10)
        .map(|_| {
            let start = Instant::now();
            drop(Project::open(&path).expect("open"));
            start.elapsed()
        })
        .collect();
    percentiles("open", opens);
}
