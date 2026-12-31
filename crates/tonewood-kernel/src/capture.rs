//! Real-time Broadcast WAV capture (Spec Section 4: "Record disk files as
//! uncompressed 24-bit PCM or 32-bit float Broadcast WAV with embedded
//! timeline timestamps").
//!
//! [`CaptureTap`] lives on the audio thread: it interleaves the armed inputs
//! into a lock-free sample ring and records the exact punch-in transport
//! frame. [`CaptureWriter`] lives on a disk thread: it drains the ring into a
//! pre-created [`BwfStreamWriter`] and, after punch-out, finalizes the file
//! with the punch-in frame as the `bext` `TimeReference`.
//!
//! A take moves through `IDLE → ARMED → RECORDING → STOPPED → IDLE`. The
//! writer arms, disarms and finalizes; the tap punches in and out. Transitions
//! that both threads can make use compare-exchange.
//!
//! * **Ring overflow keeps the timeline.** Dropped frames are accumulated as an
//!   open gap; once space returns the tap queues a gap marker *before* writing
//!   the later samples, and the writer inserts exactly that much silence.
//! * **Write errors** (disk full, 4 GiB limit) end the take: what reached the
//!   disk is finalized, queued audio is discarded and the error is returned.
//! * **Dropping the tap** mid-take punches out.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{BwfStreamWriter, WavError, WavLayout, WavSpec};

use crate::queue::{spsc_channel, SpscConsumer, SpscProducer};
use crate::sample_ring::{sample_ring, SampleRingConsumer, SampleRingProducer};

const STATE_IDLE: u8 = 0;
const STATE_ARMED: u8 = 1;
const STATE_RECORDING: u8 = 2;
const STATE_STOPPED: u8 = 3;

/// Gap markers that can be queued for the disk thread. When full, the tap
/// keeps extending its open gap, so no timeline is lost.
const GAP_MARKER_CAPACITY: usize = 256;

/// `frames` of silence belonging before stream frame `position` of take `take`.
#[derive(Debug, Clone, Copy)]
struct GapMarker {
    take: u64,
    position: u64,
    frames: u64,
}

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
    refused_punch_ins: AtomicU64,
    /// Identifies the take punched in last, and the stream frame (frames ever
    /// written to the ring) at which it starts.
    take: AtomicU64,
    take_start: AtomicU64,
    /// Gap still open at punch-out.
    tail_gap: AtomicU64,
    tap_gone: AtomicBool,
}

/// Capture health snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptureTelemetry {
    pub frames_captured: u64,
    pub dropped_frames: u64,
    pub start_frame: u64,
    /// Calls to [`CaptureTap::punch_in`] refused because no take was armed.
    pub refused_punch_ins: u64,
}

/// Audio-thread capture tap.
pub struct CaptureTap {
    shared: Arc<CaptureShared>,
    ring: SampleRingProducer,
    markers: SpscProducer<GapMarker>,
    channels: usize,
    scratch: Box<[f32]>,
    recording: bool,
    take: u64,
    written_frames: u64,
    gap_frames: u64,
}

/// Disk-thread capture writer.
pub struct CaptureWriter {
    shared: Arc<CaptureShared>,
    ring: SampleRingConsumer,
    markers: SpscConsumer<GapMarker>,
    channels: usize,
    writer: Option<BwfStreamWriter>,
    scratch: Vec<f32>,
    /// Stream frames consumed from the ring so far.
    read_frames: u64,
    next_gap: Option<GapMarker>,
    /// `TimeReference` of the current take is on disk.
    stamped: bool,
    #[cfg(test)]
    pub(crate) fail_write_after_frames: Option<u64>,
    #[cfg(test)]
    fail_finalize: bool,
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
    channel_with_marker_capacity(config, GAP_MARKER_CAPACITY)
}

