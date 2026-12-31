//! What a song plays: each source's clips placed in frames, checked against
//! the audio pool. Built off the audio thread, and again after an edit.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tonewood_dsp::{read_bwf_layout, RateConverter, SampleRate, StudioRoom, WavBitDepth};
use tonewood_kernel::GraphError;
use tonewood_project::instruments::Sound;
use tonewood_project::model::{Clip, Instrument, Lane, NoteClip, Take};
use tonewood_project::{Id, Song, Timeline};

use crate::automation;
use crate::effects;
use crate::library::{self, Library, Place};
use crate::mix::{fade_gain, gain_from_centi_db};
use crate::notes::{self, NoteTrack};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackError {
    /// The arrangement's timeline could not be built.
    Timeline(String),
    /// Takes at a rate that cannot be played, or not together, described for the
    /// musician.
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
    /// A sample library, with why it cannot be played.
    Library(String),
}

impl fmt::Display for ProblemKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("is missing"),
            Self::Unreadable(why) => write!(f, "cannot be read ({why})"),
            Self::Short => f.write_str("is shorter than its take"),
            Self::Changed => f.write_str("has changed"),
            Self::Library(why) => write!(f, "cannot be played ({why})"),
        }
    }
}

/// Audio a clip should have played and could not; the clip is silent. Or a
/// sample library that an instrument should have played; its notes are silent.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Problem {
    /// For a sample library, the part or lane that has the instrument.
    pub clip: Id,
    /// The take's file, `Audio/<name>`, or where the library should be.
    pub file: String,
    pub kind: ProblemKind,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let ProblemKind::Library(_) = self.kind {
            return write!(
                f,
                "the samples in {} {}; the notes of {} are silent",
                self.file, self.kind, self.clip
            );
        }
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
    pub frames: u64,
    pub channels: usize,
    pub bit_depth: WavBitDepth,
}

/// A clip in frames. What is said to be in the take's own are at its rate, from
/// the start of the song at that rate, so that what lies end to end there does
/// so at any other rate too.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ScheduledClip {
    pub id: Id,
    pub file: String,
    /// The first frame of the song that has it, and how many do.
    pub start: i64,
    pub length: i64,
    /// `None` if the take is at the rate of the song.
    pub converter: Option<&'static RateConverter>,
    /// In the take's own frames, like all that follow.
    pub take_start: i64,
    pub take_length: i64,
    /// Where in the take the clip starts.
    pub offset: u64,
    pub fade_in: i64,
    pub fade_out: i64,
    /// Negative in a lane that is turned over.
    pub gain: f32,
    /// `None` if the take's file cannot be played.
    pub audio: Option<Arc<AudioFile>>,
}

impl ScheduledClip {
    pub fn end(&self) -> i64 {
        self.start + self.length
    }

    /// Which frame of the take plays at `frame` of the song, or the last one
    /// before that, and how many places of the converter it is past it.
    pub fn place(&self, frame: i64) -> (i64, usize) {
        let (at, place) = self.converter.map_or((frame, 0), |c| c.place(frame));
        (at - self.take_start + self.offset as i64, place)
    }

    /// Clip gain and fades at `frame` of the song.
    pub fn gain_at(&self, frame: i64) -> f64 {
        let (at, place) = self.place(frame);
        let part = self
            .converter
            .map_or(0.0, |c| place as f64 / c.places() as f64);
        let at = (at - self.offset as i64) as f64 + part;
        let (fade_in, fade_out) = (self.fade_in as f64, self.fade_out as f64);
        let mut gain = f64::from(self.gain);
        if at < fade_in {
            gain *= fade_gain(at / fade_in);
        }
        let left = self.take_length as f64 - at;
        if left < fade_out {
            gain *= fade_gain(left / fade_out);
        }
        gain
    }
}

/// One source's clips in timeline order, and its notes.
#[derive(Debug, PartialEq)]
pub(crate) struct Schedule {
    pub clips: Vec<ScheduledClip>,
    /// The latest end among the clips up to each one, to find where to start
    /// looking when clips overlap.
    latest_end: Vec<i64>,
    pub notes: Option<NoteTrack>,
}

impl Schedule {
    pub fn new(mut clips: Vec<ScheduledClip>, notes: Option<NoteTrack>) -> Self {
        clips.sort_by_key(|c| (c.start, c.id));
        let latest_end = clips
            .iter()
            .scan(i64::MIN, |latest, c| {
                *latest = (*latest).max(c.end());
                Some(*latest)
            })
            .collect();
        Self {
            clips,
            latest_end,
            notes,
        }
    }

