//! Direct-from-disk SSD streaming engine (Spec Section 3, "24 GB Unified
//! Memory Budget").
//!
//! Each clip/voice keeps only a transient *head* resident in RAM: 64–128 KB,
//! or two maximum-size audio blocks where that is larger (many channels or big
//! blocks).
//! The tail is streamed from disk by a non-real-time [`DiskStreamer`] into a
//! per-voice lock-free [`crate::sample_ring`]. The audio thread
//! ([`StreamVoice::render`]) never touches the file system, allocates, or
//! locks.
//!
//! * **Underruns** output silence, are counted in [`StreamTelemetry`], and the
//!   missed tail samples are *discarded when they arrive* so the voice never
//!   drifts off the timeline.
//! * **Restart from the top** uses a three-step atomic handshake
//!   (request → disk rewinds & acks → audio drains stale tail & confirms);
//!   the resident head covers the handshake latency so restarts are
//!   glitch-free. The audio thread confirms during its first block, so that
//!   block must come wholly from the head; the second gives a background disk
//!   thread a block period to refill before the tail is needed.
//! * **Open files** are bounded: a [`DiskStreamer`] holds at most
//!   [`DiskStreamer::with_max_open_files`] at once, however many voices it
//!   has, and fewer if the process runs out of descriptors. A voice's file is
//!   opened when its ring wants more and closed once the clip is queued to its
//!   end, or when another voice needs the place. That happens on the disk
//!   thread, a ring ahead of the sound.
//! * **Disk errors**, including a file that is gone or no longer the same when
//!   it is opened again, are counted in [`StreamTelemetry::io_errors`]. The
//!   voice then plays silence and does not try again until the next restart or
//!   locate.

use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use rtsan_standalone::nonblocking;
use tonewood_dsp::{decode_interleaved, read_bwf_layout, WavError, WavLayout};

use crate::sample_ring::{sample_ring, SampleRingConsumer, SampleRingProducer};

/// Spec bounds for the resident transient head per clip/voice.
pub const MIN_PRELOAD_BYTES: usize = 64 * 1024;
pub const MAX_PRELOAD_BYTES: usize = 128 * 1024;
/// Spec memory budget for the core DAW on a 128-stream project.
pub const STREAMING_MEMORY_BUDGET_BYTES: u64 = 1536 * 1024 * 1024;

/// Files a [`DiskStreamer`] holds open by default: more than the 128 streams
/// that must play at once, and well under the macOS limit of 256.
pub const DEFAULT_MAX_OPEN_FILES: usize = 160;

/// Streaming voice construction parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamConfig {
    /// Resident head size in bytes of decoded `f32` (clamped to 64–128 KB).
    /// The head is raised beyond this when needed to hold two blocks of
    /// `max_block_frames`.
    pub preload_bytes: usize,
    /// Tail ring capacity in frames.
    pub ring_frames: usize,
    /// Frames read from disk per service pass.
    pub read_chunk_frames: usize,
    /// Largest audio block the voice will be asked to render.
    pub max_block_frames: usize,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            preload_bytes: 96 * 1024,
            ring_frames: 16_384,
            read_chunk_frames: 4_096,
            max_block_frames: 4_096,
        }
    }
}

impl StreamConfig {
    /// Head length for a clip long enough to need all of it.
    fn head_frames(&self, channels: usize) -> usize {
        let preload = self
            .preload_bytes
            .clamp(MIN_PRELOAD_BYTES, MAX_PRELOAD_BYTES);
        (preload / (channels * 4)).max(2 * self.max_block_frames)
    }

    /// Resident bytes for one voice with `channels` channels (head + ring +
    /// audio scratch + disk read buffers).
    pub fn resident_bytes_per_voice(&self, channels: usize) -> u64 {
        let ch = channels.max(1);
        let head = self.head_frames(ch) * ch * 4;
        let ring = (self.ring_frames * ch).max(2).next_power_of_two() * 4;
        let scratch = self.max_block_frames * ch * 4;
        let disk_bufs = self.read_chunk_frames * ch * (4 + 4);
        (head + ring + scratch + disk_bufs) as u64
    }
}

