//! How finished audio gets to a file, for `project render` and `daw-cli
//! export`: gain, sample-rate conversion, limiter, fade-out, dither and the
//! file itself, in that order. The limiter works at the file's rate, so its
//! ceiling holds for the samples written, and dither comes strictly last.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use tonewood_dsp::{
    read_bwf_wav, BwfStreamWriter, Dither, ExportResampler, FlacWriter, LoudnessMeter,
    LoudnessReport, PcmContainer, PcmWriter, Quantizer, SampleRate, TruePeakLimiter, WavBitDepth,
    WavSpec, MAX_CEILING_DBTP, MIN_CEILING_DBTP,
};

pub const USAGE: &str =
    "           daw-cli export <IN.wav> --out <OUT.wav|.aif|.flac> [--gain-db 0.0]\n\
                      [--limit <CEILING dBTP>] and the FILE options below\n\
           FILE: [--cd] [--sample-rate <HZ>] [--bit-depth 16|24|32f]\n\
                      [--dither tpdf|shaped|none] [--seed 1]";

/// Frames converted at a time.
const BLOCK: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Wav,
    Aiff,
    Flac,
}

impl FileKind {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Aiff => "aiff",
            Self::Flac => "flac",
        }
    }

    pub fn from_name(name: &str) -> Result<Self, String> {
        match name.to_ascii_lowercase().as_str() {
            "wav" => Ok(Self::Wav),
            "aif" | "aiff" => Ok(Self::Aiff),
            "flac" => Ok(Self::Flac),
            other => Err(format!(
                "cannot write {other}: the formats are wav, aiff and flac"
            )),
        }
    }

    /// From the file's extension; WAV for one that says nothing else.
    pub fn of(path: &Path) -> Result<Self, String> {
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        match extension.to_ascii_lowercase().as_str() {
            other @ ("mp3" | "m4a" | "aac" | "alac" | "ogg") => Self::from_name(other),
            other => Ok(Self::from_name(other).unwrap_or(Self::Wav)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    Int16,
    Int24,
    Float32,
}

/// What the flags say about the file and the way to it.
#[derive(Debug, Clone, Copy)]
pub struct ExportOptions {
    /// Red Book: 44.1 kHz, 16-bit, stereo.
    pub cd: bool,
    /// The file's rate; `None` is the sound's own.
    pub rate: Option<SampleRate>,
    pub depth: Option<Depth>,
    pub dither: Option<Dither>,
    pub seed: u64,
    /// Applied to the whole mix, before the limiter.
    pub gain_db: f64,
    /// The ceiling of a true-peak limiter; `None` leaves peaks alone.
    pub limit_dbtp: Option<f64>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            cd: false,
            rate: None,
            depth: None,
            dither: None,
            seed: 1,
            gain_db: 0.0,
            limit_dbtp: None,
        }
    }
}

