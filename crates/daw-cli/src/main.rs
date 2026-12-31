//! Headless deterministic CLI renderer (`daw-cli render`) and DSP
//! verification runner (`daw-cli verify`) sharing the exact Rust audio kernel
//! used by the macOS Tonewood application.

mod amp_checks;
mod amp_cmd;
mod automation_checks;
mod bridge_checks;
mod cabinet_checks;
mod cabinet_cmd;
mod compress_checks;
mod compress_cmd;
mod convolve_checks;
mod convolve_cmd;
mod de_ess_checks;
mod de_ess_cmd;
mod delay_checks;
mod delay_cmd;
mod drum_gate_checks;
mod drum_gate_cmd;
mod effects_checks;
mod effects_cmd;
mod eq_checks;
mod eq_cmd;
mod export_checks;
mod export_cmd;
mod gain_checks;
mod gain_cmd;
mod graph_checks;
mod hardware;
mod headphones;
mod keys_checks;
mod keys_cmd;
mod lanes_cmd;
mod live_checks;
mod loudness_checks;
mod master_checks;
mod master_cmd;
mod modulate_checks;
mod modulate_cmd;
mod monitor_checks;
mod note_list;
mod notes_checks;
mod notes_cmd;
mod organ_checks;
mod organ_cmd;
mod phase_checks;
mod phase_cmd;
mod playback_checks;
mod project_checks;
mod project_cmd;
mod project_render;
mod retrospective_checks;
mod reverb_checks;
mod reverb_cmd;
mod sampler_checks;
mod sampler_cmd;
mod saturate_checks;
mod saturate_cmd;
mod spectrum_checks;
mod spectrum_cmd;
mod stream_checks;
mod tempo_checks;
mod transient_checks;
mod transient_cmd;
mod tune_checks;
mod tune_cmd;
mod vocal_checks;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use tonewood_dsp::{
    compute_null_report, compute_peak_dbfs, compute_rms_dbfs, read_bwf_wav, write_bwf_wav,
    write_dirac_impulse, ClickConfig, FolkChordSynthesizer, SampleRate, SineGenerator, WavBitDepth,
    WavSpec, DEFAULT_NULL_GATE_DBFS, MAX_BPM, MIN_BPM,
};
use tonewood_kernel::{
    build_engine, EngineCommand, EngineConfig, MonitoringMode, PARAM_MASTER_GAIN,
    PARAM_PARALLEL_BLEND, PARAM_TRACK_GAIN, STREAMING_MEMORY_BUDGET_BYTES,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scene {
    FolkChord,
    Sine,
    Impulse,
}

#[derive(Debug)]
struct RenderArgs {
    output: PathBuf,
    input: Option<PathBuf>,
    scene: Scene,
    sample_rate: SampleRate,
    buffer_size: usize,
    duration_secs: f64,
    bit_depth: WavBitDepth,
    blend: f32,
    gain_db: f64,
    time_ref: u64,
    json: bool,
}

#[derive(Debug)]
struct RenderSummary {
    output: PathBuf,
    sample_rate_hz: u32,
    channels: usize,
    frames: usize,
    buffer_size: usize,
    bit_depth: &'static str,
    time_reference: u64,
    peak_dbfs: f64,
    rms_dbfs: f64,
    digest_fnv1a64: u64,
    render_ms: f64,
    realtime_speedup: f64,
}

#[derive(Debug)]
struct GateResult {
    name: String,
    passed: bool,
    detail: String,
    residual_dbfs: Option<f64>,
}

fn fnv1a_update(hash: &mut u64, samples: &[f32]) {
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    for &s in samples {
        for byte in s.to_le_bytes() {
            *hash ^= byte as u64;
            *hash = hash.wrapping_mul(FNV_PRIME);
        }
    }
}

fn render_with_kernel(
    sample_rate: SampleRate,
    channels: usize,
    buffer_size: usize,
    input_planar: &[Vec<f32>],
    blend: f32,
    gain_linear: f32,
) -> (Vec<Vec<f32>>, f64) {
    let total_frames = input_planar[0].len();
    let config = EngineConfig {
        sample_rate,
        num_channels: channels,
        max_frames: buffer_size,
        ..EngineConfig::default()
    };
    let (mut engine, controller) = build_engine(config);
    let _ = controller.send_command(EngineCommand::SetTransportPlaying(true));
    let _ = controller.send_command(EngineCommand::SetParamImmediate {
        id: PARAM_TRACK_GAIN,
        value: 1.0,
    });
    let _ = controller.send_command(EngineCommand::SetParamImmediate {
        id: PARAM_PARALLEL_BLEND,
        value: blend,
    });
    let _ = controller.send_command(EngineCommand::SetParamImmediate {
        id: PARAM_MASTER_GAIN,
        value: gain_linear,
    });

    let mut rendered: Vec<Vec<f32>> = vec![vec![0.0_f32; total_frames]; channels];
    let mut block_out: Vec<Vec<f32>> = vec![vec![0.0_f32; buffer_size]; channels];
    let mut in_slices: Vec<&[f32]> = vec![&[]; channels];

    let start = Instant::now();
    let mut pos = 0;
    while pos < total_frames {
        let frames = (total_frames - pos).min(buffer_size);
        for ch in 0..channels {
            in_slices[ch] = &input_planar[ch][pos..pos + frames];
        }
        let mut out_slices: Vec<&mut [f32]> =
            block_out.iter_mut().map(|b| &mut b[..frames]).collect();
        engine.process_block(&in_slices, &mut out_slices, frames);
        for ch in 0..channels {
            rendered[ch][pos..pos + frames].copy_from_slice(&block_out[ch][..frames]);
        }
        pos += frames;
    }
    let elapsed_s = start.elapsed().as_secs_f64();
    (rendered, elapsed_s)
}

fn generate_scene(scene: Scene, sample_rate: SampleRate, total_frames: usize) -> Vec<Vec<f32>> {
    let mut left = vec![0.0_f32; total_frames];
    let mut right = vec![0.0_f32; total_frames];
    match scene {
        Scene::FolkChord => {
            let mut synth = FolkChordSynthesizer::new(sample_rate);
            let mut ch_slices: [&mut [f32]; 2] = [&mut left, &mut right];
            synth.fill_planar(&mut ch_slices, total_frames);
        }
        Scene::Sine => {
            let mut gen = SineGenerator::new(440.0, 0.5, sample_rate);
            gen.fill_slice(&mut left);
            right.copy_from_slice(&left);
        }
        Scene::Impulse => {
            let impulse_at = (total_frames / 4) as u64;
            write_dirac_impulse(&mut left, 0, impulse_at);
            right.copy_from_slice(&left);
        }
    }
    vec![left, right]
}

fn format_dbfs(val: f64) -> String {
    if val.is_infinite() && val.is_sign_negative() {
        "-inf".to_string()
    } else {
        format!("{val:.2}")
    }
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn run_render(args: RenderArgs) -> Result<RenderSummary, String> {
    let (sample_rate, input_planar, time_ref) = if let Some(ref input_path) = args.input {
        let decoded = read_bwf_wav(input_path)
            .map_err(|e| format!("failed to read input WAV {}: {e}", input_path.display()))?;
        let tr = if args.time_ref == 0 {
            decoded.spec.time_reference
        } else {
            args.time_ref
        };
        (decoded.spec.sample_rate, decoded.channels, tr)
    } else {
        let total_frames =
            ((args.duration_secs * args.sample_rate.as_f64()).round() as usize).max(1);
        let planar = generate_scene(args.scene, args.sample_rate, total_frames);
        (args.sample_rate, planar, args.time_ref)
    };

    let channels = input_planar.len();
    let total_frames = input_planar[0].len();
    let gain_linear = 10.0_f64.powf(args.gain_db / 20.0) as f32;

    let (rendered, elapsed_s) = render_with_kernel(
        sample_rate,
        channels,
        args.buffer_size,
        &input_planar,
        args.blend,
        gain_linear,
    );

    if let Some(parent) = args.output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create output directory: {e}"))?;
        }
    }

    let mut spec = WavSpec::new(sample_rate, channels as u16, args.bit_depth);
    spec.time_reference = time_ref;
    spec.description = "Tonewood Headless CLI Render".to_string();
    let refs: Vec<&[f32]> = rendered.iter().map(|v| v.as_slice()).collect();
    write_bwf_wav(&args.output, &spec, &refs)
        .map_err(|e| format!("failed to write output WAV {}: {e}", args.output.display()))?;

    let mut digest = 0xcbf2_9ce4_8422_2325_u64;
    let mut all_samples = Vec::with_capacity(channels * total_frames);
    for ch in &rendered {
        fnv1a_update(&mut digest, ch);
        all_samples.extend_from_slice(ch);
    }

    let duration_s = total_frames as f64 / sample_rate.as_f64();
    let speedup = if elapsed_s > 0.0 {
        duration_s / elapsed_s
    } else {
        f64::INFINITY
    };

    Ok(RenderSummary {
        output: args.output,
        sample_rate_hz: sample_rate.as_hz(),
        channels,
        frames: total_frames,
        buffer_size: args.buffer_size,
        bit_depth: match args.bit_depth {
            WavBitDepth::Float32 => "32f",
            WavBitDepth::Pcm24 => "24",
        },
        time_reference: time_ref,
        peak_dbfs: compute_peak_dbfs(&all_samples),
        rms_dbfs: compute_rms_dbfs(&all_samples),
        digest_fnv1a64: digest,
        render_ms: elapsed_s * 1000.0,
        realtime_speedup: speedup,
    })
}

