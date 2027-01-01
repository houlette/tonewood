//! Song files for the app: a handle on an open [`Project`].

use std::ffi::{c_char, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use serde::Serialize;
use tonewood_dsp::{Beat, SampleRate, TempoMap, MAX_MAP_TICK};
use tonewood_playback::eq_response_db;
use tonewood_playback::{LivePart, Loop};
use tonewood_project::{Heard, Op, Project, ProjectError, SaveStatus, Song, Stretch, Timeline};

use crate::bridge::{Command, TonewoodBridge};
use crate::player::SongRef;
use crate::types::*;
use crate::{command, guard};

/// How long saving waits for the disk.
const DISK_WAIT: Duration = Duration::from_secs(20);
/// Longest JSON accepted, in bytes.
const JSON_MAX: usize = 1 << 24;
/// Most recordings shaped as one.
const CLIPS_MAX: u32 = 1 << 12;

/// An open song file, locked against other writers until it is closed.
pub struct TonewoodSong {
    /// Tells it from every other song opened, also from the same file.
    id: u64,
    bundle: PathBuf,
    project: Mutex<Project>,
    /// Apart from the project, which stays locked while the disk is awaited:
    /// the playhead must not wait with it.
    shown: Mutex<Shown>,
}

struct Shown {
    song: Arc<Song>,
    timeline: Option<Timeline>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A call's failure: code and text.
pub(crate) type Failure = (i32, String);

fn failure(error: &ProjectError) -> Failure {
    let code = match error {
        ProjectError::Io(..) => TONEWOOD_SONG_IO,
        ProjectError::NotABundle(_) => TONEWOOD_SONG_NOT_A_SONG,
        ProjectError::NewerFormat(_) => TONEWOOD_SONG_NEWER,
        ProjectError::Corrupt(_) => TONEWOOD_SONG_DAMAGED,
        ProjectError::Locked => TONEWOOD_SONG_IN_USE,
        ProjectError::Invalid(_) => TONEWOOD_SONG_REFUSED,
        ProjectError::SaveFailed(_) => TONEWOOD_SONG_NOT_SAVED,
        ProjectError::HistoryLost => TONEWOOD_SONG_HISTORY_LOST,
        ProjectError::Timeout => TONEWOOD_SONG_TIMEOUT,
    };
    (code, error.to_string())
}

pub(crate) fn bad(what: &str) -> Failure {
    (TONEWOOD_SONG_BAD_ARGUMENT, what.to_string())
}

/// Runs `f` and writes what became of it to `result`.
///
/// # Safety
/// `result` must be null or writable.
pub(crate) unsafe fn report<T>(
    result: *mut TonewoodSongResult,
    f: impl FnOnce() -> Result<T, Failure>,
) -> Option<T> {
    let done = guard(
        Err((TONEWOOD_SONG_INTERNAL, "an internal error".to_string())),
        f,
    );
    let (done, code, text) = match done {
        Ok(value) => (Some(value), TONEWOOD_SONG_OK, String::new()),
        Err((code, text)) => (None, code, text),
    };
    if !result.is_null() {
        let text = fixed(&text);
        // SAFETY: per the caller.
        unsafe { result.write(TonewoodSongResult { code, text }) };
    }
    done
}

impl TonewoodSong {
    fn new(project: Project) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            bundle: project.path().to_path_buf(),
            shown: Mutex::new(Shown {
                song: Arc::new(project.song().clone()),
                timeline: None,
            }),
            project: Mutex::new(project),
        }
    }

    /// The song as it is now. Does not wait for the disk.
    pub(crate) fn shown(&self) -> Arc<Song> {
        Arc::clone(&lock(&self.shown).song)
    }

    pub(crate) fn bundle(&self) -> &Path {
        &self.bundle
    }

    /// Shows the app what `f` made of the song; `None` if there was nothing to
    /// do.
    fn change<T>(
        &self,
        f: impl FnOnce(&mut Project) -> Result<Option<T>, ProjectError>,
    ) -> Result<(), Failure> {
        let mut project = lock(&self.project);
        // An edit can stand although saving it failed.
        let changed = f(&mut project);
        *lock(&self.shown) = Shown {
            song: Arc::new(project.song().clone()),
            timeline: None,
        };
        match changed.map_err(|e| failure(&e))? {
            Some(_) => Ok(()),
            None => Err((TONEWOOD_SONG_NOTHING, String::new())),
        }
    }

    /// Runs `f` on the active arrangement's tempo map, at `rate` if it matters.
    fn with_map<T>(&self, rate: Option<SampleRate>, f: impl FnOnce(&TempoMap) -> T) -> Option<T> {
        let mut shown = lock(&self.shown);
        let fits = |t: &Timeline| rate.map_or(true, |r| t.map().sample_rate() == r);
        if !shown.timeline.as_ref().is_some_and(fits) {
            let song = &shown.song;
            let rate = rate.unwrap_or(SampleRate::Hz48000);
            shown.timeline = Timeline::new(song, song.header.active_arrangement, rate).ok();
        }
        shown.timeline.as_ref().map(|t| f(t.map()))
    }
}