    /// Where the last clip ends, or the last note has died away.
    pub fn end(&self) -> Option<i64> {
        let notes = self.notes.as_ref().map(NoteTrack::end);
        self.latest_end.last().copied().max(notes)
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

/// A source: a lane, or (without one) the part's clips and notes that have no
/// lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SourceKey {
    pub part: Id,
    pub lane: Option<Id>,
}

pub(crate) struct SongSchedule {
    pub rate: SampleRate,
    /// Parts in song order, each part's sources together.
    pub sources: Vec<(SourceKey, Schedule)>,
    /// The earlier of frame 0 and the first clip or note.
    pub start: i64,
    /// The later of the arrangement's end and that of the last source.
    pub end: i64,
    pub problems: BTreeSet<Problem>,
    /// What the song asks for that playback does not do, in plain words.
    pub notes: Vec<String>,
    /// Every one that an instrument of the song has, with notes or without, so
    /// that they stay in memory for playing live.
    pub libraries: Vec<Library>,
}

/// Where the samples of `instrument` are, if it is a sampler that has any.
pub(crate) fn library_place(sound: &Sound) -> Option<Place> {
    match sound {
        Sound::Sampler { library, root } if !library.as_os_str().is_empty() => {
            Some((library.clone(), root.clone()))
        }
        _ => None,
    }
}

pub(crate) fn check_file(bundle: &Path, take: &Take) -> Result<AudioFile, ProblemKind> {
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
        frames: layout.frames,
        channels: usize::from(layout.spec.channels),
        bit_depth: layout.spec.bit_depth,
    })
}

/// The rate to play at: the one asked for, else that of the first take, else 48
/// kHz. Takes at another one are converted, but it has to be one of those that
/// Tonewood records at.
fn playback_rate(takes: &[&Take], asked: Option<SampleRate>) -> Result<SampleRate, PlaybackError> {
    let others: Vec<String> = takes
        .iter()
        .filter(|t| SampleRate::try_from_hz(t.sample_rate).is_err())
        .map(|t| format!("{:?} ({} Hz)", t.name, t.sample_rate))
        .collect();
    if !others.is_empty() {
        return Err(PlaybackError::Rate(format!(
            "these takes are at a sample rate that Tonewood does not support: {}",
            others.join(", ")
        )));
    }
    let own = takes.first().map(|t| t.sample_rate);
    Ok(asked
        .or_else(|| SampleRate::try_from_hz(own?).ok())
        .unwrap_or_default())
}

