//! `daw-cli project new|info|check`.

use std::path::PathBuf;
use std::time::Duration;

use tonewood_project::{inspect, Inspection, Project, PPQ};

fn print_info(found: &Inspection) {
    let song = &found.document.song;
    let h = &song.header;
    println!(
        "{}\n  {} {}, {:.1} BPM, {}/{}, format {}",
        h.title,
        h.key.tonic,
        h.key.mode,
        f64::from(h.tempo_milli_bpm) / 1000.0,
        h.time_signature.beats,
        h.time_signature.unit,
        found.document.format_version
    );
    for a in &song.arrangements {
        let active = if a.id == h.active_arrangement {
            " (active)"
        } else {
            ""
        };
        println!("  Arrangement {}{active}", a.name);
        for section in a.order.iter().filter_map(|&id| song.section(id)) {
            let ts = section.time_signature.as_ref().unwrap_or(&h.time_signature);
            let bars = section.length_ticks as f64 / ts.bar_ticks().max(PPQ / 8) as f64;
            println!(
                "    {:<20} {bars} bar(s) of {}/{}",
                section.name, ts.beats, ts.unit
            );
        }
    }
    for part in &song.parts {
        let b = &part.badges;
        let capo = b.capo.map(|c| format!("Capo {c}"));
        let badges: Vec<&str> = [&b.tuning, &capo, &b.pickup, &b.mic]
            .into_iter()
            .filter_map(|x| x.as_deref())
            .collect();
        let clips = song.clips.iter().filter(|c| c.part == part.id).count();
        println!(
            "  {:<18} {clips} clip(s)  {}",
            part.name,
            badges.join(" · ")
        );
    }
    println!(
        "  {} take(s), {} undo and {} redo step(s)",
        song.takes.len(),
        found.undo_steps,
        found.redo_steps
    );
}

/// Prints what is wrong with a song; true if nothing is.
fn print_check(found: &Inspection) -> bool {
    let report = &found.report;
    if found.in_use {
        println!("note: the song is open elsewhere and may be in the middle of saving");
    }
    if report.recovered_edits > 0 {
        println!(
            "note: {} edit(s) are in the journal and not yet in project.json; opening the song \
             writes them there",
            report.recovered_edits
        );
    }
    for file in &report.unreferenced_audio {
        println!("note: {file} is not used by the song; it can be added as a take");
    }
    for problem in &report.problems {
        println!("problem: {problem}");
    }
    for file in &report.missing_audio {
        println!("problem: {file} is missing or damaged");
    }
    report.problems.is_empty() && report.missing_audio.is_empty()
}

pub fn run_project_cmd(args: Vec<String>) -> Result<(), String> {
    let mut args = args.into_iter();
    let action = args.next().unwrap_or_default();
    let mut path: Option<PathBuf> = None;
    let mut title: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--title" if action == "new" => {
                title = Some(args.next().ok_or("missing value for --title")?);
            }
            flag if flag.starts_with('-') => return Err(format!("unknown flag '{flag}'")),
            _ if path.is_none() => path = Some(PathBuf::from(arg)),
            _ => return Err(format!("unexpected argument '{arg}'")),
        }
    }
    if !["new", "info", "check"].contains(&action.as_str()) {
        return Err("project needs new, info or check".to_string());
    }
    let path = path.ok_or("missing the path of a .songproj")?;
    let failed = |e: tonewood_project::ProjectError| format!("{}: {e}", path.display());
    match action.as_str() {
        "new" => {
            let title = title.unwrap_or_else(|| {
                path.file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
            Project::create(&path, &title)
                .and_then(|p| p.close(Duration::from_secs(60)))
                .map_err(failed)?;
            println!("Created {}", path.display());
        }
        "info" => print_info(&inspect(&path).map_err(failed)?),
        _ => {
            if !print_check(&inspect(&path).map_err(failed)?) {
                return Err(format!("{} has problems", path.display()));
            }
            println!("{} is sound", path.display());
        }
    }
    Ok(())
}
