//! `daw-cli project render`: the song as it plays, to a finished file, or one
//! file per Band Part.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use tonewood_dsp::SampleRate;
use tonewood_playback::{Player, PlayerConfig, Problem};
use tonewood_project::{inspect, Id, Song, Timeline};

use crate::export_cmd::{
    aside, print_levels, Chain, Depth, ExportOptions, FileKind, Format, Written,
};

/// Frames rendered at a time.
const BLOCK: usize = 4096;

pub struct RenderOptions {
    /// The file, and the way to it.
    pub export: ExportOptions,
    /// Render with silence for audio that cannot be played.
    pub allow_missing: bool,
    /// One file per Band Part, into the folder `--out`.
    pub stems: bool,
    /// The kind of the stem files.
    pub stem_kind: Option<FileKind>,
    /// The mix as heard while this lane is recorded, instead of the song's.
    pub recording: Option<Id>,
}

/// Whether `folder`, or the closest of its parents that exists, is in `bundle`.
/// Folders are compared as files, so another spelling does not get past.
fn inside(folder: &Path, bundle: &Path) -> Result<bool, String> {
    let same = |m: fs::Metadata| (m.dev(), m.ino());
    let bundle = fs::metadata(bundle)
        .map(same)
        .map_err(|e| format!("{}: {e}", bundle.display()))?;
    let Some(existing) = folder.ancestors().find_map(|a| {
        let a = if a.as_os_str().is_empty() {
            Path::new(".")
        } else {
            a
        };
        a.canonicalize().ok()
    }) else {
        return Ok(false);
    };
    Ok(existing
        .ancestors()
        .any(|a| fs::metadata(a).map(same).is_ok_and(|a| a == bundle)))
}

/// Makes the folder `out` goes in, refusing one inside the song: its
/// recordings are only ever added to.
pub fn output_folder(song: &Path, out: &Path) -> Result<PathBuf, String> {
    let folder = match out.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let refused = || Err("write the render outside the .songproj".to_string());
    if inside(folder, song)? {
        return refused();
    }
    fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    if inside(folder, song)? {
        return refused();
    }
    Ok(folder.to_path_buf())
}

fn list(problems: &[Problem]) -> String {
    problems.iter().map(|p| format!("\n  {p}")).collect()
}

/// A render waiting under its temporary name.
struct Rendered {
    out: PathBuf,
    temporary: PathBuf,
    written: Written,
    format: Format,
    /// The rate the song played at.
    rate: SampleRate,
    /// Frames of the file before the song's first.
    early: u64,
    notes: Vec<String>,
    problems: Vec<Problem>,
}

/// The mix, or one part's stem, to a temporary file beside `out`.
fn render_one(
    song: &Path,
    document: &Song,
    stem: Option<Id>,
    out: PathBuf,
    kind: FileKind,
    options: &RenderOptions,
    export: &ExportOptions,
) -> Result<Rendered, String> {
    let allow_missing = options.allow_missing;
    let folder = output_folder(song, &out)?;
    let name = out.file_name().ok_or("--out needs a file name")?;
    let temporary = aside(&folder, name);
    let config = PlayerConfig {
        // Applied by the chain, after the limiter.
        song_fade: false,
        stem,
        recording: options.recording,
        ..PlayerConfig::default()
    };
    let (mut player, mut audio) =
        Player::open(song, document, config).map_err(|e| e.to_string())?;
    let refusal = |problems: &[Problem]| {
        format!(
            "audio is missing; nothing was rendered (--allow-missing renders it as silence):{}",
            list(problems)
        )
    };
    let problems = player.problems();
    if !allow_missing && !problems.is_empty() {
        return Err(refusal(&problems));
    }
    let (from, to) = player.extent();
    if to <= from {
        return Err("there is nothing to render".to_string());
    }
    let rate = player.sample_rate();
    let format = export.format(kind, rate, Depth::Float32)?;
    // In frames of the file.
    let scaled = |frames: i64| {
        let (file, song) = (u128::from(format.rate.as_hz()), u128::from(rate.as_hz()));
        ((frames as u128 * file + song / 2) / song) as u64
    };
    // Refused before anything is written.
    format.check_length(scaled(to - from), 2)?;
    // A time reference counts up from the song's start, so a pickup cannot be
    // given one before it.
    let early = scaled((-from).max(0));
    let description =
        (early > 0).then(|| format!("Tonewood render; starts {early} frames before the song"));
    let rendered = (|| {
        let time = scaled(from.max(0));
        let mut chain =
            Chain::create(&temporary, &out, rate, format, 2, export, time, description)?;
        if let Some(fade) = player.song_fade() {
            chain.set_fade(Box::new(move |frame| fade.gain_at(from + frame)));
        }
        player.render(&mut audio, from, to, BLOCK, |l, r| chain.push(l, r))?;
        let written = chain.finish()?;
        let problems = player.problems();
        if !allow_missing && !problems.is_empty() {
            return Err(refusal(&problems));
        }
        Ok((written, problems))
    })();
    let (written, problems) = rendered.inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })?;
    Ok(Rendered {
        temporary,
        written,
        format,
        rate,
        early,
        notes: player.notes().to_vec(),
        problems,
        out,
    })
}