/// Stored settings that change the sound and are not evaluated yet.
fn unevaluated(song: &Song) -> Vec<String> {
    let mut said = Vec::new();
    if let Err(room) = song.studio_room() {
        said.push(format!(
            "this version has no studio room {room:?}; {} is used instead",
            StudioRoom::default().title()
        ));
    }
    for part in &song.parts {
        for band in part.make_room.iter().filter_map(|m| m.known_band().err()) {
            said.push(format!(
                "{:?} makes room in a band this version does not have, {band:?}; it is not applied",
                part.name
            ));
        }
    }
    for lane in song.parts.iter().flat_map(|p| &p.lanes) {
        if let (Some(Err(voice)), None) = (lane.known_voice(), lane.pan) {
            said.push(format!(
                "{:?} is a voice this version does not have, {voice:?}; it is in the middle",
                lane.name
            ));
        }
    }
    said.extend(effects::notes(song));
    said.extend(notes::notes(song));
    said.extend(automation::notes(song));
    said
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
    // A clip lies where it does at the rate of its take.
    let mut timelines: BTreeMap<u32, Timeline> = BTreeMap::new();
    for take in &takes {
        if let (Entry::Vacant(new), Ok(own)) = (
            timelines.entry(take.sample_rate),
            SampleRate::try_from_hz(take.sample_rate),
        ) {
            new.insert(Timeline::new(song, arrangement, own).map_err(PlaybackError::Timeline)?);
        }
    }

    let files: BTreeMap<Id, (&Take, Result<Arc<AudioFile>, ProblemKind>)> = takes
        .iter()
        .map(|&t| (t.id, (t, check_file(bundle, t).map(Arc::new))))
        .collect();
    let lanes = song.parts.iter().flat_map(|p| &p.lanes);
    let lanes: BTreeMap<Id, &Lane> = lanes.map(|l| (l.id, l)).collect();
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
        let lane = clip.lane.and_then(|id| lanes.get(&id));
        let turned_over = lane.is_some_and(|l| l.turned_over);
        let (Some(own), Ok(own_rate)) = (
            timelines.get(&take.sample_rate),
            SampleRate::try_from_hz(take.sample_rate),
        ) else {
            continue;
        };
        let converter = RateConverter::between(own_rate, rate);
        let in_song = |frame: i64| converter.map_or(frame, |c| c.first_from(frame));
        let placed = own.map().sample_of(tick);
        let take_start = placed + lane.map_or(0, |l| i64::from(l.shift_frames));
        let take_length = clip.length_frames as i64;
        let clip_start = in_song(take_start);
        let gain = gain_from_centi_db(clip.gain_centi_db);
        let scheduled = ScheduledClip {
            id: clip.id,
            file: take.file.clone(),
            start: clip_start,
            length: in_song(take_start + take_length) - clip_start,
            converter,
            take_start,
            take_length,
            offset: clip.source_offset_frames,
            fade_in: clip.fade_in_frames as i64,
            fade_out: clip.fade_out_frames as i64,
            gain: if turned_over { -gain } else { gain },
            audio,
        };
        // Lining lanes up does not move the start of the song, or of a file
        // made from it.
        start = start.min(in_song(placed));
        let key = SourceKey {
            part: clip.part,
            lane: clip.lane,
        };
        clips.entry(key).or_default().push(scheduled);
    }

    let mut note_clips: BTreeMap<SourceKey, Vec<(&NoteClip, i64)>> = BTreeMap::new();
    for clip in &song.note_clips {
        if let Some(tick) = timeline.tick_of(&clip.at) {
            let key = SourceKey {
                part: clip.part,
                lane: clip.lane,
            };
            note_clips.entry(key).or_default().push((clip, tick));
        }
    }

    let mut said = unevaluated(song);
    let mut libraries: BTreeMap<Id, Library> = BTreeMap::new();
    let lanes = song.parts.iter().flat_map(|p| &p.lanes);
    let owners = lanes.map(|l| (l.id, &l.name, &l.instrument));
    let parts = song.parts.iter().map(|p| (p.id, &p.name, &p.instrument));
    for (owner, name, instrument) in parts.chain(owners) {
        let sound = instrument.as_ref().and_then(Instrument::sound);
        let Some(sound @ Sound::Sampler { .. }) = sound else {
            continue;
        };
        let Some(place) = library_place(&sound) else {
            said.push(format!("{name:?} has a sampler with no samples chosen"));
            continue;
        };
        match library::load(&place) {
            Ok(library) => {
                if let Some((count, first)) = library.problems() {
                    said.push(format!(
                        "{name:?}: {count} of the things its sample library asks for are missing or \
                         broken, the first: {first}"
                    ));
                }
                libraries.insert(owner, library);
            }
            Err(why) => {
                problems.insert(Problem {
                    clip: owner,
                    file: place.0.display().to_string(),
                    kind: ProblemKind::Library(why),
                });
            }
        }
    }
    let mut sources = Vec::with_capacity(clips.len());
    for part in &song.parts {
        for lane in std::iter::once(None).chain((0..part.lanes.len()).map(Some)) {
            let key = SourceKey {
                part: part.id,
                lane: lane.map(|i| part.lanes[i].id),
            };
            let note_clips = note_clips.get(&key);
            let library = libraries.get(&key.lane.unwrap_or(part.id));
            let notes = note_clips.and_then(|clips| {
                notes::track(part, lane, clips, map, library.cloned(), &mut said)
            });
            let clips = clips.remove(&key).unwrap_or_default();
            // Notes that nothing plays are a silent source, so that what played
            // them until an edit has something to fade over to.
            if clips.is_empty() && note_clips.is_none() {
                continue;
            }
            if let Some(notes) = &notes {
                start = start.min(notes.start);
            }
            let schedule = Schedule::new(clips, notes);
            end = end.max(schedule.end().unwrap_or(end));
            sources.push((key, schedule));
        }
    }

    said.extend(takes.iter().filter(|t| t.channels > 2).map(|t| {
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
        notes: said,
        libraries: libraries.into_values().collect(),
    })
}