fn channel_with_marker_capacity(
    config: CaptureConfig,
    marker_capacity: usize,
) -> (CaptureTap, CaptureWriter) {
    let ch = config.channels.max(1);
    let (tx, rx) = sample_ring(config.ring_frames.max(1) * ch);
    let (marker_tx, marker_rx) = spsc_channel(marker_capacity);
    let shared = Arc::new(CaptureShared::default());
    (
        CaptureTap {
            shared: Arc::clone(&shared),
            ring: tx,
            markers: marker_tx,
            channels: ch,
            scratch: vec![0.0_f32; config.max_block_frames.max(1) * ch].into_boxed_slice(),
            recording: false,
            take: 0,
            written_frames: 0,
            gap_frames: 0,
        },
        CaptureWriter {
            shared,
            ring: rx,
            markers: marker_rx,
            channels: ch,
            writer: None,
            scratch: vec![0.0_f32; 8192 * ch],
            read_frames: 0,
            next_gap: None,
            stamped: false,
            #[cfg(test)]
            fail_write_after_frames: None,
            #[cfg(test)]
            fail_finalize: false,
        },
    )
}

impl CaptureTap {
    #[nonblocking]
    pub fn is_recording(&self) -> bool {
        self.recording && self.shared.state.load(Ordering::Acquire) == STATE_RECORDING
    }

    /// Begins capture of the armed take; the block passed to the next
    /// [`CaptureTap::push`] starts at `transport_frame` (written as the BWF
    /// `TimeReference`). Returns `false`, and counts the refusal, unless a
    /// take is armed (not while recording or finalizing the previous one).
    #[nonblocking]
    #[must_use]
    pub fn punch_in(&mut self, transport_frame: u64) -> bool {
        if self.shared.state.load(Ordering::Acquire) == STATE_ARMED {
            self.take += 1;
            self.shared.take.store(self.take, Ordering::Relaxed);
            self.shared
                .take_start
                .store(self.written_frames, Ordering::Relaxed);
            self.shared
                .start_frame
                .store(transport_frame, Ordering::Relaxed);
            // Fails if the writer disarmed in the meantime.
            if self
                .shared
                .state
                .compare_exchange(
                    STATE_ARMED,
                    STATE_RECORDING,
                    Ordering::Release,
                    Ordering::Relaxed,
                )
                .is_ok()
            {
                self.recording = true;
                self.gap_frames = 0;
                return true;
            }
        }
        self.shared
            .refused_punch_ins
            .fetch_add(1, Ordering::Relaxed);
        false
    }

    /// Ends capture after the last pushed block.
    #[nonblocking]
    pub fn punch_out(&mut self) {
        if self.recording {
            self.recording = false;
            self.shared
                .tail_gap
                .store(self.gap_frames, Ordering::Relaxed);
            // Fails if the writer already ended the take on a write error.
            let _ = self.shared.state.compare_exchange(
                STATE_RECORDING,
                STATE_STOPPED,
                Ordering::Release,
                Ordering::Relaxed,
            );
        }
    }

    /// Captures `frames` of planar `inputs` (missing channels are silent).
    #[nonblocking]
    pub fn push(&mut self, inputs: &[&[f32]], frames: usize) {
        if !self.recording {
            return;
        }
        if self.shared.state.load(Ordering::Acquire) != STATE_RECORDING {
            // The writer ended the take.
            self.recording = false;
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
            // The marker must be queued before any sample that follows it.
            if self.gap_frames > 0
                && space_frames > 0
                && self
                    .markers
                    .try_push(GapMarker {
                        take: self.take,
                        position: self.written_frames,
                        frames: self.gap_frames,
                    })
                    .is_ok()
            {
                self.gap_frames = 0;
            }
            let w = if self.gap_frames > 0 {
                0
            } else {
                n.min(space_frames)
            };
            self.ring.write(&self.scratch[..w * ch]);
            self.written_frames += w as u64;
            self.shared
                .frames_captured
                .fetch_add(w as u64, Ordering::Relaxed);
            if w < n {
                self.gap_frames += (n - w) as u64;
                self.shared
                    .dropped_frames
                    .fetch_add((n - w) as u64, Ordering::Relaxed);
            }
            done += n;
        }
    }

    /// Punches out and tells the writer no further punch-in can happen.
    #[nonblocking]
    fn release(&mut self) {
        self.punch_out();
        self.shared.tap_gone.store(true, Ordering::Release);
    }

