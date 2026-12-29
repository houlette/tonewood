//! Shows the spectrum of live audio: the audio thread copies samples into a
//! lock-free ring, and the thread that draws reads and analyzes them.
//!
//! A display with a trace before and one after the EQ uses two of these.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{Averaging, SampleRate, Spectrum, SpectrumAnalyzer};

use crate::sample_ring::{sample_ring, SampleRingConsumer, SampleRingProducer};

/// Frames copied at a time.
const CHUNK: usize = 64;

/// The audio thread's end. It costs next to nothing while nobody reads.
pub struct SpectrumTap {
    ring: SampleRingProducer,
    /// Set here when the ring is full, and cleared by the reader once it has
    /// emptied it. Nothing is written in between, so that the reader never
    /// takes audio from before and after a gap for one sound.
    behind: Arc<AtomicBool>,
}

/// The drawing thread's end.
pub struct SpectrumReader {
    ring: SampleRingConsumer,
    behind: Arc<AtomicBool>,
    analyzer: SpectrumAnalyzer,
}

/// The reader must poll at least every 0.3 s to miss nothing.
pub fn spectrum_tap(rate: SampleRate) -> (SpectrumTap, SpectrumReader) {
    // Stereo, two windows long.
    let (tx, rx) = sample_ring(4 * SpectrumAnalyzer::window_frames(rate));
    let behind = Arc::new(AtomicBool::new(false));
    (
        SpectrumTap {
            ring: tx,
            behind: Arc::clone(&behind),
        },
        SpectrumReader {
            ring: rx,
            behind,
            analyzer: SpectrumAnalyzer::new(rate),
        },
    )
}

impl SpectrumTap {
    /// Hands over a block, or drops it if the reader has fallen behind. A
    /// block has to fit in two windows (16384 frames at 44.1 and 48 kHz).
    #[nonblocking]
    pub fn push(&mut self, left: &[f32], right: &[f32]) {
        if self.behind.load(Ordering::Acquire) {
            return;
        }
        if 2 * left.len().min(right.len()) > self.ring.available_write() {
            self.behind.store(true, Ordering::Release);
            return;
        }
        let mut both = [0.0; 2 * CHUNK];
        for (left, right) in left.chunks(CHUNK).zip(right.chunks(CHUNK)) {
            let frames = left.len().min(right.len());
            for ((both, l), r) in both.chunks_exact_mut(2).zip(left).zip(right) {
                both.copy_from_slice(&[*l, *r]);
            }
            self.ring.write(&both[..2 * frames]);
        }
    }
}

impl SpectrumReader {
    /// Analyzes what has arrived; returns whether the spectrum changed. After
    /// falling behind it starts over with the audio that arrives from then on.
    pub fn poll(&mut self) -> bool {
        if self.behind.load(Ordering::Acquire) {
            self.ring.skip(usize::MAX);
            self.analyzer.reset();
            self.behind.store(false, Ordering::Release);
            return true;
        }
        let mut changed = false;
        let mut frames = self.ring.available_read() / 2;
        while frames > 0 {
            let part = frames.min(CHUNK);
            let mut both = [0.0; 2 * CHUNK];
            self.ring.read(&mut both[..2 * part]);
            let left: [f32; CHUNK] = std::array::from_fn(|i| both[2 * i]);
            let right: [f32; CHUNK] = std::array::from_fn(|i| both[2 * i + 1]);
            changed |= self.analyzer.process(&left[..part], &right[..part]);
            frames -= part;
        }
        changed
    }

    pub fn spectrum(&self) -> &Spectrum {
        self.analyzer.spectrum()
    }

    pub fn set_averaging(&mut self, averaging: Averaging) {
        self.analyzer.set_averaging(averaging);
    }
}
