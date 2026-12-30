//! P1.3 headless coverage: direct-from-disk streaming, BWF capture with
//! timeline timestamps, the sample-accurate metronome and Tap Tempo, all
//! exercised through the exact kernel code paths.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tonewood_dsp::{
    compute_null_report, mix_click, read_bwf_wav, write_bwf_wav, ClickConfig, ClickGenerator,
    ClickRouting, SampleRate, TapTempo, WavBitDepth, WavSpec, DEFAULT_NULL_GATE_DBFS,
};
use tonewood_kernel::{
    capture_channel, open_stream, CaptureConfig, DiskStreamer, StreamConfig, StreamVoice,
    MAX_PRELOAD_BYTES, MIN_PRELOAD_BYTES, STREAMING_MEMORY_BUDGET_BYTES,
};

use crate::graph_checks::GraphCheck;

const BLOCK: usize = 64;

fn temp_path(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "tonewood_cli_{tag}_{}_{nanos}.wav",
        std::process::id()
    ))
}

/// Deterministic, never-zero stereo LCG noise in ±[0.05, 0.55].
fn test_signal(frames: usize) -> Vec<Vec<f32>> {
    let mut state = 0x0bad_5eed_u32;
    let mut next = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let mag = 0.05 + 0.5 * ((state >> 8) as f32 / (1 << 24) as f32);
        if state & 1 == 0 {
            mag
        } else {
            -mag
        }
    };
    let mut l = Vec::with_capacity(frames);
    let mut r = Vec::with_capacity(frames);
    for _ in 0..frames {
        l.push(next());
        r.push(next());
    }
    vec![l, r]
}

fn write_clip(
    tag: &str,
    rate: SampleRate,
    depth: WavBitDepth,
    frames: usize,
) -> Result<(PathBuf, Vec<Vec<f32>>), String> {
    let path = temp_path(tag);
    let sig = test_signal(frames);
    let refs: Vec<&[f32]> = sig.iter().map(|c| c.as_slice()).collect();
    write_bwf_wav(&path, &WavSpec::new(rate, 2, depth), &refs).map_err(|e| e.to_string())?;
    let decoded = read_bwf_wav(&path).map_err(|e| e.to_string())?;
    Ok((path, decoded.channels))
}

fn render_into(voice: &mut StreamVoice, l: &mut [f32], r: &mut [f32]) {
    let n = l.len();
    let mut out: [&mut [f32]; 2] = [l, r];
    voice.render(&mut out, n);
}

fn fail(name: &'static str, detail: String) -> GraphCheck {
    GraphCheck {
        name,
        passed: false,
        detail,
        residual_dbfs: None,
    }
}

/// Streamed playback (head + disk tail) vs. full decode, 32f and 24-bit.
fn check_stream_null() -> GraphCheck {
    let name = "stream_null_f32_pcm24";
    let rate = SampleRate::Hz48000;
    let frames = 48_000 * 3 + 77;
    let mut worst = f64::NEG_INFINITY;
    let mut bit_exact = true;
    let mut underruns = 0;
    for (tag, depth) in [("f32", WavBitDepth::Float32), ("pcm24", WavBitDepth::Pcm24)] {
        let (path, reference) = match write_clip(tag, rate, depth, frames) {
            Ok(v) => v,
            Err(e) => return fail(name, e),
        };
        let (mut voice, mut disk) = match open_stream(&path, StreamConfig::default()) {
            Ok(v) => v,
            Err(e) => return fail(name, e.to_string()),
        };
        let mut l = vec![0.0_f32; frames];
        let mut r = vec![0.0_f32; frames];
        voice.play_from_start();
        let mut pos = 0;
        while pos < frames {
            let n = BLOCK.min(frames - pos);
            if let Err(e) = disk.fill() {
                return fail(name, e.to_string());
            }
            render_into(&mut voice, &mut l[pos..pos + n], &mut r[pos..pos + n]);
            pos += n;
        }
        bit_exact &= l == reference[0] && r == reference[1];
        for (out, refc) in [(&l, &reference[0]), (&r, &reference[1])] {
            worst = worst.max(compute_null_report(refc, out).peak_residual_dbfs);
        }
        underruns += voice.telemetry().snapshot().underrun_frames;
        let _ = std::fs::remove_file(&path);
    }
    GraphCheck {
        name,
        passed: bit_exact && underruns == 0 && worst < DEFAULT_NULL_GATE_DBFS,
        detail: format!(
            "3 s stereo BWF, 96 KB head + disk tail vs full decode: bit-exact={bit_exact}, underruns={underruns}"
        ),
        residual_dbfs: Some(worst),
    }
}