/// The tick `beat`'s bar ends at, and how many beats it has. A new section can
/// cut a bar short.
pub(crate) fn bar_of(map: &TempoMap, mut beat: Beat) -> (i64, u32) {
    let bar = beat.bar;
    loop {
        let next = map.beat_at(beat.next_tick);
        if next.bar != bar || next.tick <= beat.tick {
            return (beat.next_tick, beat.beat);
        }
        beat = next;
    }
}

fn place(map: &TempoMap, frame: f64) -> TonewoodPlace {
    let sample = frame.floor() as i64;
    let tick = map.tick_at(sample);
    let beat = map.beat_at(tick);
    let (end, beats) = bar_of(map, beat);
    let (from, to) = (map.sample_of(tick), map.sample_of(tick + 1));
    let within = ((frame - from as f64) / (to - from).max(1) as f64).clamp(0.0, 1.0);
    let gone = (tick - beat.bar_tick) as f64 + within;
    TonewoodPlace {
        bar_part: (gone / (end - beat.bar_tick).max(1) as f64).clamp(0.0, 1.0),
        bar: beat.bar,
        beat: beat.beat,
        beats,
    }
}

/// The first tick of `bar`, counted from 1.
pub(crate) fn bar_start(map: &TempoMap, bar: i64) -> i64 {
    let (mut low, mut high) = (0, MAX_MAP_TICK);
    while low < high {
        let mid = low + (high - low) / 2;
        if map.beat_at(mid).bar < bar {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    low
}

/// What `tonewood_song_json` returns.
#[derive(Serialize)]
struct Described<'a> {
    song: &'a Song,
    next_id: u64,
    undo: Option<&'a str>,
    redo: Option<&'a str>,
    recovered_edits: u64,
    problems: &'a [String],
    missing_audio: &'a [String],
}

/// Creates the song file `path`, which must not exist and ends in `.songproj`,
/// and opens it. Waits for the disk, like every call here said to; make those
/// off the main thread. Returns null and says why in `result` if it cannot.
///
/// # Safety
/// `path` and `title` must be null or C strings, `result` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_create(
    path: *const c_char,
    title: *const c_char,
    result: *mut TonewoodSongResult,
) -> *mut TonewoodSong {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let path = input(path, TONEWOOD_PATH_MAX).ok_or_else(|| bad("the path is too long"))?;
            let title = input(title, JSON_MAX).ok_or_else(|| bad("the title is not text"))?;
            Project::create(path, &title).map_err(|e| failure(&e))
        })
        .map_or(std::ptr::null_mut(), |project| {
            Box::into_raw(Box::new(TonewoodSong::new(project)))
        })
    }
}

/// Opens a song file, bringing back edits a crash left unfinished. Waits for
/// the disk. Returns null and says why in `result` if it cannot.
///
/// The functions on a song may be called from any thread, except
/// `tonewood_song_close`, which must be the last. Edits are saved by
/// themselves, soon after they are made.
///
/// # Safety
/// `path` must be null or a C string, `result` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_open(
    path: *const c_char,
    result: *mut TonewoodSongResult,
) -> *mut TonewoodSong {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let path = input(path, TONEWOOD_PATH_MAX).ok_or_else(|| bad("the path is too long"))?;
            Project::open(path).map_err(|e| failure(&e))
        })
        .map_or(std::ptr::null_mut(), |project| {
            Box::into_raw(Box::new(TonewoodSong::new(project)))
        })
    }
}

/// Closes a song. Waits for the disk to finish what it can; call
/// `tonewood_song_save` first to know whether everything was saved.
///
/// # Safety
/// `song` must be null or an open song, with no other call on it running or to
/// come.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_close(song: *mut TonewoodSong) {
    guard((), || {
        if !song.is_null() {
            // SAFETY: per the caller.
            drop(unsafe { Box::from_raw(song) });
        }
    });
}

