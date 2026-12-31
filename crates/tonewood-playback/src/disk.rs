//! The disk side: fills each source's ring from the playhead onwards, with its
//! clips and what its instrument plays. Never runs on the audio thread.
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

use tonewood_dsp::{decode_interleaved, SampleRate};
use tonewood_project::Id;

use crate::looped::{place, Loop};
use crate::mix::fade_gain;
use crate::notes::NotePlayer;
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
    /// Made with the producer, as a sampler takes too long for the disk thread.
    instrument: Option<NotePlayer>,
    /// Whether it was sent elsewhere after it was first placed.
    located: bool,
}

impl Producer {
    /// The only producer of `ring`.
    pub fn ring(&self) -> &Arc<Ring> {
        &self.ring
    }

    pub fn new(ring: Arc<Ring>, schedule: Arc<Schedule>) -> Self {
        Self {
            ring,
            instrument: schedule.notes.as_ref().map(NotePlayer::new),
            schedule,
            generation: 0,
            write: 0,
            failed: HashSet::new(),
            located: false,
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
    /// One side of what is converted to another rate.
    side: Vec<f32>,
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
    if end <= begin {
        // So short that it falls between two frames at this rate.
        return Ok(());
    }
    // From which frame of the take on, and how many.
    let (first, frames) = match clip.converter {
        None => (clip.place(begin).0, (end - begin) as usize),
        Some(c) => {
            let first = clip.place(begin).0 + 1 - c.reach() as i64;
            let last = clip.place(end - 1).0 + c.reach() as i64;
            (first, (last + 1 - first) as usize)
        }
    };
    // A converter also hears what lies beside the clip; there is nothing before
    // the recording and after it.
    let before = (-first).clamp(0, frames as i64) as usize;
    let there = match clip.converter {
        None => frames,
        Some(_) => (audio.frames as i64 - first).clamp(before as i64, frames as i64) as usize,
    } - before;
    let frame_bytes = audio.channels * audio.bit_depth.bytes_per_sample();
    scratch.bytes.resize(there * frame_bytes, 0);
    scratch.samples.resize(there * audio.channels, 0.0);
    let at = audio.data_offset + (first + before as i64) as u64 * frame_bytes as u64;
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
    let sum = &mut scratch.sum[(begin - from) as usize..][..(end - begin) as usize];
    let read = scratch.samples.chunks_exact(audio.channels);
    let Some(converter) = clip.converter else {
        for ((at, out), frame) in (begin..).zip(sum).zip(read) {
            let gain = clip.gain_at(at);
            out[0] += f64::from(frame[0]) * gain;
            out[1] += f64::from(frame[right]) * gain;
        }
        return Ok(());
    };
    for channel in 0..=right {
        scratch.side.clear();
        scratch.side.resize(before, 0.0);
        scratch.side.extend(read.clone().map(|frame| {
            let x = frame[channel];
            if x.is_finite() {
                x
            } else {
                0.0
            }
        }));
        scratch.side.resize(frames, 0.0);
        for (at, out) in (begin..).zip(sum.iter_mut()) {
            let (frame, place) = clip.place(at);
            let around = (frame + 1 - converter.reach() as i64 - first) as usize;
            let x = converter.sample(place, &scratch.side[around..]);
            let x = f64::from(x) * clip.gain_at(at);
            out[channel] += x;
            if right == 0 {
                out[1] += x;
            }
        }
    }
    Ok(())
}

pub(crate) struct Disk {
    shared: Arc<DiskShared>,
    producers: Vec<Producer>,
    files: Files,
    scratch: Scratch,
    generation: u32,
    reach: Reach,
    looped: Option<Loop>,
    /// Length of the fades where a loop cuts into a sound.
    edge: i64,
}

/// How many frames back a phrase of notes may have begun to be played from its
/// start when playing starts inside it. Nothing is heard until then.
#[derive(Clone, Copy)]
struct Reach {
    /// After an edit, while the old sound plays on. Beyond this the new sound
    /// may not go on where the old one was.
    edit: i64,
    /// After a locate, which has to be quick.
    locate: i64,
}

/// The same for live playback, in seconds. Instruments play some 50 times as
/// fast as they sound.
const LIVE_EDIT_SECS: f64 = 60.0;
const LIVE_LOCATE_SECS: f64 = 10.0;

/// Short, so that a first beat stays sharp.
const EDGE_SECS: f64 = 0.002;

/// Whether the source has a sound that begins before `frame` and goes on after.
fn sounds_across(schedule: &Schedule, frame: i64) -> bool {
    schedule
        .overlapping(frame - 1, frame + 1)
        .any(|c| c.start < frame && c.end() > frame)
        || schedule
            .notes
            .as_ref()
            .is_some_and(|n| n.sounds_across(frame))
}

/// Fades what a loop cuts off at its end, and what it comes into the middle of
/// at its start. The frames are the song's from `frame` on, in a pass after the
/// first if `again`.
fn soften(
    schedule: &Schedule,
    looped: Loop,
    edge: i64,
    frame: i64,
    again: bool,
    sum: &mut [[f64; 2]],
) {
    let last = frame + sum.len() as i64;
    let cut = last > looped.to() - edge && sounds_across(schedule, looped.to());
    let joined = again && frame < looped.from() + edge && sounds_across(schedule, looped.from());
    if !cut && !joined {
        return;
    }
    for (at, sides) in (frame..).zip(sum) {
        let left = if cut { looped.to() - at } else { edge };
        let into = if joined { at - looped.from() } else { edge };
        let near = left.min(into);
        if near < edge {
            let gain = fade_gain(near as f64 / edge as f64);
            *sides = sides.map(|x| x * gain);
        }
    }
}

impl Disk {
    pub fn new(
        shared: Arc<DiskShared>,
        open_limit: usize,
        looped: Option<Loop>,
        rate: SampleRate,
    ) -> Self {
        Self {
            shared,
            producers: Vec::new(),
            files: Files {
                open: Vec::new(),
                limit: open_limit.max(1),
            },
            scratch: Scratch::default(),
            generation: 0,
            reach: Reach {
                edit: i64::MAX,
                locate: i64::MAX,
            },
            looped,
            edge: (EDGE_SECS * rate.as_f64()) as i64,
        }
    }

    /// From now on someone waits for the sound.
    pub fn go_live(&mut self, rate: SampleRate) {
        let frames = |secs: f64| (secs * rate.as_f64()) as i64;
        self.reach = Reach {
            edit: frames(LIVE_EDIT_SECS),
            locate: frames(LIVE_LOCATE_SECS),
        };
    }

    pub fn add(&mut self, producer: Producer) {
        self.producers.push(producer);
    }

    /// Writes at most one chunk for each source, or plays as much unheard where
    /// an instrument has to catch up. Returns the frames of both.
    pub fn service(&mut self) -> usize {
        // A ring nobody else holds is no longer played.
        self.producers.retain(|p| Arc::strong_count(&p.ring) > 1);
        let mut written = 0;
        let looped = self.looped;
        for producer in &mut self.producers {
            // Read for each source, so that a locate takes effect at once.
            let (generation, position) = self.shared.cursor.load();
            if generation != self.generation {
                self.generation = generation;
                self.files.open.clear();
            }
            if generation != producer.generation {
                producer.located = producer.generation != 0;
                producer.generation = generation;
                producer.write = position;
                producer.failed.clear();
                if let Some(instrument) = &mut producer.instrument {
                    instrument.jump();
                }
                // SAFETY: the one producer; nothing is written.
                unsafe { producer.ring.write(generation, position, &[]) };
            }
            // After an underrun, carry on from the playhead.
            if producer.write < position {
                producer.write = position;
                // It may have missed the end of a loop.
                if let Some(instrument) = producer.instrument.as_mut().filter(|_| looped.is_some())
                {
                    instrument.jump();
                }
            }
            let capacity = producer.ring.capacity();
            let chunk = (capacity / 8).max(1);
            // Whole chunks only, so that reads do not shrink to a block each.
            if position + capacity as i64 - producer.write < chunk as i64 {
                continue;
            }
            let from = producer.write;
            // Up to the end of a loop at most.
            let (frame, run) = place(looped, from);
            let frames = (chunk as i64).min(run) as usize;
            let to = frame + frames as i64;
            if let Some(notes) = &producer.schedule.notes {
                let instrument = &mut producer.instrument;
                let instrument = instrument.get_or_insert_with(|| NotePlayer::new(notes));
                let reach = match producer.located || looped.is_some() {
                    true => self.reach.locate,
                    false => self.reach.edit,
                };
                if !instrument.catch_up(notes, frame, chunk, reach) {
                    written += chunk;
                    continue;
                }
            }
            self.scratch.sum.clear();
            self.scratch.sum.resize(frames, [0.0; 2]);
            for clip in producer.schedule.overlapping(frame, to) {
                let Some(audio) = &clip.audio else {
                    continue;
                };
                if producer.failed.contains(&clip.id) {
                    continue;
                }
                if let Err(kind) = add_clip(&mut self.files, clip, audio, frame, &mut self.scratch)
                {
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
            let schedule = &producer.schedule;
            if let Some((notes, instrument)) =
                schedule.notes.as_ref().zip(producer.instrument.as_mut())
            {
                instrument.add(notes, &mut self.scratch.sum);
                if frames as i64 == run {
                    instrument.jump();
                }
            }
            if let Some(looped) = looped {
                let again = from >= looped.to();
                soften(
                    schedule,
                    looped,
                    self.edge,
                    frame,
                    again,
                    &mut self.scratch.sum,
                );
            }
            self.scratch.frames.clear();
            self.scratch
                .frames
                .extend(self.scratch.sum.iter().map(|&[l, r]| [l as f32, r as f32]));
            // SAFETY: the one producer, from at or after the cursor read
            // above to less than a capacity past it.
            unsafe { producer.ring.write(generation, from, &self.scratch.frames) };
            producer.write = from + frames as i64;
            written += frames;
        }
        written
    }

    /// Fills every ring.
    pub fn fill(&mut self) {
        while self.service() > 0 {}
    }
}