/// Starved disk: the voice must play its head, then silence, and count
/// every missing frame exactly.
fn check_underrun_telemetry() -> GraphCheck {
    let name = "stream_underrun_telemetry";
    let frames = 48_000;
    let (path, reference) =
        match write_clip("starve", SampleRate::Hz48000, WavBitDepth::Float32, frames) {
            Ok(v) => v,
            Err(e) => return fail(name, e),
        };
    let (mut voice, _disk) = match open_stream(&path, StreamConfig::default()) {
        Ok(v) => v,
        Err(e) => return fail(name, e.to_string()),
    };
    let head = voice.head_frames();
    let mut l = vec![0.0_f32; frames];
    let mut r = vec![0.0_f32; frames];
    voice.play_from_start();
    let mut pos = 0;
    while pos < frames {
        let n = BLOCK.min(frames - pos);
        render_into(&mut voice, &mut l[pos..pos + n], &mut r[pos..pos + n]);
        pos += n;
    }
    let t = voice.telemetry().snapshot();
    let _ = std::fs::remove_file(&path);
    let expected = (frames - head) as u64;
    let head_ok = l[..head] == reference[0][..head];
    let silent = l[head..].iter().chain(r[head..].iter()).all(|&s| s == 0.0);
    GraphCheck {
        name,
        passed: t.underrun_frames == expected && head_ok && silent,
        detail: format!(
            "disk starved: head {head} frames from RAM, underrun_frames={} (expected {expected}), events={}",
            t.underrun_frames, t.underrun_events
        ),
        residual_dbfs: None,
    }
}

/// Restart from the top after consuming tail data: must replay the file
/// bit-exactly with zero underruns (resident head covers the handshake).
fn check_restart() -> GraphCheck {
    let name = "stream_restart_glitch_free";
    let frames = 96_000;
    let (path, reference) =
        match write_clip("restart", SampleRate::Hz48000, WavBitDepth::Pcm24, frames) {
            Ok(v) => v,
            Err(e) => return fail(name, e),
        };
    let (mut voice, mut disk) = match open_stream(&path, StreamConfig::default()) {
        Ok(v) => v,
        Err(e) => return fail(name, e.to_string()),
    };
    let mut bl = vec![0.0_f32; BLOCK];
    let mut br = vec![0.0_f32; BLOCK];
    voice.play_from_start();
    for _ in 0..(40_000 / BLOCK) {
        let _ = disk.fill();
        render_into(&mut voice, &mut bl, &mut br);
    }
    let restart_at = voice.position();
    voice.play_from_start();
    let mut l = vec![0.0_f32; frames];
    let mut r = vec![0.0_f32; frames];
    let mut pos = 0;
    while pos < frames {
        let n = BLOCK.min(frames - pos);
        let _ = disk.fill();
        render_into(&mut voice, &mut l[pos..pos + n], &mut r[pos..pos + n]);
        pos += n;
    }
    let _ = std::fs::remove_file(&path);
    let underruns = voice.telemetry().snapshot().underrun_frames;
    let exact = l == reference[0] && r == reference[1];
    let worst = compute_null_report(&reference[0], &l)
        .peak_residual_dbfs
        .max(compute_null_report(&reference[1], &r).peak_residual_dbfs);
    GraphCheck {
        name,
        passed: exact && underruns == 0,
        detail: format!(
            "restart at frame {restart_at} (tail consumed): replay bit-exact={exact}, underruns={underruns}"
        ),
        residual_dbfs: Some(worst),
    }
}