/// Writes the whole song and waits for the disk. Edits save themselves, so
/// this is for closing a song and for trying again after saving failed.
///
/// # Safety
/// `song` must be null or an open song, `result` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_save(
    song: *const TonewoodSong,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            lock(&song.project)
                .checkpoint(DISK_WAIT)
                .map_err(|e| failure(&e))
        });
    }
}

/// Whether every edit is on disk. Returns `TONEWOOD_ERR_BUSY` while
/// `tonewood_song_save` runs.
///
/// # Safety
/// `song` must be null or an open song, `out` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_save_status(
    song: *const TonewoodSong,
    out: *mut TonewoodSaveStatus,
) -> i32 {
    guard(TONEWOOD_ERR_INTERNAL, || {
        // SAFETY: per the caller.
        let Some(song) = (unsafe { song.as_ref() }) else {
            return TONEWOOD_ERR_NULL;
        };
        if out.is_null() {
            return TONEWOOD_ERR_NULL;
        }
        let status = match song.project.try_lock() {
            Ok(project) => project.status(),
            Err(TryLockError::Poisoned(project)) => project.into_inner().status(),
            Err(TryLockError::WouldBlock) => return TONEWOOD_ERR_BUSY,
        };
        let (state, unsaved, text) = match status {
            SaveStatus::Saved => (TONEWOOD_SAVE_SAVED, 0, String::new()),
            SaveStatus::Saving { pending } => (TONEWOOD_SAVE_SAVING, pending, String::new()),
            SaveStatus::Failed { reason, unsaved } => (TONEWOOD_SAVE_FAILED, unsaved, reason),
        };
        // SAFETY: per the caller.
        unsafe {
            out.write(TonewoodSaveStatus {
                unsaved,
                state,
                reserved: 0,
                text: fixed(&text),
            });
        }
        TONEWOOD_OK
    })
}

/// The song as JSON, to be freed with `tonewood_string_free`; null if there is
/// no song. An object of: `song`, as in `project.json`; `next_id`, which the
/// next thing added to the song will have as its id; `undo` and `redo`, the
/// names of the steps they would take, or null; and what opening found:
/// `recovered_edits`, `problems` and `missing_audio`.
///
/// # Safety
/// `song` must be null or an open song.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_json(song: *const TonewoodSong) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        // SAFETY: per the caller.
        let Some(song) = (unsafe { song.as_ref() }) else {
            return std::ptr::null_mut();
        };
        let project = lock(&song.project);
        let report = project.report();
        serde_json::to_string(&Described {
            song: project.song(),
            next_id: project.document().next_id,
            undo: project.undo_label(),
            redo: project.redo_label(),
            recovered_edits: report.recovered_edits,
            problems: &report.problems,
            missing_audio: &report.missing_audio,
        })
        .ok()
        .and_then(|json| CString::new(json).ok())
        .map_or(std::ptr::null_mut(), CString::into_raw)
    })
}

/// Frees a string returned by `tonewood_song_json` or
/// `tonewood_song_take_path`.
///
/// # Safety
/// `text` must be null or such a string, not freed before.
#[no_mangle]
pub unsafe extern "C" fn tonewood_string_free(text: *mut c_char) {
    if !text.is_null() {
        // SAFETY: per the caller.
        drop(unsafe { CString::from_raw(text) });
    }
}

/// Makes the edits in the JSON array `ops`, all or none, as one undo step
/// called `label`. They are the operations of `Op` in
/// `crates/tonewood-project/src/ops.rs`, such as
/// `[{"set_title":"River"},{"set_tempo":{"milli_bpm":92000}}]`. Does not wait
/// for the disk.
///
/// # Safety
/// `song` must be null or an open song, `label` and `ops` null or C strings,
/// and `result` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_edit(
    song: *const TonewoodSong,
    label: *const c_char,
    ops: *const c_char,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let (label, ops) = edits(label, ops)?;
            song.change(|project| project.apply(&label, &ops).map(Some))
        });
    }
}

/// As `tonewood_song_edit`, for edits that change which sections follow one
/// another in the active arrangement, how long they are, or which arrangement is
/// active. Recordings that cross from one section into another that will no
/// longer follow it are cut there, so that each section keeps its own bars.
///
/// # Safety
/// As for `tonewood_song_edit`.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_arrange(
    song: *const TonewoodSong,
    label: *const c_char,
    ops: *const c_char,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let (label, ops) = edits(label, ops)?;
            song.change(|project| project.arrange(&label, &ops).map(Some))
        });
    }
}

