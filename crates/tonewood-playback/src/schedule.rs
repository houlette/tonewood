//! What a song plays: each source's clips placed in frames, checked against
//! the audio pool. Built off the audio thread, and again after an edit.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tonewood_dsp::{read_bwf_layout, SampleRate, StudioRoom, WavBitDepth};
use tonewood_kernel::GraphError;
use tonewood_project::model::{Clip, Take};
use tonewood_project::{Id, Song, Timeline};

use crate::mix::{fade_gain, gain_from_centi_db};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackError {
    /// The arrangement's timeline could not be built.
    Timeline(String),
    /// Takes not at the playback rate, described for the musician.
    Rate(String),
    Graph(GraphError),
}

impl fmt::Display for PlaybackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeline(e) | Self::Rate(e) => f.write_str(e),
            Self::Graph(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PlaybackError {}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProblemKind {
    Missing,
    Unreadable(String),
    /// Fewer frames than the song recorded for the take.
    Short,
    /// No longer the file that was opened, or not the format of the take.
    Changed,
}

impl fmt::Display for ProblemKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("is missing"),
            Self::Unreadable(why) => write!(f, "cannot be read ({why})"),
            Self::Short => f.write_str("is shorter than its take"),
            Self::Changed => f.write_str("has changed"),
        }
    }
}

/// Audio a clip should have played and could not; the clip is silent.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Problem {
    pub clip: Id,
    /// The take's file, `Audio/<name>`.
    pub file: String,
    pub kind: ProblemKind,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}; clip {} is silent",
            self.file, self.kind, self.clip
        )
    }
}

/// Tells one file from another, or from itself rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Identity {
    device: u64,
    inode: u64,
    pub length: u64,
    modified: (i64, i64),
}

impl Identity {
    pub fn of(m: &Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            length: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
        }
    }
}

/// A take's file as it was found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AudioFile {
    pub path: PathBuf,
    pub name: String,
    pub identity: Identity,
    pub data_offset: u64,
    pub channels: usize,
    pub bit_depth: WavBitDepth,
}

/// A clip in frames.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ScheduledClip {
    pub id: Id,
    pub file: String,
    pub start: i64,
    pub length: i64,
    /// Where in the take the clip starts.
    pub offset: u64,
    pub fade_in: i64,
    pub fade_out: i64,
    pub gain: f32,
    /// `None` if the take's file cannot be played.
    pub audio: Option<Arc<AudioFile>>,
}

impl ScheduledClip {
    pub fn end(&self) -> i64 {
        self.start + self.length
    }

    /// Clip gain and fades at `at` frames into the clip.
    pub fn gain_at(&self, at: i64) -> f64 {
        let mut gain = f64::from(self.gain);
        if at < self.fade_in {
            gain *= fade_gain(at as f64 / self.fade_in as f64);
        }
        let left = self.length - at;
        if left < self.fade_out {
            gain *= fade_gain(left as f64 / self.fade_out as f64);
        }
        gain
    }
}

/// One source's clips in timeline order.
#[derive(Debug, PartialEq)]
pub(crate) struct Schedule {
    pub clips: Vec<ScheduledClip>,
    /// The latest end among the clips up to each one, to find where to start
    /// looking when clips overlap.
    latest_end: Vec<i64>,
}

impl Schedule {
    pub fn new(mut clips: Vec<ScheduledClip>) -> Self {
        clips.sort_by_key(|c| (c.start, c.id));
        let latest_end = clips
            .iter()
            .scan(i64::MIN, |latest, c| {
                *latest = (*latest).max(c.end());
                Some(*latest)
            })
            .collect();
        Self { clips, latest_end }
    }

    /// Where the last clip ends.
    pub fn end(&self) -> Option<i64> {
        self.latest_end.last().copied()
    }

