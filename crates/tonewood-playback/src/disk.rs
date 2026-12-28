//! The disk side: fills each source's ring from the playhead onwards. Never
//! runs on the audio thread.
//!
//! Files are opened when the writing position reaches a clip, which is a ring
//! ahead of the sound, and closed when it has passed. At most
//! [`Files::limit`] are open at once however many clips overlap; past that
//! the least recently used one is closed and reopened when next needed. The
//! same happens sooner if the process runs out of file descriptors.

use std::collections::{BTreeSet, HashSet};
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tonewood_dsp::decode_interleaved;
use tonewood_project::Id;

use crate::ring::{Cursor, Ring};
use crate::schedule::{AudioFile, Identity, Problem, ProblemKind, Schedule, ScheduledClip};

/// What the disk side shares with the player.
pub(crate) struct DiskShared {
    pub cursor: Arc<Cursor>,
    pub problems: Mutex<BTreeSet<Problem>>,
    pub peak_open: AtomicUsize,
}

/// `EMFILE` or `ENFILE`, which have these numbers on macOS and Linux.
fn out_of_descriptors(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(23 | 24))
}

struct Files {
    /// Most recently used last.
    open: Vec<(Arc<AudioFile>, File)>,
    limit: usize,
}

impl Files {
    /// The open file, checked to still be the one that was scheduled.
    fn get(&mut self, audio: &Arc<AudioFile>) -> Result<&File, ProblemKind> {
        let failed = |e: io::Error| match e.kind() {
            io::ErrorKind::NotFound => ProblemKind::Missing,
            _ => ProblemKind::Unreadable(e.to_string()),
        };
        // By identity too: after an edit the same path may be another file.
        let held = self.open.iter().position(|(a, _)| a == audio);
        let file = match held {
            Some(i) => self.open.remove(i).1,
            None => {
                // Closed first, so the limit holds while opening.
                if self.open.len() >= self.limit {
                    self.open.remove(0);
                }
                self.open_path(&audio.path).map_err(failed)?
            }
        };
        let now = Identity::of(&file.metadata().map_err(failed)?);
        if now != audio.identity {
            return Err(if now.length < audio.identity.length {
                ProblemKind::Short
            } else {
                ProblemKind::Changed
            });
        }
        self.open.push((Arc::clone(audio), file));
        Ok(&self.open[self.open.len() - 1].1)
    }

    /// Opens `path`, giving up files held here if the process has none left.
    fn open_path(&mut self, path: &Path) -> io::Result<File> {
        loop {
            match File::open(path) {
                Err(e) if out_of_descriptors(&e) && !self.open.is_empty() => {
                    self.open.remove(0);
                }
                other => return other,
            }
        }
    }

    fn close(&mut self, audio: &AudioFile) {
        self.open.retain(|(a, _)| a.path != audio.path);
    }
}

/// One source's writing position.
pub(crate) struct Producer {
    ring: Arc<Ring>,
    schedule: Arc<Schedule>,
    generation: u32,
    write: i64,
    /// Clips that failed since the last locate, not retried until the next.
    failed: HashSet<Id>,
}

impl Producer {
    /// The only producer of `ring`.
    pub fn ring(&self) -> &Arc<Ring> {
        &self.ring
    }

    pub fn new(ring: Arc<Ring>, schedule: Arc<Schedule>) -> Self {
        Self {
            ring,
            schedule,
            generation: 0,
            write: 0,
            failed: HashSet::new(),
        }
    }
}

/// Buffers for one chunk, shared by every source.
#[derive(Default)]
struct Scratch {
    sum: Vec<[f64; 2]>,
    frames: Vec<[f32; 2]>,
    bytes: Vec<u8>,
    samples: Vec<f32>,
}

