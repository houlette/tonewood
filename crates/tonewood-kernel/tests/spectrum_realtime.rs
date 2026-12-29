//! Live audio reaches the spectrum without allocating on the audio thread
//! (RTSan checks the rest when enabled), and gaps never show as sound.

use std::f64::consts::TAU;

use tonewood_dsp::{spectrum_hz, SampleRate, Spectrum, SpectrumAnalyzer, SPECTRUM_POINTS};
use tonewood_kernel::{assert_zero_allocations, spectrum_tap, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

const RATE: SampleRate = SampleRate::Hz48000;

fn tone(hz: f64, from: usize, frames: usize) -> Vec<f32> {
    (from..from + frames)
        .map(|i| (0.5 * (TAU * hz * i as f64 / RATE.as_f64()).sin()) as f32)
        .collect()
}

#[test]
fn the_reader_sees_what_a_direct_analysis_sees() {
    let left = tone(440.0, 0, 48_000);
    let right = tone(3000.0, 0, 48_000);
    let mut direct = SpectrumAnalyzer::new(RATE);
    direct.process(&left, &right);
    let (mut tap, mut reader) = spectrum_tap(RATE);
    for (i, (l, r)) in left.chunks(100).zip(right.chunks(100)).enumerate() {
        tap.push(l, r);
        if i % 7 == 0 {
            reader.poll();
        }
    }
    reader.poll();
    assert_ne!(reader.spectrum(), &Spectrum::SILENT);
    assert_eq!(reader.spectrum(), direct.spectrum());
}

#[test]
fn neither_end_allocates() {
    let audio = tone(440.0, 0, 128);
    let (mut tap, mut reader) = spectrum_tap(RATE);
    assert_zero_allocations("spectrum tap", || {
        for i in 0..2000 {
            tap.push(&audio, &audio);
            // Falls behind for a while, too.
            if i % 4 == 0 && !(500..1000).contains(&i) {
                std::hint::black_box(reader.poll());
            }
        }
    });
}

#[test]
fn a_reader_that_fell_behind_starts_over() {
    let (mut tap, mut reader) = spectrum_tap(RATE);
    for i in 0..1000 {
        let old = tone(200.0, 128 * i, 128);
        tap.push(&old, &old);
    }
    reader.poll();
    assert_eq!(reader.spectrum(), &Spectrum::SILENT);
    for i in 0..200 {
        let new = tone(5000.0, 128 * i, 128);
        tap.push(&new, &new);
        reader.poll();
    }
    // Only the new tone: no trace of the old one or of the jump.
    for i in 0..SPECTRUM_POINTS {
        let (hz, db) = (spectrum_hz(i), reader.spectrum().db(i));
        assert!(hz > 4000.0 || db < -100.0, "{db:.1} dB at {hz:.0} Hz");
    }
}

#[test]
fn threads_that_race_never_show_a_gap() {
    let (mut tap, mut reader) = spectrum_tap(RATE);
    // Not a whole number of waves per block, so that a lost one shows.
    let audio = tone(3137.0, 0, 48_000);
    let writer = std::thread::spawn(move || {
        for round in 0..40 {
            for (i, block) in audio.chunks(160).enumerate() {
                tap.push(block, block);
                // Every other round leaves the reader time to keep up.
                if round % 2 == 0 && i % 20 == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        }
    });
    let mut seen = false;
    while !writer.is_finished() {
        reader.poll();
        let low = (0..100).map(|i| reader.spectrum().db(i));
        let low = low.fold(f64::NEG_INFINITY, f64::max);
        assert!(low < -100.0, "a gap showed as {low:.1} dB");
        seen |= reader.spectrum() != &Spectrum::SILENT;
    }
    writer.join().unwrap();
    assert!(seen);
}
