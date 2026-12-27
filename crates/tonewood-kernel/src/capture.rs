//! Real-time Broadcast WAV capture (Spec Section 4: "Record disk files as
//! uncompressed 24-bit PCM or 32-bit float Broadcast WAV with embedded
//! timeline timestamps").
//!
//! [`CaptureTap`] lives on the audio thread: it interleaves the armed inputs
//! into a lock-free sample ring and records the exact punch-in transport
//! frame. [`CaptureWriter`] lives on a disk thread: it drains the ring into a
//! pre-created [`BwfStreamWriter`] and, after punch-out, finalizes the file
//! with the punch-in frame as the `bext` `TimeReference`.

use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{BwfStreamWriter, WavError, WavLayout, WavSpec};

use crate::sample_ring::{sample_ring, SampleRingConsumer, SampleRingProducer};

const STATE_IDLE: u8 = 0;
const STATE_RECORDING: u8 = 1;
const STATE_STOPPED: u8 = 2;

/// Capture construction parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureConfig {
    pub channels: usize,
    /// Ring capacity in frames (default ≈ 2.7 s at 48 kHz) — the disk thread
    /// may stall this long without losing audio.
    pub ring_frames: usize,
    pub max_block_frames: usize,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            channels: 2,
            ring_frames: 1 << 17,
            max_block_frames: 4096,
        }
    }
}

#[derive(Default)]
struct CaptureShared {
    state: AtomicU8,
    start_frame: AtomicU64,
    frames_captured: AtomicU64,
    dropped_frames: AtomicU64,
}

/// Capture health snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptureTelemetry {
    pub frames_captured: u64,
    pub dropped_frames: u64,
    pub start_frame: u64,
}

/// Audio-thread capture tap.
pub struct CaptureTap {
    shared: Arc<CaptureShared>,
    ring: SampleRingProducer,
    channels: usize,
    scratch: Box<[f32]>,
    recording: bool,
}

/// Disk-thread capture writer.
pub struct CaptureWriter {
    shared: Arc<CaptureShared>,
    ring: SampleRingConsumer,
    channels: usize,
    writer: Option<BwfStreamWriter>,
    scratch: Vec<f32>,
}

/// Result of one [`CaptureWriter::service`] pass.
#[derive(Debug)]
pub enum CaptureStatus {
    /// Still waiting for punch-in or recording; frames written this pass.
    Running(usize),
    /// Punch-out processed and file finalized.
    Finished(WavLayout),
}

pub fn capture_channel(config: CaptureConfig) -> (CaptureTap, CaptureWriter) {
    let ch = config.channels.max(1);
    let (tx, rx) = sample_ring(config.ring_frames.max(1) * ch);
    let shared = Arc::new(CaptureShared::default());
    (
        CaptureTap {
            shared: Arc::clone(&shared),
            ring: tx,
            channels: ch,
            scratch: vec![0.0_f32; config.max_block_frames.max(1) * ch].into_boxed_slice(),
            recording: false,
        },
        CaptureWriter {
            shared,
            ring: rx,
            channels: ch,
            writer: None,
            scratch: vec![0.0_f32; 8192 * ch],
        },
    )
}

impl CaptureTap {
    #[nonblocking]
    pub fn is_recording(&self) -> bool {
        self.recording
    }

    /// Begins capture; the block passed to the next [`CaptureTap::push`]
    /// starts at `transport_frame` (written as the BWF `TimeReference`).
    #[nonblocking]
    pub fn punch_in(&mut self, transport_frame: u64) {
        if self.shared.state.load(Ordering::Relaxed) != STATE_IDLE {
            return;
        }
        self.shared
            .start_frame
            .store(transport_frame, Ordering::Relaxed);
        self.shared.state.store(STATE_RECORDING, Ordering::Release);
        self.recording = true;
    }

    /// Ends capture after the last pushed block.
    #[nonblocking]
    pub fn punch_out(&mut self) {
        if self.recording {
            self.recording = false;
            self.shared.state.store(STATE_STOPPED, Ordering::Release);
        }
    }

    /// Captures `frames` of planar `inputs` (missing channels are silent).
    #[nonblocking]
    pub fn push(&mut self, inputs: &[&[f32]], frames: usize) {
        if !self.recording {
            return;
        }
        let ch = self.channels;
        let max = self.scratch.len() / ch;
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(max);
            for f in 0..n {
                for c in 0..ch {
                    self.scratch[f * ch + c] = inputs
                        .get(c)
                        .and_then(|s| s.get(done + f))
                        .copied()
                        .unwrap_or(0.0);
                }
            }
            let space_frames = self.ring.available_write() / ch;
            let w = n.min(space_frames);
            self.ring.write(&self.scratch[..w * ch]);
            self.shared
                .frames_captured
                .fetch_add(w as u64, Ordering::Relaxed);
            if w < n {
                self.shared
                    .dropped_frames
                    .fetch_add((n - w) as u64, Ordering::Relaxed);
            }
            done += n;
        }
    }

    pub fn telemetry(&self) -> CaptureTelemetry {
        CaptureTelemetry {
            frames_captured: self.shared.frames_captured.load(Ordering::Relaxed),
            dropped_frames: self.shared.dropped_frames.load(Ordering::Relaxed),
            start_frame: self.shared.start_frame.load(Ordering::Relaxed),
        }
    }
}

impl CaptureWriter {
    /// Pre-creates the destination file (header written) before punch-in so
    /// no file-system latency lands on the critical path.
    pub fn arm(&mut self, path: impl AsRef<Path>, spec: &WavSpec) -> Result<(), WavError> {
        if spec.channels as usize != self.channels {
            return Err(WavError::ChannelMismatch);
        }
        self.writer = Some(BwfStreamWriter::create(path, spec)?);
        Ok(())
    }

    /// Drains captured audio to disk; finalizes after punch-out.
    pub fn service(&mut self) -> Result<CaptureStatus, WavError> {
        let state = self.shared.state.load(Ordering::Acquire);
        let ch = self.channels;
        let mut written = 0;
        loop {
            let avail = self.ring.available_read() / ch * ch;
            if avail == 0 {
                break;
            }
            let n = avail.min(self.scratch.len());
            let got = self.ring.read(&mut self.scratch[..n]);
            if let Some(w) = self.writer.as_mut() {
                w.write_interleaved(&self.scratch[..got])?;
            }
            written += got / ch;
        }
        if state == STATE_STOPPED {
            if let Some(mut w) = self.writer.take() {
                w.set_time_reference(self.shared.start_frame.load(Ordering::Relaxed));
                let layout = w.finalize()?;
                self.shared.state.store(STATE_IDLE, Ordering::Release);
                return Ok(CaptureStatus::Finished(layout));
            }
        }
        Ok(CaptureStatus::Running(written))
    }

    /// Services in a loop (with short sleeps) until the file is finalized.
    pub fn run_until_finished(mut self) -> Result<WavLayout, WavError> {
        if self.writer.is_none() {
            return Err(WavError::InvalidHeader("capture writer not armed"));
        }
        loop {
            match self.service()? {
                CaptureStatus::Finished(layout) => return Ok(layout),
                CaptureStatus::Running(0) => std::thread::sleep(Duration::from_micros(500)),
                CaptureStatus::Running(_) => {}
            }
        }
    }
}
