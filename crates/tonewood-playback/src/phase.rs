//! Whether the lanes of a part that recorded one performance add up (Spec
//! Section 1.1): two microphones, or a DI and its amp. Reads the disk: never
//! call it on the audio thread, nor on one that draws.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

use tonewood_dsp::{decode_interleaved, PhaseMeter, PhaseReport, PhaseVerdict};
use tonewood_project::model::MAX_LANE_SHIFT;
use tonewood_project::{Id, Op, Song};

use crate::schedule::{
    schedule, AudioFile, PlaybackError, Problem, ProblemKind, Schedule, ScheduledClip,
};

/// Windows looked at for each pair of takes, spread over all they share. It is
/// some two minutes of sound, and keeps a kit of ten microphones to seconds.
const MOST_WINDOWS: i64 = 400;

/// Two takes that play at the same time, in two lanes of one part.
#[derive(Debug, Clone, PartialEq)]
pub struct PhasePair {
    pub part: Id,
    /// In the order of the part.
    pub lanes: [Id; 2],
    /// One of each lane.
    pub takes: [Id; 2],
    /// The first frame of the song that has both.
    pub from: i64,
    /// The second against the first. `None` if there is too little of both.
    pub report: Option<PhaseReport>,
}

impl PhasePair {
    /// What puts it right: the second lane turned over, moved, or both. Empty
    /// if there is nothing to do, or it is too far to move.
    ///
    /// It goes for all of the lane, so where its takes disagree it helps some
    /// and harms others.
    pub fn remedy(&self, song: &Song) -> Vec<Op> {
        let id = self.lanes[1];
        let mut lanes = song.parts.iter().flat_map(|p| &p.lanes);
        let (Some(report), Some(lane)) = (self.report, lanes.find(|l| l.id == id)) else {
            return Vec::new();
        };
        let turn = Op::SetLaneTurnedOver {
            lane: id,
            turned_over: !lane.turned_over,
        };
        let frames = lane.shift_frames - report.late.round() as i32;
        let line_up = Op::SetLaneShift { lane: id, frames };
        let near = frames.abs() <= MAX_LANE_SHIFT;
        match report.verdict() {
            PhaseVerdict::TurnOver => vec![turn],
            PhaseVerdict::LineUp if near => vec![line_up],
            PhaseVerdict::TurnOverAndLineUp if near => vec![turn, line_up],
            _ => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PhaseCheck {
    /// In the order of the song's parts and lanes, then in that of time.
    pub pairs: Vec<PhasePair>,
    /// Audio that could not be looked at.
    pub problems: BTreeSet<Problem>,
}

/// Compares the takes of every two lanes of a part that play at the same time.
/// The voices of a vocal stack are left out, as they are meant to differ.
///
/// It is the recordings that are compared, where the song puts them, with their
/// lanes turned over and shifted as they are, but without clip gains, fades, effects, blends and pans. A stereo take counts as the sum
/// of its sides. Two takes that meet more than once, as after a split, are one
/// pair, unless one was moved against the other in between.
pub fn phase_check(bundle: &Path, song: &Song) -> Result<PhaseCheck, PlaybackError> {
    let song_schedule = schedule(bundle, song, None)?;
    let mut sources = song_schedule.sources.iter();
    if sources.any(|(_, s)| s.clips.iter().any(|c| c.converter.is_some())) {
        return Err(PlaybackError::Rate(
            "recordings at different sample rates cannot be compared".into(),
        ));
    }
    let mut check = PhaseCheck {
        pairs: Vec::new(),
        problems: song_schedule.problems,
    };
    let takes: BTreeMap<&str, Id> = song.takes.iter().map(|t| (&*t.file, t.id)).collect();
    for part in &song.parts {
        let source = |lane: Id| {
            let mut sources = song_schedule.sources.iter();
            let found = sources.find(|(key, _)| key.part == part.id && key.lane == Some(lane));
            found.map(|(_, schedule)| (lane, schedule))
        };
        let lanes = part.lanes.iter().filter(|l| l.voice.is_none());
        let lanes: Vec<(Id, &Schedule)> = lanes.filter_map(|l| source(l.id)).collect();
        for (i, a) in lanes.iter().enumerate() {
            for b in &lanes[i + 1..] {
                for meeting in meetings(a.1, b.1) {
                    let clips = meeting.clips;
                    let mut meter = PhaseMeter::new(song_schedule.rate);
                    let report = match compare(&mut meter, &meeting) {
                        Ok(()) => meter.report(),
                        Err((side, kind)) => {
                            check.problems.insert(Problem {
                                clip: clips[side].id,
                                file: clips[side].file.clone(),
                                kind,
                            });
                            continue;
                        }
                    };
                    let Some(takes) = both(clips.map(|c| takes.get(&*c.file).copied())) else {
                        continue;
                    };
                    check.pairs.push(PhasePair {
                        part: part.id,
                        lanes: [a.0, b.0],
                        takes,
                        from: meeting.stretches[0][0],
                        report,
                    });
                }
            }
        }
    }
    Ok(check)
}

fn both<T>([a, b]: [Option<T>; 2]) -> Option<[T; 2]> {
    Some([a?, b?])
}

/// Two takes lying one way against each other.
struct Meeting<'a> {
    /// The first of each that meet.
    clips: [&'a ScheduledClip; 2],
    /// Where both play, in frames of the song.
    stretches: Vec<[i64; 2]>,
}

/// The frame of the song where the clip's take would begin.
fn origin(clip: &ScheduledClip) -> i64 {
    clip.take_start - clip.offset as i64
}

fn meetings<'a>(a: &'a Schedule, b: &'a Schedule) -> Vec<Meeting<'a>> {
    let mut found: BTreeMap<(&str, &str, i64), Meeting> = BTreeMap::new();
    for a in a.clips.iter().filter(|c| c.audio.is_some()) {
        let with = b.overlapping(a.start, a.end());
        for b in with.filter(|c| c.audio.is_some()) {
            let key = (&*a.file, &*b.file, origin(a) - origin(b));
            let meeting = found.entry(key).or_insert(Meeting {
                clips: [a, b],
                stretches: Vec::new(),
            });
            let stretch = [a.start.max(b.start), a.end().min(b.end())];
            meeting.stretches.push(stretch);
        }
    }
    let mut found: Vec<Meeting> = found.into_values().collect();
    found.sort_by_key(|m| m.stretches[0][0]);
    found
}

/// Which of the two could not be read, and why.
type Failed = (usize, ProblemKind);

fn compare(meter: &mut PhaseMeter, meeting: &Meeting) -> Result<(), Failed> {
    let Some(audio) = both(meeting.clips.map(|c| c.audio.as_deref())) else {
        return Ok(());
    };
    let size = meter.window();
    let hop = size as i64 / 2;
    // Whole windows only.
    let windows = |[from, to]: [i64; 2]| ((to - from - size as i64) / hop + 1).max(0);
    let total: i64 = meeting.stretches.iter().map(|&s| windows(s)).sum();
    let every = (total + MOST_WINDOWS - 1) / MOST_WINDOWS;
    if total == 0 {
        return Ok(());
    }
    let open = |side: usize| Reader::open(audio[side], size).map_err(|e| (side, failed(e)));
    let mut readers = [open(0)?, open(1)?];
    for (reader, clip) in readers.iter_mut().zip(meeting.clips) {
        // The lane is turned over.
        reader.gain = if clip.gain < 0.0 { -0.5 } else { 0.5 };
    }
    // Whatever of the clip is heard, it is the same take at the same place.
    let origins = meeting.clips.map(origin);
    let starts = meeting
        .stretches
        .iter()
        .flat_map(|&s| (0..windows(s)).map(move |n| s[0] + n * hop));
    for start in starts.step_by(every as usize) {
        for (side, reader) in readers.iter_mut().enumerate() {
            let at = (start - origins[side]) as u64;
            reader.read(at).map_err(|e| (side, failed(e)))?;
        }
        meter.add(&readers[0].mono, &readers[1].mono);
    }
    Ok(())
}

fn failed(e: io::Error) -> ProblemKind {
    match e.kind() {
        io::ErrorKind::NotFound => ProblemKind::Missing,
        io::ErrorKind::UnexpectedEof => ProblemKind::Short,
        _ => ProblemKind::Unreadable(e.to_string()),
    }
}

struct Reader<'a> {
    audio: &'a AudioFile,
    file: File,
    bytes: Vec<u8>,
    samples: Vec<f32>,
    mono: Vec<f32>,
    /// Of each side in `mono`.
    gain: f32,
}

impl<'a> Reader<'a> {
    fn open(audio: &'a AudioFile, frames: usize) -> io::Result<Self> {
        let samples = frames * audio.channels;
        Ok(Self {
            audio,
            file: File::open(&audio.path)?,
            bytes: vec![0; samples * audio.bit_depth.bytes_per_sample()],
            samples: vec![0.0; samples],
            mono: vec![0.0; frames],
            gain: 0.5,
        })
    }

    /// Fills `mono` from this frame of the take on.
    fn read(&mut self, at: u64) -> io::Result<()> {
        let frame_bytes = self.bytes.len() / self.mono.len();
        let at = self.audio.data_offset + at * frame_bytes as u64;
        self.file.read_exact_at(&mut self.bytes, at)?;
        decode_interleaved(&self.bytes, self.audio.bit_depth, &mut self.samples);
        // Of more than two channels the first two play.
        let right = usize::from(self.audio.channels > 1);
        let frames = self.samples.chunks_exact(self.audio.channels);
        for (mono, frame) in self.mono.iter_mut().zip(frames) {
            *mono = self.gain * (frame[0] + frame[right]);
        }
        Ok(())
    }
}