/// Adds `clip`'s part of the chunk starting at `from` into `scratch.sum`.
fn add_clip(
    files: &mut Files,
    clip: &ScheduledClip,
    audio: &Arc<AudioFile>,
    from: i64,
    scratch: &mut Scratch,
) -> Result<(), ProblemKind> {
    let begin = clip.start.max(from);
    let end = clip.end().min(from + scratch.sum.len() as i64);
    let frames = (end - begin) as usize;
    let into = begin - clip.start;
    let frame_bytes = audio.channels * audio.bit_depth.bytes_per_sample();
    scratch.bytes.resize(frames * frame_bytes, 0);
    scratch.samples.resize(frames * audio.channels, 0.0);
    let at = audio.data_offset + (clip.offset + into as u64) * frame_bytes as u64;
    files
        .get(audio)?
        .read_exact_at(&mut scratch.bytes, at)
        .map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => ProblemKind::Short,
            _ => ProblemKind::Unreadable(e.to_string()),
        })?;
    decode_interleaved(&scratch.bytes, audio.bit_depth, &mut scratch.samples);
    // Mono feeds both sides; beyond two channels only the first two play.
    let right = usize::from(audio.channels > 1);
    let sum = &mut scratch.sum[(begin - from) as usize..][..frames];
    for (i, (out, frame)) in sum
        .iter_mut()
        .zip(scratch.samples.chunks_exact(audio.channels))
        .enumerate()
    {
        let gain = clip.gain_at(into + i as i64);
        out[0] += f64::from(frame[0]) * gain;
        out[1] += f64::from(frame[right]) * gain;
    }
    Ok(())
}

pub(crate) struct Disk {
    shared: Arc<DiskShared>,
    producers: Vec<Producer>,
    files: Files,
    scratch: Scratch,
    generation: u32,
}

impl Disk {
    pub fn new(shared: Arc<DiskShared>, open_limit: usize) -> Self {
        Self {
            shared,
            producers: Vec::new(),
            files: Files {
                open: Vec::new(),
                limit: open_limit.max(1),
            },
            scratch: Scratch::default(),
            generation: 0,
        }
    }

    pub fn add(&mut self, producer: Producer) {
        self.producers.push(producer);
    }

    /// Writes at most one chunk for each source. Returns frames written.
    pub fn service(&mut self) -> usize {
        // A ring nobody else holds is no longer played.
        self.producers.retain(|p| Arc::strong_count(&p.ring) > 1);
        let mut written = 0;
        for producer in &mut self.producers {
            // Read for each source, so that a locate takes effect at once.
            let (generation, position) = self.shared.cursor.load();
            if generation != self.generation {
                self.generation = generation;
                self.files.open.clear();
            }
            if generation != producer.generation {
                producer.generation = generation;
                producer.write = position;
                producer.failed.clear();
                // SAFETY: the one producer; nothing is written.
                unsafe { producer.ring.write(generation, position, &[]) };
            }
            // After an underrun, carry on from the playhead.
            producer.write = producer.write.max(position);
            let capacity = producer.ring.capacity();
            let chunk = (capacity / 8).max(1);
            // Whole chunks only, so that reads do not shrink to a block each.
            if position + capacity as i64 - producer.write < chunk as i64 {
                continue;
            }
            let from = producer.write;
            let to = from + chunk as i64;
            self.scratch.sum.clear();
            self.scratch.sum.resize(chunk, [0.0; 2]);
            for clip in producer.schedule.overlapping(from, to) {
                let Some(audio) = &clip.audio else {
                    continue;
                };
                if producer.failed.contains(&clip.id) {
                    continue;
                }
                if let Err(kind) = add_clip(&mut self.files, clip, audio, from, &mut self.scratch) {
                    producer.failed.insert(clip.id);
                    self.files.close(audio);
                    if let Ok(mut problems) = self.shared.problems.lock() {
                        problems.insert(Problem {
                            clip: clip.id,
                            file: audio.name.clone(),
                            kind,
                        });
                    }
                }
                self.shared
                    .peak_open
                    .fetch_max(self.files.open.len(), Ordering::Relaxed);
                if clip.end() <= to {
                    self.files.close(audio);
                }
            }
            self.scratch.frames.clear();
            self.scratch
                .frames
                .extend(self.scratch.sum.iter().map(|&[l, r]| [l as f32, r as f32]));
            // SAFETY: the one producer, from at or after the cursor read
            // above to less than a capacity past it.
            unsafe { producer.ring.write(generation, from, &self.scratch.frames) };
            producer.write = to;
            written += chunk;
        }
        written
    }

    /// Fills every ring.
    pub fn fill(&mut self) {
        while self.service() > 0 {}
    }
}
