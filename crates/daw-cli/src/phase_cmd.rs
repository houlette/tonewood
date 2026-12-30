//! `daw-cli project phase`: whether lanes that recorded one performance add up.

use std::path::Path;

use tonewood_dsp::{PhaseReport, PhaseVerdict};
use tonewood_playback::{phase_check, PhasePair};
use tonewood_project::{Op, Song};

/// What to tell someone about `b` against `a`.
fn advice(report: &PhaseReport, [a, b]: [&str; 2], hz: f64) -> String {
    let lost = |db: f64| {
        if db < 40.0 {
            format!("{db:.1} dB")
        } else {
            "nearly everything".to_string()
        }
    };
    let now = lost(report.lost_db);
    let then = lost(report.lost_lined_up_db);
    let (late, first) = if report.late < 0.0 { (a, b) } else { (b, a) };
    let frames = report.late.abs();
    let comes = format!(
        "{late} comes {:.2} ms ({frames:.0} frames) after {first}",
        frames * 1000.0 / hz
    );
    match report.verdict() {
        PhaseVerdict::Unrelated => "two performances, or too different to line up".to_string(),
        PhaseVerdict::InStep => format!("in step; {now} is lost"),
        PhaseVerdict::TurnOver => format!(
            "{b} is upside down against {a}. {now} is lost; with one of them turned over, {}",
            lost(report.lost_turned_db)
        ),
        PhaseVerdict::LineUp => format!("{comes}. {now} is lost; lined up, {then}"),
        PhaseVerdict::TurnOverAndLineUp => format!(
            "{comes}, and upside down. {now} is lost; with one turned over and lined up, {then}"
        ),
    }
}

pub fn print_phase(path: &Path, song: &Song) -> Result<(), String> {
    let check = phase_check(path, song).map_err(|e| format!("{}: {e}", path.display()))?;
    let take = |id| song.takes.iter().find(|t| t.id == id);
    println!("{}", song.header.title);
    for pair in &check.pairs {
        let PhasePair {
            part,
            lanes,
            takes,
            from,
            report,
        } = pair;
        let part = song.parts.iter().find(|p| p.id == *part);
        let name = |id| {
            let lane = part.and_then(|p| p.lanes.iter().find(|l| l.id == id));
            lane.map_or("", |l| &*l.name)
        };
        let [a, b] = lanes.map(name);
        let [first, second] = takes.map(|id| take(id).map_or("", |t| &*t.name));
        let hz = f64::from(take(takes[0]).map_or(48_000, |t| t.sample_rate));
        println!(
            "  {a} and {b}, from {} ({first} and {second}):",
            clock(*from as f64 / hz)
        );
        println!(
            "    {}",
            match report {
                Some(report) => advice(report, [a, b], hz),
                None => "too little of both to tell".to_string(),
            }
        );
        let flags: String = pair.remedy(song).iter().map(flag).collect();
        if !flags.is_empty() {
            println!(
                "    To put it right: lanes ... set --id {}{flags}",
                lanes[1]
            );
        }
    }
    for problem in &check.problems {
        println!("  {} {}; not compared", problem.file, problem.kind);
    }
    if check.pairs.is_empty() {
        println!("  No two lanes of a part play at the same time");
    }
    Ok(())
}

/// How `daw-cli project lanes` does it.
fn flag(op: &Op) -> String {
    match op {
        Op::SetLaneTurnedOver { turned_over, .. } => {
            format!(" --turned-over {}", if *turned_over { "yes" } else { "no" })
        }
        Op::SetLaneShift { frames, .. } => format!(" --shift {frames}"),
        _ => String::new(),
    }
}

/// Minutes and seconds, to a tenth.
fn clock(secs: f64) -> String {
    let tenths = (secs.abs() * 10.0).round() as u64;
    let sign = if secs < 0.0 && tenths > 0 { "-" } else { "" };
    let (minutes, rest) = (tenths / 600, tenths % 600);
    format!("{sign}{minutes}:{:02}.{}", rest / 10, rest % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_advice_read_as_meant() {
        assert_eq!(clock(0.0), "0:00.0");
        assert_eq!(clock(59.96), "1:00.0");
        assert_eq!(clock(-0.5), "-0:00.5");
        assert_eq!(clock(754.32), "12:34.3");
        let report = PhaseReport {
            alike: 0.9,
            late: -48.0,
            flipped: false,
            lost_db: 4.0,
            lost_turned_db: 6.0,
            lost_lined_up_db: 0.2,
        };
        let said = advice(&report, ["Neck", "Body"], 48_000.0);
        assert_eq!(
            said,
            "Neck comes 1.00 ms (48 frames) after Body. 4.0 dB is lost; lined up, 0.2 dB"
        );
        let report = PhaseReport {
            alike: 0.2,
            ..report
        };
        assert!(advice(&report, ["Neck", "Body"], 48_000.0).starts_with("two performances"));
    }
}