fn run_verify(json: bool) -> bool {
    let mut results = Vec::new();

    // 1. Unity pass-through null test across 44.1 / 48 / 88.2 / 96 kHz
    let mut worst_unity = f64::NEG_INFINITY;
    let mut unity_ok = true;
    for rate in SampleRate::ALL {
        let input = generate_scene(Scene::FolkChord, rate, 4096);
        let (out, _) = render_with_kernel(rate, 2, 64, &input, 1.0, 1.0);
        for ch in 0..2 {
            let report = compute_null_report(&input[ch], &out[ch]);
            if report.peak_residual_dbfs > worst_unity {
                worst_unity = report.peak_residual_dbfs;
            }
            if !report.passes_gate(DEFAULT_NULL_GATE_DBFS) {
                unity_ok = false;
            }
        }
    }
    results.push(GateResult {
        name: "unity_passthrough_all_rates".to_string(),
        passed: unity_ok,
        detail: "44.1/48/88.2/96 kHz, 64-spl blocks, gate < -130.0 dBFS".to_string(),
        residual_dbfs: Some(worst_unity),
    });

    // 2. Parallel inline dry/wet blend null test across 0/25/50/68/100%
    let input48 = generate_scene(Scene::FolkChord, SampleRate::Hz48000, 4096);
    let mut worst_blend = f64::NEG_INFINITY;
    let mut blend_ok = true;
    for blend in [0.0_f32, 0.25, 0.5, 0.68, 1.0] {
        let (out, _) = render_with_kernel(SampleRate::Hz48000, 2, 64, &input48, blend, 1.0);
        for ch in 0..2 {
            let report = compute_null_report(&input48[ch], &out[ch]);
            if report.peak_residual_dbfs > worst_blend {
                worst_blend = report.peak_residual_dbfs;
            }
            if !report.passes_gate(DEFAULT_NULL_GATE_DBFS) {
                blend_ok = false;
            }
        }
    }
    results.push(GateResult {
        name: "parallel_blend_null".to_string(),
        passed: blend_ok,
        detail: "Blend 0%/25%/50%/68%/100% at 48 kHz, gate < -130.0 dBFS".to_string(),
        residual_dbfs: Some(worst_blend),
    });

    // 3. 32-bit float BWF round-trip & bext TimeReference preservation
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp_wav = std::env::temp_dir().join(format!(
        "tonewood_verify_{}_{nanos}.wav",
        std::process::id()
    ));
    let expected_ref = 48_000_u64 * 42 + 17;
    let mut spec = WavSpec::new(SampleRate::Hz48000, 2, WavBitDepth::Float32);
    spec.time_reference = expected_ref;
    let refs: Vec<&[f32]> = input48.iter().map(|v| v.as_slice()).collect();
    let bwf_result = write_bwf_wav(&tmp_wav, &spec, &refs)
        .and_then(|()| read_bwf_wav(&tmp_wav))
        .map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&tmp_wav);

    let (bwf_ok, bwf_residual, bwf_detail) = match bwf_result {
        Ok(decoded) => {
            let r0 = compute_null_report(&input48[0], &decoded.channels[0]);
            let r1 = compute_null_report(&input48[1], &decoded.channels[1]);
            let worst = r0.peak_residual_dbfs.max(r1.peak_residual_dbfs);
            let ok = decoded.spec.time_reference == expected_ref
                && r0.passes_gate(DEFAULT_NULL_GATE_DBFS)
                && r1.passes_gate(DEFAULT_NULL_GATE_DBFS);
            (
                ok,
                Some(worst),
                format!(
                    "bext TimeReference={}/{}",
                    decoded.spec.time_reference, expected_ref
                ),
            )
        }
        Err(err) => (false, None, err),
    };
    results.push(GateResult {
        name: "bwf_float32_roundtrip".to_string(),
        passed: bwf_ok,
        detail: bwf_detail,
        residual_dbfs: bwf_residual,
    });

    // 4. Deterministic bit-identical dual render check
    let (render_a, _) = render_with_kernel(SampleRate::Hz48000, 2, 64, &input48, 0.68, 0.85);
    let (render_b, _) = render_with_kernel(SampleRate::Hz48000, 2, 64, &input48, 0.68, 0.85);
    let mut hash_a = 0xcbf2_9ce4_8422_2325_u64;
    let mut hash_b = 0xcbf2_9ce4_8422_2325_u64;
    for ch in 0..2 {
        fnv1a_update(&mut hash_a, &render_a[ch]);
        fnv1a_update(&mut hash_b, &render_b[ch]);
    }
    let det_ok = hash_a == hash_b;
    results.push(GateResult {
        name: "deterministic_dual_render".to_string(),
        passed: det_ok,
        detail: format!("FNV-1a64 {hash_a:#018x} == {hash_b:#018x}"),
        residual_dbfs: if det_ok {
            Some(f64::NEG_INFINITY)
        } else {
            None
        },
    });

    // 5-8. P1.2 dynamic DAG: PDC, sidechain PDC, 64f summing, parallel determinism
    // 9-15. P1.3 SSD streaming, BWF capture, metronome, Tap Tempo, memory budget
    // 16-20. P1.4 safety latch, cue tilt, unprinted reverb, CueMix mode, MIDI
    // 21-24. P2.2 song bundle round trip, undo across restarts, torn journal,
    // newer format
    // 25-29. P2.5 tempo map round trip, curves, odd bars, block size, cues off
    // the mains
    // P2.1 peak meters and the app bridge on the simulated device
    // 30-35. P4.1 playing a song: null, placement, crossfade, block size and
    // workers, locate, a thousand clips
    // 36-39. P4.3 EQ: sweep, null, dynamics curve, automation
    // 40-43. P4.3 spectrum: level, EQ traces, masking, live tap
    // 44-47. P4.3 compressor: curves, null, timing, automation
    // 48-51. P4.3 saturation: harmonics, null and blend, wrong notes, automation
    // 52-56. P4.3 cabinet: null, timing, sample rates, files, automation
    // 57-60. P4.3 amp: curves, off and overdrive, wrong notes, automation
    // 61-64. P4.3 de-esser: curve, null, what it touches, automation
    // 65-68. P4.3 drum gate: curve, null, timing, automation
    // 69-72. P4.3 transient shaper: curves, null, hits, automation
    // 73-76. P4.3 channel reverb: decay, null, silence, automation
    // 77-80. P4.3 convolution reverb: null, timing, files, automation
    // 81-84. P4.3 channel delay: timing, null, ducking, automation
    // 85-89. P4.3 chorus, phaser, tremolo: beat, depth, notches, null, automation
    // 90-92. P4.3 tuner: notes, strobe, silence and block size
    // 93-97. P6.1 automation: rule, block size and locate, sections, null, fade
    // After the streaming checks: P2.4 retrospective capture: audio and MIDI
    // 98-100. P4.3 gain, trim and polarity: levels, null, automation
    // 101-105. P4.3 effects in songs: null, alignment, processors, block size, edits
    // 106-110. P3.4 notes in songs: processors, null, block size, locate, edits
    // 111-115. P3.5 sampler: null, pitch, which regions play, block size, bad files
    // 116-119. P6.2 export: dither, rate conversion, block size, stems
    // Last: P6.2 loudness and true-peak calibration, true-peak limiter
    for c in graph_checks::run_graph_checks()
        .into_iter()
        .chain(stream_checks::run_stream_checks())
        .chain(retrospective_checks::run_retrospective_checks())
        .chain(monitor_checks::run_monitor_checks())
        .chain(project_checks::run_project_checks())
        .chain(tempo_checks::run_tempo_checks())
        .chain(bridge_checks::run_bridge_checks())
        .chain(playback_checks::run_playback_checks())
        .chain(vocal_checks::run_vocal_checks())
        .chain(phase_checks::run_phase_checks())
        .chain(eq_checks::run_eq_checks())
        .chain(spectrum_checks::run_spectrum_checks())
        .chain(compress_checks::run_compress_checks())
        .chain(saturate_checks::run_saturate_checks())
        .chain(cabinet_checks::run_cabinet_checks())
        .chain(amp_checks::run_amp_checks())
        .chain(de_ess_checks::run_de_ess_checks())
        .chain(drum_gate_checks::run_drum_gate_checks())
        .chain(transient_checks::run_transient_checks())
        .chain(reverb_checks::run_reverb_checks())
        .chain(convolve_checks::run_convolve_checks())
        .chain(delay_checks::run_delay_checks())
        .chain(modulate_checks::run_modulate_checks())
        .chain(tune_checks::run_tune_checks())
        .chain(automation_checks::run_automation_checks())
        .chain(gain_checks::run_gain_checks())
        .chain(effects_checks::run_effects_checks())
        .chain(notes_checks::run_notes_checks())
        .chain(live_checks::run_live_checks())
        .chain(sampler_checks::run_sampler_checks())
        .chain(export_checks::run_export_checks())
        .chain(loudness_checks::run_loudness_checks())
        .chain(master_checks::run_master_checks())
        .chain(organ_checks::run_organ_checks())
        .chain(keys_checks::run_keys_checks())
    {
        results.push(GateResult {
            name: c.name.to_string(),
            passed: c.passed,
            detail: c.detail,
            residual_dbfs: c.residual_dbfs,
        });
    }

    let all_passed = results.iter().all(|r| r.passed);
    if json {
        let items: Vec<String> = results
            .iter()
            .map(|r| {
                let res_str = match r.residual_dbfs {
                    Some(v) if v.is_infinite() && v.is_sign_negative() => "\"-inf\"".to_string(),
                    Some(v) => format!("{v:.3}"),
                    None => "null".to_string(),
                };
                format!(
                    "{{\"name\":\"{}\",\"passed\":{},\"residual_dbfs\":{},\"detail\":\"{}\"}}",
                    json_escape(&r.name),
                    r.passed,
                    res_str,
                    json_escape(&r.detail)
                )
            })
            .collect();
        println!(
            "{{\"passed\":{},\"gate_dbfs\":{DEFAULT_NULL_GATE_DBFS:.1},\"checks\":[{}]}}",
            all_passed,
            items.join(",")
        );
    } else {
        println!("Tonewood DSP Verification Suite (gate: < {DEFAULT_NULL_GATE_DBFS:.1} dBFS)");
        for r in &results {
            let status = if r.passed { "PASS" } else { "FAIL" };
            let res = r
                .residual_dbfs
                .map(|v| format!("{} dBFS", format_dbfs(v)))
                .unwrap_or_else(|| "n/a".to_string());
            println!(
                "  [{status}] {:<32} residual={:<14} ({})",
                r.name, res, r.detail
            );
        }
    }
    all_passed
}

