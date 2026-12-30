//! `daw-cli sampler` plays notes on an SFZ instrument or a folder of WAV files
//! and says what became of it; `daw-cli sampler-bench` measures a large one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tonewood_dsp::{compute_peak_dbfs, write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_kernel::{MidiMessage, STREAMING_MEMORY_BUDGET_BYTES};
use tonewood_sampler::{
    note_number, render, Instrument, LoadOptions, Mapping, Sampler, SamplerConfig, SamplerEvent,
};

use crate::compress_cmd::print_peak;

/// Keys without a length are let go this long before the end.
const TAIL_SECS: f64 = 1.0;
const MOST_SECS: f64 = 600.0;
/// Lines of the report's lists that are printed.
const SHOWN: usize = 12;

/// A key, when it goes down, for how long and how hard.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Held {
    key: u8,
    start: f64,
    length: Option<f64>,
    velocity: u8,
}

struct Args {
    instrument: PathBuf,
    options: LoadOptions,
    config: SamplerConfig,
    /// Without one, the instrument is only loaded.
    output: Option<PathBuf>,
    depth: WavBitDepth,
    seconds: f64,
    notes: Vec<Held>,
    /// When the pedal is down.
    pedal: Vec<[f64; 2]>,
}

fn number(what: &str, value: &str, [low, high]: [f64; 2]) -> Result<f64, String> {
    value
        .parse()
        .ok()
        .filter(|x| (low..=high).contains(x))
        .ok_or_else(|| format!("{what} takes a number from {low} to {high}"))
}

/// Like `C4`, `36@0.5` or `Eb3@1+0.25:90`: a key, when it goes down, for how
/// long, both in seconds, and its velocity.
fn note(item: &str) -> Result<Held, String> {
    let (rest, velocity) = match item.split_once(':') {
        Some((rest, v)) => (rest, number("a velocity", v, [1.0, 127.0])? as u8),
        None => (item, 100),
    };
    let (name, when) = rest.split_once('@').unwrap_or((rest, "0"));
    let (start, length) = match when.split_once('+') {
        Some((start, length)) => (start, Some(length)),
        None => (when, None),
    };
    Ok(Held {
        key: note_number(name)
            .and_then(|k| u8::try_from(k).ok())
            .ok_or_else(|| format!("'{name}' is not a key: C4, 60"))?,
        start: number("a note's start", start, [0.0, MOST_SECS])?,
        length: length
            .map(|l| number("a note's length", l, [0.0, MOST_SECS]))
            .transpose()?,
        velocity,
    })
}

