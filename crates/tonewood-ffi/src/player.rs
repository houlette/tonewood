//! Gets songs ready to play on a thread of their own: opening one reads the
//! header of every recording, and taking in an edit waits for the disk. The
//! control thread, which looks after a take, must do neither.

use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use tonewood_dsp::SampleRate;
use tonewood_kernel::session::SongAudio;
use tonewood_playback::{
    Loop, PlaybackError, Player, PlayerAudio, PlayerConfig, Problem, ProblemKind,
};
use tonewood_project::Song;

/// How often a playing song is looked after.
const UPKEEP: Duration = Duration::from_millis(10);

/// A song as it was when it was handed over.
#[derive(Clone)]
pub(crate) struct SongRef {
    /// Of the open file, which stays the same through edits.
    pub id: u64,
    pub bundle: PathBuf,
    pub song: Arc<Song>,
    pub looped: Option<Loop>,
}

/// A song from when it is given to an open device until another is, or none, or
/// the device closes. The same song given again after that is a new turn: what
/// was read for the one before may have been thrown away unheard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Key {
    pub song: u64,
    pub turn: u64,
    /// Set when the song is opened, so another loop is a new turn.
    pub looped: Option<Loop>,
}

struct Job {
    key: Key,
    song: SongRef,
    rate: SampleRate,
}

pub(crate) enum Failure {
    Rate(String),
    Other(String),
}

impl From<PlaybackError> for Failure {
    fn from(error: PlaybackError) -> Self {
        match error {
            PlaybackError::Rate(why) => Self::Rate(why),
            other => Self::Other(other.to_string()),
        }
    }
}

/// Recordings and sample libraries that cannot be played.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Silent {
    pub recordings: u64,
    /// How many of them are missing from the song's folder.
    pub missing: u64,
    /// Sample libraries that cannot be played either.
    pub libraries: u64,
    pub text: String,
}

impl Silent {
    fn of(problems: &[Problem]) -> Self {
        let (samples, recordings): (Vec<_>, Vec<_>) =
            (problems.iter()).partition(|p| matches!(p.kind, ProblemKind::Library(_)));
        let samples: BTreeMap<&str, &ProblemKind> = samples
            .into_iter()
            .map(|p| (p.file.as_str(), &p.kind))
            .collect();
        let files: BTreeMap<&str, &ProblemKind> = recordings
            .into_iter()
            .map(|p| (p.file.as_str(), &p.kind))
            .collect();
        let missing = files.values().filter(|&&k| *k == ProblemKind::Missing);
        let mut said: Vec<String> = files
            .iter()
            .take(3)
            .map(|(file, kind)| format!("{} {kind}", file.trim_start_matches("Audio/")))
            .collect();
        if files.len() > said.len() {
            said.push(format!("and {} more", files.len() - said.len()));
        }
        let found = samples.iter().take(3);
        said.extend(found.map(|(file, kind)| format!("the samples in {file} {kind}")));
        Self {
            libraries: samples.len() as u64,
            recordings: files.len() as u64,
            missing: missing.count() as u64,
            text: said.join(", "),
        }
    }
}

/// What becomes of the audio thread's half.
pub(crate) enum Audio {
    /// It plays on, with the edit in it if that worked.
    Same,
    New(Box<PlayerAudio>),
    /// The song could not be opened, so there is none.
    Nothing,
}

pub(crate) struct News {
    pub key: Key,
    pub audio: Audio,
    pub outcome: Result<Silent, Failure>,
}

/// The control thread's end. Dropping it waits for the thread, which finishes
/// what it is reading first.
pub(crate) struct Loader {
    /// `None` puts the song away.
    jobs: Option<Sender<Option<Job>>>,
    news: Receiver<News>,
    thread: Option<JoinHandle<()>>,
}

impl Loader {
    pub(crate) fn new() -> Self {
        let (jobs, queue) = channel();
        let (tell, news) = channel();
        let thread = std::thread::Builder::new()
            .name("tw-songs".to_string())
            .spawn(move || work(&queue, &tell))
            .ok();
        Self {
            jobs: Some(jobs),
            news,
            thread,
        }
    }