/// More clips than files may be open: every clip must still play bit-exactly.
fn check_open_files() -> GraphCheck {
    const CLIPS: usize = 24;
    const LIMIT: usize = 4;
    let name = "stream_bounded_open_files";
    let frames = 48_000;
    let (path, reference) =
        match write_clip("files", SampleRate::Hz48000, WavBitDepth::Pcm24, frames) {
            Ok(v) => v,
            Err(e) => return fail(name, e),
        };
    let mut streamer = DiskStreamer::with_max_open_files(LIMIT);
    let mut voices = Vec::with_capacity(CLIPS);
    for _ in 0..CLIPS {
        let (mut voice, disk) = match open_stream(&path, StreamConfig::default()) {
            Ok(v) => v,
            Err(e) => return fail(name, e.to_string()),
        };
        voice.play_from_start();
        streamer.add(disk);
        voices.push(voice);
    }
    let mut l = vec![0.0_f32; BLOCK];
    let mut r = vec![0.0_f32; BLOCK];
    let mut exact = true;
    for pos in (0..frames).step_by(BLOCK) {
        streamer.fill_all();
        for voice in &mut voices {
            render_into(voice, &mut l, &mut r);
            exact &= l == reference[0][pos..pos + BLOCK] && r == reference[1][pos..pos + BLOCK];
        }
    }
    let _ = std::fs::remove_file(&path);
    let (mut underruns, mut errors) = (0, 0);
    for voice in &voices {
        let t = voice.telemetry().snapshot();
        underruns += t.underrun_frames;
        errors += t.io_errors;
    }
    let peak = streamer.peak_open_files();
    GraphCheck {
        name,
        passed: exact && underruns == 0 && errors == 0 && peak == LIMIT,
        detail: format!(
            "{CLIPS} clips at once with at most {peak} files open: bit-exact={exact}, underruns={underruns}, disk errors={errors}"
        ),
        residual_dbfs: None,
    }
}

fn capture_once(depth: WavBitDepth, punch: u64) -> Result<(f64, u64, u64), String> {
    let rate = SampleRate::Hz48000;
    let frames = 48_000 * 2 + 31;
    let sig = test_signal(frames);
    let path = temp_path("capture");
    let (mut tap, mut writer) = capture_channel(CaptureConfig::default());
    writer
        .arm(&path, &WavSpec::new(rate, 2, depth))
        .map_err(|e| e.to_string())?;
    let disk = std::thread::spawn(move || writer.run_until_finished());
    if !tap.punch_in(punch) {
        return Err("punch-in refused".to_string());
    }
    let mut pos = 0;
    while pos < frames {
        let n = BLOCK.min(frames - pos);
        let inputs: [&[f32]; 2] = [&sig[0][pos..pos + n], &sig[1][pos..pos + n]];
        tap.push(&inputs, n);
        pos += n;
    }
    tap.punch_out();
    disk.join()
        .map_err(|_| "capture writer panicked".to_string())?
        .map_err(|e| e.to_string())?;
    let decoded = read_bwf_wav(&path).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&path);
    if decoded.channels[0].len() != frames {
        return Err(format!(
            "captured {} frames, expected {frames}",
            decoded.channels[0].len()
        ));
    }
    let mut worst = f64::NEG_INFINITY;
    for c in 0..2 {
        worst = worst.max(compute_null_report(&sig[c], &decoded.channels[c]).peak_residual_dbfs);
    }
    Ok((
        worst,
        decoded.spec.time_reference,
        tap.telemetry().dropped_frames,
    ))
}

