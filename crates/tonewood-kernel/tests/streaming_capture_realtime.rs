//! P1.3 verification gates for direct-from-disk streaming, BWF capture and
//! the metronome:
//! * Streamed playback (resident head + disk tail) is bit-identical to a
//!   full in-memory decode for 32-bit float and 24-bit PCM Broadcast WAV.
//! * Underruns output silence, are counted exactly, and never knock the voice
//!   off the timeline.
//! * Restart-from-top is glitch-free (head covers the lock-free handshake).
//! * Zero heap allocation in `StreamVoice`, `CaptureTap` and
//!   `ClickGenerator` audio-thread paths.
//! * Captured BWF files carry the punch-in frame as `TimeReference`.
//! * 128 resident stereo streams fit far inside the 1.5 GB budget.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tonewood_dsp::{
    compute_null_report, read_bwf_wav, write_bwf_wav, ClickConfig, ClickGenerator, SampleRate,
    WavBitDepth, WavSpec, DEFAULT_NULL_GATE_DBFS,
};
use tonewood_kernel::{
    assert_zero_allocations, capture_channel, open_stream, CaptureConfig, CountingAllocator,
    DiskStreamer, StreamConfig, MAX_PRELOAD_BYTES, MIN_PRELOAD_BYTES,
    STREAMING_MEMORY_BUDGET_BYTES,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

const BLOCK: usize = 64;
const RATE: SampleRate = SampleRate::Hz48000;

fn temp_path(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "tonewood_p13_{tag}_{}_{nanos}.wav",
        std::process::id()
    ))
}