/// Failure opening a streamed clip.
#[derive(Debug)]
pub enum StreamError {
    Wav(WavError),
    Io(io::Error),
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StreamError::Wav(e) => write!(f, "{e}"),
            StreamError::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for StreamError {}

impl From<io::Error> for StreamError {
    fn from(e: io::Error) -> Self {
        StreamError::Io(e)
    }
}

impl From<WavError> for StreamError {
    fn from(e: WavError) -> Self {
        StreamError::Wav(e)
    }
}

#[derive(Default)]
struct VoiceShared {
    restart_req: AtomicU64,
    /// Clip frame the pending restart continues from.
    restart_frame: AtomicU64,
    restart_ack: AtomicU64,
    drained: AtomicU64,
    underrun_frames: AtomicU64,
    underrun_events: AtomicU64,
    frames_played: AtomicU64,
    disk_frames_read: AtomicU64,
    io_errors: AtomicU64,
}

/// Snapshot of a voice's streaming health.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StreamTelemetry {
    pub underrun_frames: u64,
    pub underrun_events: u64,
    pub frames_played: u64,
    pub disk_frames_read: u64,
    /// Files that could not be opened again, and reads that failed.
    pub io_errors: u64,
}

/// Cloneable, thread-safe telemetry reader for UI / `daw-cli`.
#[derive(Clone)]
pub struct StreamTelemetryHandle(Arc<VoiceShared>);

