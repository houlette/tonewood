//! P2.2 headless coverage of the `.songproj` bundle, through the same API the
//! app will use.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_project::{inspect, Op, Position, Project, ProjectError, PPQ};

use crate::graph_checks::GraphCheck;

const WAIT: Duration = Duration::from_secs(60);

pub(crate) type Outcome = Result<String, String>;

pub(crate) fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub(crate) fn ensure(ok: bool, what: &str) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(what.to_string())
    }
}

/// A folder of its own for one check, removed afterwards.
fn in_folder(tag: &str, check: impl FnOnce(&Path) -> Outcome) -> Outcome {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir: PathBuf =
        std::env::temp_dir().join(format!("tonewood_cli_{tag}_{}_{nanos}", std::process::id()));
    fs::create_dir_all(&dir).map_err(text)?;
    let result = check(&dir);
    let _ = fs::remove_dir_all(&dir);
    result
}

/// A song with a section, a take, a clip and a lyric.
fn song(dir: &Path) -> Result<Project, String> {
    let mut p = Project::create(dir.join("Check.songproj"), "Check").map_err(text)?;
    let arrangement = p.song().arrangements[0].id;
    let part = p.song().parts[0].id;
    let section = p
        .apply(
            "Section added",
            &[Op::AddSection {
                arrangement,
                index: 0,
                name: "Verse".into(),
                length_ticks: 32 * PPQ,
                time_signature: None,
            }],
        )
        .map_err(text)?
        .created[0];
    let source = dir.join("Take.wav");
    let audio = [0.25_f32; 480];
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    write_bwf_wav(&source, &spec, &[&audio]).map_err(text)?;
    let take = p.adopt_take(&source, "Take 1", WAIT).map_err(text)?;
    p.apply(
        "Take placed",
        &[
            Op::AddClip {
                part,
                lane: None,
                take,
                at: Position::in_section(section, 0),
                source_offset_frames: 0,
                length_frames: 480,
            },
            Op::AddLine {
                kind: "lyric".into(),
                at: Position::in_section(section, PPQ),
                text: "Down by the water".into(),
            },
        ],
    )
    .map_err(text)?;
    p.flush(WAIT).map_err(text)?;
    Ok(p)
}

fn check_round_trip(dir: &Path) -> Outcome {
    let p = song(dir)?;
    let (path, saved) = (p.path().to_path_buf(), p.song().clone());
    p.close(WAIT).map_err(text)?;
    let file = path.join("project.json");
    let json = fs::read_to_string(&file).map_err(text)?;
    let marked = json.replace("\"mode\": \"major\"", "\"mode\": \"major\", \"x_new\": [7]");
    ensure(marked != json, "nothing to mark")?;
    fs::write(&file, marked).map_err(text)?;
    let mut p = Project::open(&path).map_err(text)?;
    p.apply("Title", &[Op::SetTitle("Changed".into())])
        .map_err(text)?;
    p.undo().map_err(text)?;
    ensure(p.song().takes == saved.takes, "takes changed")?;
    ensure(p.song().clips == saved.clips, "clips changed")?;
    p.close(WAIT).map_err(text)?;
    let after = fs::read_to_string(&file).map_err(text)?;
    ensure(after.contains("x_new"), "an unknown field was lost")?;
    Ok("reopened equal; unknown field kept".into())
}

fn check_undo_across_reopen(dir: &Path) -> Outcome {
    let p = song(dir)?;
    let (path, end) = (p.path().to_path_buf(), p.song().clone());
    let steps = p.undo_steps();
    drop(p);
    let mut p = Project::open(&path).map_err(text)?;
    while p.undo().map_err(text)?.is_some() {}
    ensure(p.song().clips.is_empty(), "undo left a clip")?;
    ensure(path.join("Audio/Take.wav").is_file(), "undo removed audio")?;
    drop(p);
    let mut p = Project::open(&path).map_err(text)?;
    while p.redo().map_err(text)?.is_some() {}
    ensure(p.song() == &end, "redo did not return to the end")?;
    Ok(format!("{steps} steps undone and redone across restarts"))
}

fn check_torn_journal(dir: &Path) -> Outcome {
    let mut p = song(dir)?;
    let path = p.path().to_path_buf();
    p.checkpoint(WAIT).map_err(text)?;
    let before = p.song().clone();
    p.apply("Tempo", &[Op::SetTempo { milli_bpm: 92_000 }])
        .map_err(text)?;
    let after = p.song().clone();
    p.flush(WAIT).map_err(text)?;
    let log = path.join("journal/edits.log");
    let whole = fs::read(&log).map_err(text)?;
    // As if the process had died here, part way through each write.
    let crash = dir.join("Crash.songproj");
    for sub in ["journal", "Audio"] {
        fs::create_dir_all(crash.join(sub)).map_err(text)?;
    }
    for file in ["project.json", "journal/history.json", "Audio/Take.wav"] {
        fs::copy(path.join(file), crash.join(file)).map_err(text)?;
    }
    let header = whole.iter().position(|&b| b == b'\n').unwrap_or(0) + 1;
    for cut in header..=whole.len() {
        fs::write(crash.join("journal/edits.log"), &whole[..cut]).map_err(text)?;
        let found = inspect(&crash).map_err(text)?.document.song;
        let expected = if cut == whole.len() { &after } else { &before };
        ensure(&found == expected, &format!("wrong song when cut at {cut}"))?;
    }
    Ok(format!("{} cut points", whole.len() - header + 1))
}

fn check_newer_format(dir: &Path) -> Outcome {
    let p = song(dir)?;
    let path = p.path().to_path_buf();
    p.close(WAIT).map_err(text)?;
    let file = path.join("project.json");
    let json = fs::read_to_string(&file).map_err(text)?;
    let newer = json.replace("\"format_version\": 1", "\"format_version\": 99");
    fs::write(&file, &newer).map_err(text)?;
    let refused = matches!(Project::open(&path), Err(ProjectError::NewerFormat(99)));
    ensure(refused, "a newer format was opened")?;
    ensure(fs::read_to_string(&file).map_err(text)? == newer, "changed")?;
    Ok("format 99 refused and left untouched".into())
}

pub(crate) fn run(name: &'static str, check: fn(&Path) -> Outcome) -> GraphCheck {
    let result = in_folder(name, check);
    GraphCheck {
        name,
        passed: result.is_ok(),
        detail: result.unwrap_or_else(|e| e),
        residual_dbfs: None,
    }
}

pub fn run_project_checks() -> Vec<GraphCheck> {
    vec![
        run("songproj_round_trip", check_round_trip),
        run("songproj_undo_across_reopen", check_undo_across_reopen),
        run("songproj_torn_journal", check_torn_journal),
        run("songproj_newer_format", check_newer_format),
    ]
}
