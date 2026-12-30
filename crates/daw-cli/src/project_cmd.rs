//! `daw-cli project new|info|check|click|render|effects|lanes|phase|instrument|notes`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tonewood_dsp::SampleRate;
use tonewood_project::model::Section;
use tonewood_project::{inspect, Inspection, Project, Timeline};

use crate::effects_cmd::{print_effects, run_effects_cmd};
use crate::export_cmd::{ExportOptions, FileKind};
use crate::headphones::Headphones;
use crate::lanes_cmd::{print_lanes, run_lanes_cmd};
use crate::notes_cmd::{print_instruments, print_notes, run_instrument_cmd, run_notes_cmd};
use crate::phase_cmd::print_phase;
use crate::project_render::{output_folder, render_song, RenderOptions};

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
    match song.studio_room() {
        Ok(room) => println!("  Studio Room: {}", room.title()),
        Err(name) => println!("  Studio Room: {name:?}, which this version does not have"),
    }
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
        let distance = match part.distance {
            0 => String::new(),
            d => format!("  distance {}%", f64::from(d) / 10.0),
        };
        println!(
            "  {:<18} {clips} clip(s){distance}  {}",
            part.name,
            badges.join(" · ")
        );
        for m in &part.make_room {
            let Some(owner) = song.part_of(m.key) else {
                continue;
            };
            let lane = owner.lanes.iter().find(|l| l.id == m.key);
            let lane = lane.map_or(String::new(), |l| format!(", {}", l.name));
            let band = match m.known_band() {
                Ok(band) => {
                    let [low, high] = band.range_hz();
                    format!("{low}-{high} Hz")
                }
                Err(name) => format!("{name:?}, which this version does not have"),
            };
            println!(
                "    makes room for {}{lane}: {}% ({band})",
                owner.name,
                f64::from(m.amount) / 10.0
            );
        }
    }
    print_lanes(song);
    print_instruments(song);
    print_notes(song);
    print_effects(song);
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
    output_folder(song, out)?;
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
    if action == "effects" {
        return run_effects_cmd(args);
    }
    if action == "lanes" {
        return run_lanes_cmd(args);
    }
    if action == "instrument" {
        return run_instrument_cmd(args);
    }
    if action == "notes" {
        return run_notes_cmd(args);
    }
    let mut path: Option<PathBuf> = None;
    let mut title: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut rate = None;
    let mut export = ExportOptions::default();
    let mut allow_missing = false;
    let mut cues = false;
    let mut stems = false;
    let mut stem_kind = None;
    let mut recording = None;
    while let Some(arg) = args.next() {
        if action == "render" && export.flag(&arg, &mut args)? {
            continue;
        }
        match arg.as_str() {
            "--title" if action == "new" => {
                title = Some(args.next().ok_or("missing value for --title")?);
            }
            "--out" if action == "click" || action == "render" => {
                out = Some(args.next().ok_or("missing value for --out")?.into());
            }
            "--sample-rate" if action == "click" => {
                let hz = args.next().ok_or("missing value for --sample-rate")?;
                let hz = hz.parse().map_err(|_| "invalid --sample-rate")?;
                rate = Some(SampleRate::try_from_hz(hz).map_err(|e| e.to_string())?);
            }
            "--cues" if action == "click" => cues = true,
            "--stems" if action == "render" => stems = true,
            "--format" if action == "render" => {
                let name = args.next().ok_or("missing value for --format")?;
                stem_kind = Some(FileKind::from_name(&name)?);
            }
            "--recording" if action == "render" => {
                let id = args.next().ok_or("missing value for --recording")?;
                let bad = |_| "--recording takes the id of a lane";
                recording = Some(id.parse().map_err(bad)?);
            }
            "--allow-missing" if action == "render" => allow_missing = true,
            flag if flag.starts_with('-') => return Err(format!("unknown flag '{flag}'")),
            _ if path.is_none() => path = Some(PathBuf::from(arg)),
            _ => return Err(format!("unexpected argument '{arg}'")),
        }
    }
    if !["new", "info", "check", "click", "render", "phase"].contains(&action.as_str()) {
        return Err(
            "project needs new, info, check, click, render, effects, lanes, phase, instrument or notes"
                .to_string(),
        );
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
        "click" => {
            let out = out.ok_or("missing --out")?;
            render_click(&path, &out, rate.unwrap_or_default(), cues)?;
        }
        "render" => render_song(
            &path,
            &out.ok_or("missing --out")?,
            RenderOptions {
                export,
                allow_missing,
                stems,
                stem_kind,
                recording,
            },
        )?,
        "phase" => print_phase(&path, &inspect(&path).map_err(failed)?.document.song)?,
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