impl ExportOptions {
    /// Takes `flag` if it is one of these, reading its value from `args`.
    pub fn flag(
        &mut self,
        flag: &str,
        args: &mut impl Iterator<Item = String>,
    ) -> Result<bool, String> {
        let mut value = || args.next().ok_or(format!("missing value for {flag}"));
        match flag {
            "--cd" => self.cd = true,
            "--sample-rate" => {
                let hz = value()?.parse().map_err(|_| "invalid --sample-rate")?;
                self.rate = Some(SampleRate::try_from_hz(hz).map_err(|e| e.to_string())?);
            }
            "--bit-depth" => {
                self.depth = Some(match value()?.as_str() {
                    "16" => Depth::Int16,
                    "24" => Depth::Int24,
                    "32f" => Depth::Float32,
                    _ => return Err("--bit-depth is 16, 24 or 32f".to_string()),
                });
            }
            "--dither" => {
                self.dither = Some(match value()?.as_str() {
                    "tpdf" => Dither::Tpdf,
                    "shaped" => Dither::Shaped,
                    "none" => Dither::None,
                    _ => return Err("--dither is tpdf, shaped or none".to_string()),
                });
            }
            "--seed" => {
                self.seed = value()?.parse().map_err(|_| "--seed is a whole number")?;
            }
            "--gain-db" => {
                self.gain_db = value()?
                    .parse()
                    .ok()
                    .filter(|db| (-60.0..=60.0).contains(db))
                    .ok_or("--gain-db is from -60 to 60")?;
            }
            "--limit" => {
                let range = MIN_CEILING_DBTP..=MAX_CEILING_DBTP;
                let db = value()?.parse().ok().filter(|db| range.contains(db));
                self.limit_dbtp = Some(db.ok_or_else(|| {
                    format!("--limit is from {MIN_CEILING_DBTP} to {MAX_CEILING_DBTP} dBTP")
                })?);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The format of a `kind` file made from sound at `source`, or why there
    /// is none. Without a bit depth, WAV is `plain`.
    pub fn format(
        &self,
        kind: FileKind,
        source: SampleRate,
        plain: Depth,
    ) -> Result<Format, String> {
        if self.cd {
            if kind == FileKind::Flac {
                return Err("--cd is WAV or AIFF".to_string());
            }
            if self.rate.is_some_and(|r| r != SampleRate::Hz44100)
                || self.depth.is_some_and(|d| d != Depth::Int16)
            {
                return Err("--cd is 44100 Hz and 16 bits".to_string());
            }
        }
        let rate = if self.cd {
            SampleRate::Hz44100
        } else {
            self.rate.unwrap_or(source)
        };
        let depth = if self.cd {
            Depth::Int16
        } else {
            self.depth.unwrap_or(match kind {
                FileKind::Wav => plain,
                _ => Depth::Int24,
            })
        };
        if depth == Depth::Float32 && kind != FileKind::Wav {
            return Err("only WAV holds 32f; give --bit-depth 16 or 24".to_string());
        }
        if depth == Depth::Float32 && self.dither.is_some_and(|d| d != Dither::None) {
            return Err("32f is not rounded, so there is nothing to dither".to_string());
        }
        let dither = self.dither.unwrap_or(if depth == Depth::Int16 {
            Dither::Tpdf
        } else {
            Dither::None
        });
        if dither == Dither::Shaped && rate.as_hz() > 48_000 {
            return Err("--dither shaped is made for 44100 and 48000 Hz".to_string());
        }
        Ok(Format {
            kind,
            depth,
            dither,
            rate,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Format {
    pub kind: FileKind,
    pub depth: Depth,
    pub dither: Dither,
    pub rate: SampleRate,
}

impl Format {
    pub fn words(&self) -> String {
        let depth = match self.depth {
            Depth::Int16 => "16-bit",
            Depth::Int24 => "24-bit",
            Depth::Float32 => "32-bit float",
        };
        let kind = match self.kind {
            FileKind::Wav => "",
            FileKind::Aiff => " AIFF",
            FileKind::Flac => " FLAC",
        };
        let dither = match self.dither {
            Dither::None => "",
            Dither::Tpdf => ", TPDF dither",
            Dither::Shaped => ", noise-shaped dither",
        };
        format!("{depth}{kind}{dither}")
    }

    /// Whether the file carries a BWF time reference.
    pub fn has_time(&self) -> bool {
        self.kind == FileKind::Wav && self.depth != Depth::Int16
    }

    /// Refuses what a WAV or AIFF, which end at 4 GiB, cannot hold.
    pub fn check_length(&self, frames: u64, channels: u16) -> Result<(), String> {
        let bytes: u64 = match self.depth {
            Depth::Int16 => 2,
            Depth::Int24 => 3,
            Depth::Float32 => 4,
        };
        let size = frames.saturating_mul(bytes * u64::from(channels));
        if self.kind != FileKind::Flac && size > u64::from(u32::MAX) - 4096 {
            return Err("too long for a WAV or AIFF file".to_string());
        }
        Ok(())
    }
}

enum Sink {
    /// 24-bit and float WAV.
    Bwf(BwfStreamWriter),
    Pcm(PcmWriter),
    Flac(FlacWriter),
}

/// What went into a file.
pub struct Written {
    pub frames: u64,
    /// The highest sample before rounding and clipping.
    pub peak: f32,
    /// Of the samples as they are in the file.
    pub measured: LoudnessReport,
    /// Samples held at full scale.
    pub clipped: u64,
    /// The ceiling and the most the limiter took off, in dB.
    pub limited: Option<(f64, f64)>,
}

/// Frame `n` of the file is at this frame of the sound.
fn source_frame(n: u64, from: SampleRate, to: SampleRate) -> i64 {
    let (from, to) = (u128::from(from.as_hz()), u128::from(to.as_hz()));
    ((u128::from(n) * from + to / 2) / to) as i64
}

/// Gain for the frame of the sound, counted from the first one pushed.
pub type Fade = Box<dyn Fn(i64) -> f32>;

/// Stereo goes in; a mono file takes the left.
pub struct Chain {
    source: SampleRate,
    format: Format,
    channels: u16,
    gain: f64,
    resampler: Option<ExportResampler>,
    limiter: Option<TruePeakLimiter>,
    /// Frames of the limiter's delay still to be dropped.
    early: usize,
    fade: Option<Fade>,
    quantizer: Option<Quantizer>,
    sink: Sink,
    meter: LoudnessMeter,
    peak: f32,
    frames: u64,
    name: PathBuf,
}

impl Chain {
    /// Writes to `path`. `time_reference` is in frames of the file, and
    /// `name` is what errors call it.
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        path: &Path,
        name: &Path,
        source: SampleRate,
        format: Format,
        channels: u16,
        options: &ExportOptions,
        time_reference: u64,
        description: Option<String>,
    ) -> Result<Self, String> {
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", name.display());
        let bits = match format.depth {
            Depth::Int16 => Some(16),
            Depth::Int24 => Some(24),
            Depth::Float32 => None,
        };
        let quantizer = bits
            .map(|bits| {
                Quantizer::new(
                    bits,
                    channels.into(),
                    format.rate,
                    format.dither,
                    options.seed,
                )
                .ok_or_else(|| failed(&"this dither cannot make that file"))
            })
            .transpose()?;
        let sink = match (format.kind, bits) {
            (FileKind::Wav, Some(24) | None) => {
                let depth = if bits.is_none() {
                    WavBitDepth::Float32
                } else {
                    WavBitDepth::Pcm24
                };
                let mut spec = WavSpec::new(format.rate, channels, depth);
                spec.time_reference = time_reference;
                if let Some(description) = description {
                    spec.description = description;
                }
                Sink::Bwf(BwfStreamWriter::create(path, &spec).map_err(|e| failed(&e))?)
            }
            (FileKind::Flac, Some(bits)) => Sink::Flac(
                FlacWriter::create(path, format.rate, channels, bits).map_err(|e| failed(&e))?,
            ),
            (kind, Some(bits)) => {
                let container = if kind == FileKind::Aiff {
                    PcmContainer::Aiff
                } else {
                    PcmContainer::Wav
                };
                Sink::Pcm(
                    PcmWriter::create(path, container, format.rate, channels, bits)
                        .map_err(|e| failed(&e))?,
                )
            }
            (_, None) => return Err(failed(&"only WAV holds 32f")),
        };
        let limiter = options
            .limit_dbtp
            .map(|ceiling| TruePeakLimiter::new(format.rate, ceiling));
        Ok(Self {
            source,
            format,
            channels,
            gain: 10.0_f64.powf(options.gain_db / 20.0),
            resampler: (source != format.rate)
                .then(|| ExportResampler::new(source, format.rate, 2)),
            early: limiter.as_ref().map_or(0, TruePeakLimiter::latency_frames),
            limiter,
            fade: None,
            quantizer,
            sink,
            meter: LoudnessMeter::new(format.rate),
            peak: 0.0,
            frames: 0,
            name: name.to_path_buf(),
        })
    }

    /// Fades the sound after the limiter.
    pub fn set_fade(&mut self, fade: Fade) {
        self.fade = Some(fade);
    }

    pub fn push(&mut self, left: &[f32], right: &[f32]) -> Result<(), String> {
        let gain = self.gain;
        let scaled = |x: &[f32]| -> Vec<f32> {
            let scale = |&x: &f32| (f64::from(x) * gain) as f32;
            x.iter().map(scale).collect()
        };
        let mut sides = [scaled(left), scaled(right)];
        if let Some(resampler) = &mut self.resampler {
            let mut out = [Vec::new(), Vec::new()];
            resampler.push(&[&sides[0], &sides[1]], &mut out);
            sides = out;
        }
        self.limit(sides)
    }

    /// From the limiter on, at the file's rate.
    fn limit(&mut self, [mut left, mut right]: [Vec<f32>; 2]) -> Result<(), String> {
        if let Some(limiter) = &mut self.limiter {
            limiter.process(&mut left, &mut right);
        }
        let skip = self.early.min(left.len());
        self.early -= skip;
        let (left, right) = (&mut left[skip..], &mut right[skip..]);
        if let Some(fade) = &self.fade {
            for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
                let n = self.frames + i as u64;
                let gain = fade(source_frame(n, self.source, self.format.rate));
                (*l, *r) = (*l * gain, *r * gain);
            }
        }
        self.write(left, right)
    }

    fn write(&mut self, left: &[f32], right: &[f32]) -> Result<(), String> {
        let name = &self.name;
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", name.display());
        let channels = usize::from(self.channels);
        let interleaved: Vec<f32> = if channels == 1 {
            left.to_vec()
        } else {
            left.iter().zip(right).flat_map(|(&l, &r)| [l, r]).collect()
        };
        self.peak = interleaved.iter().fold(self.peak, |p, x| p.max(x.abs()));
        // What the file holds, back as sound.
        let mut held = interleaved;
        let mut integers = Vec::new();
        if let Some(quantizer) = &mut self.quantizer {
            quantizer.process(&held, &mut integers);
            let bits = if self.format.depth == Depth::Int16 {
                16
            } else {
                24
            };
            let scale = Quantizer::scale(bits);
            held.clear();
            held.extend(integers.iter().map(|&x| (f64::from(x) / scale) as f32));
        }
        match &mut self.sink {
            Sink::Bwf(wav) => wav.write_interleaved(&held).map_err(|e| failed(&e))?,
            Sink::Pcm(file) => file.write(&integers).map_err(|e| failed(&e))?,
            Sink::Flac(file) => file.write(&integers).map_err(|e| failed(&e))?,
        }
        if channels == 1 {
            self.meter.process(&held, &held);
        } else {
            let side = |c| held.iter().skip(c).step_by(2).copied().collect::<Vec<_>>();
            self.meter.process(&side(0), &side(1));
        }
        self.frames += (held.len() / channels) as u64;
        Ok(())
    }

    /// Gets out what is still on its way and closes the file.
    pub fn finish(mut self) -> Result<Written, String> {
        if let Some(mut resampler) = self.resampler.take() {
            let mut out = [Vec::new(), Vec::new()];
            resampler.finish(&mut out);
            self.limit(out)?;
        }
        // As much silence as the limiter is late by.
        let late = self
            .limiter
            .as_ref()
            .map_or(0, TruePeakLimiter::latency_frames);
        self.limit([vec![0.0; late], vec![0.0; late]])?;
        let name = self.name.display();
        match self.sink {
            Sink::Bwf(wav) => {
                wav.finalize().map_err(|e| format!("{name}: {e}"))?;
            }
            Sink::Pcm(file) => file.finalize().map_err(|e| format!("{name}: {e}"))?,
            Sink::Flac(file) => file.finalize().map_err(|e| format!("{name}: {e}"))?,
        }
        let mut measured = self.meter.finish();
        if self.channels == 1 {
            // It was measured as two speakers.
            let two = 10.0 * 2.0_f64.log10();
            measured.integrated -= two;
            measured.max_short_term -= two;
        }
        Ok(Written {
            frames: self.frames,
            peak: self.peak,
            measured,
            clipped: self.quantizer.map_or(0, |q| q.clipped()),
            limited: self
                .limiter
                .as_mut()
                .map(|l| (l.ceiling_dbtp(), l.take_reduction_db().abs())),
        })
    }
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

/// What was measured, and what to watch out for.
pub fn print_levels(written: &Written, format: &Format, source: SampleRate) {
    if source != format.rate {
        println!(
            "  converted from {} Hz to {} Hz",
            source.as_hz(),
            format.rate.as_hz()
        );
    }
    let Written {
        peak,
        measured,
        clipped,
        limited,
        ..
    } = written;
    if *peak > 0.0 {
        println!("  peak {:.2} dBFS", 20.0 * f64::from(*peak).log10());
        println!("  {}", loudness(measured));
        if let Some((ceiling, most)) = limited {
            println!("  limited to {ceiling:.2} dBTP, by {most:.1} dB at most");
            if measured.true_peak > ceiling + 0.01 {
                println!(
                    "  warning: the file's true peak, {:.2} dBTP, is above the {ceiling:.2} \
                     asked for",
                    measured.true_peak
                );
            }
        }
    } else {
        println!("  the render is silent");
    }
    if *peak > 1.0 {
        match format.depth {
            Depth::Float32 => println!(
                "  warning: above 0 dBFS; this file keeps it, but playing it or a 24-bit copy \
                 will clip"
            ),
            _ => println!("  warning: above 0 dBFS; the file is clipped"),
        }
    }
    if *clipped > 0 {
        println!("  {clipped} samples did not fit and were held at full scale");
    }
    if *peak <= 1.0 && measured.true_peak > 0.0 {
        println!(
            "  warning: the true peak is above 0 dBTP; the file is not clipped, but converters and \
             MP3 or AAC copies may clip"
        );
    }
}

/// The name a file is written under before it gets `name`, so that a failure
/// leaves no half a file and an existing one, or a link, is never written into.
pub fn aside(folder: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let mut aside = name.to_os_string();
    aside.push(format!(".{}.part", std::process::id()));
    folder.join(aside)
}

/// Refuses an output that is the input, or lands in a song bundle.
fn check_output(input: &Path, out: &Path) -> Result<PathBuf, String> {
    let folder = match out.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let existing = folder.ancestors().find_map(|a| {
        let a = if a.as_os_str().is_empty() {
            Path::new(".")
        } else {
            a
        };
        a.canonicalize().ok()
    });
    let in_song = |p: &Path| {
        p.ancestors()
            .any(|a| a.extension().is_some_and(|e| e == "songproj"))
    };
    if existing.is_some_and(|p| in_song(&p)) || in_song(folder) {
        return Err("write the file outside the .songproj".to_string());
    }
    let same = |p: &Path| fs::metadata(p).map(|m| (m.dev(), m.ino())).ok();
    if same(out).is_some() && same(out) == same(input) {
        return Err("--out is the input".to_string());
    }
    fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    Ok(folder.to_path_buf())
}

fn convert(input: &Path, out: &Path, options: &ExportOptions) -> Result<(), String> {
    let wav = read_bwf_wav(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let source = wav.spec.sample_rate;
    let Some(left) = wav.channels.first().filter(|_| wav.channels.len() <= 2) else {
        return Err("export takes mono or stereo".to_string());
    };
    let right = wav.channels.last().unwrap_or(left);
    let format = options.format(FileKind::of(out)?, source, Depth::Int24)?;
    // A CD is stereo.
    let channels = if options.cd {
        2
    } else {
        wav.channels.len() as u16
    };
    let frames = ExportResampler::new(source, format.rate, 0).frames_out(left.len() as u64);
    format.check_length(frames, channels)?;
    let folder = check_output(input, out)?;
    let name = out.file_name().ok_or("--out needs a file name")?;
    let temporary = aside(&folder, name);
    let written = (|| {
        let time = source_frame(wav.spec.time_reference, format.rate, source) as u64;
        let mut chain = Chain::create(
            &temporary, out, source, format, channels, options, time, None,
        )?;
        for (left, right) in left.chunks(BLOCK).zip(right.chunks(BLOCK)) {
            chain.push(left, right)?;
        }
        let written = chain.finish()?;
        fs::rename(&temporary, out).map_err(|e| format!("{}: {e}", out.display()))?;
        Ok::<_, String>(written)
    })()
    .inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })?;
    println!(
        "Exported {}: {:.3} s ({} frames) at {} Hz, {}",
        out.display(),
        written.frames as f64 / format.rate.as_f64(),
        written.frames,
        format.rate.as_hz(),
        format.words()
    );
    print_levels(&written, &format, source);
    Ok(())
}

pub fn run_export_cmd(args: Vec<String>) -> Result<(), String> {
    let mut args = args.into_iter();
    let (mut input, mut out) = (None::<PathBuf>, None::<PathBuf>);
    let mut options = ExportOptions::default();
    while let Some(arg) = args.next() {
        if options.flag(&arg, &mut args)? {
            continue;
        }
        match arg.as_str() {
            "--out" => out = Some(args.next().ok_or("missing value for --out")?.into()),
            flag if flag.starts_with('-') => return Err(format!("unknown flag '{flag}'")),
            _ if input.is_none() => input = Some(arg.into()),
            _ => return Err(format!("unexpected argument '{arg}'")),
        }
    }
    let input = input.ok_or("missing the WAV to export")?;
    convert(&input, &out.ok_or("missing --out")?, &options)
}
