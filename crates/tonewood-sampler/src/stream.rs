//! Reading samples from the disk while they play.
//!
//! Each voice has a ring that its audio side empties and the disk side fills.
//! The start of a sample is in memory, so a voice sounds at once and the disk
//! has until the end of that to deliver the rest.
//!
//! A voice that starts a sample puts its number, with a new generation, into
//! one atomic. The disk side notes where in the ring the new audio will begin,
//! confirms the generation, and goes on writing; the audio side skips to that
//! place. What was still queued for an earlier sample is never heard.
//!
//! An endless loop is written out turn after turn. A loop that ends with the
//! note is left at the first turn that a full ring cannot already hold, so it
//! does not depend on how far ahead the disk was.

use std::fs::File;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use rtsan_standalone::nonblocking;
use tonewood_kernel::open_files::{out_of_descriptors, FileIdentity};
use tonewood_kernel::{sample_ring, SampleRingConsumer, SampleRingProducer};

use crate::instrument::Instrument;
use crate::region::LoopMode;

/// Frames read at once.
const CHUNK: usize = 4_096;
/// Samples in each voice's ring: 0.34 s of stereo at 48 kHz.
const RING: usize = 8 * CHUNK;
const _: () = assert!(RING.is_power_of_two());

/// The generation is in the upper half, a region's number and one in the
/// lower. 0 there is no sample.
#[derive(Default)]
struct Shared {
    request: AtomicU64,
    /// The generation the disk side works for.
    ready: AtomicU64,
    /// How many samples had been written before that one's first.
    begins: AtomicU64,
    /// The generation (16 bits) and the frame of its stream from which on it
    /// leaves its loop.
    leaves: AtomicU64,
}

const FRAME_BITS: u32 = 48;

#[nonblocking]
fn leave_word(generation: u32, frame: u64) -> u64 {
    (u64::from(generation as u16) << FRAME_BITS) | frame.min((1 << FRAME_BITS) - 1)
}

/// Counts for all voices of a sampler.
#[derive(Default)]
pub(crate) struct DiskCounts {
    pub missed_frames: AtomicU64,
    pub errors: AtomicU64,
    pub frames_read: AtomicU64,
    pub most_open: AtomicUsize,
}

/// The audio thread's half of one voice's stream.
pub(crate) struct VoiceStream {
    shared: Arc<Shared>,
    ring: SampleRingConsumer,
    counts: Arc<DiskCounts>,
    generation: u32,
    /// Whether the ring has been skipped to the current sample.
    ready: bool,
    /// Samples taken out in all.
    taken: u64,
    channels: usize,
    /// Of the current sample.
    frames: u64,
    /// Samples that were missing when they were due, to skip when they come.
    owed: usize,
}

impl VoiceStream {
    #[nonblocking]
    fn request(&mut self, what: u32) {
        self.generation = self.generation.wrapping_add(1);
        let word = (u64::from(self.generation) << 32) | u64::from(what);
        self.shared.request.store(word, Ordering::Release);
        self.taken += self.ring.skip(usize::MAX) as u64;
        self.ready = false;
        self.frames = 0;
        self.owed = 0;
    }

    /// Asks for what follows the part of a region's sample that is in memory.
    #[nonblocking]
    pub fn start(&mut self, region: u32, channels: usize) {
        self.channels = channels;
        self.request(region + 1);
    }

    /// Lets the disk side close the file.
    #[nonblocking]
    pub fn stop(&mut self) {
        self.request(0);
    }

    /// Leaves the loop, and returns the frame of the stream after which that
    /// happens, at the end of the turn it is in.
    #[nonblocking]
    pub fn leave_loop(&mut self) -> u64 {
        let frame = self.frames + (RING / self.channels) as u64;
        let word = leave_word(self.generation, frame);
        self.shared.leaves.store(word, Ordering::Release);
        frame
    }

    /// Takes the next frames, interleaved. What is not there yet is silent and
    /// counted, and the voice stays in time.
    #[nonblocking]
    pub fn read(&mut self, out: &mut [f32]) {
        if !self.ready && self.shared.ready.load(Ordering::Acquire) == u64::from(self.generation) {
            let begins = self.shared.begins.load(Ordering::Relaxed);
            self.taken += self.ring.skip((begins - self.taken) as usize) as u64;
            self.ready = true;
        }
        let mut got = 0;
        if self.ready {
            let skipped = self.ring.skip(self.owed);
            self.owed -= skipped;
            self.taken += skipped as u64;
            if self.owed == 0 {
                // Whole frames only: both sides count in those.
                got = self.ring.read(out);
                self.taken += got as u64;
            }
        }
        if got < out.len() {
            out[got..].fill(0.0);
            self.owed += out.len() - got;
            let missed = (out.len() - got) / self.channels;
            self.counts
                .missed_frames
                .fetch_add(missed as u64, Ordering::Relaxed);
        }
        self.frames += (out.len() / self.channels) as u64;
    }
}