    pub fn telemetry(&self) -> CaptureTelemetry {
        CaptureTelemetry {
            frames_captured: self.shared.frames_captured.load(Ordering::Relaxed),
            dropped_frames: self.shared.dropped_frames.load(Ordering::Relaxed),
            start_frame: self.shared.start_frame.load(Ordering::Relaxed),
            refused_punch_ins: self.shared.refused_punch_ins.load(Ordering::Relaxed),
        }
    }
}

impl Drop for CaptureTap {
    fn drop(&mut self) {
        self.release();
    }
}

impl CaptureWriter {
    /// Pre-creates the destination file (header written) before punch-in so
    /// no file-system latency lands on the critical path.
    ///
    /// Fails, without touching `path`, if a file is there, while a take is armed, recording or not
    /// yet finalized, or once the tap has been dropped.
    pub fn arm(&mut self, path: impl AsRef<Path>, spec: &WavSpec) -> Result<(), WavError> {
        if spec.channels as usize != self.channels {
            return Err(WavError::ChannelMismatch);
        }
        if self.shared.tap_gone.load(Ordering::Acquire) {
            return Err(WavError::InvalidHeader("capture tap dropped"));
        }
        if self.writer.is_some() || self.shared.state.load(Ordering::Acquire) != STATE_IDLE {
            return Err(WavError::InvalidHeader("capture take already in progress"));
        }
        let writer = BwfStreamWriter::create_new(path, spec)?;
        self.discard_queued();
        self.stamped = false;
        self.writer = Some(writer);
        self.shared.state.store(STATE_ARMED, Ordering::Release);
        Ok(())
    }

    /// Cancels an armed take that has not been punched in and removes its
    /// (still empty) file. Fails if nothing is armed or punch-in won the race.
    pub fn disarm(&mut self) -> Result<(), WavError> {
        if self.writer.is_none() {
            return Err(WavError::InvalidHeader("capture writer not armed"));
        }
        if self
            .shared
            .state
            .compare_exchange(STATE_ARMED, STATE_IDLE, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(WavError::InvalidHeader("capture take already punched in"));
        }
        if let Some(writer) = self.writer.take() {
            let path = writer.path().to_path_buf();
            drop(writer);
            std::fs::remove_file(path)?;
        }
        Ok(())
    }

    pub(crate) fn has_file(&self) -> bool {
        self.writer.is_some()
    }

    /// Whether a take is armed that was not punched in.
    pub(crate) fn awaits_punch_in(&self) -> bool {
        self.writer.is_some() && self.shared.state.load(Ordering::Acquire) == STATE_ARMED
    }

    /// Frames the tap could not queue, over every take.
    pub fn dropped_frames(&self) -> u64 {
        self.shared.dropped_frames.load(Ordering::Relaxed)
    }

    /// Drains captured audio to disk; finalizes after punch-out.
    ///
    /// On a write error the take is finalized as far as it reached the disk,
    /// the writer returns to idle and the original error is returned.
    pub fn service(&mut self) -> Result<CaptureStatus, WavError> {
        // Read before `state`: once the tap is gone it cannot punch in.
        let tap_gone = self.shared.tap_gone.load(Ordering::Acquire);
        let state = self.shared.state.load(Ordering::Acquire);
        if self.writer.is_none() || state == STATE_IDLE {
            return Ok(CaptureStatus::Running(0));
        }
        if state == STATE_ARMED {
            if tap_gone {
                self.close()?;
                return Err(WavError::InvalidHeader(
                    "capture tap dropped before punch-in",
                ));
            }
            return Ok(CaptureStatus::Running(0));
        }
        match self.drain(state == STATE_STOPPED) {
            Ok(_) if state == STATE_STOPPED => Ok(CaptureStatus::Finished(self.close()?)),
            Ok(written) => Ok(CaptureStatus::Running(written)),
            Err(error) => {
                // The original error matters more than a second one here.
                let _ = self.close();
                Err(error)
            }
        }
    }