fn next_arg(iter: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    iter.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_render_args(args: Vec<String>) -> Result<RenderArgs, String> {
    let mut output: Option<PathBuf> = None;
    let mut input: Option<PathBuf> = None;
    let mut scene = Scene::FolkChord;
    let mut sample_rate = SampleRate::Hz48000;
    let mut buffer_size = 64_usize;
    let mut duration_secs = 1.0_f64;
    let mut bit_depth = WavBitDepth::Float32;
    let mut blend = 1.0_f32;
    let mut gain_db = 0.0_f64;
    let mut time_ref = 0_u64;
    let mut json = false;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--output" | "-o" => output = Some(PathBuf::from(next_arg(&mut iter, "--output")?)),
            "--input" | "-i" => input = Some(PathBuf::from(next_arg(&mut iter, "--input")?)),
            "--scene" => {
                let s = next_arg(&mut iter, "--scene")?;
                scene = match s.as_str() {
                    "folk-chord" => Scene::FolkChord,
                    "sine" => Scene::Sine,
                    "impulse" => Scene::Impulse,
                    other => {
                        return Err(format!("unknown scene '{other}' (folk-chord|sine|impulse)"))
                    }
                };
            }
            "--sample-rate" => {
                let hz: u32 = next_arg(&mut iter, "--sample-rate")?
                    .parse()
                    .map_err(|_| "invalid integer for --sample-rate".to_string())?;
                sample_rate = SampleRate::try_from_hz(hz).map_err(|e| e.to_string())?;
            }
            "--buffer-size" => {
                buffer_size = next_arg(&mut iter, "--buffer-size")?
                    .parse()
                    .map_err(|_| "invalid integer for --buffer-size".to_string())?;
                if buffer_size == 0 || buffer_size > 4096 {
                    return Err("--buffer-size must be in 1..=4096".to_string());
                }
            }
            "--duration-secs" => {
                duration_secs = next_arg(&mut iter, "--duration-secs")?
                    .parse()
                    .map_err(|_| "invalid float for --duration-secs".to_string())?;
                if duration_secs <= 0.0 || duration_secs > 600.0 {
                    return Err("--duration-secs must be in (0, 600]".to_string());
                }
            }
            "--bit-depth" => {
                let bd = next_arg(&mut iter, "--bit-depth")?;
                bit_depth = match bd.as_str() {
                    "32f" => WavBitDepth::Float32,
                    "24" => WavBitDepth::Pcm24,
                    other => return Err(format!("invalid --bit-depth '{other}' (32f|24)")),
                };
            }
            "--blend" => {
                blend = next_arg(&mut iter, "--blend")?
                    .parse()
                    .map_err(|_| "invalid float for --blend".to_string())?;
                if !(0.0..=1.0).contains(&blend) {
                    return Err("--blend must be in [0.0, 1.0]".to_string());
                }
            }
            "--gain-db" => {
                gain_db = next_arg(&mut iter, "--gain-db")?
                    .parse()
                    .map_err(|_| "invalid float for --gain-db".to_string())?;
            }
            "--time-ref" => {
                time_ref = next_arg(&mut iter, "--time-ref")?
                    .parse()
                    .map_err(|_| "invalid integer for --time-ref".to_string())?;
            }
            "--json" => json = true,
            other => return Err(format!("unknown flag '{other}'")),
        }
    }

    let output = output.ok_or_else(|| "missing required --output <PATH>".to_string())?;
    Ok(RenderArgs {
        output,
        input,
        scene,
        sample_rate,
        buffer_size,
        duration_secs,
        bit_depth,
        blend,
        gain_db,
        time_ref,
        json,
    })
}