/// Replaces the words and chords of a section by `text`, as one undo step
/// called `label`. Each line is a phrase, with each chord in brackets before the
/// word it changes on: "[G]We left the [Em7]porchlight". A line shares the bars
/// of the section with the others, or says with `|` where its bars begin.
/// Chords are those that are fingered with the song's capo. Does not wait for
/// the disk.
///
/// # Safety
/// `song` must be null or an open song, `label` and `text` null or C strings,
/// and `result` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_set_words(
    song: *const TonewoodSong,
    label: *const c_char,
    section: u64,
    text: *const c_char,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let label = input(label, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad label"))?;
            let text = input(text, JSON_MAX).ok_or_else(|| bad("the words are not text"))?;
            song.change(|project| project.set_words(&label, section, &text).map(Some))
        });
    }
}

/// Shapes recordings on the timeline, as one undo step called `label`: `clips`
/// of them, by their ids, which are one to the eye, such as two mics. `shape`
/// is JSON, with frames of the song at `TONEWOOD_LAYOUT_RATE`: one of
/// `{"move":{"from":0,"to":48000}}` (in musical time), `{"start":0}` and
/// `{"end":0}` (heard from there or up to there), `{"fade_in":0}` and
/// `{"fade_out":0}` (how long), `{"gain":-300}` (hundredths of a dB, of the
/// first; the others change as much), `{"split":0}`, or `"remove"`. What a
/// recording newly covers gives way. With a `gesture`, not null, as
/// `tonewood_song_drag`. Does not wait for the disk.
///
/// # Safety
/// `song` must be null or an open song, `gesture`, `label` and `shape` null or
/// C strings, `clips` null or readable for `count` elements, and `result` null
/// or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_shape(
    song: *const TonewoodSong,
    gesture: *const c_char,
    label: *const c_char,
    clips: *const u64,
    count: u32,
    shape: *const c_char,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let gesture = match gesture.is_null() {
                true => None,
                false => Some(input(gesture, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad gesture"))?),
            };
            let label = input(label, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad label"))?;
            let shape = input(shape, JSON_MAX).ok_or_else(|| bad("the shape is not text"))?;
            let shape = serde_json::from_str(&shape).map_err(|e| bad(&e.to_string()))?;
            if clips.is_null() || count > CLIPS_MAX {
                return Err(bad("no recordings"));
            }
            let clips = std::slice::from_raw_parts(clips, count as usize);
            let rate =
                SampleRate::try_from_hz(TONEWOOD_LAYOUT_RATE).map_err(|e| bad(&e.to_string()))?;
            song.change(|project| {
                project
                    .shape(gesture.as_deref(), &label, clips, shape, rate)
                    .map(Some)
            })
        });
    }
}

/// # Safety
/// `label` and `ops` must be null or C strings.
unsafe fn edits(label: *const c_char, ops: *const c_char) -> Result<(String, Vec<Op>), Failure> {
    // SAFETY: per the caller.
    let (label, ops) = unsafe { (input(label, TONEWOOD_NAME_MAX), input(ops, JSON_MAX)) };
    let label = label.ok_or_else(|| bad("bad label"))?;
    let ops = ops.ok_or_else(|| bad("the edits are not text"))?;
    let ops = serde_json::from_str(&ops).map_err(|e| bad(&e.to_string()))?;
    Ok((label, ops))
}

/// As `tonewood_song_edit`, for a control being dragged: calls in a row with
/// the same `gesture`, a name for the control, make one undo step, until
/// `tonewood_song_end_drag` or any other edit, undo or redo.
///
/// # Safety
/// As `tonewood_song_edit`; `gesture` must be null or a C string.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_drag(
    song: *const TonewoodSong,
    gesture: *const c_char,
    label: *const c_char,
    ops: *const c_char,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let gesture = input(gesture, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad gesture"))?;
            let (label, ops) = edits(label, ops)?;
            song.change(|project| project.drag(&gesture, &label, &ops).map(Some))
        });
    }
}

/// The control was let go: the next drag is an undo step of its own.
///
/// # Safety
/// `song` must be null or an open song.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_end_drag(song: *const TonewoodSong) {
    guard((), || {
        // SAFETY: per the caller.
        if let Some(song) = unsafe { song.as_ref() } {
            lock(&song.project).end_drag();
        }
    });
}

/// Takes back the latest step, or with `redo` = 1 makes the last one taken back
/// again. `TONEWOOD_SONG_NOTHING` if there is none.
///
/// # Safety
/// `song` must be null or an open song, `result` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_undo(
    song: *const TonewoodSong,
    redo: u32,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            song.change(|project| match redo {
                0 => project.undo(),
                _ => project.redo(),
            })
        });
    }
}