    /// Writes queued audio and gaps of the current take. Returns frames written.
    fn drain(&mut self, stopped: bool) -> Result<usize, WavError> {
        let take = self.shared.take.load(Ordering::Relaxed);
        if !self.stamped {
            if let Some(w) = self.writer.as_mut() {
                w.set_time_reference(self.shared.start_frame.load(Ordering::Relaxed));
                w.checkpoint()?;
            }
            self.stamped = true;
        }
        let ch = self.channels;
        // Skip anything left over from an earlier take.
        let take_start = self.shared.take_start.load(Ordering::Relaxed);
        if self.read_frames < take_start {
            let stale = (take_start - self.read_frames) as usize * ch;
            self.read_frames += (self.ring.skip(stale) / ch) as u64;
        }
        let mut written = 0;
        loop {
            // Order matters: sample the ring (Acquire) *before* looking for a
            // marker. The tap queues a marker before publishing the samples
            // after it, so any such sample visible here implies its marker is.
            let available = (self.ring.available_read() / ch) as u64;
            while self.next_gap.is_none() {
                match self.markers.try_pop() {
                    Some(gap) if gap.take != take => {}
                    Some(gap) => self.next_gap = Some(gap),
                    None => break,
                }
            }
            let until_gap = match self.next_gap {
                Some(gap) => gap.position - self.read_frames,
                None => u64::MAX,
            };
            if until_gap == 0 {
                if let Some(gap) = self.next_gap.take() {
                    written += self.write_silence(gap.frames)?;
                }
                continue;
            }
            let n = available
                .min(until_gap)
                .min((self.scratch.len() / ch) as u64) as usize;
            if n == 0 {
                break;
            }
            let got = self.ring.read(&mut self.scratch[..n * ch]);
            self.read_frames += (got / ch) as u64;
            self.emit(got)?;
            written += got / ch;
        }
        if stopped {
            written += self.write_silence(self.shared.tail_gap.load(Ordering::Relaxed))?;
        }
        Ok(written)
    }

    /// Appends `frames` of silence in chunks of at most the scratch buffer.
    fn write_silence(&mut self, frames: u64) -> Result<usize, WavError> {
        let ch = self.channels;
        self.scratch.fill(0.0);
        let mut left = frames;
        while left > 0 {
            let n = left.min((self.scratch.len() / ch) as u64);
            self.emit(n as usize * ch)?;
            left -= n;
        }
        Ok(frames as usize)
    }

    /// Writes the first `samples` of the scratch buffer to the file.
    fn emit(&mut self, samples: usize) -> Result<(), WavError> {
        let Some(w) = self.writer.as_mut() else {
            return Ok(());
        };
        #[cfg(test)]
        if let Some(limit) = self.fail_write_after_frames {
            if w.frames_written() + (samples / self.channels) as u64 > limit {
                return Err(std::io::Error::other("injected write failure").into());
            }
        }
        w.write_interleaved(&self.scratch[..samples])
    }

    /// Finalizes the file and returns to idle, whether or not that succeeds.
    fn close(&mut self) -> Result<WavLayout, WavError> {
        let result = match self.writer.take() {
            Some(w) => w.finalize(),
            None => Err(WavError::InvalidHeader("capture writer not armed")),
        };
        #[cfg(test)]
        let result = if self.fail_finalize {
            Err(std::io::Error::other("injected finalize failure").into())
        } else {
            result
        };
        self.discard_queued();
        self.shared.state.store(STATE_IDLE, Ordering::Release);
        result
    }