fn pedal(item: &str) -> Result<[f64; 2], String> {
    let (down, up) = item
        .split_once('-')
        .ok_or("the pedal is written like 0.5-2: down at 0.5 s, up at 2 s")?;
    let secs = |x| number("the pedal", x, [0.0, MOST_SECS]);
    let [down, up] = [secs(down)?, secs(up)?];
    if up < down {
        return Err("the pedal goes up before it goes down".to_string());
    }
    Ok([down, up])
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut instrument = None;
    let mut out = Args {
        instrument: PathBuf::new(),
        options: LoadOptions::default(),
        config: SamplerConfig::default(),
        output: None,
        depth: WavBitDepth::Float32,
        seconds: 4.0,
        notes: Vec::new(),
        pedal: Vec::new(),
    };
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--instrument" => instrument = Some(value.into()),
            "--output" => out.output = Some(value.into()),
            "--root" => out.options.root = Some(value.into()),
            "--map" => {
                out.options.mapping = match value.as_str() {
                    "auto" => Mapping::Auto,
                    "keys" => Mapping::Keys,
                    "pads" => Mapping::Pads,
                    other => return Err(format!("no mapping '{other}': auto, keys or pads")),
                }
            }
            "--notes" => {
                for item in value.split(',') {
                    out.notes.push(note(item)?);
                }
            }
            "--pedal" => {
                for item in value.split(',') {
                    out.pedal.push(pedal(item)?);
                }
            }
            "--voices" => out.config.voices = number(&flag, &value, [1.0, 256.0])? as usize,
            "--duration-secs" => out.seconds = number(&flag, &value, [0.1, MOST_SECS])?,
            "--sample-rate" => {
                let hz = value.parse().map_err(|_| "invalid sample rate")?;
                out.config.rate = SampleRate::try_from_hz(hz).map_err(|e| e.to_string())?;
            }
            "--bit-depth" => {
                out.depth = match value.as_str() {
                    "32f" => WavBitDepth::Float32,
                    "24" => WavBitDepth::Pcm24,
                    other => return Err(format!("unsupported bit depth '{other}'")),
                }
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    out.instrument = instrument.ok_or("--instrument is required")?;
    if out.output.is_some() == out.notes.is_empty() {
        return Err("--output and --notes go together".to_string());
    }
    Ok(out)
}

fn events(args: &Args) -> Vec<(u64, MidiMessage)> {
    let frame = |secs: f64| (secs * args.config.rate.as_f64()).round() as u64;
    let mut events = Vec::new();
    for [down, up] in &args.pedal {
        for (at, value) in [(down, 127), (up, 0)] {
            let message = MidiMessage::ControlChange {
                channel: 0,
                controller: 64,
                value,
            };
            events.push((frame(*at), message));
        }
    }
    for held in &args.notes {
        let end = held
            .length
            .map_or(args.seconds - TAIL_SECS, |length| held.start + length);
        let (channel, key) = (0, held.key);
        events.push((
            frame(held.start),
            MidiMessage::NoteOn {
                channel,
                key,
                velocity: held.velocity,
            },
        ));
        events.push((
            // A note of no length still sounds.
            frame(end).max(frame(held.start) + 1),
            MidiMessage::NoteOff {
                channel,
                key,
                velocity: 64,
            },
        ));
    }
    events.sort_by_key(|e| e.0);
    events
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1 << 20)
}

fn print_report(path: &Path, instrument: &Instrument) {
    let report = instrument.report();
    println!("{}", path.display());
    println!(
        "  {} regions, {} samples; {:.1} of {:.1} MiB of audio in memory",
        report.regions,
        report.samples,
        mib(report.preload_bytes),
        mib(report.sample_bytes)
    );
    if !report.ignored.is_empty() {
        println!("  not supported, and ignored:");
        for (name, count) in report.ignored.iter().take(SHOWN) {
            println!("    {name} ({count}x)");
        }
        if report.ignored.len() > SHOWN {
            println!("    and {} more", report.ignored.len() - SHOWN);
        }
    }
    if report.problem_count > 0 {
        println!("  problems:");
        let shown = report.problems.iter().take(SHOWN);
        shown.clone().for_each(|p| println!("    {p}"));
        if report.problem_count > shown.len() {
            println!("    and {} more", report.problem_count - shown.len());
        }
    }
}

pub fn run_sampler_cmd(args: Vec<String>) -> Result<(), String> {
    let args = parse(args)?;
    let instrument =
        Instrument::load(&args.instrument, &args.options).map_err(|e| e.to_string())?;
    let instrument = Arc::new(instrument);
    print_report(&args.instrument, &instrument);
    let Some(output) = &args.output else {
        return Ok(());
    };

    let (mut sampler, mut streamer) = Sampler::new(instrument, args.config);
    let frames = (args.seconds * args.config.rate.as_f64()).round() as usize;
    let start = Instant::now();
    let audio = render(&mut sampler, &mut streamer, &events(&args), frames);
    let took = start.elapsed().as_secs_f64();
    if let Some(folder) = output.parent() {
        std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    let spec = WavSpec::new(args.config.rate, 2, args.depth);
    write_bwf_wav(output, &spec, &[&audio[0], &audio[1]])
        .map_err(|e| format!("{}: {e}", output.display()))?;

    let stats = sampler.stats().read();
    println!(
        "Wrote {} ({} Hz, {:.0}x real time)",
        output.display(),
        args.config.rate.as_hz(),
        args.seconds / took
    );
    println!(
        "  at most {} voices and {} files open, {} voices stolen, {} frames missing, {} disk errors",
        stats.most_voices,
        stats.most_open_files,
        stats.stolen,
        stats.missed_frames,
        stats.disk_errors
    );
    let peaks = audio.iter().map(|side| compute_peak_dbfs(side));
    print_peak(peaks.fold(f64::NEG_INFINITY, f64::max));
    Ok(())
}

/// Memory the process holds, where Linux tells.
fn process_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}