impl StreamTelemetryHandle {
    pub fn snapshot(&self) -> StreamTelemetry {
        let s = &self.0;
        StreamTelemetry {
            underrun_frames: s.underrun_frames.load(Ordering::Relaxed),
            underrun_events: s.underrun_events.load(Ordering::Relaxed),
            frames_played: s.frames_played.load(Ordering::Relaxed),
            disk_frames_read: s.disk_frames_read.load(Ordering::Relaxed),
            io_errors: s.io_errors.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TailState {
    Ready,
    Draining,
}

/// Audio-thread side of a streamed clip.
pub struct StreamVoice {
    shared: Arc<VoiceShared>,
    ring: SampleRingConsumer,
    head: Box<[f32]>,
    head_frames: usize,
    total_frames: u64,
    channels: usize,
    position: u64,
    playing: bool,
    tail_touched: bool,
    /// Clip frame of the first sample the ring holds or will hold.
    tail_start: u64,
    generation: u64,
    state: TailState,
    owed_samples: usize,
    scratch: Box<[f32]>,
}

/// Tells a file from another under the same name, or from itself rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Identity {
    length: u64,
    modified: Option<SystemTime>,
    /// Device and inode.
    node: Option<(u64, u64)>,
}

impl Identity {
    fn of(m: &Metadata) -> Self {
        #[cfg(unix)]
        let node = {
            use std::os::unix::fs::MetadataExt;
            Some((m.dev(), m.ino()))
        };
        #[cfg(not(unix))]
        let node = None;
        Self {
            length: m.len(),
            modified: m.modified().ok(),
            node,
        }
    }
}

/// `EMFILE` or `ENFILE`, which have these numbers on macOS and Linux.
fn out_of_descriptors(e: &io::Error) -> bool {
    cfg!(unix) && matches!(e.raw_os_error(), Some(23 | 24))
}

/// Disk-thread side of a streamed clip.
pub struct DiskVoice {
    shared: Arc<VoiceShared>,
    ring: SampleRingProducer,
    path: PathBuf,
    identity: Identity,
    /// Open only while the tail is being read.
    file: Option<File>,
    /// When the file was last used, on the [`DiskStreamer`]'s count.
    used: u64,
    /// Set by an error until the next restart or locate.
    failed: bool,
    /// Queued frames that leave time to wait for a whole chunk.
    comfortable_frames: usize,
    layout: WavLayout,
    channels: usize,
    next_frame: u64,
    generation: u64,
    awaiting_drain: bool,
    read_chunk_frames: usize,
    bytes: Vec<u8>,
    samples: Vec<f32>,
}

/// Opens `path`, pre-caches the transient head, and returns the split
/// `(audio_voice, disk_voice)` pair. Call off the audio thread.
pub fn open_stream(
    path: impl AsRef<Path>,
    config: StreamConfig,
) -> Result<(StreamVoice, DiskVoice), StreamError> {
    let path = path.as_ref();
    let layout = read_bwf_layout(path)?;
    let ch = layout.spec.channels as usize;
    let frame_bytes = layout.frame_bytes();
    let head_frames = (config.head_frames(ch) as u64).min(layout.frames) as usize;

    let mut file = File::open(path)?;
    let identity = Identity::of(&file.metadata()?);
    let mut head_bytes = vec![0_u8; head_frames * frame_bytes];
    file.seek(SeekFrom::Start(layout.data_offset))?;
    file.read_exact(&mut head_bytes)?;
    let mut head = vec![0.0_f32; head_frames * ch];
    decode_interleaved(&head_bytes, layout.spec.bit_depth, &mut head);

    let (ring_tx, ring_rx) = sample_ring(config.ring_frames.max(1) * ch);
    let shared = Arc::new(VoiceShared::default());
    let chunk = config.read_chunk_frames.max(1);
    let max_block = config.max_block_frames.max(1);

    let voice = StreamVoice {
        shared: Arc::clone(&shared),
        ring: ring_rx,
        head: head.into_boxed_slice(),
        head_frames,
        total_frames: layout.frames,
        channels: ch,
        position: 0,
        playing: false,
        tail_touched: false,
        tail_start: head_frames as u64,
        generation: 0,
        state: TailState::Ready,
        owed_samples: 0,
        scratch: vec![0.0_f32; max_block * ch].into_boxed_slice(),
    };
    let disk = DiskVoice {
        shared,
        ring: ring_tx,
        path: path.to_path_buf(),
        identity,
        file: None,
        used: 0,
        failed: false,
        comfortable_frames: 2 * max_block,
        channels: ch,
        next_frame: head_frames as u64,
        generation: 0,
        awaiting_drain: false,
        read_chunk_frames: chunk,
        bytes: vec![0_u8; chunk * frame_bytes],
        samples: vec![0.0_f32; chunk * ch],
        layout,
    };
    Ok((voice, disk))
}

impl StreamVoice {
    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn total_frames(&self) -> u64 {
        self.total_frames
    }

    pub fn head_frames(&self) -> usize {
        self.head_frames
    }

    /// Resident bytes held by this voice (head + ring + scratch).
    pub fn resident_bytes(&self) -> u64 {
        ((self.head.len() + self.ring.capacity() + self.scratch.len()) * 4) as u64
    }

    #[nonblocking]
    pub fn position(&self) -> u64 {
        self.position
    }

    #[nonblocking]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn telemetry(&self) -> StreamTelemetryHandle {
        StreamTelemetryHandle(Arc::clone(&self.shared))
    }

    /// Starts playback from the first frame. If the tail was already
    /// consumed, performs the lock-free restart handshake with the disk
    /// thread while the resident head plays.
    #[nonblocking]
    pub fn play_from_start(&mut self) {
        if self.tail_touched || self.position > 0 || self.tail_start != self.head_frames as u64 {
            self.restart_tail(self.head_frames as u64);
        }
        self.position = 0;
        self.owed_samples = 0;
        self.playing = true;
    }

    /// Moves to `frame` of the clip (capped at its end) without changing
    /// whether it is playing. Past the resident head, output is silent (and
    /// counted as underrun) until the disk thread has caught up; the voice
    /// stays on the timeline.
    #[nonblocking]
    pub fn locate(&mut self, frame: u64) {
        let frame = frame.min(self.total_frames);
        let tail = frame.max(self.head_frames as u64);
        if self.tail_touched || self.tail_start != tail {
            self.restart_tail(tail);
        }
        self.position = frame;
        self.owed_samples = 0;
    }

    /// Asks the disk thread to drop the queued tail and continue from `frame`.
    #[nonblocking]
    fn restart_tail(&mut self, frame: u64) {
        self.generation += 1;
        self.shared.restart_frame.store(frame, Ordering::Relaxed);
        self.shared
            .restart_req
            .store(self.generation, Ordering::Release);
        self.state = TailState::Draining;
        self.tail_touched = false;
        self.tail_start = frame;
    }

    #[nonblocking]
    pub fn pause(&mut self) {
        self.playing = false;
    }

    #[nonblocking]
    pub fn resume(&mut self) {
        if self.position < self.total_frames {
            self.playing = true;
        }
    }

    #[inline]
    #[nonblocking]
    fn write_interleaved(
        out: &mut [&mut [f32]],
        offset: usize,
        src: &[f32],
        frames: usize,
        channels: usize,
    ) {
        for (oc, dst) in out.iter_mut().enumerate() {
            let sc = oc % channels;
            let end = (offset + frames).min(dst.len());
            if offset >= end {
                continue;
            }
            for (i, d) in dst[offset..end].iter_mut().enumerate() {
                *d = src[i * channels + sc];
            }
        }
    }

    #[inline]
    #[nonblocking]
    fn zero(out: &mut [&mut [f32]], offset: usize, frames: usize) {
        for dst in out.iter_mut() {
            let end = (offset + frames).min(dst.len());
            if offset < end {
                dst[offset..end].fill(0.0);
            }
        }
    }

    /// Renders `frames` into planar `out` (overwriting). Output channel `i`
    /// carries clip channel `i % channels`. Real-time safe.
    #[nonblocking]
    pub fn render(&mut self, out: &mut [&mut [f32]], frames: usize) {
        // Restart handshake step 3: the disk thread has stopped writing stale
        // tail data and rewound; drop everything queued and confirm.
        if self.state == TailState::Draining
            && self.shared.restart_ack.load(Ordering::Acquire) == self.generation
        {
            let avail = self.ring.available_read();
            self.ring.skip(avail);
            self.shared
                .drained
                .store(self.generation, Ordering::Release);
            self.state = TailState::Ready;
        }

        let ch = self.channels;
        let scratch_frames = self.scratch.len() / ch;
        let mut played = 0_u64;
        let mut f = 0;
        while f < frames {
            if !self.playing || self.position >= self.total_frames {
                if self.position >= self.total_frames {
                    self.playing = false;
                }
                Self::zero(out, f, frames - f);
                break;
            }
            let remaining_clip = (self.total_frames - self.position) as usize;

            // 1. Resident transient head.
            if (self.position as usize) < self.head_frames {
                let pos = self.position as usize;
                let n = (frames - f).min(self.head_frames - pos);
                Self::write_interleaved(out, f, &self.head[pos * ch..], n, ch);
                self.position += n as u64;
                played += n as u64;
                f += n;
                continue;
            }

            // 2. Streamed tail.
            self.tail_touched = true;
            let n = (frames - f).min(remaining_clip).min(scratch_frames);
            let mut got_frames = 0;
            if self.state == TailState::Ready {
                if self.owed_samples > 0 {
                    let skipped = self.ring.skip(self.owed_samples);
                    self.owed_samples -= skipped;
                }
                if self.owed_samples == 0 {
                    let got = self.ring.read(&mut self.scratch[..n * ch]);
                    got_frames = got / ch;
                }
            }
            if got_frames > 0 {
                Self::write_interleaved(out, f, &self.scratch[..got_frames * ch], got_frames, ch);
            }
            if got_frames < n {
                let missing = n - got_frames;
                Self::zero(out, f + got_frames, missing);
                self.owed_samples += missing * ch;
                self.shared
                    .underrun_frames
                    .fetch_add(missing as u64, Ordering::Relaxed);
                self.shared.underrun_events.fetch_add(1, Ordering::Relaxed);
            }
            self.position += n as u64;
            played += n as u64;
            f += n;
        }
        if self.position >= self.total_frames {
            self.playing = false;
        }
        if played > 0 {
            self.shared
                .frames_played
                .fetch_add(played, Ordering::Relaxed);
        }
    }
}

impl DiskVoice {
    pub fn layout(&self) -> &WavLayout {
        &self.layout
    }