/// Records through the real-time tap + disk writer thread; checks the
/// embedded `TimeReference` and the audio round-trip at 32f and 24-bit.
fn check_capture() -> GraphCheck {
    let name = "bwf_capture_time_reference";
    let punch = 48_000_u64 * 7 + 123;
    let f32_res = match capture_once(WavBitDepth::Float32, punch) {
        Ok(v) => v,
        Err(e) => return fail(name, e),
    };
    let pcm_res = match capture_once(WavBitDepth::Pcm24, punch) {
        Ok(v) => v,
        Err(e) => return fail(name, e),
    };
    let f32_lossless = f32_res.0.is_infinite() && f32_res.0 < 0.0;
    let passed = f32_lossless
        && f32_res.1 == punch
        && pcm_res.1 == punch
        && pcm_res.0 < DEFAULT_NULL_GATE_DBFS
        && f32_res.2 == 0
        && pcm_res.2 == 0;
    GraphCheck {
        name,
        passed,
        detail: format!(
            "punch-in @ {punch}: TimeReference 32f={} / 24-bit={}, 32f lossless={f32_lossless}, dropped={}",
            f32_res.1,
            pcm_res.1,
            f32_res.2 + pcm_res.2
        ),
        residual_dbfs: Some(pcm_res.0),
    }
}

/// Renders the click in `block`-sized chunks and returns (onset frames, audio).
pub fn render_click(config: ClickConfig, frames: usize, block: usize) -> (Vec<u64>, Vec<f32>) {
    let mut click = ClickGenerator::new(config);
    let mut audio = vec![0.0_f32; frames];
    let mut onsets = Vec::new();
    let mut last = None;
    let mut pos = 0;
    while pos < frames {
        let n = block.min(frames - pos);
        click.process(pos as u64, &mut audio[pos..pos + n]);
        if click.last_onset() != last {
            last = click.last_onset();
            if let Some((f, _)) = last {
                onsets.push(f);
            }
        }
        pos += n;
    }
    (onsets, audio)
}

/// Max |onset - ideal| over the grid, ideal beat k = k * 60 * sr / bpm.
fn max_onset_error(onsets: &[u64], sr: f64, bpm: f64) -> f64 {
    let spb = 60.0 * sr / bpm;
    onsets
        .iter()
        .enumerate()
        .map(|(k, &o)| (o as f64 - k as f64 * spb).abs())
        .fold(0.0, f64::max)
}

fn check_click() -> GraphCheck {
    let name = "click_sample_accurate";
    // 120 BPM @ 48 kHz: every onset on an exact 24000-sample grid.
    let cfg120 = ClickConfig {
        sample_rate: SampleRate::Hz48000,
        bpm: 120.0,
        ..ClickConfig::default()
    };
    let (on120, audio120) = render_click(cfg120, 48_000 * 10, BLOCK);
    let exact120 = on120.len() == 20
        && on120
            .iter()
            .enumerate()
            .all(|(k, &o)| o == k as u64 * 24_000);
    let accent_ok = audio120[0] == cfg120.accent_level && audio120[24_000] == cfg120.beat_level;

    // 97 BPM @ 44.1 kHz (non-integer beat length) for 10 minutes: no drift,
    // and output independent of block size.
    let cfg97 = ClickConfig {
        sample_rate: SampleRate::Hz44100,
        bpm: 97.0,
        ..ClickConfig::default()
    };
    let frames97 = 44_100 * 600;
    let (on97, audio97) = render_click(cfg97, frames97, BLOCK);
    let (on97b, audio97b) = render_click(cfg97, frames97, 37);
    let err97 = max_onset_error(&on97, 44_100.0, 97.0);
    let block_invariant = on97 == on97b && audio97 == audio97b;
    let count_ok = on97.len() == 970;

    // Cue-only routing (default): mains stay silent, cue carries the click.
    let mut mains_l = vec![0.0_f32; 48_000];
    let mut mains_r = vec![0.0_f32; 48_000];
    let mut cue_l = vec![0.0_f32; 48_000];
    let mut cue_r = vec![0.0_f32; 48_000];
    {
        let mut mains: [&mut [f32]; 2] = [&mut mains_l, &mut mains_r];
        let mut cue: [&mut [f32]; 2] = [&mut cue_l, &mut cue_r];
        mix_click(
            &audio120[..48_000],
            ClickRouting::default(),
            &mut mains,
            &mut cue,
        );
    }
    let mains_silent = mains_l.iter().chain(mains_r.iter()).all(|&s| s == 0.0);
    let cue_has_click = cue_l[0] != 0.0 && cue_l == cue_r;

    GraphCheck {
        name,
        passed: exact120
            && accent_ok
            && err97 < 1.0
            && block_invariant
            && count_ok
            && mains_silent
            && cue_has_click,
        detail: format!(
            "120@48k exact grid={exact120}; 97@44.1k x10 min: {} onsets, max |onset-ideal| {err97:.3} spl (<1, no cumulative drift), block-invariant={block_invariant}; cue-only mains silent={mains_silent}",
            on97.len()
        ),
        residual_dbfs: None,
    }
}