/// Piano-like: up to 88 keys, each with as many layers as it takes, 3 seconds
/// of stereo in 24 bits at 44.1 kHz.
fn write_large(folder: &Path, samples: usize) -> Result<PathBuf, String> {
    let spec = WavSpec::new(SampleRate::Hz44100, 2, WavBitDepth::Pcm24);
    let frames = 3 * 44_100;
    let side = |hz: f64| -> Vec<f32> {
        let turn = std::f64::consts::TAU * hz / 44_100.0;
        (0..frames)
            .map(|i| (0.05 * (turn * i as f64).sin()) as f32)
            .collect()
    };
    let first = folder.join("0.wav");
    write_bwf_wav(&first, &spec, &[&side(220.0), &side(221.0)]).map_err(|e| e.to_string())?;
    let layers = samples.div_ceil(88);
    let mut sfz = String::from("<global> ampeg_release=0.3\n");
    for i in 0..samples {
        if i > 0 {
            let copy = folder.join(format!("{i}.wav"));
            std::fs::copy(&first, copy).map_err(|e| e.to_string())?;
        }
        let (key, layer) = (21 + i % 88, i / 88);
        sfz += &format!(
            "<region> sample={i}.wav key={key} lovel={} hivel={}\n",
            128 * layer / layers,
            128 * (layer + 1) / layers - 1
        );
    }
    let path = folder.join("large.sfz");
    std::fs::write(&path, sfz).map_err(|e| e.to_string())?;
    Ok(path)
}

struct Bench {
    samples: usize,
    voices: usize,
    block: usize,
    seconds: f64,
}