fn print_usage() {
    eprintln!(
        "Tonewood daw-cli — headless deterministic renderer & DSP verifier\n\
         \n\
         USAGE:\n\
           daw-cli render --output <PATH> [--input <PATH>] [--scene folk-chord|sine|impulse]\n\
                          [--sample-rate 48000] [--buffer-size 64] [--duration-secs 1.0]\n\
                          [--bit-depth 32f|24] [--blend 1.0] [--gain-db 0.0] [--time-ref 0] [--json]\n\
           daw-cli verify [--json]\n\
           daw-cli graph-bench [--tracks 128] [--workers 0] [--buffer-size 128]\n\
                               [--sample-rate 48000] [--duration-secs 2.0] [--json]\n\
           daw-cli click --output <PATH> [--bpm 120] [--beats-per-bar 4] [--sample-rate 48000]\n\
                         [--duration-secs 8.0] [--bit-depth 32f|24] [--json]\n\
           daw-cli monitor --cue <PATH> --mains <PATH> [--sample-rate 48000] [--buffer-size 64]\n\
                           [--duration-secs 4.0] [--tilt 0.0] [--reverb 0.3]\n\
                           [--mode software|hardware] [--arm-secs 1.0] [--disarm-secs 2.5]\n\
                           [--bit-depth 32f|24]\n\
           daw-cli stream-bench [--streams 128] [--buffer-size 128] [--sample-rate 48000]\n\
                                [--duration-secs 3.0] [--json]\n\
           daw-cli eq --input <PATH> --output <PATH> --band <BAND> [--band <BAND> ...]\n\
                      [--solo <NUMBER>] [--bit-depth 32f|24]\n\
                      BAND: bell|lowshelf|highshelf|tilt:<HZ>:<GAIN dB>[:<Q>]\n\
                            notch:<HZ>[:<Q>]  lowcut|highcut:<HZ>[:<SLOPE 12-96>[:<Q>]]\n\
                            each with [:mid|:side], and with a gain also\n\
                            [:<THRESHOLD>/<RATIO>/<RANGE dB>] to make it dynamic\n\
           daw-cli spectrum --input <PATH> [--band <BAND> ...] [--against <PATH> ...]\n\
                      [--csv <PATH>]\n\
           daw-cli cabinet --input <PATH> --ir <PATH> --output <PATH> [--blend 1.0]\n\
                      [--output-gain 0.0 | --match] [--bit-depth 32f|24]\n\
           daw-cli reverb --input <PATH> --output <PATH> [--kind room|plate|hall|spring]\n\
                      [--decay <SECS>] [--predelay <MS>] [--damping <HZ>] [--low-cut <HZ>]\n\
                      [--blend 0.25] [--bit-depth 32f|24]\n\
           daw-cli convolve --input <PATH> --ir <PATH> --output <PATH> [--predelay <MS>]\n\
                      [--low-cut 100] [--blend 0.25] [--bit-depth 32f|24]\n\
           daw-cli delay --input <PATH> --output <PATH> [--note 1/8d --bpm 120 | --time <MS>]\n\
                      [--feedback 0.35] [--low-cut 150] [--high-cut 5000] [--ping-pong]\n\
                      [--duck 9] [--duck-threshold -36] [--duck-release 250] [--blend 0.25]\n\
                      [--bit-depth 32f|24]\n\
           daw-cli modulate --input <PATH> --output <PATH> --kind chorus|phaser|tremolo\n\
                      [--rate <HZ> | --note 1/8 --bpm 120] [--depth 0.5] [--width <0-1>]\n\
                      [--feedback 0.3 (phaser)] [--shape 0 (tremolo)] [--blend <0-1>]\n\
                      [--bit-depth 32f|24]\n\
           daw-cli tune --input <PATH> [--a4 440]\n\
           daw-cli master --input <PATH> --output <PATH> [--eq <BAND> ...]\n\
                      [--mono-below <HZ>] [--width <0-2>] [--ceiling -1.0 | --no-limiter]\n\
                      [--multiband 3|4 [--crossovers 120,1000,6000]\n\
                       [--band <N>:<THRESHOLD>:<RATIO>[:<GAIN>[:<ATTACK>:<RELEASE>]] ...]]\n\
                      [--glue <THRESHOLD> [--glue-ratio 2] [--glue-makeup 0]]\n\
                      [--bit-depth 32f|24]\n\
           daw-cli organ --output <PATH> --notes C3,E3,G3[@<start>[+<secs>]] [--lower-notes <LIST>]\n\
                      [--pedals C1] [--drawbars 888000000] [--lower-drawbars <9 digits>]\n\
                      [--pedal-drawbars 80] [--percussion 2nd|3rd[,soft][,slow]]\n\
                      [--vibrato off|v1|v2|v3|c1|c2|c3] [--click 0.7] [--drive 0]\n\
                      [--rotary slow|fast|brake [--rotary-change fast@2.0]]\n\
                      [--duration-secs 4] [--sample-rate 48000] [--bit-depth 32f|24]\n\
           daw-cli rotary --input <PATH> --output <PATH> [--speed slow|fast|brake]\n\
                      [--change fast@2.0] [--bit-depth 32f|24]\n\
           daw-cli gain --input <PATH> --output <PATH> [--gain 0.0] [--trim-left 0.0]\n\
                      [--trim-right 0.0] [--invert left|right|both] [--bit-depth 32f|24]\n\
           daw-cli electric-piano --output <PATH> --notes C3[:<velocity>][@<start>[+<secs>]],...\n\
                      [--chords C,Am7,F [--chord-secs 2]] [--velocity 90] [--pedal 0-3.5]\n\
                      [--kind tine|reed] [--bark 0.5] [--bell 0.5]\n\
                      [--tremolo 0 [--tremolo-hz 5] [--pan on|off]]\n\
                      [--duration-secs 4] [--sample-rate 48000] [--bit-depth 32f|24]\n\
           daw-cli synth --output <PATH> --notes ... | --chords ... (as electric-piano)\n\
                      [--preset saw|bass|pad|pluck|glass] [--wave analog|pulse|vocal|glass]\n\
                      [--position <0-1>] [--second <0-1>] [--unison 1-5] [--detune <CENTS>]\n\
                      [--filter low24|low12|band|high] [--cutoff <HZ>] [--resonance <0-1>]\n\
                      [--filter-envelope <OCTAVES>] [--attack <SECS>] [--release <SECS>]\n\
                      [--lfo-hz 5] [--vibrato <CENTS>] [--wobble <OCTAVES>]\n\
           daw-cli sampler --instrument <SFZ OR FOLDER> [--root <FOLDER>] [--map auto|keys|pads]\n\
                      [--output <PATH> --notes <KEY>[@<START>[+<LENGTH>]][:<VELOCITY>],...]\n\
                      [--pedal <DOWN>-<UP>,...] [--voices 64] [--duration-secs 4.0]\n\
                      [--sample-rate 48000] [--bit-depth 32f|24]\n\
           daw-cli sampler-bench [--samples 704] [--voices 64] [--buffer-size 128]\n\
                      [--duration-secs 5.0]\n\
{}\n\
           daw-cli project new <NAME.songproj> [--title <TITLE>]\n\
           daw-cli project info|check <NAME.songproj>\n\
           daw-cli project click <NAME.songproj> --out <PATH> [--sample-rate 48000] [--cues]\n\
           daw-cli project effects --kinds\n\
           daw-cli project effects <NAME.songproj>\n\
                                  [add --part <NAME> [--lane <NAME>] --kind <KIND> [--at <N>]]\n\
                                  [set --id <ID>] [move --id <ID> --at <N>] [remove --id <ID>]\n\
                                  [--set <NAME>=<VALUE>].. [--band <N>] [--blend 0-1000]\n\
                                  [--on | --off]\n\
           daw-cli project lanes <NAME.songproj>\n\
                                  [add --part <NAME> --name <NAME>] [set --id <ID>]\n\
                                  [--voice lead|double|high|mid|low|none]\n\
                                  [--pan -1000..1000|auto] [--blend 0-1000]\n\
                                  [--turned-over yes|no] [--shift <FRAMES LATER>]\n\
           daw-cli project phase <NAME.songproj>\n\
           daw-cli project instrument --kinds\n\
           daw-cli project instrument <NAME.songproj>\n\
                                  [set --kind <KIND> [--preset <NAME>] | change | remove]\n\
                                  [--part <NAME> [--lane <NAME>]] [--set <NAME>=<VALUE>]..\n\
           daw-cli project notes <NAME.songproj> [remove --id <ID>]\n\
                                  [add --part <NAME> [--lane <NAME>] [--section <NAME>] [--at 0]]\n\
                                  [--notes <KEY>[:<VELOCITY>][@<START>[+<LENGTH>]],...]\n\
                                  [--chords <NAME>,...] [--chord-length 4] [--velocity 90]\n\
                                  [--pedal <DOWN>-<UP>,...] [--length <N>], all in quarter notes\n\
           daw-cli project render <NAME.songproj> --out <PATH.wav|.aif|.flac>\n\
                                  [--allow-missing] [--gain-db 0.0] [--limit <CEILING dBTP>]\n\
                                  [--recording <LANE ID>]\n\
                                  [--stems [--format wav|aiff|flac], --out <FOLDER>]\n\
                                  and the FILE options below",
        export_cmd::USAGE
    );
    eprintln!("\n{}", hardware::USAGE);
}