fn check_tap_tempo() -> GraphCheck {
    let name = "tap_tempo";
    let mut tap = TapTempo::new(SampleRate::Hz48000);
    let mut est = None;
    for i in 0..6_u64 {
        est = tap.tap(i * 24_000);
    }
    let steady = est.unwrap_or(0.0);
    // ±1 ms humanised taps around 100 BPM (28800 spl).
    let jitter = [0_i64, 40, -35, 20, -10, 30, -25, 0];
    let mut human = None;
    tap.reset();
    for (i, j) in jitter.iter().enumerate() {
        human = tap.tap((1_000_000 + i as i64 * 28_800 + j) as u64);
    }
    let human_bpm = human.unwrap_or(0.0);
    // A gap longer than a 20 BPM beat (3 s, plus leeway) restarts the estimate.
    let after_gap = tap.tap(1_000_000 + 7 * 28_800 + 48_000 * 4);
    let passed =
        (steady - 120.0).abs() < 1e-9 && (human_bpm - 100.0).abs() < 0.5 && after_gap.is_none();
    GraphCheck {
        name,
        passed,
        detail: format!(
            "steady 120 BPM -> {steady:.3}; humanised 100 BPM -> {human_bpm:.3}; reset after 4 s gap={}",
            after_gap.is_none()
        ),
        residual_dbfs: None,
    }
}

fn check_memory_budget() -> GraphCheck {
    let name = "memory_budget_128_streams";
    let cfg = StreamConfig::default();
    let per_voice = cfg.resident_bytes_per_voice(2);
    let total = 128 * per_voice;
    let head_ok = (MIN_PRELOAD_BYTES..=MAX_PRELOAD_BYTES).contains(&cfg.preload_bytes);
    GraphCheck {
        name,
        passed: head_ok && total < STREAMING_MEMORY_BUDGET_BYTES,
        detail: format!(
            "128 stereo streams: {:.1} MiB resident ({} KiB/voice, head {} KiB) vs 1536 MiB budget",
            total as f64 / (1024.0 * 1024.0),
            per_voice / 1024,
            cfg.preload_bytes / 1024
        ),
        residual_dbfs: None,
    }
}

pub fn run_stream_checks() -> Vec<GraphCheck> {
    vec![
        check_stream_null(),
        check_underrun_telemetry(),
        check_restart(),
        check_open_files(),
        check_capture(),
        check_click(),
        check_tap_tempo(),
        check_memory_budget(),
    ]
}

