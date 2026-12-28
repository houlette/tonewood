//! `daw-cli project render`: the song as it plays, to a Broadcast WAV.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use tonewood_dsp::{
    BwfStreamWriter, LoudnessMeter, LoudnessReport, SampleRate, WavBitDepth, WavSpec,
};
use tonewood_playback::{Player, PlayerConfig, Problem};
use tonewood_project::inspect;

/// Frames rendered at a time.
const BLOCK: usize = 4096;

pub struct RenderOptions {
    /// `None` is the takes' own rate.
    pub rate: Option<SampleRate>,
    pub depth: WavBitDepth,
    /// Render with silence for audio that cannot be played.
    pub allow_missing: bool,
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

/// Loudness and true peak, on one line.
fn loudness(report: &LoudnessReport) -> String {
    let lufs = |x: f64| {
        if x.is_finite() {
            format!("{x:.1} LUFS")
        } else {
            "too quiet or short to measure".to_string()
        }
    };
    format!(
        "loudness {}, loudest 3 s {}, true peak {:.2} dBTP",
        lufs(report.integrated),
        lufs(report.max_short_term),
        report.true_peak
    )
}

/// Renders the active arrangement of `song` to `out`.
pub fn render_song(song: &Path, out: &Path, options: RenderOptions) -> Result<(), String> {
    let found = inspect(song).map_err(|e| format!("{}: {e}", song.display()))?;
    let folder = output_folder(song, out)?;
    let name = out.file_name().ok_or("--out needs a file name")?;
    let config = PlayerConfig {
        sample_rate: options.rate,
        ..PlayerConfig::default()
    };
    let (mut player, mut audio) =
        Player::open(song, &found.document.song, config).map_err(|e| e.to_string())?;
    let refusal = |problems: &[Problem]| {
        format!(
            "audio is missing; nothing was rendered (--allow-missing renders it as silence):{}",
            list(problems)
        )
    };
    let problems = player.problems();
    if !options.allow_missing && !problems.is_empty() {
        return Err(refusal(&problems));
    }
    let (from, to) = player.extent();
    if to <= from {
        return Err("there is nothing to render".to_string());
    }
    let rate = player.sample_rate();
    let frames = (to - from) as u64;
    // Refused before anything is written: a WAV ends at 4 GiB.
    if frames.saturating_mul(2 * options.depth.bytes_per_sample() as u64)
        > u64::from(u32::MAX) - 4096
    {
        return Err("the song is too long for a WAV file".to_string());
    }

    let mut spec = WavSpec::new(rate, 2, options.depth);
    // A time reference counts up from the song's start, so a pickup cannot be
    // given one before it.
    let early = (-from).max(0);
    spec.time_reference = from.max(0) as u64;
    if early > 0 {
        spec.description = format!("Tonewood render; starts {early} frames before the song");
    }
    // Written aside and renamed, so a failure leaves no half a render and an
    // existing file, or a link to a take, is never written into.
    let mut aside = name.to_os_string();
    aside.push(format!(".{}.part", std::process::id()));
    let aside = folder.join(aside);
    let text = |e: tonewood_dsp::WavError| format!("{}: {e}", out.display());
    let rendered = (|| {
        let mut wav = BwfStreamWriter::create(&aside, &spec).map_err(text)?;
        let mut interleaved = Vec::with_capacity(2 * BLOCK);
        let mut peak = 0.0_f32;
        let mut meter = LoudnessMeter::new(rate);
        player.render(&mut audio, from, to, BLOCK, |left, right| {
            interleaved.clear();
            interleaved.extend(left.iter().zip(right).flat_map(|(&l, &r)| [l, r]));
            peak = interleaved.iter().fold(peak, |p, x| p.max(x.abs()));
            meter.process(left, right);
            wav.write_interleaved(&interleaved).map_err(text)
        })?;
        wav.finalize().map_err(text)?;
        let problems = player.problems();
        if !options.allow_missing && !problems.is_empty() {
            return Err(refusal(&problems));
        }
        fs::rename(&aside, out).map_err(|e| format!("{}: {e}", out.display()))?;
        Ok((peak, meter.finish(), problems))
    })();
    let (peak, measured, problems) = rendered.inspect_err(|_| {
        let _ = fs::remove_file(&aside);
    })?;

    let depth = match options.depth {
        WavBitDepth::Float32 => "32-bit float",
        WavBitDepth::Pcm24 => "24-bit",
    };
    println!(
        "Rendered {}: {:.3} s ({frames} frames) at {} Hz, {depth}",
        out.display(),
        frames as f64 / rate.as_f64(),
        rate.as_hz()
    );
    if peak > 0.0 {
        println!("  peak {:.2} dBFS", 20.0 * f64::from(peak).log10());
        println!("  {}", loudness(&measured));
    } else {
        println!("  the render is silent");
    }
    if peak > 1.0 {
        match options.depth {
            WavBitDepth::Pcm24 => println!("  warning: above 0 dBFS; the file is clipped"),
            WavBitDepth::Float32 => println!(
                "  warning: above 0 dBFS; this file keeps it, but playing it or a 24-bit copy \
                 will clip"
            ),
        }
    }
    if peak <= 1.0 && measured.true_peak > 0.0 {
        println!(
            "  warning: the true peak is above 0 dBTP; the file is not clipped, but converters and \
             MP3 or AAC copies may clip"
        );
    }
    if early > 0 {
        println!(
            "  note: the file starts {early} frames ({:.3} s) before the song does. A BWF time \
             reference cannot be negative, so it says 0: move the file {early} frames earlier to \
             line it up",
            early as f64 / rate.as_f64()
        );
    }
    for note in player.notes() {
        println!("  note: {note}");
    }
    for problem in &problems {
        println!("  warning: {problem}");
    }
    Ok(())
}
