//! Capture take life cycle, overflow timeline, tap drop and crash safety.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tonewood_dsp::{
    read_bwf_layout, read_bwf_wav, SampleRate, WavBitDepth, WavError, WavLayout, WavSpec,
};
use tonewood_kernel::{
    assert_zero_allocations, capture_channel, CaptureConfig, CaptureStatus, CaptureTap,
    CaptureWriter, CountingAllocator,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

fn temp_path(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "tonewood_capb_{tag}_{}_{nanos}.wav",
        std::process::id()
    ))
}

fn mono(ring_frames: usize) -> CaptureConfig {
    CaptureConfig {
        channels: 1,
        ring_frames,
        max_block_frames: 64,
    }
}

fn spec() -> WavSpec {
    WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32)
}

/// Sample `i` of the test signal is `i + 1`: never zero, position-revealing.
fn ramp(from: usize, n: usize) -> Vec<f32> {
    (from..from + n).map(|i| (i + 1) as f32).collect()
}

fn push_ramp(tap: &mut CaptureTap, from: usize, n: usize) {
    tap.push(&[&ramp(from, n)], n);
}

fn finish(writer: &mut CaptureWriter) -> WavLayout {
    for _ in 0..10 {
        if let CaptureStatus::Finished(layout) = writer.service().expect("service") {
            return layout;
        }
    }
    panic!("take did not finish");
}

fn samples(path: &Path) -> Vec<f32> {
    let mut decoded = read_bwf_wav(path).expect("read capture");
    decoded.channels.remove(0)
}

/// `run_until_finished` on its own thread, failing rather than hanging.
fn run_with_timeout(writer: CaptureWriter) -> Result<WavLayout, WavError> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || tx.send(writer.run_until_finished()));
    rx.recv_timeout(Duration::from_secs(5))
        .expect("run_until_finished did not return")
}