/// What a voice wants from the disk.
struct Job {
    sample: usize,
    /// The next frame of the file.
    next: u64,
    end: u64,
    loop_points: Option<(u64, u64)>,
    until_release: bool,
    /// Frames written so far.
    written: u64,
}

struct Slot {
    shared: Arc<Shared>,
    ring: SampleRingProducer,
    generation: u32,
    /// Samples written in all.
    written: u64,
    job: Option<Job>,
    file: Option<File>,
    /// When the file was last used.
    used: u64,
}

/// The disk's half: fills the rings of all voices of one
/// [`crate::Sampler`], with a bounded number of files open.
pub struct SampleStreamer {
    instrument: Arc<Instrument>,
    slots: Vec<Slot>,
    counts: Arc<DiskCounts>,
    max_open_files: usize,
    clock: u64,
    samples: Box<[f32]>,
    bytes: Box<[u8]>,
}

/// Makes both halves for `voices` voices.
pub(crate) fn streams(
    instrument: &Arc<Instrument>,
    voices: usize,
    max_open_files: usize,
    counts: &Arc<DiskCounts>,
) -> (Vec<VoiceStream>, SampleStreamer) {
    let (audio, slots) = (0..voices)
        .map(|_| {
            let (tx, rx) = sample_ring(RING);
            let shared = Arc::new(Shared::default());
            let audio = VoiceStream {
                shared: Arc::clone(&shared),
                ring: rx,
                counts: Arc::clone(counts),
                generation: 0,
                ready: false,
                taken: 0,
                channels: 1,
                frames: 0,
                owed: 0,
            };
            let slot = Slot {
                shared,
                ring: tx,
                generation: 0,
                written: 0,
                job: None,
                file: None,
                used: 0,
            };
            (audio, slot)
        })
        .unzip();
    let streamer = SampleStreamer {
        instrument: Arc::clone(instrument),
        slots,
        counts: Arc::clone(counts),
        max_open_files: max_open_files.max(1),
        clock: 0,
        samples: vec![0.0; 2 * CHUNK].into(),
        bytes: vec![0; 2 * 4 * CHUNK].into(),
    };
    (audio, streamer)
}

/// What the rings of one voice take in memory.
pub(crate) const BYTES_PER_VOICE: usize = 4 * RING;

impl Slot {
    /// Takes up a new request, and returns how many frames to read now.
    fn wanted(&mut self, instrument: &Instrument) -> usize {
        let request = self.shared.request.load(Ordering::Acquire);
        let generation = (request >> 32) as u32;
        if generation != self.generation {
            self.generation = generation;
            self.job = job(instrument, request as u32);
            self.file = None;
            self.shared.begins.store(self.written, Ordering::Relaxed);
            self.shared
                .ready
                .store(u64::from(generation), Ordering::Release);
        }
        let Some(job) = &self.job else { return 0 };
        let channels = instrument.samples[job.sample].info.channels;
        let space = self.ring.available_write() / channels;
        let left = match job.loop_points {
            Some(_) => u64::MAX,
            None => job.end - job.next,
        };
        let frames = CHUNK.min(usize::try_from(left).unwrap_or(CHUNK));
        // A read for a few frames costs as much as one for many.
        if space >= frames {
            frames
        } else {
            0
        }
    }
}

/// What is left of a region's sample once the part in memory has played.
fn job(instrument: &Instrument, what: u32) -> Option<Job> {
    let region = instrument.regions.get(what.checked_sub(1)? as usize)?;
    let audio = region.audio?;
    (audio.head_end < audio.end).then_some(Job {
        sample: audio.sample,
        next: audio.head_end,
        end: audio.end,
        // One that is all in memory is turned there.
        loop_points: audio.loop_points.filter(|(_, end)| *end > audio.head_end),
        until_release: region.loop_mode == LoopMode::Sustain,
        written: 0,
    })
}