    fn send(&self, job: Option<Job>) -> bool {
        self.jobs.as_ref().is_some_and(|j| j.send(job).is_ok())
    }

    /// Asks for `song` at `rate`: answered by a [`News`], unless a later request
    /// overtakes it. `false` if there is no thread to do it.
    pub(crate) fn load(&self, key: Key, song: SongRef, rate: SampleRate) -> bool {
        self.send(Some(Job { key, song, rate }))
    }

    /// Lets go of the song and its files.
    pub(crate) fn unload(&self) {
        self.send(None);
    }

    pub(crate) fn news(&self) -> Option<News> {
        self.news.try_recv().ok()
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Loaded {
    key: Key,
    player: Player,
    /// What was last told of it.
    silent: Silent,
}

fn open(job: &Job) -> Result<(Player, PlayerAudio), Failure> {
    let config = PlayerConfig {
        sample_rate: Some(job.rate),
        looped: job.song.looped,
        ..PlayerConfig::default()
    };
    let (mut player, audio) = Player::open(&job.song.bundle, &job.song.song, config)?;
    player
        .start_disk_thread()
        .map_err(|e| Failure::Other(e.to_string()))?;
    Ok((player, audio))
}

fn take_in(loaded: &mut Option<Loaded>, job: &Job) -> News {
    let key = job.key;
    if let Some(open) = loaded.as_mut().filter(|l| l.key == key) {
        let outcome = open.player.update(&job.song.song).map_err(Failure::from);
        return News {
            key,
            audio: Audio::Same,
            outcome: outcome.map(|()| {
                open.silent = Silent::of(&open.player.problems());
                open.silent.clone()
            }),
        };
    }
    // The audio thread may still be fading the one before out, from memory.
    *loaded = None;
    match open(job) {
        Ok((player, audio)) => {
            let silent = Silent::of(&player.problems());
            *loaded = Some(Loaded {
                key,
                player,
                silent: silent.clone(),
            });
            News {
                key,
                audio: Audio::New(Box::new(audio)),
                outcome: Ok(silent),
            }
        }
        Err(failure) => News {
            key,
            audio: Audio::Nothing,
            outcome: Err(failure),
        },
    }
}

fn work(jobs: &Receiver<Option<Job>>, tell: &Sender<News>) {
    let mut loaded: Option<Loaded> = None;
    loop {
        let job = if loaded.is_some() {
            jobs.recv_timeout(UPKEEP)
        } else {
            jobs.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match job {
            Ok(job) => {
                // Only the latest matters: each holds the whole song.
                let Some(job) = jobs.try_iter().last().unwrap_or(job) else {
                    loaded = None;
                    continue;
                };
                let done = catch_unwind(AssertUnwindSafe(|| take_in(&mut loaded, &job)));
                let news = done.unwrap_or_else(|_| {
                    loaded = None;
                    News {
                        key: job.key,
                        audio: Audio::Nothing,
                        outcome: Err(Failure::Other("an internal error".to_string())),
                    }
                });
                if tell.send(news).is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if let Some(open) = &mut loaded {
            open.player.maintain();
            // Also what only turned up while playing.
            let silent = Silent::of(&open.player.problems());
            if silent != open.silent {
                open.silent = silent.clone();
                let news = News {
                    key: open.key,
                    audio: Audio::Same,
                    outcome: Ok(silent),
                };
                if tell.send(news).is_err() {
                    return;
                }
            }
        }
    }
}

/// Stands in for a song that is being opened, so that Play waits for it.
pub(crate) struct Opening(pub(crate) u64);

impl SongAudio for Opening {
    fn play(&mut self) {}
    fn stop(&mut self) {}
    fn locate(&mut self, frame: u64) {
        self.0 = frame;
    }
    fn position(&self) -> u64 {
        self.0
    }
    fn is_silent(&self) -> bool {
        true
    }
    fn process(&mut self, left: &mut [f32], right: &mut [f32], _frames: usize) {
        left.fill(0.0);
        right.fill(0.0);
    }
    fn underrun_frames(&self) -> u64 {
        0
    }
}