    /// The clips sounding in `from..to`, in timeline order.
    pub fn overlapping(&self, from: i64, to: i64) -> impl Iterator<Item = &ScheduledClip> {
        let first = self.latest_end.partition_point(|&end| end <= from);
        self.clips[first..]
            .iter()
            .take_while(move |c| c.start < to)
            .filter(move |c| c.end() > from)
    }
}

/// A source: a lane, or (without one) the part's clips that have no lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SourceKey {
    pub part: Id,
    pub lane: Option<Id>,
}

pub(crate) struct SongSchedule {
    pub rate: SampleRate,
    /// Parts in song order, each part's sources together.
    pub sources: Vec<(SourceKey, Schedule)>,
    /// The earlier of frame 0 and the first clip.
    pub start: i64,
    /// The later of the arrangement's end and the last clip's end.
    pub end: i64,
    pub problems: BTreeSet<Problem>,
    /// What the song asks for that playback does not do, in plain words.
    pub notes: Vec<String>,
}

fn check_file(bundle: &Path, take: &Take) -> Result<AudioFile, ProblemKind> {
    let path = bundle.join(&take.file);
    let failed = |e: io::Error| match e.kind() {
        io::ErrorKind::NotFound => ProblemKind::Missing,
        _ => ProblemKind::Unreadable(e.to_string()),
    };
    let found = fs::symlink_metadata(&path).map_err(failed)?;
    // The pool holds plain files; a pipe or a link is not followed.
    if !found.is_file() {
        return Err(ProblemKind::Unreadable("not a regular file".into()));
    }
    let layout = read_bwf_layout(&path).map_err(|e| ProblemKind::Unreadable(e.to_string()))?;
    if layout.spec.sample_rate.as_hz() != take.sample_rate || layout.spec.channels != take.channels
    {
        return Err(ProblemKind::Changed);
    }
    if layout.frames < take.frames {
        return Err(ProblemKind::Short);
    }
    Ok(AudioFile {
        path,
        name: take.file.clone(),
        identity: Identity::of(&found),
        data_offset: layout.data_offset,
        channels: usize::from(layout.spec.channels),
        bit_depth: layout.spec.bit_depth,
    })
}

/// The rate to play at: the one asked for, else the takes' own, else 48 kHz.
/// There is no resampling, so every take must be at it.
fn playback_rate(takes: &[&Take], asked: Option<SampleRate>) -> Result<SampleRate, PlaybackError> {
    let hz = asked
        .map(SampleRate::as_hz)
        .or_else(|| takes.first().map(|t| t.sample_rate))
        .unwrap_or(48_000);
    let rate = SampleRate::try_from_hz(hz).ok();
    let others: Vec<String> = takes
        .iter()
        .filter(|t| rate.is_none() || t.sample_rate != hz)
        .map(|t| format!("{:?} ({} Hz)", t.name, t.sample_rate))
        .collect();
    match rate {
        Some(rate) if others.is_empty() => Ok(rate),
        Some(_) => Err(PlaybackError::Rate(format!(
            "cannot play at {hz} Hz: Tonewood does not resample yet, and these takes are at \
             another rate: {}",
            others.join(", ")
        ))),
        None => Err(PlaybackError::Rate(format!(
            "cannot play at {hz} Hz, which is not a supported rate: {}",
            others.join(", ")
        ))),
    }
}

/// Stored settings that change the sound and are not evaluated yet.
fn unevaluated(song: &Song) -> Vec<String> {
    let arrangement = song.header.active_arrangement;
    let mut notes = Vec::new();
    if let Err(room) = song.studio_room() {
        notes.push(format!(
            "this version has no studio room {room:?}; {} is used instead",
            StudioRoom::default().title()
        ));
    }
    for part in &song.parts {
        for band in part.make_room.iter().filter_map(|m| m.known_band().err()) {
            notes.push(format!(
                "{:?} makes room in a band this version does not have, {band:?}; it is not applied",
                part.name
            ));
        }
    }
    let count = |n: usize, what: &str| (n > 0).then(|| format!("{n} {what} not applied"));
    notes.extend(count(
        song.snapshot_assignments
            .iter()
            .filter(|x| x.arrangement == arrangement)
            .count(),
        "section mix snapshot(s)",
    ));
    notes.extend(count(
        song.adjustments
            .iter()
            .filter(|x| x.arrangement == arrangement)
            .count(),
        "section adjustment(s)",
    ));
    notes.extend(count(
        song.curves
            .iter()
            .filter(|x| x.arrangement == arrangement)
            .count(),
        "automation curve(s)",
    ));
    if song
        .arrangement(arrangement)
        .is_some_and(|a| a.fade_out.is_some())
    {
        notes.push("the song fade-out is not applied".into());
    }
    notes
}