/// Deterministic, never-zero stereo test signal (LCG noise, |x| in [0.05, 0.55]).
fn test_signal(frames: usize) -> Vec<Vec<f32>> {
    let mut state = 0x1234_5678_u32;
    let mut next = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let u = (state >> 8) as f32 / (1 << 24) as f32; // [0, 1)
        let mag = 0.05 + 0.5 * u;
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

/// Writes the test signal to disk and returns the file plus its decoded
/// reference (which, for 24-bit, is the quantized signal).
fn write_clip(tag: &str, bit_depth: WavBitDepth, frames: usize) -> (PathBuf, Vec<Vec<f32>>) {
    let path = temp_path(tag);
    let sig = test_signal(frames);
    let spec = WavSpec::new(RATE, 2, bit_depth);
    let refs: Vec<&[f32]> = sig.iter().map(|c| c.as_slice()).collect();
    write_bwf_wav(&path, &spec, &refs).expect("write clip");
    let decoded = read_bwf_wav(&path).expect("read clip");
    (path, decoded.channels)
}

fn render_block(voice: &mut tonewood_kernel::StreamVoice, l: &mut [f32], r: &mut [f32]) {
    let n = l.len();
    let mut out: [&mut [f32]; 2] = [l, r];
    voice.render(&mut out, n);
}

#[test]
fn offline_stream_is_bit_identical_for_f32_and_pcm24() {
    for (tag, depth) in [("f32", WavBitDepth::Float32), ("pcm24", WavBitDepth::Pcm24)] {
        let frames = RATE.as_hz() as usize * 3 + 77;
        let (path, reference) = write_clip(tag, depth, frames);
        let (mut voice, mut disk) = open_stream(&path, StreamConfig::default()).expect("open");
        assert_eq!(voice.total_frames(), frames as u64);
        let mut out_l = vec![0.0_f32; frames];
        let mut out_r = vec![0.0_f32; frames];
        voice.play_from_start();
        let mut pos = 0;
        while pos < frames {
            let n = BLOCK.min(frames - pos);
            disk.fill().expect("disk fill");
            assert_zero_allocations("StreamVoice::render (offline)", || {
                render_block(
                    &mut voice,
                    &mut out_l[pos..pos + n],
                    &mut out_r[pos..pos + n],
                )
            });
            pos += n;
        }
        assert_eq!(out_l, reference[0], "{tag}: left channel differs");
        assert_eq!(out_r, reference[1], "{tag}: right channel differs");
        let report = compute_null_report(&reference[0], &out_l);
        assert!(report.passes_gate(DEFAULT_NULL_GATE_DBFS));
        let t = voice.telemetry().snapshot();
        assert_eq!(t.underrun_frames, 0, "{tag}: unexpected underruns");
        assert_eq!(t.frames_played, frames as u64);
        assert!(!voice.is_playing(), "voice stops at clip end");
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn background_disk_thread_keeps_timeline_sync() {
    let frames = RATE.as_hz() as usize * 3;
    let (path, reference) = write_clip("bg", WavBitDepth::Float32, frames);
    let (mut voice, disk) = open_stream(&path, StreamConfig::default()).expect("open");
    let telemetry = voice.telemetry();
    let mut streamer = DiskStreamer::new();
    streamer.add(disk);
    let thread = streamer.spawn();

    let mut out_l = vec![0.0_f32; frames];
    let mut out_r = vec![0.0_f32; frames];
    voice.play_from_start();
    let mut pos = 0;
    while pos < frames {
        let n = BLOCK.min(frames - pos);
        assert_zero_allocations("StreamVoice::render (threaded)", || {
            render_block(
                &mut voice,
                &mut out_l[pos..pos + n],
                &mut out_r[pos..pos + n],
            )
        });
        pos += n;
        std::thread::sleep(Duration::from_micros(100));
    }
    drop(thread.stop());

    let t = telemetry.snapshot();
    let mut zeroed = 0_u64;
    for i in 0..frames {
        for (out, refc) in [(&out_l, &reference[0]), (&out_r, &reference[1])] {
            assert!(
                out[i] == refc[i] || out[i] == 0.0,
                "frame {i} is neither the reference nor silence (timeline drift)"
            );
        }
        if out_l[i] == 0.0 {
            zeroed += 1;
        }
    }
    assert!(
        zeroed <= t.underrun_frames,
        "{zeroed} silent frames but only {} underrun frames reported",
        t.underrun_frames
    );
    assert_eq!(t.frames_played, frames as u64);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn starved_disk_reports_exact_underrun_frames() {
    let frames = RATE.as_hz() as usize;
    let (path, reference) = write_clip("starve", WavBitDepth::Float32, frames);
    let (mut voice, _disk) = open_stream(&path, StreamConfig::default()).expect("open");
    let head = voice.head_frames();
    let mut out_l = vec![0.0_f32; frames];
    let mut out_r = vec![0.0_f32; frames];
    voice.play_from_start();
    let mut pos = 0;
    while pos < frames {
        let n = BLOCK.min(frames - pos);
        render_block(
            &mut voice,
            &mut out_l[pos..pos + n],
            &mut out_r[pos..pos + n],
        );
        pos += n;
    }
    let t = voice.telemetry().snapshot();
    assert_eq!(t.underrun_frames, (frames - head) as u64);
    assert!(t.underrun_events > 0);
    assert_eq!(&out_l[..head], &reference[0][..head], "head plays from RAM");
    assert!(out_l[head..].iter().all(|&s| s == 0.0));
    assert!(out_r[head..].iter().all(|&s| s == 0.0));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn restart_from_top_is_glitch_free() {
    let frames = RATE.as_hz() as usize * 2;
    let (path, reference) = write_clip("restart", WavBitDepth::Pcm24, frames);
    let (mut voice, mut disk) = open_stream(&path, StreamConfig::default()).expect("open");
    let mut l = vec![0.0_f32; BLOCK];
    let mut r = vec![0.0_f32; BLOCK];

    // First pass: well into the streamed tail.
    voice.play_from_start();
    for _ in 0..(40_000 / BLOCK) {
        disk.fill().expect("fill");
        render_block(&mut voice, &mut l, &mut r);
    }
    assert!(voice.position() as usize > voice.head_frames());

    // Restart: audio thread requests; disk acks; audio drains; disk refills.
    assert_zero_allocations("StreamVoice::play_from_start", || voice.play_from_start());
    let mut out_l = vec![0.0_f32; frames];
    let mut out_r = vec![0.0_f32; frames];
    let mut pos = 0;
    while pos < frames {
        let n = BLOCK.min(frames - pos);
        disk.fill().expect("fill");
        render_block(
            &mut voice,
            &mut out_l[pos..pos + n],
            &mut out_r[pos..pos + n],
        );
        pos += n;
    }
    assert_eq!(voice.telemetry().snapshot().underrun_frames, 0);
    assert_eq!(out_l, reference[0], "second pass differs from file");
    assert_eq!(out_r, reference[1]);
    let _ = std::fs::remove_file(&path);
}

fn capture_round_trip(depth: WavBitDepth) -> (f64, u64) {
    let frames = RATE.as_hz() as usize * 2 + 31;
    let sig = test_signal(frames);
    let path = temp_path("capture");
    let (mut tap, mut writer) = capture_channel(CaptureConfig::default());
    writer
        .arm(&path, &WavSpec::new(RATE, 2, depth))
        .expect("arm");
    let disk = std::thread::spawn(move || writer.run_until_finished());

    let punch = 96_000_u64;
    assert_zero_allocations("CaptureTap::punch_in", || tap.punch_in(punch));
    let mut pos = 0;
    while pos < frames {
        let n = BLOCK.min(frames - pos);
        let inputs: [&[f32]; 2] = [&sig[0][pos..pos + n], &sig[1][pos..pos + n]];
        assert_zero_allocations("CaptureTap::push", || tap.push(&inputs, n));
        pos += n;
    }
    assert_zero_allocations("CaptureTap::punch_out", || tap.punch_out());
    let layout = disk.join().expect("writer thread").expect("finalize");
    assert_eq!(layout.frames, frames as u64);
    assert_eq!(tap.telemetry().dropped_frames, 0);

    let decoded = read_bwf_wav(&path).expect("read capture");
    assert_eq!(decoded.spec.bit_depth, depth);
    let mut worst = f64::NEG_INFINITY;
    for c in 0..2 {
        let rep = compute_null_report(&sig[c], &decoded.channels[c]);
        worst = worst.max(rep.peak_residual_dbfs);
    }
    let _ = std::fs::remove_file(&path);
    (worst, decoded.spec.time_reference)
}

#[test]
fn bwf_capture_embeds_punch_in_time_reference() {
    let (res_f32, tr_f32) = capture_round_trip(WavBitDepth::Float32);
    assert_eq!(tr_f32, 96_000);
    assert!(
        res_f32.is_infinite() && res_f32 < 0.0,
        "f32 capture must be lossless, got {res_f32}"
    );

    let (res_24, tr_24) = capture_round_trip(WavBitDepth::Pcm24);
    assert_eq!(tr_24, 96_000);
    assert!(
        res_24 < DEFAULT_NULL_GATE_DBFS,
        "24-bit residual {res_24} dBFS"
    );
}

#[test]
fn click_generator_is_allocation_free() {
    let mut click = ClickGenerator::new(ClickConfig::default());
    let mut buf = vec![0.0_f32; BLOCK];
    let mut frame = 0_u64;
    assert_zero_allocations("ClickGenerator::process", || {
        for _ in 0..2000 {
            click.process(frame, &mut buf);
            frame += BLOCK as u64;
        }
        click.set_bpm(97.0);
        for _ in 0..2000 {
            click.process(frame, &mut buf);
            frame += BLOCK as u64;
        }
    });
    assert!(click.onsets_emitted() > 0);
}

#[test]
fn memory_budget_for_128_streams() {
    let cfg = StreamConfig::default();
    assert!((MIN_PRELOAD_BYTES..=MAX_PRELOAD_BYTES).contains(&cfg.preload_bytes));
    let total = 128 * cfg.resident_bytes_per_voice(2);
    assert!(
        total < STREAMING_MEMORY_BUDGET_BYTES,
        "128 streams need {total} bytes"
    );

    // Real voices agree with the model.
    let (path, _) = write_clip("mem", WavBitDepth::Float32, 48_000);
    let (voice, disk) = open_stream(&path, cfg).expect("open");
    assert_eq!(
        voice.resident_bytes() + disk.resident_bytes(),
        cfg.resident_bytes_per_voice(2)
    );
    assert!(voice.head_frames() * 2 * 4 >= MIN_PRELOAD_BYTES - 8);
    assert!(voice.head_frames() * 2 * 4 <= MAX_PRELOAD_BYTES);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn restart_is_glitch_free_when_blocks_outgrow_the_preload_size() {
    for (channels, block) in [(28_usize, 1024_usize), (8, 4096)] {
        let frames = block * 12;
        let sig: Vec<Vec<f32>> = (0..channels)
            .map(|c| (0..frames).map(|i| (i * channels + c) as f32).collect())
            .collect();
        let refs: Vec<&[f32]> = sig.iter().map(|c| c.as_slice()).collect();
        let path = temp_path("wide");
        let spec = WavSpec::new(RATE, channels as u16, WavBitDepth::Float32);
        write_bwf_wav(&path, &spec, &refs).expect("write clip");
        let cfg = StreamConfig {
            max_block_frames: block,
            ..StreamConfig::default()
        };
        let (mut voice, mut disk) = open_stream(&path, cfg).expect("open");
        assert!(voice.head_frames() >= 2 * block);
        assert_eq!(
            voice.resident_bytes() + disk.resident_bytes(),
            cfg.resident_bytes_per_voice(channels)
        );

        let mut out = vec![vec![0.0_f32; frames]; channels];
        for pass in 0..2 {
            voice.play_from_start();
            let blocks = if pass == 0 { 6 } else { 12 };
            for b in 0..blocks {
                disk.fill().expect("fill");
                let mut slices: Vec<&mut [f32]> = out
                    .iter_mut()
                    .map(|c| &mut c[b * block..(b + 1) * block])
                    .collect();
                voice.render(&mut slices, block);
            }
        }
        assert_eq!(
            voice.telemetry().snapshot().underrun_frames,
            0,
            "{channels} ch at {block}"
        );
        assert_eq!(out, sig, "{channels} ch at {block}");
        let _ = std::fs::remove_file(&path);
    }
}
