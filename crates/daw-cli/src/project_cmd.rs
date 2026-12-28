//! `daw-cli project new|info|check|click`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tonewood_dsp::SampleRate;
use tonewood_project::model::Section;
use tonewood_project::{inspect, Inspection, Project, Timeline};

use crate::headphones::Headphones;

/// Minutes, seconds and milliseconds.
fn clock(seconds: f64) -> String {
    let ms = (seconds * 1000.0).round() as u64;
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

fn signatures(section: &Section, song: &tonewood_project::model::TimeSignature) -> String {
    let first = section.time_signature.as_ref().unwrap_or(song);
    let mut out = format!("{}/{}", first.beats, first.unit);
    for c in &section.signatures {
        out += &format!(", {}/{}", c.beats, c.unit);
    }
    out
}

/// The section's own tempo points, if any.
fn tempo(section: &Section) -> String {
    let points: Vec<String> = section
        .tempo
        .iter()
        .map(|p| (f64::from(p.milli_bpm) / 1000.0).to_string())
        .collect();
    if points.is_empty() {
        String::new()
    } else {
        format!(" at {} BPM", points.join(" -> "))
    }
}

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
        let timeline = match Timeline::new(song, a.id, SampleRate::Hz48000) {
            Ok(t) => t,
            Err(e) => {
                println!("    {e}");
                continue;
            }
        };
        let map = timeline.map();
        let rate = map.sample_rate().as_f64();
        for placed in timeline.sections() {
            let Some(section) = song.section(placed.section) else {
                continue;
            };
            let start = map.sample_of(placed.start_tick) as f64 / rate;
            let end = placed.start_tick + placed.length_ticks;
            let bars = map.beat_at(end - 1).bar - map.beat_at(placed.start_tick).bar + 1;
            println!(
                "    {:>9}  {:<20} {bars} bar(s) of {}{}",
                clock(start),
                section.name,
                signatures(section, &h.time_signature),
                tempo(section)
            );
        }
        let end = map.sample_of(timeline.end_tick()) as f64 / rate;
        println!("    {:>9}  end", clock(end));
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

/// Renders the click, and cues if asked, of the active arrangement.
fn render_click(song: &Path, out: &Path, rate: SampleRate, cues: bool) -> Result<(), String> {
    let found = inspect(song).map_err(|e| format!("{}: {e}", song.display()))?;
    // A song's recordings are only ever added to; keep renders out of it.
    let folder = match out.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let resolve = |p: &Path| {
        p.canonicalize()
            .map_err(|e| format!("{}: {e}", p.display()))
    };
    let bundle = resolve(song)?;
    let target = out.canonicalize().or_else(|_| resolve(folder))?;
    if target.starts_with(&bundle) {
        return Err("write the render outside the .songproj".to_string());
    }
    let phones = Headphones::new(&found.document.song, rate, cues)?;
    if phones.timeline.sections().is_empty() {
        return Err("the arrangement has no sections".to_string());
    }
    phones.write_cue_bus(out)?;
    println!(
        "Rendered {} for the headphones: {} at {} Hz, {}",
        out.display(),
        clock(phones.frames() as f64 / rate.as_f64()),
        rate.as_hz(),
        if cues { "click and cues" } else { "click" }
    );
    Ok(())
}

pub fn run_project_cmd(args: Vec<String>) -> Result<(), String> {
    let mut args = args.into_iter();
    let action = args.next().unwrap_or_default();
    let mut path: Option<PathBuf> = None;
    let mut title: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut rate = SampleRate::Hz48000;
    let mut cues = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--title" if action == "new" => {
                title = Some(args.next().ok_or("missing value for --title")?);
            }
            "--out" if action == "click" => {
                out = Some(args.next().ok_or("missing value for --out")?.into());
            }
            "--sample-rate" if action == "click" => {
                let hz = args.next().ok_or("missing value for --sample-rate")?;
                let hz = hz.parse().map_err(|_| "invalid --sample-rate")?;
                rate = SampleRate::try_from_hz(hz).map_err(|e| e.to_string())?;
            }
            "--cues" if action == "click" => cues = true,
            flag if flag.starts_with('-') => return Err(format!("unknown flag '{flag}'")),
            _ if path.is_none() => path = Some(PathBuf::from(arg)),
            _ => return Err(format!("unexpected argument '{arg}'")),
        }
    }
    if !["new", "info", "check", "click"].contains(&action.as_str()) {
        return Err("project needs new, info, check or click".to_string());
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
        "click" => render_click(&path, &out.ok_or("missing --out")?, rate, cues)?,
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
