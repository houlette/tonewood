//! P3.5 headless checks of the streaming multi-sampler.

use std::f64::consts::TAU;
use std::path::Path;
use std::sync::Arc;

use tonewood_dsp::{
    compute_null_report, write_bwf_wav, SampleRate, WavBitDepth, WavSpec, DEFAULT_NULL_GATE_DBFS,
};
use tonewood_kernel::MidiMessage;
use tonewood_sampler::{render, Instrument, LoadOptions, Sampler, SamplerConfig, SamplerEvent};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, text, Outcome};

fn write(dir: &Path, name: &str, rate: SampleRate, audio: &[f32]) -> Result<(), String> {
    let spec = WavSpec::new(rate, 1, WavBitDepth::Float32);
    write_bwf_wav(dir.join(name), &spec, &[audio]).map_err(text)
}

fn load(dir: &Path, sfz: &str) -> Result<Arc<Instrument>, String> {
    let path = dir.join("check.sfz");
    std::fs::write(&path, sfz).map_err(text)?;
    let instrument = Instrument::load(path, &LoadOptions::default());
    instrument.map(Arc::new).map_err(text)
}

fn on(key: u8, velocity: u8) -> MidiMessage {
    MidiMessage::NoteOn {
        channel: 0,
        key,
        velocity,
    }
}

fn off(key: u8) -> MidiMessage {
    MidiMessage::NoteOff {
        channel: 0,
        key,
        velocity: 64,
    }
}

fn noise(frames: usize) -> Vec<f32> {
    let mut state = 0x0bad_5eed_u32;
    (0..frames)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1 << 24) as f32 - 0.5
        })
        .collect()
}

/// The left side. Fails if the disk could not keep up.
fn play(
    instrument: &Arc<Instrument>,
    events: &[(u64, MidiMessage)],
    frames: usize,
) -> Result<Vec<f32>, String> {
    let (mut sampler, mut streamer) =
        Sampler::new(Arc::clone(instrument), SamplerConfig::default());
    let [left, _] = render(&mut sampler, &mut streamer, events, frames);
    let stats = sampler.stats().read();
    ensure(
        stats.missed_frames == 0 && stats.disk_errors == 0,
        &format!("the disk fell behind: {stats:?}"),
    )?;
    Ok(left)
}

fn check_null(dir: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let audio = noise(60_000);
    write(dir, "a.wav", rate, &audio)?;
    let instrument = load(dir, "<region> sample=a.wav key=60 loop_mode=one_shot")?;
    let kept = instrument.report().preload_bytes / 4;
    let out = play(&instrument, &[(0, on(60, 127))], 60_000)?;
    let report = compute_null_report(&audio, &out);
    ensure(
        report.passes_gate(DEFAULT_NULL_GATE_DBFS),
        &format!("{:.1} dBFS left", report.peak_residual_dbfs),
    )?;
    Ok(format!(
        "a sample at its own pitch nulls, {kept} frames from memory and {} from disk",
        60_000 - kept
    ))
}

fn check_pitch(dir: &Path) -> Outcome {
    let source = SampleRate::Hz44100;
    let tone: Vec<f32> = (0..88_200)
        .map(|i| (0.5 * (TAU * 1_000.0 * f64::from(i) / 44_100.0).sin()) as f32)
        .collect();
    write(dir, "a.wav", source, &tone)?;
    let instrument = load(dir, "<region> sample=a.wav")?;
    let mut worst = f64::NEG_INFINITY;
    for key in [48, 59, 60, 64, 72] {
        let out = play(&instrument, &[(0, on(key, 127))], 24_000)?;
        // What is left of the note without the sine that it should be.
        let turn = TAU * 1_000.0 * (f64::from(i32::from(key) - 60) / 12.0).exp2() / 48_000.0;
        let error = out[1_000..]
            .iter()
            .zip(1_000..)
            .map(|(x, i)| (f64::from(*x) - 0.5 * (turn * f64::from(i)).sin()).abs())
            .fold(0.0, f64::max);
        worst = worst.max(20.0 * (error / 0.5).log10());
    }
    ensure(worst < -80.0, &format!("{worst:.1} dB off"))?;
    Ok(format!(
        "44.1 kHz at 48, an octave down to one up: within {worst:.1} dB of a perfect sine"
    ))
}