fn run_graph_bench_cmd(args: Vec<String>) -> Result<(), String> {
    let mut tracks = 128_usize;
    let mut workers = 0_usize;
    let mut buffer_size = 128_usize;
    let mut rate = SampleRate::Hz48000;
    let mut seconds = 2.0_f64;
    let mut json = false;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--tracks" => {
                tracks = next_arg(&mut iter, "--tracks")?
                    .parse()
                    .map_err(|_| "invalid integer for --tracks".to_string())?;
                if tracks == 0 {
                    return Err("--tracks must be >= 1".to_string());
                }
            }
            "--workers" => {
                workers = next_arg(&mut iter, "--workers")?
                    .parse()
                    .map_err(|_| "invalid integer for --workers".to_string())?;
                if workers > 64 {
                    return Err("--workers must be in 0..=64".to_string());
                }
            }
            "--buffer-size" => {
                buffer_size = next_arg(&mut iter, "--buffer-size")?
                    .parse()
                    .map_err(|_| "invalid integer for --buffer-size".to_string())?;
                if buffer_size == 0 || buffer_size > 4096 {
                    return Err("--buffer-size must be in 1..=4096".to_string());
                }
            }
            "--sample-rate" => {
                let hz: u32 = next_arg(&mut iter, "--sample-rate")?
                    .parse()
                    .map_err(|_| "invalid integer for --sample-rate".to_string())?;
                rate = SampleRate::try_from_hz(hz).map_err(|e| e.to_string())?;
            }
            "--duration-secs" => {
                seconds = next_arg(&mut iter, "--duration-secs")?
                    .parse()
                    .map_err(|_| "invalid float for --duration-secs".to_string())?;
                if !(seconds > 0.0 && seconds <= 600.0) {
                    return Err("--duration-secs must be in (0, 600]".to_string());
                }
            }
            "--json" => json = true,
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    let s = graph_checks::run_graph_bench(tracks, workers, buffer_size, rate, seconds);
    if json {
        println!(
            "{{\"tracks\":{},\"workers\":{},\"buffer_size\":{},\"sample_rate_hz\":{},\"nodes\":{},\"levels\":{},\"latency_samples\":{},\"seconds_rendered\":{:.3},\"wall_ms\":{:.3},\"dsp_load_percent\":{:.2},\"worker_nodes\":{},\"workgroup_joined\":{}}}",
            s.tracks, s.workers, s.buffer_size, s.sample_rate_hz, s.nodes, s.levels,
            s.latency_samples, s.seconds_rendered, s.wall_ms, s.dsp_load_percent,
            s.worker_nodes, s.workgroup_joined
        );
    } else {
        println!(
            "Graph bench: {} tracks, {} nodes / {} levels, PDC latency {} spl\n  {} workers + audio thread, {} spl @ {} Hz: {:.1} ms for {:.2} s audio => DSP load {:.2}% (worker-executed nodes: {})",
            s.tracks, s.nodes, s.levels, s.latency_samples, s.workers, s.buffer_size,
            s.sample_rate_hz, s.wall_ms, s.seconds_rendered, s.dsp_load_percent, s.worker_nodes
        );
    }
    Ok(())
}