    /// Resident bytes held by the disk side (read/decode buffers).
    pub fn resident_bytes(&self) -> u64 {
        (self.bytes.len() + self.samples.len() * 4) as u64
    }

    /// Whether this voice holds its file open.
    pub fn is_open(&self) -> bool {
        self.file.is_some()
    }

    /// One non-blocking service pass: handles restart requests and tops up
    /// the ring by at most one chunk. Returns frames queued. An error is
    /// returned once; the voice then waits for the next restart or locate.
    pub fn service(&mut self) -> io::Result<usize> {
        let frames = self.wanted();
        if frames == 0 {
            return Ok(0);
        }
        let result = self.open().and_then(|()| self.read(frames));
        self.note(result)
    }

    /// Answers a restart request and returns the frames to read now.
    fn wanted(&mut self) -> usize {
        let req = self.shared.restart_req.load(Ordering::Acquire);
        if req != self.generation {
            // Handshake step 2: stop stale writes, move to the new tail start.
            // A newer request seen here only means another pass rewinds again.
            self.generation = req;
            self.next_frame = self.shared.restart_frame.load(Ordering::Relaxed);
            self.awaiting_drain = true;
            self.failed = false;
            self.shared.restart_ack.store(req, Ordering::Release);
            return 0;
        }
        if self.awaiting_drain {
            if self.shared.drained.load(Ordering::Acquire) != self.generation {
                return 0;
            }
            self.awaiting_drain = false;
        }
        if self.failed || self.next_frame >= self.layout.frames {
            return 0;
        }
        let left = self.layout.frames - self.next_frame;
        let space = self.ring.available_write() / self.channels;
        let frames = space.min(self.read_chunk_frames).min(left as usize);
        // Opening a file for a few frames at a time would cost more than
        // reading them, so a closed one waits for a chunk while it can.
        let queued = self.ring.capacity() / self.channels - space;
        let partial = frames < self.read_chunk_frames && (frames as u64) < left;
        if self.file.is_none() && partial && queued >= self.comfortable_frames {
            return 0;
        }
        frames
    }