/// A new file in the song's folder to record a take called `name` into, to be
/// freed with `tonewood_string_free`. Recording there means that nothing has to
/// be moved afterwards, and that a crash leaves the take with its song. Null if
/// there is no room for one; `result` says why.
///
/// # Safety
/// `song` must be null or an open song, `name` null or a C string, `result`
/// null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_take_path(
    song: *const TonewoodSong,
    name: *const c_char,
    result: *mut TonewoodSongResult,
) -> *mut c_char {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let name = input(name, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad name"))?;
            let path = lock(&song.project)
                .take_path(&name)
                .map_err(|e| failure(&e))?;
            path.into_os_string()
                .into_string()
                .ok()
                .and_then(|p| CString::new(p).ok())
                .ok_or_else(|| bad("the song's folder has a name that is not text"))
        })
        .map_or(std::ptr::null_mut(), CString::into_raw)
    }
}

/// Puts the finished take at `path` into the song as `name`, on part `part`,
/// where it was played, as one undo step called `label`. `latency_frames` is
/// `TonewoodStatus.latency_frames` of the device it was recorded on: the take
/// is moved earlier by that much, so that it lies with what was heard. Undo
/// takes it out of the song and leaves the file. Waits for the disk.
///
/// # Safety
/// `song` must be null or an open song, `path`, `name` and `label` null or C
/// strings, and `result` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_add_take(
    song: *const TonewoodSong,
    path: *const c_char,
    part: u64,
    name: *const c_char,
    label: *const c_char,
    latency_frames: u32,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let path = input(path, TONEWOOD_PATH_MAX).ok_or_else(|| bad("the path is too long"))?;
            let name = input(name, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad name"))?;
            let label = input(label, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad label"))?;
            song.change(|project| {
                let latency = u64::from(latency_frames);
                project
                    .place_take(path, part, &name, &label, latency, DISK_WAIT)
                    .map(|_| Some(()))
            })
        });
    }
}

/// Adds what `tonewood_keep_played` of `bridge` kept last, in one undo step: as
/// `tonewood_song_add_take` its file, of which only `frames` from `first_frame`
/// on are to be heard, at transport frame `at_frame`; and what was played on a
/// keyboard then, as notes of `keys_part`, which gets an electric piano if it
/// has no instrument. `path` is null if there is no file, and with a null
/// `bridge` no notes are added. For something played along with the song, add
/// `TonewoodStatus.latency_frames` to `first_frame`. The rest stays in the file.
///
/// # Safety
/// As for `tonewood_song_add_take`, and `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_add_played(
    song: *const TonewoodSong,
    bridge: *const TonewoodBridge,
    path: *const c_char,
    part: u64,
    keys_part: u64,
    name: *const c_char,
    label: *const c_char,
    at_frame: u64,
    first_frame: u64,
    frames: u64,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let name = input(name, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad name"))?;
            let label = input(label, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad label"))?;
            let keys = bridge.as_ref().and_then(|bridge| {
                let kept = bridge.shared.kept.lock();
                let kept = kept.unwrap_or_else(PoisonError::into_inner);
                let keys = kept.as_ref()?;
                Some(keys.placed(keys_part, at_frame, first_frame, frames))
            });
            let keys = keys.filter(|k| !k.keys.is_empty());
            if path.is_null() {
                let keys = keys.ok_or_else(|| bad("nothing was played"))?;
                return song.change(|project| {
                    project
                        .place_keys(&label, &keys, DISK_WAIT)
                        .map(|()| Some(()))
                });
            }
            let path = input(path, TONEWOOD_PATH_MAX).ok_or_else(|| bad("the path is too long"))?;
            let heard = Heard {
                at: at_frame,
                offset: first_frame,
                frames,
            };
            song.change(|project| {
                project
                    .place_part(path, part, &name, &label, heard, keys.as_ref(), DISK_WAIT)
                    .map(|_| Some(()))
            })
        });
    }
}

