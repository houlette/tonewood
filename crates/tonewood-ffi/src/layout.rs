//! What the app draws of a song: where its sections, clips and bars lie, and
//! what its recordings look like.

use std::ffi::{c_char, CString};
use std::sync::Arc;

use serde::Serialize;
use tonewood_dsp::SampleRate;
use tonewood_playback::ProblemKind;
use tonewood_project::{words, Song, Timeline};

use crate::guard;
use crate::song::{bad, bar_of, bar_start, report, TonewoodSong};
use crate::types::*;

/// Most peaks asked for at once.
const PEAKS_MAX: usize = 1 << 20;

/// What `tonewood_song_layout` returns. Times are frames at
/// `TONEWOOD_LAYOUT_RATE` from the start of the song.
#[derive(Serialize)]
struct Layout<'a> {
    sections: Vec<LaidSection<'a>>,
    clips: Vec<LaidClip>,
    note_clips: Vec<LaidNotes>,
    takes: Vec<LaidTake>,
    lanes: Vec<LaidLane>,
}

#[derive(Serialize)]
struct LaidLane {
    id: u64,
    pan: i32,
}

#[derive(Serialize)]
struct LaidSection<'a> {
    id: u64,
    name: &'a str,
    first_bar: i64,
    bars: i64,
    words: String,
    phrases: Vec<Phrase>,
}

#[derive(Serialize)]
struct Phrase {
    cells: Vec<LaidCell>,
}

#[derive(Serialize)]
struct LaidCell {
    at: f64,
    chord: Option<String>,
    words: String,
}

#[derive(Serialize)]
struct LaidClip {
    id: u64,
    start: i64,
    end: f64,
}

#[derive(Serialize)]
struct LaidNotes {
    id: u64,
    part: u64,
    lane: Option<u64>,
    start: i64,
    end: i64,
    /// Start, end and key.
    notes: Vec<(i64, i64, u8)>,
}

#[derive(Serialize)]
struct LaidTake {
    id: u64,
    part: u64,
    start: i64,
    end: f64,
    source_offset_frames: u64,
}

fn timeline(song: &Song) -> Option<Timeline> {
    let rate = SampleRate::try_from_hz(TONEWOOD_LAYOUT_RATE).ok()?;
    Timeline::new(song, song.header.active_arrangement, rate).ok()
}

fn layout(song: &Song) -> Option<Layout<'_>> {
    let timeline = timeline(song)?;
    let map = timeline.map();
    // From 0, and in parts of a bar.
    let bars = |tick: i64| {
        let bar = map.beat_at(tick.max(0)).bar;
        let start = bar_start(map, bar);
        let end = bar_of(map, map.beat_at(start)).0;
        (bar - 1) as f64 + (tick - start) as f64 / (end - start).max(1) as f64
    };
    let sections = timeline
        .sections()
        .iter()
        .filter_map(|placed| {
            let first_bar = map.beat_at(placed.start_tick).bar;
            let last = placed.start_tick + placed.length_ticks - 1;
            Some(LaidSection {
                id: placed.section,
                name: &song.section(placed.section)?.name,
                first_bar,
                bars: map.beat_at(last).bar - first_bar + 1,
                words: words::text(song, placed.section),
                phrases: words::phrases(song, placed.section)
                    .into_iter()
                    .map(|cells| Phrase {
                        cells: cells
                            .into_iter()
                            .map(|cell| LaidCell {
                                at: bars(placed.start_tick + cell.tick),
                                chord: cell.chord,
                                words: cell.words,
                            })
                            .collect(),
                    })
                    .collect(),
            })
        })
        .collect();
    // Recordings are never stretched, whatever the tempo does.
    let lasting = |frames: u64, rate: u32| {
        frames as f64 * f64::from(TONEWOOD_LAYOUT_RATE) / f64::from(rate.max(1))
    };
    let clips = song
        .clips
        .iter()
        .filter_map(|clip| {
            let take = song.takes.iter().find(|t| t.id == clip.take)?;
            let start = map.sample_of(timeline.tick_of(&clip.at)?);
            Some(LaidClip {
                id: clip.id,
                start,
                end: start as f64 + lasting(clip.length_frames, take.sample_rate),
            })
        })
        .collect();
    let note_clips = song
        .note_clips
        .iter()
        .filter_map(|clip| {
            song.part(clip.part)?;
            let start = timeline.tick_of(&clip.at)?;
            // Notes follow the tempo; what is past the clip's end is not heard.
            let frame = |tick: i64| map.sample_of(start + tick.min(clip.length_ticks));
            let heard = clip.notes.iter().filter(|n| n.tick < clip.length_ticks);
            Some(LaidNotes {
                id: clip.id,
                part: clip.part,
                lane: clip.lane,
                start: frame(0),
                end: frame(clip.length_ticks),
                notes: heard
                    .map(|n| {
                        let end = n.tick.saturating_add(n.length_ticks);
                        (frame(n.tick), frame(end), n.key)
                    })
                    .collect(),
            })
        })
        .collect();
    let takes = song
        .takes
        .iter()
        .flat_map(|take| {
            let homes = tonewood_project::homes_of(song, take.id);
            homes.into_iter().map(move |home| (take, home))
        })
        .filter_map(|(take, home)| {
            song.part(home.part)?;
            let start = map.sample_of(timeline.tick_of(&home.at)?);
            Some(LaidTake {
                id: take.id,
                part: home.part,
                start,
                end: start as f64 + lasting(home.length_frames, take.sample_rate),
                source_offset_frames: home.source_offset_frames,
            })
        })
        .collect();
    Some(Layout {
        sections,
        clips,
        note_clips,
        takes,
        lanes: (song.parts.iter().flat_map(|p| p.lane_pans()))
            .map(|(id, pan)| LaidLane { id, pan })
            .collect(),
    })
}