fn parse_rate(iter: &mut impl Iterator<Item = String>) -> Result<SampleRate, String> {
    let hz: u32 = next_arg(iter, "--sample-rate")?
        .parse()
        .map_err(|_| "invalid integer for --sample-rate".to_string())?;
    SampleRate::try_from_hz(hz).map_err(|e| e.to_string())
}

fn parse_seconds(iter: &mut impl Iterator<Item = String>) -> Result<f64, String> {
    let s: f64 = next_arg(iter, "--duration-secs")?
        .parse()
        .map_err(|_| "invalid float for --duration-secs".to_string())?;
    if !(s > 0.0 && s <= 600.0) {
        return Err("--duration-secs must be in (0, 600]".to_string());
    }
    Ok(s)
}

/// Renders the sample-accurate metronome (headphone cue bus) to a stereo BWF.
fn run_click_cmd(args: Vec<String>) -> Result<(), String> {
    let mut output: Option<PathBuf> = None;
    let mut bpm = 120.0_f64;
    let mut beats_per_bar = 4_u32;
    let mut rate = SampleRate::Hz48000;
    let mut seconds = 8.0_f64;
    let mut bit_depth = WavBitDepth::Float32;
    let mut json = false;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--output" | "-o" => output = Some(PathBuf::from(next_arg(&mut iter, "--output")?)),
            "--bpm" => {
                bpm = next_arg(&mut iter, "--bpm")?
                    .parse()
                    .map_err(|_| "invalid float for --bpm".to_string())?;
                if !(MIN_BPM..=MAX_BPM).contains(&bpm) {
                    return Err(format!("--bpm must be in [{MIN_BPM}, {MAX_BPM}]"));
                }
            }
            "--beats-per-bar" => {
                beats_per_bar = next_arg(&mut iter, "--beats-per-bar")?
                    .parse()
                    .map_err(|_| "invalid integer for --beats-per-bar".to_string())?;
                if beats_per_bar == 0 || beats_per_bar > 32 {
                    return Err("--beats-per-bar must be in 1..=32".to_string());
                }
            }
            "--sample-rate" => rate = parse_rate(&mut iter)?,
            "--duration-secs" => seconds = parse_seconds(&mut iter)?,
            "--bit-depth" => {
                bit_depth = match next_arg(&mut iter, "--bit-depth")?.as_str() {
                    "32f" => WavBitDepth::Float32,
                    "24" => WavBitDepth::Pcm24,
                    other => return Err(format!("invalid --bit-depth '{other}' (32f|24)")),
                };
            }
            "--json" => json = true,
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    let output = output.ok_or_else(|| "missing required --output <PATH>".to_string())?;
    let frames = (seconds * rate.as_f64()).round() as usize;
    let cfg = ClickConfig {
        sample_rate: rate,
        bpm,
        beats_per_bar,
        ..ClickConfig::default()
    };
    let (onsets, audio) = stream_checks::render_click(cfg, frames, 64);
    let spec = WavSpec::new(rate, 2, bit_depth);
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create output directory: {e}"))?;
        }
    }
    write_bwf_wav(&output, &spec, &[&audio, &audio]).map_err(|e| e.to_string())?;
    let first: Vec<String> = onsets.iter().take(4).map(|o| o.to_string()).collect();
    if json {
        println!(
            "{{\"output\":\"{}\",\"bpm\":{bpm},\"beats_per_bar\":{beats_per_bar},\"sample_rate_hz\":{},\"frames\":{frames},\"onsets\":{},\"first_onsets\":[{}],\"samples_per_beat\":{:.6}}}",
            json_escape(&output.to_string_lossy()),
            rate.as_hz(),
            onsets.len(),
            first.join(","),
            60.0 * rate.as_f64() / bpm
        );
    } else {
        println!(
            "Rendered click {} ({bpm} BPM, {beats_per_bar}/bar, {} Hz, {frames} frames): {} onsets, first at [{}]",
            output.display(),
            rate.as_hz(),
            onsets.len(),
            first.join(", ")
        );
    }
    Ok(())
}