/// The schedule of the active arrangement of a valid song in `bundle`.
pub(crate) fn schedule(
    bundle: &Path,
    song: &Song,
    asked: Option<SampleRate>,
) -> Result<SongSchedule, PlaybackError> {
    let arrangement = song.header.active_arrangement;
    // Which clips play, and where, does not depend on the rate.
    let at_any_rate =
        Timeline::new(song, arrangement, SampleRate::Hz48000).map_err(PlaybackError::Timeline)?;
    let playing: Vec<(&Clip, i64)> = song
        .clips
        .iter()
        .filter_map(|c| Some((c, at_any_rate.tick_of(&c.at)?)))
        .collect();
    let used: BTreeSet<Id> = playing.iter().map(|(c, _)| c.take).collect();
    let takes: Vec<&Take> = song.takes.iter().filter(|t| used.contains(&t.id)).collect();
    let rate = playback_rate(&takes, asked)?;
    let timeline = Timeline::new(song, arrangement, rate).map_err(PlaybackError::Timeline)?;
    let map = timeline.map();

    let files: BTreeMap<Id, (&Take, Result<Arc<AudioFile>, ProblemKind>)> = takes
        .iter()
        .map(|&t| (t.id, (t, check_file(bundle, t).map(Arc::new))))
        .collect();
    let mut problems = BTreeSet::new();
    let mut clips: BTreeMap<SourceKey, Vec<ScheduledClip>> = BTreeMap::new();
    let mut start = 0;
    let mut end = map.sample_of(timeline.end_tick());
    for (clip, tick) in playing {
        let Some((take, file)) = files.get(&clip.take) else {
            continue;
        };
        let audio = match file {
            Ok(audio) => Some(Arc::clone(audio)),
            Err(kind) => {
                problems.insert(Problem {
                    clip: clip.id,
                    file: take.file.clone(),
                    kind: kind.clone(),
                });
                None
            }
        };
        let scheduled = ScheduledClip {
            id: clip.id,
            file: take.file.clone(),
            start: map.sample_of(tick),
            length: clip.length_frames as i64,
            offset: clip.source_offset_frames,
            fade_in: clip.fade_in_frames as i64,
            fade_out: clip.fade_out_frames as i64,
            gain: gain_from_centi_db(clip.gain_centi_db),
            audio,
        };
        start = start.min(scheduled.start);
        end = end.max(scheduled.end());
        let key = SourceKey {
            part: clip.part,
            lane: clip.lane,
        };
        clips.entry(key).or_default().push(scheduled);
    }

    let mut sources = Vec::with_capacity(clips.len());
    for part in &song.parts {
        let keys = std::iter::once(None).chain(part.lanes.iter().map(|l| Some(l.id)));
        for lane in keys {
            let key = SourceKey {
                part: part.id,
                lane,
            };
            if let Some(clips) = clips.remove(&key) {
                sources.push((key, Schedule::new(clips)));
            }
        }
    }

    let mut notes = unevaluated(song);
    notes.extend(takes.iter().filter(|t| t.channels > 2).map(|t| {
        format!(
            "take {:?} has {} channels; only the first two are played",
            t.name, t.channels
        )
    }));
    Ok(SongSchedule {
        rate,
        sources,
        start,
        end,
        problems,
        notes,
    })
}