/// Puts what was played on keys between `tonewood_start_notes` and
/// `tonewood_end_notes` of `bridge` on `part`, as one undo step called `label`.
/// The three numbers `tonewood_end_notes` answered are `first_frame`, `frames`
/// and `at_frame`; `latency_frames` is `TonewoodStatus.latency_frames`. Only
/// what was played from transport frame `from_frame` up to `to_frame` counts,
/// or to its end if that is sooner, and it takes the place of the notes that
/// the part, without its lanes, has there. A key struck up to a 32nd note early
/// counts as on time. The part gets an electric piano if it has no instrument.
/// Refused, and nothing changes, if no key was played there. Waits for the
/// disk.
///
/// # Safety
/// `song` must be null or an open song, `bridge` null or live, `label` null or a
/// C string, and `result` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_add_notes(
    song: *const TonewoodSong,
    bridge: *const TonewoodBridge,
    part: u64,
    label: *const c_char,
    latency_frames: u32,
    at_frame: u64,
    first_frame: u64,
    frames: u64,
    from_frame: u64,
    to_frame: u64,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let bridge = bridge.as_ref().ok_or_else(|| bad("no bridge"))?;
            let label = input(label, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad label"))?;
            // It was played to what was heard, which is this much late.
            let late = u64::from(latency_frames).min(frames);
            let first = first_frame.saturating_add(late);
            let (keys, lead) = {
                let kept = bridge.shared.recorded.lock();
                let kept = kept.unwrap_or_else(PoisonError::into_inner);
                let kept = kept.as_ref();
                let kept =
                    kept.ok_or_else(|| (TONEWOOD_SONG_REFUSED, "no key was played".into()))?;
                let lead = first.min(kept.lead());
                let frames = frames - late + lead;
                (kept.placed(part, at_frame, first - lead, frames), lead)
            };
            let stretch = Stretch {
                from: from_frame,
                to: to_frame,
            };
            song.change(|project| {
                project
                    .record_keys(&label, &keys, lead, stretch, DISK_WAIT)
                    .map(|()| Some(()))
            })
        });
    }
}

/// As `tonewood_song_add_take`, for a take that was only meant for the stretch
/// from transport frame `from_frame` up to `to_frame` and was played along to
/// before and after it. What the part had there gives way, with a crossfade on
/// each side; the rest of the take stays in the song, to be chosen later with
/// `tonewood_song_choose_take`. Refused if the take ends before the stretch.
///
/// # Safety
/// As for `tonewood_song_add_take`.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_add_punched(
    song: *const TonewoodSong,
    path: *const c_char,
    part: u64,
    name: *const c_char,
    label: *const c_char,
    latency_frames: u32,
    from_frame: u64,
    to_frame: u64,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let path = input(path, TONEWOOD_PATH_MAX).ok_or_else(|| bad("the path is too long"))?;
            let name = input(name, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad name"))?;
            let label = input(label, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad label"))?;
            let stretch = Stretch {
                from: from_frame,
                to: to_frame,
            };
            let latency = u64::from(latency_frames);
            song.change(|project| {
                project
                    .punch_take(path, part, &name, &label, latency, stretch, DISK_WAIT)
                    .map(|_| Some(()))
            })
        });
    }
}

/// As `tonewood_song_add_punched`, for a take that was recorded while the
/// stretch was repeated, with `tonewood_set_song_looped`: every pass becomes a
/// recording of its own, the first called `name` and the others after it, and
/// the last whole one is heard. One that was broken off in its first half is
/// left out, unless it is the only one. One undo step.
///
/// # Safety
/// As for `tonewood_song_add_take`.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_add_looped(
    song: *const TonewoodSong,
    path: *const c_char,
    part: u64,
    name: *const c_char,
    label: *const c_char,
    latency_frames: u32,
    from_frame: u64,
    to_frame: u64,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let path = input(path, TONEWOOD_PATH_MAX).ok_or_else(|| bad("the path is too long"))?;
            let name = input(name, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad name"))?;
            let label = input(label, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad label"))?;
            let stretch = Stretch {
                from: from_frame,
                to: to_frame,
            };
            let latency = u64::from(latency_frames);
            song.change(|project| {
                project
                    .loop_take(path, part, &name, &label, latency, stretch, DISK_WAIT)
                    .map(|_| Some(()))
            })
        });
    }
}

/// Has the recording `take` heard from frame `from_frame` up to `to_frame` of
/// the song, counted at the recording's own sample rate, in place of what its
/// part has there, as one undo step called `label`. As far as the recording
/// reaches; refused if it has nothing there, or if it is not known where it was
/// played. Does not wait for the disk.
///
/// # Safety
/// `song` must be null or an open song, `label` null or a C string, `result`
/// null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_choose_take(
    song: *const TonewoodSong,
    label: *const c_char,
    take: u64,
    from_frame: u64,
    to_frame: u64,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let label = input(label, TONEWOOD_NAME_MAX).ok_or_else(|| bad("bad label"))?;
            let stretch = Stretch {
                from: from_frame,
                to: to_frame,
            };
            song.change(|project| project.choose_take(&label, take, stretch).map(Some))
        });
    }
}