pub fn run_sampler_bench_cmd(args: Vec<String>) -> Result<(), String> {
    let mut bench = Bench {
        samples: 704,
        voices: 64,
        block: 128,
        seconds: 5.0,
    };
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        let whole = |low, high| number(&flag, &value, [low, high]).map(|x| x as usize);
        match flag.as_str() {
            "--samples" => bench.samples = whole(1.0, 4_000.0)?,
            "--voices" => bench.voices = whole(1.0, 256.0)?,
            "--buffer-size" => bench.block = whole(16.0, 4_096.0)?,
            "--duration-secs" => bench.seconds = number(&flag, &value, [0.1, MOST_SECS])?,
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    let name = format!("tonewood_sampler_bench_{}", std::process::id());
    let folder = std::env::temp_dir().join(name);
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let result = measure(&folder, &bench);
    let _ = std::fs::remove_dir_all(&folder);
    result
}

/// Plays as many voices as there are, all the time, at the speed of sound.
fn measure(folder: &Path, bench: &Bench) -> Result<(), String> {
    let path = write_large(folder, bench.samples)?;
    let before = process_bytes();
    let start = Instant::now();
    let instrument = Instrument::load(path, &LoadOptions::default()).map_err(|e| e.to_string())?;
    let load_secs = start.elapsed().as_secs_f64();
    let instrument = Arc::new(instrument);
    let config = SamplerConfig {
        voices: bench.voices,
        ..SamplerConfig::default()
    };
    let (mut sampler, streamer) = Sampler::new(Arc::clone(&instrument), config);
    let counted = instrument.resident_bytes() + sampler.resident_bytes();
    let stats = sampler.stats();
    let disk = streamer.spawn().map_err(|e| e.to_string())?;

    let period = bench.block as f64 / config.rate.as_f64();
    let blocks = (bench.seconds / period).ceil() as usize;
    let mut side = [vec![0.0; bench.block], vec![0.0; bench.block]];
    let keys = bench.samples.min(88);
    let mut pressed = 0;
    let mut times = Vec::with_capacity(blocks);
    let mut peak = 0.0_f32;
    let start = Instant::now();
    for block in 0..blocks {
        // Each voice lasts 2 seconds, and they start evenly spread.
        let due = (block as f64 * period / 2.0 * bench.voices as f64) as usize + 1;
        let mut here = Vec::new();
        for i in pressed..due.min(pressed + 8) {
            let message = MidiMessage::NoteOn {
                channel: 0,
                key: (21 + i * 37 % keys) as u8,
                velocity: (1 + i * 53 % 127) as u8,
            };
            here.push(SamplerEvent { offset: 0, message });
        }
        pressed += here.len();
        let at = Duration::from_secs_f64(block as f64 * period);
        std::thread::sleep(at.saturating_sub(start.elapsed()));
        let [left, right] = &mut side;
        let begun = Instant::now();
        sampler.process(left, right, &here);
        times.push(begun.elapsed().as_secs_f64());
        peak = left.iter().fold(peak, |p, x| p.max(x.abs()));
    }
    let after = process_bytes();
    drop(disk);

    let stats = stats.read();
    // The second half: by then all voices play.
    let busy = &mut times[blocks / 2..];
    busy.sort_by(f64::total_cmp);
    let average = busy.iter().sum::<f64>() / busy.len() as f64;
    let (nearly_all, longest) = (busy[busy.len() * 99 / 100], busy[busy.len() - 1]);
    println!(
        "Sampler bench: {} samples ({:.0} MiB of audio), loaded in {load_secs:.2} s",
        instrument.report().samples,
        mib(instrument.report().sample_bytes)
    );
    print!(
        "  memory {:.0} MiB counted (budget {:.0} MiB)",
        mib(counted),
        mib(STREAMING_MEMORY_BUDGET_BYTES)
    );
    if let (Some(before), Some(after)) = (before, after) {
        print!(
            ", the process grew by {:.0} MiB",
            mib(after.saturating_sub(before))
        );
    }
    println!(
        "\n  {} voices of stereo at another rate, {} frames per block: {:.2}% of one core on average",
        stats.voices,
        bench.block,
        100.0 * average / period
    );
    println!(
        "  per block {:.0} us, 99% under {:.0}, at most {:.0} of {:.0}",
        1.0e6 * average,
        1.0e6 * nearly_all,
        1.0e6 * longest,
        1.0e6 * period
    );
    println!(
        "  {} files open at most, {} voices stolen, {} frames missing, {} disk errors",
        stats.most_open_files, stats.stolen, stats.missed_frames, stats.disk_errors
    );
    if peak == 0.0 {
        return Err("nothing was heard".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Args, String> {
        parse(text.split(' ').map(String::from).collect())
    }

    #[test]
    fn notes_and_flags_are_read_and_checked() {
        let args =
            read("--instrument a.sfz --output b.wav --notes C4,36@0.5,Eb3@1+0.25:90 --pedal 0.5-2")
                .unwrap();
        let held = |key, start, length, velocity| Held {
            key,
            start,
            length,
            velocity,
        };
        let want = [
            held(60, 0.0, None, 100),
            held(36, 0.5, None, 100),
            held(51, 1.0, Some(0.25), 90),
        ];
        assert_eq!(
            (&args.notes[..], &args.pedal[..]),
            (&want[..], &[[0.5, 2.0]][..])
        );
        assert_eq!(events(&args).len(), 8);
        assert!(read("--instrument a.sfz").unwrap().output.is_none());
        for bad in [
            "--notes C4 --output a.wav",
            "--instrument a.sfz --notes C4",
            "--instrument a.sfz --output a.wav",
            "--instrument a.sfz --output a.wav --notes H4",
            "--instrument a.sfz --output a.wav --notes -1",
            "--instrument a.sfz --output a.wav --notes C4:0",
            "--instrument a.sfz --output a.wav --notes C4@x",
            "--instrument a.sfz --output a.wav --notes C4 --pedal 2-1",
            "--instrument a.sfz --voices 0",
            "--instrument a.sfz --map drums",
            "--instrument",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