fn check_rules(dir: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    for n in [1_u8, 2, 4, 8] {
        write(
            dir,
            &format!("{n}.wav"),
            rate,
            &vec![f32::from(n) / 20.0; 48_000],
        )?;
    }
    let instrument = load(
        dir,
        "<global> amp_veltrack=0 ampeg_attack=0.005 pitch_keytrack=0
         <group> key=42 group=1 off_by=1 seq_length=2 hivel=99
         <region> sample=1.wav <region> sample=2.wav seq_position=2
         <group> key=42 group=1 off_by=1 <region> sample=4.wav lovel=100
         <group> key=50 trigger=release <region> sample=8.wav",
    )?;
    let events = [
        (0, on(42, 50)),
        (5_000, on(42, 50)),
        (10_000, on(42, 120)),
        (15_000, on(42, 50)),
        (20_000, off(42)),
        (25_000, on(50, 50)),
        (30_000, off(50)),
    ];
    let out = play(&instrument, &events, 40_000)?;
    let heard: Vec<i32> = (0..8)
        .map(|i| (20.0 * out[i * 5_000 + 4_900]).round() as i32)
        .collect();
    let want = [1, 2, 4, 1, 0, 0, 8, 8];
    ensure(heard == want, &format!("heard {heard:?}, not {want:?}"))?;
    let step = out.windows(2).map(|w| (w[1] - w[0]).abs());
    let step = step.fold(0.0, f32::max);
    ensure(step < 0.02, &format!("a step of {step}"))?;
    Ok(format!(
        "round robin, velocity layers, choke group and release play as written, no step above {step:.4}"
    ))
}

fn check_blocks(dir: &Path) -> Outcome {
    let rate = SampleRate::Hz44100;
    write(dir, "a.wav", rate, &noise(40_000))?;
    let instrument = load(
        dir,
        "<region> sample=a.wav loop_mode=loop_sustain loop_start=9000 loop_end=30000
         offset_random=900 pitch_random=30 ampeg_release=0.2",
    )?;
    let mut whole = Vec::new();
    for block in [64, 1, 1_000] {
        let config = SamplerConfig {
            voices: 4,
            ..SamplerConfig::default()
        };
        let (mut sampler, mut streamer) = Sampler::new(Arc::clone(&instrument), config);
        let mut out = vec![0.0; 48_000];
        for (i, left) in out.chunks_mut(block).enumerate() {
            let start = i * block;
            let mut events = Vec::new();
            for at in start..start + left.len() {
                let key = 50 + (at / 4_001 * 5 % 24) as u8;
                let message = match at % 4_001 {
                    7 => on(key, 90),
                    3_000 => off(key),
                    _ => continue,
                };
                let offset = (at - start) as u32;
                events.push(SamplerEvent { offset, message });
            }
            let mut right = vec![0.0; left.len()];
            sampler.process(left, &mut right, &events);
            streamer.fill();
        }
        let stats = sampler.stats().read();
        ensure(stats.missed_frames == 0, "the disk fell behind")?;
        if whole.is_empty() {
            whole = out;
        } else {
            ensure(out == whole, &format!("depends on blocks of {block}"))?;
        }
    }
    Ok("streamed loops, chance and stolen voices are the same in blocks of 1, 64 and 1000".into())
}

fn check_files(dir: &Path) -> Outcome {
    write(dir, "good.wav", SampleRate::Hz48000, &noise(1_000))?;
    let mut huge = std::fs::read(dir.join("good.wav")).map_err(text)?;
    huge.truncate(700);
    std::fs::write(dir.join("huge.wav"), huge).map_err(text)?;
    std::fs::write(dir.join("loop.sfz"), "#include \"loop.sfz\"").map_err(text)?;
    let bad = [
        ("<region> sample=huge.wav", "longer than the file"),
        ("<region> sample=../../../etc/passwd", "outside"),
        ("<region> sample=/etc/passwd", "relative"),
        ("#include \"loop.sfz\"", "includes itself"),
        ("<region> key=60", "nothing to play"),
    ];
    for (sfz, why) in bad {
        match load(dir, sfz) {
            Ok(_) => return Err(format!("{sfz} loads")),
            Err(e) => ensure(e.contains(why), &format!("{sfz}: {e}"))?,
        }
    }
    let instrument = load(
        dir,
        "<region> sample=huge.wav <region> sample=good.wav cutoff=900",
    )?;
    let report = instrument.report();
    ensure(
        report.regions == 1 && report.problem_count == 1 && report.ignored.contains_key("cutoff"),
        &format!("{report:?}"),
    )?;
    Ok("broken files, paths outside and endless includes are refused by name; unknown opcodes are listed".into())
}

pub fn run_sampler_checks() -> Vec<GraphCheck> {
    vec![
        run("sampler_null", check_null),
        run("sampler_pitch", check_pitch),
        run("sampler_rules", check_rules),
        run("sampler_blocks", check_blocks),
        run("sampler_files", check_files),
    ]
}