impl SampleStreamer {
    /// Tops up every voice by one read at most. Returns the frames read.
    pub fn service(&mut self) -> usize {
        let mut total = 0;
        for i in 0..self.slots.len() {
            let frames = self.slots[i].wanted(&self.instrument);
            if frames == 0 {
                continue;
            }
            self.clock += 1;
            self.slots[i].used = self.clock;
            match self.open(i).and_then(|()| self.read(i, frames)) {
                Ok(()) => {
                    total += frames;
                    self.counts
                        .frames_read
                        .fetch_add(frames as u64, Ordering::Relaxed);
                }
                Err(_) => {
                    // Silent from here on.
                    self.slots[i].job = None;
                    self.slots[i].file = None;
                    self.counts.errors.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        total
    }

    /// Reads until every voice has all it can hold.
    pub fn fill(&mut self) {
        while self.service() > 0 {}
    }

    pub fn open_files(&self) -> usize {
        self.slots.iter().filter(|s| s.file.is_some()).count()
    }

    fn close_oldest(&mut self) -> bool {
        let open = self.slots.iter_mut().filter(|s| s.file.is_some());
        match open.min_by_key(|s| s.used) {
            Some(slot) => {
                slot.file = None;
                true
            }
            None => false,
        }
    }

    /// Opens voice `i`'s file if it is closed, and makes room for it.
    fn open(&mut self, i: usize) -> io::Result<()> {
        let Some(job) = &self.slots[i].job else {
            return Ok(());
        };
        if self.slots[i].file.is_some() {
            return Ok(());
        }
        let instrument = Arc::clone(&self.instrument);
        let sample = &instrument.samples[job.sample];
        while self.open_files() >= self.max_open_files {
            self.close_oldest();
        }
        let file = loop {
            match File::open(&sample.path) {
                Err(e) if out_of_descriptors(&e) && self.close_oldest() => {}
                file => break file?,
            }
        };
        if FileIdentity::of(&file.metadata()?) != sample.identity {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the file has changed since it was loaded",
            ));
        }
        self.slots[i].file = Some(file);
        self.counts
            .most_open
            .fetch_max(self.open_files(), Ordering::Relaxed);
        Ok(())
    }

    /// Reads and queues `frames`, for which there is room, turning at the end
    /// of a loop.
    fn read(&mut self, i: usize, frames: usize) -> io::Result<()> {
        let slot = &mut self.slots[i];
        let (Some(job), Some(file)) = (&mut slot.job, &mut slot.file) else {
            return Ok(());
        };
        let info = &self.instrument.samples[job.sample].info;
        // After the ring was found to have room: a voice that has read so far
        // that the loop has to be left has also said so.
        let word = slot.shared.leaves.load(Ordering::Acquire);
        let leaves = (job.until_release
            && word != 0
            && word >> FRAME_BITS == u64::from(slot.generation as u16))
        .then_some(word & ((1 << FRAME_BITS) - 1));

        let out = &mut self.samples[..frames * info.channels];
        let mut filled = 0;
        while filled < frames {
            if let Some((first, end)) = job.loop_points.filter(|l| l.1 == job.next) {
                if leaves.is_some_and(|frame| job.written >= frame) {
                    job.loop_points = None;
                } else {
                    debug_assert!(end > first);
                    job.next = first;
                }
            }
            let end = job.loop_points.map_or(job.end, |l| l.1);
            if job.next >= end {
                break;
            }
            let n = (frames - filled).min((end - job.next) as usize);
            let part = &mut out[filled * info.channels..(filled + n) * info.channels];
            info.read(file, job.next, part, &mut self.bytes)?;
            filled += n;
            job.next += n as u64;
            job.written += n as u64;
        }
        let queued = slot.ring.write(&out[..filled * info.channels]);
        debug_assert_eq!(queued, filled * info.channels);
        slot.written += queued as u64;
        if job.loop_points.is_none() && job.next >= job.end {
            slot.job = None;
            slot.file = None;
        }
        Ok(())
    }

    /// Moves the streamer to a thread of its own.
    pub fn spawn(self) -> io::Result<SampleThread> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("tonewood-samples".to_string())
            .spawn(move || {
                let mut streamer = self;
                while !stopped.load(Ordering::Acquire) {
                    if streamer.service() == 0 {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            })?;
        Ok(SampleThread {
            stop,
            handle: Some(handle),
        })
    }
}

/// A [`SampleStreamer`] at work until this is dropped.
pub struct SampleThread {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for SampleThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