/// Where things lie in the active arrangement, as JSON to be freed with
/// `tonewood_string_free`; null if there is no song. An object of: `sections`
/// in playing order, with `id`, `name`, `first_bar` (the song's first is 1),
/// `bars`, `words` (as for `tonewood_song_set_words`) and `phrases`, each with
/// `cells`: some `words`, the `chord` over them, and `at`, how many bars into
/// the song they come, in parts of a bar; `clips`, those that play, with `id`, `start` and `end` in frames
/// at `TONEWOOD_LAYOUT_RATE`, whatever rate the song plays at; `note_clips`
/// likewise, with their `part`, their `lane` or null, and `notes`, each a list of its start, its end
/// and its key, 60 being middle C; `takes`,
/// where each recording was played as a whole, heard there or not, in several
/// pieces if its sections were moved apart: `id`, `part`,
/// `start`, `end` and `source_offset_frames`, its frame at `start`; and
/// `lanes`, each with its `id` and `pan`, where its voice or the user put it
/// within its part. Does not wait for the disk.
///
/// # Safety
/// `song` must be null or an open song.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_layout(song: *const TonewoodSong) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        // SAFETY: per the caller.
        let Some(song) = (unsafe { song.as_ref() }) else {
            return std::ptr::null_mut();
        };
        let song = song.shown();
        layout(&song)
            .and_then(|layout| serde_json::to_string(&layout).ok())
            .and_then(|json| CString::new(json).ok())
            .map_or(std::ptr::null_mut(), CString::into_raw)
    })
}

/// The frame, at `TONEWOOD_LAYOUT_RATE`, of each of `count` points from the
/// start of `first_bar` (1 or later), `per_bar` of them evenly spaced in each
/// bar. Between two of them time goes by evenly, near enough to draw. Does not
/// wait for the disk.
///
/// # Safety
/// `song` must be null or an open song, `frames` null or writable for `count`
/// elements.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_grid(
    song: *const TonewoodSong,
    first_bar: i64,
    per_bar: u32,
    frames: *mut i64,
    count: u32,
) -> i32 {
    guard(TONEWOOD_ERR_INTERNAL, || {
        // SAFETY: per the caller.
        let Some(song) = (unsafe { song.as_ref() }) else {
            return TONEWOOD_ERR_NULL;
        };
        if frames.is_null() {
            return TONEWOOD_ERR_NULL;
        }
        if first_bar < 1 || per_bar == 0 {
            return TONEWOOD_ERR_RANGE;
        }
        let song = song.shown();
        let Some(timeline) = timeline(&song) else {
            return TONEWOOD_ERR_INTERNAL;
        };
        let map = timeline.map();
        let mut start = bar_start(map, first_bar);
        let mut end = bar_of(map, map.beat_at(start)).0;
        for i in 0..count {
            let step = i % per_bar;
            if step == 0 && i > 0 {
                start = end;
                end = bar_of(map, map.beat_at(start)).0;
            }
            let tick = start + (end - start) * i64::from(step) / i64::from(per_bar);
            // SAFETY: per the caller.
            unsafe { frames.add(i as usize).write(map.sample_of(tick)) };
        }
        TONEWOOD_OK
    })
}

/// The lowest and the highest sample (0 if all are above or below it), one after
/// the other, in each of `count` runs of `frames_per_peak` frames of the
/// recording `take`, from its frame `first_frame` on. Zeros past its end. Waits for the disk, but not for other
/// calls on the song: read a long recording piece by piece, off the main
/// thread. `TONEWOOD_SONG_AUDIO_MISSING` or `TONEWOOD_SONG_AUDIO_UNUSABLE` if
/// the recording cannot be played either.
///
/// # Safety
/// `song` must be null or an open song, `peaks` null or writable for twice
/// `count` elements, `result` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_song_waveform(
    song: *const TonewoodSong,
    take: u64,
    first_frame: u64,
    frames_per_peak: u32,
    peaks: *mut f32,
    count: u32,
    result: *mut TonewoodSongResult,
) {
    // SAFETY: per the caller.
    unsafe {
        report(result, || {
            let song = song.as_ref().ok_or_else(|| bad("no song"))?;
            let count = count as usize;
            if peaks.is_null() || frames_per_peak == 0 || count > PEAKS_MAX {
                return Err(bad("nowhere to put the waveform"));
            }
            let shown: Arc<Song> = song.shown();
            let take = shown.takes.iter().find(|t| t.id == take);
            let take = take.ok_or_else(|| bad("no such recording"))?;
            let mut found = vec![[0.0; 2]; count];
            let read = tonewood_playback::waveform(
                song.bundle(),
                take,
                first_frame,
                frames_per_peak,
                &mut found,
            );
            read.map_err(|problem| {
                let code = match problem {
                    ProblemKind::Missing => TONEWOOD_SONG_AUDIO_MISSING,
                    _ => TONEWOOD_SONG_AUDIO_UNUSABLE,
                };
                (code, problem.to_string())
            })?;
            for (i, pair) in found.iter().enumerate() {
                peaks.add(2 * i).cast::<[f32; 2]>().write_unaligned(*pair);
            }
            Ok(())
        });
    }
}