/// Renders the monitoring engine's mains and headphone cue offline to BWF.
fn run_monitor_cmd(args: Vec<String>) -> Result<(), String> {
    let mut cue: Option<PathBuf> = None;
    let mut mains: Option<PathBuf> = None;
    let mut rate = SampleRate::Hz48000;
    let mut buffer_size = 64_usize;
    let mut seconds = 4.0_f64;
    let mut tilt = 0.0_f32;
    let mut reverb = 0.3_f32;
    let mut mode = MonitoringMode::Software;
    let mut arm_secs = 1.0_f64;
    let mut disarm_secs = 2.5_f64;
    let mut bit_depth = WavBitDepth::Float32;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let mut number = |range: std::ops::RangeInclusive<f64>| -> Result<f64, String> {
            next_arg(&mut iter, &flag)?
                .parse()
                .ok()
                .filter(|v| range.contains(v))
                .ok_or_else(|| format!("{flag} must be a number in {range:?}"))
        };
        match flag.as_str() {
            "--tilt" => tilt = number(-1.0..=1.0)? as f32,
            "--reverb" => reverb = number(0.0..=1.0)? as f32,
            "--arm-secs" => arm_secs = number(0.0..=600.0)?,
            "--disarm-secs" => disarm_secs = number(0.0..=600.0)?,
            "--buffer-size" => buffer_size = number(1.0..=4096.0)? as usize,
            "--duration-secs" => seconds = parse_seconds(&mut iter)?,
            "--sample-rate" => rate = parse_rate(&mut iter)?,
            "--cue" => cue = Some(PathBuf::from(next_arg(&mut iter, "--cue")?)),
            "--mains" => mains = Some(PathBuf::from(next_arg(&mut iter, "--mains")?)),
            "--mode" => {
                mode = match next_arg(&mut iter, "--mode")?.as_str() {
                    "software" => MonitoringMode::Software,
                    "hardware" => MonitoringMode::HardwareDirect,
                    other => return Err(format!("invalid --mode '{other}' (software|hardware)")),
                };
            }
            "--bit-depth" => {
                bit_depth = match next_arg(&mut iter, "--bit-depth")?.as_str() {
                    "32f" => WavBitDepth::Float32,
                    "24" => WavBitDepth::Pcm24,
                    other => return Err(format!("invalid --bit-depth '{other}' (32f|24)")),
                };
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    let cue = cue.ok_or("missing required --cue <PATH>")?;
    let mains = mains.ok_or("missing required --mains <PATH>")?;
    let frame = |secs: f64| (secs * rate.as_f64()).round() as usize;
    let render = monitor_checks::MonitorRender {
        rate,
        block: buffer_size,
        frames: frame(seconds),
        tilt,
        reverb,
        mode,
        arm_at: frame(arm_secs),
        disarm_at: frame(disarm_secs),
    };
    let rendered = monitor_checks::render_monitor(&render)?;
    let spec = WavSpec::new(rate, 2, bit_depth);
    for (path, audio) in [(&mains, &rendered.mains), (&cue, &rendered.cue)] {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create output directory: {e}"))?;
            }
        }
        write_bwf_wav(path, &spec, &[&audio[0], &audio[1]]).map_err(|e| e.to_string())?;
        println!(
            "Rendered {} ({} Hz, {} frames): peak {} dBFS",
            path.display(),
            rate.as_hz(),
            render.frames,
            format_dbfs(compute_peak_dbfs(&audio[0]).max(compute_peak_dbfs(&audio[1])))
        );
    }
    Ok(())
}