/// Where transport frame `frame` lies in the active arrangement. Never waits
/// for the disk; meant to be called every frame.
///
/// # Safety
/// `song` must be null or an open song, `out` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_place(
    song: *const TonewoodSong,
    sample_rate_hz: u32,
    frame: f64,
    out: *mut TonewoodPlace,
) -> i32 {
    guard(TONEWOOD_ERR_INTERNAL, || {
        // SAFETY: per the caller.
        let Some(song) = (unsafe { song.as_ref() }) else {
            return TONEWOOD_ERR_NULL;
        };
        if out.is_null() {
            return TONEWOOD_ERR_NULL;
        }
        let Ok(rate) = SampleRate::try_from_hz(sample_rate_hz) else {
            return TONEWOOD_ERR_RANGE;
        };
        match song.with_map(Some(rate), |map| place(map, frame)) {
            Some(place) => {
                // SAFETY: per the caller.
                unsafe { out.write(place) };
                TONEWOOD_OK
            }
            None => TONEWOOD_ERR_INTERNAL,
        }
    })
}

/// How much the EQ of `part`, a band part or a lane of one, turns each of
/// `count` pitches up or down, in dB. They go from `low_hz` to `high_hz`, both
/// from 10 to 20000, in equal musical steps. For drawing: bands that react to
/// the level are shown at rest. Does not wait for the disk.
///
/// # Safety
/// `song` must be null or an open song, `db` null or writable for `count`
/// elements.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_eq_curve(
    song: *const TonewoodSong,
    part: u64,
    low_hz: f64,
    high_hz: f64,
    db: *mut f32,
    count: u32,
) -> i32 {
    guard(TONEWOOD_ERR_INTERNAL, || {
        // SAFETY: per the caller.
        let Some(song) = (unsafe { song.as_ref() }) else {
            return TONEWOOD_ERR_NULL;
        };
        if db.is_null() {
            return TONEWOOD_ERR_NULL;
        }
        let audible = 10.0..=20_000.0;
        if !(audible.contains(&low_hz) && audible.contains(&high_hz)) {
            return TONEWOOD_ERR_RANGE;
        }
        let song = song.shown();
        let mut chains = song.effect_chains();
        let Some((_, effects)) = chains.find(|(owner, _)| *owner == part) else {
            return TONEWOOD_ERR_RANGE;
        };
        let steps = f64::from(count.saturating_sub(1).max(1));
        for i in 0..count {
            let hz = low_hz * (high_hz / low_hz).powf(f64::from(i) / steps);
            let gain = eq_response_db(effects, hz, SampleRate::Hz48000);
            // SAFETY: per the caller.
            unsafe { db.add(i as usize).write(gain as f32) };
        }
        TONEWOOD_OK
    })
}

/// How many beats each of `count` bars from `first_bar` (1 or later) has.
///
/// # Safety
/// `song` must be null or an open song, `beats` null or writable for `count`
/// elements.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_bars(
    song: *const TonewoodSong,
    first_bar: i64,
    beats: *mut u32,
    count: u32,
) -> i32 {
    guard(TONEWOOD_ERR_INTERNAL, || {
        // SAFETY: per the caller.
        let Some(song) = (unsafe { song.as_ref() }) else {
            return TONEWOOD_ERR_NULL;
        };
        if beats.is_null() {
            return TONEWOOD_ERR_NULL;
        }
        if first_bar < 1 {
            return TONEWOOD_ERR_RANGE;
        }
        let written = song.with_map(None, |map| {
            let mut tick = bar_start(map, first_bar);
            for i in 0..count as usize {
                let (end, n) = bar_of(map, map.beat_at(tick));
                // SAFETY: per the caller.
                unsafe { beats.add(i).write(n) };
                tick = end;
            }
        });
        written.map_or(TONEWOOD_ERR_INTERNAL, |()| TONEWOOD_OK)
    })
}

/// Plays the recordings of `song` as it is now, and makes the click follow its
/// tempo and time signatures, on the open device and any opened later. Null
/// plays none, with the click at `tonewood_set_bpm`'s steady tempo. Call it
/// again after each edit, which is then heard without stopping.
///
/// The result only answers for the click. The recordings are read meanwhile,
/// and a `TONEWOOD_EVENT_SONG` tells what became of them each time; playing
/// waits for a song that is read for the first time. A song may be closed while
/// it plays, but its folder must stay where it is.
///
/// # Safety
/// `bridge` must be null or live, `song` null or an open song.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_song(
    bridge: *const TonewoodBridge,
    song: *const TonewoodSong,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            let song = song.as_ref().map(|s| SongRef {
                id: s.id,
                bundle: s.bundle.clone(),
                song: s.shown(),
                looped: None,
            });
            Some(Command::Song(song))
        })
    }
}