#[test]
fn unarmed_punch_in_does_not_harm_the_next_take() {
    let (mut tap, mut writer) = capture_channel(mono(1024));
    let _ = tap.punch_in(5);
    push_ramp(&mut tap, 900, 64);
    tap.punch_out();

    let path = temp_path("unarmed");
    writer.arm(&path, &spec()).expect("arm");
    let _ = tap.punch_in(777);
    push_ramp(&mut tap, 0, 64);
    tap.punch_out();
    finish(&mut writer);
    assert_eq!(samples(&path), ramp(0, 64));
    assert_eq!(read_bwf_layout(&path).unwrap().spec.time_reference, 777);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn punch_in_reports_and_counts_refusals() {
    let (mut tap, mut writer) = capture_channel(mono(1024));
    assert!(!tap.punch_in(1), "unarmed");
    assert!(!tap.is_recording());
    let path = temp_path("refused");
    writer.arm(&path, &spec()).expect("arm");
    assert!(tap.punch_in(2));
    assert!(!tap.punch_in(3), "already recording");
    push_ramp(&mut tap, 0, 64);
    tap.punch_out();
    assert!(!tap.punch_in(4), "previous take still finalizing");
    assert_eq!(finish(&mut writer).spec.time_reference, 2);
    assert!(!tap.punch_in(5), "finalized, not re-armed");
    assert_eq!(tap.telemetry().refused_punch_ins, 4);
    assert_eq!(tap.telemetry().start_frame, 2);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn arm_during_a_take_is_refused_and_leaves_it_intact() {
    let (mut tap, mut writer) = capture_channel(mono(1024));
    let path = temp_path("first");
    let other = temp_path("other");
    std::fs::write(&other, b"keep me").unwrap();
    writer.arm(&path, &spec()).expect("arm");
    assert!(writer.arm(&other, &spec()).is_err(), "while armed");
    let _ = tap.punch_in(0);
    push_ramp(&mut tap, 0, 64);
    writer.service().expect("service");
    assert!(writer.arm(&other, &spec()).is_err(), "while recording");
    assert!(writer.arm(&path, &spec()).is_err(), "same path");
    push_ramp(&mut tap, 64, 64);
    tap.punch_out();
    assert!(writer.arm(&other, &spec()).is_err(), "unfinalized");
    finish(&mut writer);
    assert_eq!(samples(&path), ramp(0, 128));
    assert_eq!(std::fs::read(&other).unwrap(), b"keep me");
    let _ = std::fs::remove_file(&other);
    writer.arm(&other, &spec()).expect("free again");
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&other);
}

#[test]
fn disarm_cancels_only_a_take_not_punched_in() {
    let (mut tap, mut writer) = capture_channel(mono(1024));
    assert!(writer.disarm().is_err(), "nothing armed");
    let path = temp_path("disarm");
    writer.arm(&path, &spec()).expect("arm");
    writer.disarm().expect("disarm");
    assert!(!path.exists());
    assert!(!tap.punch_in(0));

    writer.arm(&path, &spec()).expect("re-arm");
    assert!(tap.punch_in(0));
    assert!(writer.disarm().is_err(), "punched in");
    push_ramp(&mut tap, 0, 32);
    tap.punch_out();
    assert!(writer.disarm().is_err(), "unfinalized");
    finish(&mut writer);
    assert_eq!(samples(&path), ramp(0, 32));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn concurrent_disarm_and_punch_in_have_exactly_one_winner() {
    let (mut tap, mut writer) = capture_channel(mono(1024));
    let path = temp_path("race");
    for _ in 0..300 {
        writer.arm(&path, &spec()).expect("arm");
        let start = std::sync::Barrier::new(2);
        let (punched, disarmed) = std::thread::scope(|s| {
            let audio = s.spawn(|| {
                start.wait();
                tap.punch_in(0)
            });
            start.wait();
            let disarmed = writer.disarm().is_ok();
            (audio.join().unwrap(), disarmed)
        });
        assert_ne!(punched, disarmed);
        if punched {
            tap.punch_out();
            finish(&mut writer);
            std::fs::remove_file(&path).expect("the take's file");
        }
        assert!(!path.exists(), "a cancelled take left its file");
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn ring_overflow_becomes_silence_of_the_same_length() {
    let (mut tap, mut writer) = capture_channel(mono(256));
    let path = temp_path("overflow");
    writer.arm(&path, &spec()).expect("arm");
    let _ = tap.punch_in(0);
    // Longer than the writer's scratch buffer, so silence is chunked.
    assert_zero_allocations("overflowing push", || {
        let block = [0.5_f32; 64];
        for _ in 0..400 {
            tap.push(&[&block], 64);
        }
    });
    writer.service().expect("drain");
    push_ramp(&mut tap, 25_600, 100); // after the first gap
    push_ramp(&mut tap, 25_700, 300); // overflows again, open at punch-out
    tap.punch_out();
    finish(&mut writer);

    let mut expected = vec![0.5; 256];
    expected.resize(25_600, 0.0);
    expected.extend(ramp(25_600, 256));
    expected.resize(26_000, 0.0);
    assert_eq!(samples(&path), expected);
    let t = tap.telemetry();
    assert_eq!(t.frames_captured, 512);
    assert_eq!(t.dropped_frames, 26_000 - 512);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn concurrent_overflow_never_shifts_the_timeline() {
    const TOTAL: usize = 200_000;
    let (mut tap, mut writer) = capture_channel(mono(128));
    let path = temp_path("stress");
    writer.arm(&path, &spec()).expect("arm");
    let disk = std::thread::spawn(move || writer.run_until_finished());
    let _ = tap.punch_in(0);
    let signal = ramp(0, TOTAL);
    for (i, block) in signal.chunks(64).enumerate() {
        tap.push(&[block], block.len());
        if i % 7 == 0 {
            std::thread::yield_now();
        }
    }
    tap.punch_out();
    let layout = disk.join().unwrap().expect("finalize");
    assert_eq!(layout.frames, TOTAL as u64);
    let out = samples(&path);
    let mut silent = 0;
    for (i, &s) in out.iter().enumerate() {
        if s == 0.0 {
            silent += 1;
        } else {
            assert_eq!(s, signal[i], "frame {i} shifted");
        }
    }
    assert_eq!(silent, tap.telemetry().dropped_frames);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn dropping_the_tap_mid_take_finalizes_it() {
    let (mut tap, mut writer) = capture_channel(mono(1024));
    let path = temp_path("drop_rec");
    writer.arm(&path, &spec()).expect("arm");
    let _ = tap.punch_in(31);
    push_ramp(&mut tap, 0, 64);
    drop(tap);
    let layout = run_with_timeout(writer).expect("finalize");
    assert_eq!(layout.spec.time_reference, 31);
    assert_eq!(samples(&path), ramp(0, 64));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn dropping_the_tap_while_armed_releases_the_writer() {
    let (tap, mut writer) = capture_channel(mono(1024));
    let path = temp_path("drop_armed");
    writer.arm(&path, &spec()).expect("arm");
    drop(tap);
    assert!(run_with_timeout(writer).is_err());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn arm_fails_once_the_tap_is_gone() {
    let (tap, mut writer) = capture_channel(mono(1024));
    drop(tap);
    let path = temp_path("gone");
    assert!(writer.arm(&path, &spec()).is_err());
    assert!(!path.exists());
    assert!(run_with_timeout(writer).is_err());
}

#[test]
fn interrupted_recording_is_readable_with_its_time_reference() {
    let (mut tap, mut writer) = capture_channel(mono(1 << 14));
    let path = temp_path("crash");
    let crashed = temp_path("crash_copy");
    writer.arm(&path, &spec()).expect("arm");
    let _ = tap.punch_in(123_456);
    push_ramp(&mut tap, 0, 64);
    writer.service().expect("service");
    // On disk as soon as recording starts.
    std::fs::copy(&path, &crashed).unwrap();
    assert_eq!(
        read_bwf_layout(&crashed)
            .expect("early")
            .spec
            .time_reference,
        123_456
    );

    let mut pos = 64;
    while pos < 48_000 * 5 / 2 {
        push_ramp(&mut tap, pos, 512);
        writer.service().expect("service");
        pos += 512;
    }
    // "Crash": copy without finalizing, plus more audio nobody has claimed.
    std::fs::copy(&path, &crashed).unwrap();
    let mut bytes = std::fs::read(&crashed).unwrap();
    for v in ramp(0, 1000) {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(&crashed, bytes).unwrap();

    let layout = read_bwf_layout(&crashed).expect("layout of interrupted file");
    assert!(layout.frames >= 96_000, "only {} frames", layout.frames);
    assert_eq!(layout.spec.time_reference, 123_456);
    let decoded = samples(&crashed);
    assert_eq!(decoded.len() as u64, layout.frames);
    assert_eq!(decoded, ramp(0, decoded.len()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&crashed);
}