    /// Opens the file if it is closed, checking that it is still the same one.
    fn open(&mut self) -> io::Result<()> {
        if self.file.is_none() {
            let file = File::open(&self.path)?;
            if Identity::of(&file.metadata()?) != self.identity {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the file has changed since it was loaded",
                ));
            }
            self.file = Some(file);
        }
        Ok(())
    }

    /// Queues `frames` from the open file, and closes it after the last.
    fn read(&mut self, frames: usize) -> io::Result<usize> {
        let ch = self.channels;
        let fb = self.layout.frame_bytes();
        let nbytes = frames * fb;
        let file = self.file.as_mut().expect("opened before reading");
        file.seek(SeekFrom::Start(
            self.layout.data_offset + self.next_frame * fb as u64,
        ))?;
        file.read_exact(&mut self.bytes[..nbytes])?;
        decode_interleaved(
            &self.bytes[..nbytes],
            self.layout.spec.bit_depth,
            &mut self.samples[..frames * ch],
        );
        let written = self.ring.write(&self.samples[..frames * ch]);
        debug_assert_eq!(written, frames * ch);
        self.next_frame += frames as u64;
        if self.next_frame >= self.layout.frames {
            self.file = None;
        }
        self.shared
            .disk_frames_read
            .fetch_add(frames as u64, Ordering::Relaxed);
        Ok(frames)
    }

    /// Counts an error and gives the file up.
    fn note(&mut self, result: io::Result<usize>) -> io::Result<usize> {
        if result.is_err() {
            self.failed = true;
            self.file = None;
            self.shared.io_errors.fetch_add(1, Ordering::Relaxed);
        }
        result
    }

    /// Services until the ring is full or the clip is fully queued.
    pub fn fill(&mut self) -> io::Result<usize> {
        let mut total = 0;
        loop {
            let n = self.service()?;
            if n == 0 {
                // A restart ack needs one more pass once the audio side drains.
                return Ok(total);
            }
            total += n;
        }
    }
}

/// Owns every [`DiskVoice`] and services them round-robin, with a bounded
/// number of files open.
pub struct DiskStreamer {
    voices: Vec<DiskVoice>,
    max_open_files: usize,
    peak_open_files: usize,
    /// Counts reads, to find the file that has gone unused the longest.
    clock: u64,
}