/// Has every MIDI keyboard play the instrument of `part` as it is played, in the
/// song given with `tonewood_set_song`, on the open device and any opened later.
/// It is heard stopped and along with the song, through the part's effects,
/// level and room, and follows each edit given with `tonewood_set_song`.
///
/// Keys that are down when the part changes are let go. A part without an
/// instrument is silent, or with a nonzero `or_piano` an electric piano. If only
/// its lanes have instruments, the first of those plays. 0, or a part that the
/// song does not have, plays nothing. Drum pads, on MIDI channel 10, are not
/// heard.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_live_part(
    bridge: *const TonewoodBridge,
    part: u64,
    or_piano: u32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            let or_piano = or_piano != 0;
            let part = (part != 0).then_some(LivePart { part, or_piano });
            Some(Command::LivePart(part))
        })
    }
}

/// As `tonewood_set_song`, but with nothing of `part`'s own recordings from
/// transport frame `from_frame` up to `to_frame`, at `sample_rate_hz`: what to
/// play along with while that is recorded anew. The song itself does not
/// change; give it again with `tonewood_set_song` afterwards. Returns 0 if
/// there is no such part or rate.
///
/// # Safety
/// `bridge` must be null or live, `song` null or an open song.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_song_without(
    bridge: *const TonewoodBridge,
    song: *const TonewoodSong,
    part: u64,
    sample_rate_hz: u32,
    from_frame: u64,
    to_frame: u64,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        song_without(
            bridge,
            song,
            part,
            sample_rate_hz,
            [from_frame, to_frame],
            false,
        )
    }
}

/// As `tonewood_set_song_without`, but without `part`'s own notes there instead
/// of its recordings: for `tonewood_start_notes`. `to_frame` may be past the end
/// of the song.
///
/// # Safety
/// As for `tonewood_set_song_without`.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_song_without_notes(
    bridge: *const TonewoodBridge,
    song: *const TonewoodSong,
    part: u64,
    sample_rate_hz: u32,
    from_frame: u64,
    to_frame: u64,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            let song = song.as_ref()?;
            let rate = SampleRate::try_from_hz(sample_rate_hz).ok()?;
            let stretch = Stretch {
                from: from_frame,
                to: to_frame,
            };
            let left = tonewood_project::without_notes(&song.shown(), part, rate, stretch).ok()?;
            Some(Command::Song(Some(SongRef {
                id: song.id,
                bundle: song.bundle.clone(),
                song: Arc::new(left),
                looped: None,
            })))
        })
    }
}

/// As `tonewood_set_song_without`, and with those frames repeated without a gap
/// once they are reached. The transport position goes on counting: at `to_frame`
/// and past it, it is the song at `from_frame` that is heard, then on from
/// there, again and again. A take is one file over all the passes, to be added
/// with `tonewood_song_add_looped`. Give it while stopped. Returns 0 if the
/// stretch is empty, too.
///
/// # Safety
/// `bridge` must be null or live, `song` null or an open song.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_song_looped(
    bridge: *const TonewoodBridge,
    song: *const TonewoodSong,
    part: u64,
    sample_rate_hz: u32,
    from_frame: u64,
    to_frame: u64,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        song_without(
            bridge,
            song,
            part,
            sample_rate_hz,
            [from_frame, to_frame],
            true,
        )
    }
}

/// # Safety
/// As for `tonewood_set_song_without`.
unsafe fn song_without(
    bridge: *const TonewoodBridge,
    song: *const TonewoodSong,
    part: u64,
    sample_rate_hz: u32,
    [from, to]: [u64; 2],
    repeats: bool,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            let song = song.as_ref()?;
            let rate = SampleRate::try_from_hz(sample_rate_hz).ok()?;
            let looped = if repeats {
                Some(Loop::new(from.try_into().ok()?, to.try_into().ok()?)?)
            } else {
                None
            };
            let stretch = Stretch { from, to };
            let left = tonewood_project::without(&song.shown(), part, rate, stretch).ok()?;
            Some(Command::Song(Some(SongRef {
                id: song.id,
                bundle: song.bundle.clone(),
                song: Arc::new(left),
                looped,
            })))
        })
    }
}