pub struct StreamBenchSummary {
    pub streams: usize,
    pub buffer_size: usize,
    pub sample_rate_hz: u32,
    pub seconds_rendered: f64,
    pub resident_bytes: u64,
    pub underrun_frames: u64,
    pub underrun_events: u64,
    pub disk_frames_read: u64,
    pub io_errors: u64,
    pub peak_open_files: usize,
    pub avg_block_us: f64,
    pub max_block_us: f64,
    pub dsp_load_percent: f64,
}

/// Plays `streams` stereo voices from SSD in real-time-paced blocks with a
/// background disk thread and reports underruns, memory and render cost.
pub fn run_stream_bench(
    streams: usize,
    buffer_size: usize,
    rate: SampleRate,
    seconds: f64,
) -> Result<StreamBenchSummary, String> {
    let frames = (seconds * rate.as_f64()).round() as usize;
    let path = temp_path("bench");
    let sig = test_signal(frames.max(1));
    let refs: Vec<&[f32]> = sig.iter().map(|c| c.as_slice()).collect();
    write_bwf_wav(&path, &WavSpec::new(rate, 2, WavBitDepth::Pcm24), &refs)
        .map_err(|e| e.to_string())?;
    drop(sig);

    let cfg = StreamConfig::default();
    let mut voices = Vec::with_capacity(streams);
    let mut streamer = DiskStreamer::new();
    let mut resident = 0;
    for _ in 0..streams {
        let (mut v, d) = open_stream(&path, cfg).map_err(|e| e.to_string())?;
        resident += v.resident_bytes() + d.resident_bytes();
        v.play_from_start();
        voices.push(v);
        streamer.add(d);
    }
    // Pre-roll: let the disk thread fill the rings like a transport start.
    streamer.fill_all();
    let thread = streamer.spawn();

    let mut l = vec![0.0_f32; buffer_size];
    let mut r = vec![0.0_f32; buffer_size];
    let mut mix_l = vec![0.0_f32; buffer_size];
    let block_dur = Duration::from_secs_f64(buffer_size as f64 / rate.as_f64());
    let start = Instant::now();
    let mut deadline = start;
    let mut busy = Duration::ZERO;
    let mut max_block = Duration::ZERO;
    let mut blocks = 0_u64;
    let mut pos = 0;
    while pos < frames {
        let n = buffer_size.min(frames - pos);
        let t0 = Instant::now();
        mix_l[..n].fill(0.0);
        for v in &mut voices {
            render_into(v, &mut l[..n], &mut r[..n]);
            for (m, &s) in mix_l[..n].iter_mut().zip(l[..n].iter()) {
                *m += s;
            }
        }
        let dt = t0.elapsed();
        busy += dt;
        max_block = max_block.max(dt);
        blocks += 1;
        pos += n;
        deadline += block_dur;
        if let Some(wait) = deadline.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
    }
    let peak_open_files = thread.stop().peak_open_files();
    let _ = std::fs::remove_file(&path);

    let mut underrun_frames = 0;
    let mut underrun_events = 0;
    let mut disk_frames_read = 0;
    let mut io_errors = 0;
    for v in &voices {
        let t = v.telemetry().snapshot();
        underrun_frames += t.underrun_frames;
        underrun_events += t.underrun_events;
        disk_frames_read += t.disk_frames_read;
        io_errors += t.io_errors;
    }
    let avg_us = busy.as_secs_f64() * 1e6 / blocks.max(1) as f64;
    Ok(StreamBenchSummary {
        streams,
        buffer_size,
        sample_rate_hz: rate.as_hz(),
        seconds_rendered: frames as f64 / rate.as_f64(),
        resident_bytes: resident,
        underrun_frames,
        underrun_events,
        disk_frames_read,
        io_errors,
        peak_open_files,
        avg_block_us: avg_us,
        max_block_us: max_block.as_secs_f64() * 1e6,
        dsp_load_percent: avg_us / (block_dur.as_secs_f64() * 1e6) * 100.0,
    })
}