impl Default for DiskStreamer {
    fn default() -> Self {
        Self::with_max_open_files(DEFAULT_MAX_OPEN_FILES)
    }
}

impl DiskStreamer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Holds at most `max` files open (at least one). More voices than that
    /// can still play at once; their files are then opened for each chunk.
    pub fn with_max_open_files(max: usize) -> Self {
        Self {
            voices: Vec::new(),
            max_open_files: max.max(1),
            peak_open_files: 0,
            clock: 0,
        }
    }

    pub fn add(&mut self, mut voice: DiskVoice) {
        // It may have been serviced alone, outside the limit.
        voice.file = None;
        voice.used = 0;
        self.voices.push(voice);
    }

    pub fn open_files(&self) -> usize {
        self.voices.iter().filter(|v| v.is_open()).count()
    }

    /// The most files held open at once so far.
    pub fn peak_open_files(&self) -> usize {
        self.peak_open_files
    }

    /// Closes the file that has gone unused the longest. False with none open.
    fn close_oldest(&mut self) -> bool {
        let open = self.voices.iter_mut().filter(|v| v.is_open());
        match open.min_by_key(|v| v.used) {
            Some(voice) => {
                voice.file = None;
                true
            }
            None => false,
        }
    }

    /// Opens voice `i`'s file, first closing others as the limit, or a process
    /// out of descriptors, requires.
    fn open(&mut self, i: usize) -> io::Result<()> {
        if self.voices[i].is_open() {
            return Ok(());
        }
        while self.open_files() >= self.max_open_files {
            self.close_oldest();
        }
        loop {
            match self.voices[i].open() {
                Err(e) if out_of_descriptors(&e) && self.close_oldest() => {}
                Err(e) => return Err(e),
                Ok(()) => break,
            }
        }
        self.peak_open_files = self.peak_open_files.max(self.open_files());
        Ok(())
    }

    pub fn voice_count(&self) -> usize {
        self.voices.len()
    }

    pub fn resident_bytes(&self) -> u64 {
        self.voices.iter().map(|v| v.resident_bytes()).sum()
    }

    /// One pass over every voice. Returns frames queued in total.
    pub fn service_all(&mut self) -> usize {
        let mut total = 0;
        for i in 0..self.voices.len() {
            let frames = self.voices[i].wanted();
            if frames == 0 {
                continue;
            }
            self.clock += 1;
            self.voices[i].used = self.clock;
            let opened = self.open(i);
            let voice = &mut self.voices[i];
            let result = opened.and_then(|()| voice.read(frames));
            // Counted in the voice's telemetry.
            total += voice.note(result).unwrap_or(0);
        }
        total
    }

    /// Fills every ring (offline/deterministic rendering helper).
    pub fn fill_all(&mut self) -> usize {
        let mut total = 0;
        loop {
            let n = self.service_all();
            if n == 0 {
                return total;
            }
            total += n;
        }
    }

    /// Moves the streamer onto a dedicated background disk thread.
    pub fn spawn(self) -> DiskThread {
        let shutdown = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&shutdown);
        let handle = std::thread::Builder::new()
            .name("tonewood-disk".to_string())
            .spawn(move || {
                let mut streamer = self;
                while !flag.load(Ordering::Acquire) {
                    if streamer.service_all() == 0 {
                        std::thread::sleep(Duration::from_micros(500));
                    }
                }
                streamer
            })
            .expect("failed to spawn disk streaming thread");
        DiskThread {
            shutdown,
            handle: Some(handle),
        }
    }
}

/// Handle to the background disk streaming thread.
pub struct DiskThread {
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<DiskStreamer>>,
}

impl DiskThread {
    /// Stops the thread and returns the streamer.
    pub fn stop(mut self) -> DiskStreamer {
        self.shutdown.store(true, Ordering::Release);
        self.handle
            .take()
            .expect("disk thread already stopped")
            .join()
            .expect("disk thread panicked")
    }
}

impl Drop for DiskThread {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