/// Gives the renders their names and says what is in them.
fn deliver(renders: &[Rendered]) -> Result<(), String> {
    let renamed = renders.iter().try_for_each(|r| {
        fs::rename(&r.temporary, &r.out).map_err(|e| format!("{}: {e}", r.out.display()))
    });
    if renamed.is_err() {
        for r in renders {
            let _ = fs::remove_file(&r.temporary);
        }
        return renamed;
    }
    for r in renders {
        println!(
            "Rendered {}: {:.3} s ({} frames) at {} Hz, {}",
            r.out.display(),
            r.written.frames as f64 / r.format.rate.as_f64(),
            r.written.frames,
            r.format.rate.as_hz(),
            r.format.words()
        );
        print_levels(&r.written, &r.format, r.rate);
    }
    // The same for all of them.
    let Some(r) = renders.last() else {
        return Ok(());
    };
    if r.early > 0 {
        let early = r.early;
        let seconds = early as f64 / r.format.rate.as_f64();
        let why = if r.format.has_time() {
            "A BWF time reference cannot be negative, so it says 0"
        } else {
            "This kind of file has no time reference"
        };
        println!(
            "  note: the file starts {early} frames ({seconds:.3} s) before the song does. {why}: \
             move the file {early} frames earlier to line it up"
        );
    }
    for note in &r.notes {
        println!("  note: {note}");
    }
    for problem in &r.problems {
        println!("  warning: {problem}");
    }
    Ok(())
}

/// A part's name as part of a file name.
fn file_safe(name: &str) -> String {
    let safe = |c: char| {
        if c.is_control() || "/\\:*?\"<>|".contains(c) {
            '-'
        } else {
            c
        }
    };
    let out: String = name.chars().map(safe).take(60).collect();
    out.trim().trim_end_matches('.').to_string()
}

/// The parts with a clip, or notes and something to play them, in the active
/// arrangement, numbered as in the song.
fn stem_parts(document: &Song) -> Result<Vec<(usize, Id, String)>, String> {
    let arrangement = document.header.active_arrangement;
    let timeline = Timeline::new(document, arrangement, SampleRate::Hz48000)?;
    let clips = document.clips.iter().map(|c| (c.part, &c.at));
    let notes = document.note_clips.iter().filter(|c| {
        let instrument = document.instrument(c.lane.unwrap_or(c.part));
        instrument.is_some_and(|i| i.sound().is_some())
    });
    let playing: BTreeSet<Id> = clips
        .chain(notes.map(|c| (c.part, &c.at)))
        .filter(|(_, at)| timeline.tick_of(at).is_some())
        .map(|(part, _)| part)
        .collect();
    Ok(document
        .parts
        .iter()
        .enumerate()
        .filter(|(_, p)| playing.contains(&p.id))
        .map(|(i, p)| (i + 1, p.id, p.name.clone()))
        .collect())
}

fn render_stems(
    song: &Path,
    document: &Song,
    folder: &Path,
    options: &RenderOptions,
) -> Result<(), String> {
    if options.export.limit_dbtp.is_some() {
        return Err(
            "--limit does not go with --stems: a limiter works on the whole mix, and limited \
             stems would not add up to it"
                .to_string(),
        );
    }
    let kind = options.stem_kind.unwrap_or(FileKind::Wav);
    let parts = stem_parts(document)?;
    if parts.is_empty() {
        return Err("there is nothing to render".to_string());
    }
    let mut renders = Vec::with_capacity(parts.len());
    for (number, id, name) in &parts {
        let out = folder.join(format!(
            "{number:02} {}.{}",
            file_safe(name),
            kind.extension()
        ));
        // Its own dither noise.
        let export = ExportOptions {
            seed: options.export.seed.wrapping_add(*number as u64),
            ..options.export
        };
        let one = render_one(song, document, Some(*id), out, kind, options, &export);
        match one {
            Ok(one) => renders.push(one),
            Err(e) => {
                for r in &renders {
                    let _ = fs::remove_file(&r.temporary);
                }
                return Err(e);
            }
        }
    }
    deliver(&renders)?;
    let without: Vec<&str> = document
        .parts
        .iter()
        .filter(|p| !parts.iter().any(|(_, id, _)| *id == p.id))
        .map(|p| p.name.as_str())
        .collect();
    if !without.is_empty() {
        println!(
            "No stem for parts with nothing to play: {}",
            without.join(", ")
        );
    }
    println!(
        "{} stems, all of one length and starting together. Each is a part's sound and its share \
         of the studio room, before any limiter; together they are the mix without one.",
        renders.len()
    );
    Ok(())
}

/// Renders the active arrangement of `song` to `out`. The song fade-out comes
/// after the limiter and is part of the loudness measured.
pub fn render_song(song: &Path, out: &Path, options: RenderOptions) -> Result<(), String> {
    let found = inspect(song).map_err(|e| format!("{}: {e}", song.display()))?;
    let document = &found.document.song;
    let lanes = || document.parts.iter().flat_map(|p| &p.lanes);
    let recorded = match options.recording {
        Some(_) if options.stems => {
            return Err("--recording is for the whole mix, not --stems".to_string())
        }
        Some(id) => Some(
            lanes()
                .find(|l| l.id == id)
                .ok_or(format!("no lane {id}"))?,
        ),
        None => None,
    };
    if options.stems {
        return render_stems(song, document, out, &options);
    }
    if options.stem_kind.is_some() {
        return Err("--format goes with --stems; else the name of --out says it".to_string());
    }
    let kind = FileKind::of(out)?;
    let one = render_one(
        song,
        document,
        None,
        out.to_path_buf(),
        kind,
        &options,
        &options.export,
    )?;
    deliver(&[one])?;
    if let Some(lane) = recorded {
        println!(
            "  note: this is what is heard while {} is recorded, not the song's own mix",
            lane.name
        );
    }
    Ok(())
}