    /// Drops queued samples and gap markers.
    fn discard_queued(&mut self) {
        let queued = self.ring.available_read();
        self.read_frames += (self.ring.skip(queued) / self.channels) as u64;
        self.next_gap = None;
        while self.markers.try_pop().is_some() {}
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tonewood_dsp::{read_bwf_layout, read_bwf_wav, SampleRate, WavBitDepth};

    fn tmp(name: &str) -> PathBuf {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "tonewood_cap_{name}_{}_{n}.wav",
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

    fn ramp(from: usize, n: usize) -> Vec<f32> {
        (from..from + n).map(|i| (i + 1) as f32).collect()
    }

    /// Records a clean second take and checks nothing leaked into it.
    fn assert_next_take_is_clean(tap: &mut CaptureTap, writer: &mut CaptureWriter) {
        let path = tmp("next");
        writer.arm(&path, &spec()).expect("re-arm");
        assert!(tap.punch_in(7));
        tap.push(&[&ramp(5000, 32)], 32);
        tap.punch_out();
        assert!(matches!(
            writer.service().expect("service"),
            CaptureStatus::Finished(_)
        ));
        let decoded = read_bwf_wav(&path).expect("read");
        assert_eq!(decoded.channels[0], ramp(5000, 32));
        assert_eq!(decoded.spec.time_reference, 7);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn write_error_finalizes_resets_and_discards_leftovers() {
        let (mut tap, mut writer) = capture_channel(mono(64));
        let path = tmp("full");
        writer.arm(&path, &spec()).expect("arm");
        assert!(tap.punch_in(1234));
        tap.push(&[&ramp(0, 64)], 64);
        writer.service().expect("first block fits");
        writer.fail_write_after_frames = Some(64);
        // Fills the ring and leaves a gap open, then queues its marker.
        tap.push(&[&ramp(64, 100)], 100);
        let error = writer.service().expect_err("disk full");
        assert!(error.to_string().contains("injected write failure"));

        let decoded = read_bwf_wav(&path).expect("finalized file is readable");
        assert_eq!(decoded.channels[0], ramp(0, 64));
        assert_eq!(decoded.spec.time_reference, 1234);
        let layout = read_bwf_layout(&path).expect("layout");
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            layout.data_offset + 64 * 4
        );

        // The tap still believes it is recording until its next call.
        assert!(!tap.is_recording());
        writer.fail_write_after_frames = None;
        tap.push(&[&ramp(164, 40)], 40);
        tap.punch_out();
        assert_next_take_is_clean(&mut tap, &mut writer);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn arming_never_replaces_a_file() {
        let (_tap, mut writer) = capture_channel(mono(64));
        let path = tmp("taken");
        std::fs::write(&path, b"a take").expect("write");
        assert!(matches!(
            writer.arm(&path, &spec()),
            Err(WavError::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists
        ));
        assert_eq!(std::fs::read(&path).expect("read"), b"a take");
        std::fs::remove_file(&path).expect("remove");
        writer.arm(&path, &spec()).expect("arm");
        writer.disarm().expect("disarm");
    }

    #[test]
    fn finalize_failure_still_returns_to_idle() {
        let (mut tap, mut writer) = capture_channel(mono(64));
        let path = tmp("finalize");
        writer.arm(&path, &spec()).expect("arm");
        assert!(tap.punch_in(0));
        tap.push(&[&ramp(0, 16)], 16);
        tap.punch_out();
        writer.fail_finalize = true;
        assert!(writer.service().is_err());
        writer.fail_finalize = false;
        assert_next_take_is_clean(&mut tap, &mut writer);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn full_marker_queue_extends_the_open_gap() {
        // Two markers only, and a writer too slow to reach either of them.
        let (mut tap, mut writer) = channel_with_marker_capacity(mono(64), 2);
        let path = tmp("markers");
        writer.arm(&path, &spec()).expect("arm");
        assert!(tap.punch_in(0));
        let consume_16 = |writer: &mut CaptureWriter| {
            let n = writer.ring.read(&mut writer.scratch[..16]);
            writer.read_frames += n as u64;
            writer.emit(n).expect("emit");
        };
        tap.push(&[&ramp(0, 64)], 64);
        tap.push(&[&ramp(64, 10)], 10); // ring full: first gap
        consume_16(&mut writer);
        tap.push(&[&ramp(74, 16)], 16); // queues marker 1
        tap.push(&[&ramp(90, 10)], 10);
        consume_16(&mut writer);
        tap.push(&[&ramp(100, 16)], 16); // queues marker 2
        tap.push(&[&ramp(116, 10)], 10);
        consume_16(&mut writer);
        // No room for marker 3: the gap stays open although the ring has room.
        tap.push(&[&ramp(126, 16)], 16);
        assert_eq!(tap.gap_frames, 26);
        assert_eq!(tap.ring.available_write(), 16);
        tap.punch_out();
        assert!(matches!(
            writer.service().expect("service"),
            CaptureStatus::Finished(_)
        ));

        let mut expected = ramp(0, 64);
        expected.extend(vec![0.0; 10]);
        expected.extend(ramp(74, 16));
        expected.extend(vec![0.0; 10]);
        expected.extend(ramp(100, 16));
        expected.extend(vec![0.0; 26]);
        let decoded = read_bwf_wav(&path).expect("read");
        let _ = std::fs::remove_file(&path);
        assert_eq!(decoded.channels[0], expected);
    }
}