fn run_stream_bench_cmd(args: Vec<String>) -> Result<(), String> {
    let mut streams = 128_usize;
    let mut buffer_size = 128_usize;
    let mut rate = SampleRate::Hz48000;
    let mut seconds = 3.0_f64;
    let mut json = false;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--streams" => {
                streams = next_arg(&mut iter, "--streams")?
                    .parse()
                    .map_err(|_| "invalid integer for --streams".to_string())?;
                if streams == 0 || streams > 1024 {
                    return Err("--streams must be in 1..=1024".to_string());
                }
            }
            "--buffer-size" => {
                buffer_size = next_arg(&mut iter, "--buffer-size")?
                    .parse()
                    .map_err(|_| "invalid integer for --buffer-size".to_string())?;
                if buffer_size == 0 || buffer_size > 4096 {
                    return Err("--buffer-size must be in 1..=4096".to_string());
                }
            }
            "--sample-rate" => rate = parse_rate(&mut iter)?,
            "--duration-secs" => seconds = parse_seconds(&mut iter)?,
            "--json" => json = true,
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    let s = stream_checks::run_stream_bench(streams, buffer_size, rate, seconds)?;
    let mib = s.resident_bytes as f64 / (1024.0 * 1024.0);
    if json {
        println!(
            "{{\"streams\":{},\"buffer_size\":{},\"sample_rate_hz\":{},\"seconds_rendered\":{:.3},\"resident_bytes\":{},\"resident_mib\":{mib:.2},\"budget_bytes\":{STREAMING_MEMORY_BUDGET_BYTES},\"underrun_frames\":{},\"underrun_events\":{},\"disk_frames_read\":{},\"io_errors\":{},\"peak_open_files\":{},\"avg_block_us\":{:.2},\"max_block_us\":{:.2},\"dsp_load_percent\":{:.2}}}",
            s.streams, s.buffer_size, s.sample_rate_hz, s.seconds_rendered, s.resident_bytes,
            s.underrun_frames, s.underrun_events, s.disk_frames_read, s.io_errors, s.peak_open_files,
            s.avg_block_us, s.max_block_us, s.dsp_load_percent
        );
    } else {
        println!(
            "Stream bench: {} stereo SSD streams, {} spl @ {} Hz for {:.2} s (real-time paced)\n  resident {mib:.1} MiB (budget 1536 MiB) | underruns {} frames / {} events | disk read {} frames, {} errors, at most {} files open\n  render avg {:.1} us, max {:.1} us per block => DSP load {:.2}%",
            s.streams, s.buffer_size, s.sample_rate_hz, s.seconds_rendered, s.underrun_frames,
            s.underrun_events, s.disk_frames_read, s.io_errors, s.peak_open_files,
            s.avg_block_us, s.max_block_us, s.dsp_load_percent
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    // Room for more than the files that streaming holds; see `open_files`.
    if let Err(e) = tonewood_kernel::open_files::raise_open_file_limit() {
        eprintln!("warning: could not raise the open file limit: {e}");
    }
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        return ExitCode::FAILURE;
    }

    let cmd = args.remove(0);
    match cmd.as_str() {
        "render" => {
            let parsed = match parse_render_args(args) {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("error: {err}");
                    print_usage();
                    return ExitCode::FAILURE;
                }
            };
            let json = parsed.json;
            match run_render(parsed) {
                Ok(summary) => {
                    if json {
                        println!(
                            "{{\"output\":\"{}\",\"sample_rate_hz\":{},\"channels\":{},\"frames\":{},\"buffer_size\":{},\"bit_depth\":\"{}\",\"time_reference\":{},\"peak_dbfs\":{},\"rms_dbfs\":{},\"digest_fnv1a64\":\"{:#018x}\",\"render_ms\":{:.3},\"realtime_speedup\":{:.1}}}",
                            json_escape(&summary.output.to_string_lossy()),
                            summary.sample_rate_hz,
                            summary.channels,
                            summary.frames,
                            summary.buffer_size,
                            summary.bit_depth,
                            summary.time_reference,
                            if summary.peak_dbfs.is_infinite() { "\"-inf\"".to_string() } else { format!("{:.3}", summary.peak_dbfs) },
                            if summary.rms_dbfs.is_infinite() { "\"-inf\"".to_string() } else { format!("{:.3}", summary.rms_dbfs) },
                            summary.digest_fnv1a64,
                            summary.render_ms,
                            summary.realtime_speedup
                        );
                    } else {
                        println!(
                            "Rendered {} ({} Hz, {} ch, {} frames, {}, bext TimeReference={})\n  Peak: {} dBFS | RMS: {} dBFS | Digest: {:#018x} | Time: {:.2} ms ({:.0}x RT)",
                            summary.output.display(),
                            summary.sample_rate_hz,
                            summary.channels,
                            summary.frames,
                            summary.bit_depth,
                            summary.time_reference,
                            format_dbfs(summary.peak_dbfs),
                            format_dbfs(summary.rms_dbfs),
                            summary.digest_fnv1a64,
                            summary.render_ms,
                            summary.realtime_speedup
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        "verify" => {
            let json = args.iter().any(|a| a == "--json");
            if run_verify(json) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        "graph-bench" => match run_graph_bench_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                print_usage();
                ExitCode::FAILURE
            }
        },
        "click" => match run_click_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                print_usage();
                ExitCode::FAILURE
            }
        },
        "monitor" => match run_monitor_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                print_usage();
                ExitCode::FAILURE
            }
        },
        "eq" => match eq_cmd::run_eq_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "export" => match export_cmd::run_export_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "cabinet" => match cabinet_cmd::run_cabinet_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "compress" => match compress_cmd::run_compress_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "convolve" => match convolve_cmd::run_convolve_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "amp" => match amp_cmd::run_amp_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "de-ess" => match de_ess_cmd::run_de_ess_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "drum-gate" => match drum_gate_cmd::run_drum_gate_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "transient" => match transient_cmd::run_transient_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "organ" => match organ_cmd::run_organ_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "electric-piano" => match keys_cmd::run_electric_piano_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "rotary" => match organ_cmd::run_rotary_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "synth" => match keys_cmd::run_synth_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "modulate" => match modulate_cmd::run_modulate_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "tune" => match tune_cmd::run_tune_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "gain" => match gain_cmd::run_gain_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "delay" => match delay_cmd::run_delay_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "reverb" => match reverb_cmd::run_reverb_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "sampler" => match sampler_cmd::run_sampler_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "sampler-bench" => match sampler_cmd::run_sampler_bench_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "saturate" => match saturate_cmd::run_saturate_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "master" => match master_cmd::run_master_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "spectrum" => match spectrum_cmd::run_spectrum_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "stream-bench" => match run_stream_bench_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                print_usage();
                ExitCode::FAILURE
            }
        },
        "project" => match project_cmd::run_project_cmd(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        "--help" | "-h" | "help" => {
            print_usage();
            ExitCode::SUCCESS
        }
        other => match hardware::run(other, &args) {
            Some(Ok(())) => ExitCode::SUCCESS,
            Some(Err(err)) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
            None => {
                eprintln!("error: unknown subcommand '{other}'");
                print_usage();
                ExitCode::FAILURE
            }
        },
    }
}
