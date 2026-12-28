//! A late disk, a real disk thread, and files that change under the player.

mod common;

use std::fs::{self, OpenOptions};
use std::time::{Duration, Instant};

use common::*;
use tonewood_playback::{Player, PlayerAudio, PlayerConfig, ProblemKind};
use tonewood_project::Id;

/// A take whose every frame says where it is, exactly, even summed eight
/// times.
fn ramp(frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (100_000 + i) as f32 / (1 << 24) as f32)
        .collect()
}

/// What `ramp` should sound like at `frame`, once.
fn value(frame: i64, frames: usize) -> f32 {
    if (0..frames as i64).contains(&frame) {
        (100_000 + frame) as f32 / (1 << 24) as f32
    } else {
        0.0
    }
}

#[test]
fn a_stalled_disk_is_silence_that_shifts_nothing() {
    let mut rig = Rig::new("stall");
    let take = rig.take(&[ramp(100_000)]);
    rig.clip(0, None, take, 0);
    let (mut player, mut audio) = rig.open(config());
    fade_in(&mut player, &mut audio);
    audio.locate(0);
    process(&mut audio, FADE);
    // Nothing has been read for the new place, so it waits there.
    assert_eq!(process(&mut audio, 700)[0], vec![0.0; 700]);
    assert_eq!((audio.position(), audio.underrun_frames()), (0, 0));
    let got = step(&mut player, &mut audio, 512);
    assert_eq!(got[0][FADE..], ramp(512)[FADE..]);
    // The disk stops. What was buffered plays, then silence.
    let got = process(&mut audio, 10_000);
    let buffered = got[0].iter().take_while(|&&x| x != 0.0).count();
    assert!((RING / 2..RING).contains(&buffered), "{buffered}");
    for (i, &x) in got[0].iter().enumerate().take(buffered) {
        assert_eq!(x, value(512 + i as i64, 100_000), "{i}");
    }
    assert!(got[0][buffered..].iter().all(|&x| x == 0.0));
    assert_eq!(audio.underrun_frames(), (10_000 - buffered) as u64);
    // It comes back: the audio is where the timeline says, not where it left.
    let got = step(&mut player, &mut audio, 512);
    let want: Vec<f32> = (10_512..11_024).map(|f| value(f, 100_000)).collect();
    assert_eq!(got[0], want);
    assert_eq!(audio.underrun_frames(), (10_000 - buffered) as u64);
}

const SOURCES: usize = 8;

/// How many of the sources are sounding at `frame`, played at `gain`;
/// anything that is not a whole number of them came from somewhere else.
fn sources_heard(x: f32, frame: i64, gain: f32, frames: usize) -> usize {
    let one = value(frame, frames);
    if one * gain == 0.0 {
        assert_eq!(x, 0.0, "sound at {frame}, where there is none");
        return SOURCES;
    }
    let n = (x / (one * gain)).round();
    assert!(
        n >= 0.0 && n <= SOURCES as f32 && n * one * gain == x,
        "stale or shifted audio at {frame}: {x} is {} sources",
        x / (one * gain)
    );
    n as usize
}

/// Sleeps rather than spins, so it cannot starve the disk thread.
fn wait_primed(audio: &mut PlayerAudio) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !audio.is_primed() {
        assert!(Instant::now() < deadline, "never primed");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_real_disk_thread_and_constant_locates_never_play_stale_audio() {
    const FRAMES: usize = 60_000;
    let mut rig = Rig::new("threaded");
    let take = rig.take(&[ramp(FRAMES)]);
    for _ in 0..SOURCES {
        let lane = rig.lane(0, 500);
        rig.clip(0, Some(lane), take, 0);
    }
    // Nothing here may depend on how fast the disk thread gets to run.
    let patient = PlayerConfig {
        prime_timeout: Duration::from_secs(60),
        ..config()
    };
    let (mut player, mut audio) = rig.open(patient);
    player.start_disk_thread().unwrap();
    audio.play();
    let mut random = Random::new(11);
    for turn in 0..300 {
        let at = random.range(-2000, FRAMES as i64);
        // Out of the old place, so that all that follows is the new one.
        audio.locate(at);
        process(&mut audio, FADE);
        // The disk thread may have been quick enough for it to have started.
        let mut level = (audio.position() - at) as usize;
        // Sometimes without waiting: whatever is there must still be right.
        let primed = turn % 3 == 0;
        if primed {
            wait_primed(&mut audio);
        }
        let before = audio.underrun_frames();
        // At most half a ring, which is what priming promises.
        for _ in 0..random.range(1, 4) {
            let position = audio.position();
            let frames = random.range(1, RING as i64 / 8) as usize;
            let got = process(&mut audio, frames);
            if audio.position() == position {
                // Still waiting for the disk.
                assert!(!primed && got[0].iter().all(|&x| x == 0.0));
                continue;
            }
            assert_eq!(audio.position(), position + frames as i64);
            for (i, &x) in got[0].iter().enumerate() {
                let gain = fade_level(level);
                level += 1;
                let heard = sources_heard(x, position + i as i64, gain, FRAMES);
                if primed {
                    assert_eq!(heard, SOURCES, "missing after priming, turn {turn}");
                }
            }
            if !primed && random.range(0, 1) == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        if primed {
            assert_eq!(audio.underrun_frames(), before);
        }
    }
    // Edits while the thread runs: the update waits for the new audio.
    audio.locate(1000);
    process(&mut audio, FADE);
    wait_primed(&mut audio);
    process(&mut audio, FADE);
    for edit in 1..10 {
        for clip in &mut rig.song.clips {
            clip.source_offset_frames = edit * 100;
            clip.length_frames = (FRAMES as u64) - edit * 100;
        }
        player.update(&rig.song).unwrap();
        let position = audio.position();
        let got = process(&mut audio, 500);
        for (i, &x) in got[0].iter().enumerate() {
            let want = value(position + i as i64 + edit as i64 * 100, FRAMES);
            assert_eq!(x, SOURCES as f32 * want, "edit {edit} frame {i}");
        }
        player.maintain();
        wait_primed(&mut audio);
    }
    assert!(player.problems().is_empty(), "{:?}", player.problems());
}

/// A song of one long take used twice, with a second take beside it.
fn two_takes(tag: &str) -> (Rig, Id, Id) {
    let mut rig = Rig::new(tag);
    let long = rig.take(&[ramp(40_000)]);
    let other = rig.take(&[vec![0.25; 80_000]]);
    rig.clip(0, None, long, 0);
    rig.clip(0, None, long, 2400);
    rig.clip(1, None, other, 0);
    (rig, long, other)
}

/// Plays on in small blocks and returns the whole output.
fn play(player: &mut Player, audio: &mut PlayerAudio, frames: usize) -> Vec<f32> {
    let mut out = Vec::new();
    while out.len() < frames {
        out.extend(step(player, audio, 500.min(frames - out.len()))[0].iter());
    }
    out
}

/// The second use of the long take starts at frame 60000.
const AGAIN: usize = 60_000;

#[test]
fn a_file_deleted_mid_play_silences_its_later_clips_and_is_named() {
    let (rig, long, _) = two_takes("deleted");
    let (mut player, mut audio) = rig.open(config());
    audio.play();
    play(&mut player, &mut audio, 1000);
    fs::remove_file(rig.path(long)).unwrap();
    let rest = play(&mut player, &mut audio, 99_000);
    // The first use was already open and plays out; the second cannot open.
    assert_eq!(rest[10_000 - 1000], value(10_000, 40_000) + 0.25);
    assert_eq!(rest[AGAIN + 500 - 1000], 0.25);
    assert_eq!(audio.underrun_frames(), 0);
    let problems = player.problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].kind, ProblemKind::Missing);
    assert_eq!(problems[0].clip, rig.song.clips[1].id);
    assert!(problems[0]
        .to_string()
        .contains(&format!("take-{long}.wav")));
}

#[test]
fn a_file_truncated_or_replaced_mid_play_is_silenced_and_named() {
    for replaced in [false, true] {
        let (mut rig, long, _) = two_takes("changed");
        let (mut player, mut audio) = rig.open(config());
        audio.play();
        play(&mut player, &mut audio, 1000);
        let path = rig.path(long);
        if replaced {
            // Another file of the same length under the same name.
            let other = rig.take(&[vec![0.5; 40_000]]);
            fs::rename(rig.path(other), &path).unwrap();
        } else {
            let file = OpenOptions::new().write(true).open(&path).unwrap();
            file.set_len(2000).unwrap();
        }
        // Back to the start, so that the file is opened again.
        audio.locate(0);
        process(&mut audio, FADE);
        let out = play(&mut player, &mut audio, 70_000);
        assert!(out[FADE..40_000].iter().all(|&x| x == 0.25), "{replaced}");
        assert_eq!(audio.underrun_frames(), 0);
        let problems = player.problems();
        let want = if replaced {
            ProblemKind::Changed
        } else {
            ProblemKind::Short
        };
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().all(|p| p.kind == want), "{problems:?}");
    }
}

#[test]
fn a_file_truncated_while_it_is_being_read_stops_there() {
    let (rig, long, _) = two_takes("cut");
    let (mut player, mut audio) = rig.open(config());
    audio.play();
    play(&mut player, &mut audio, 1000);
    let file = OpenOptions::new().write(true).open(rig.path(long)).unwrap();
    file.set_len(2000).unwrap();
    let out = play(&mut player, &mut audio, 20_000);
    // What had been buffered still plays; nothing wrong ever does.
    assert!(out[10_000..].iter().all(|&x| x == 0.25));
    assert_eq!(player.problems()[0].kind, ProblemKind::Short);
}

#[test]
fn files_bad_from_the_start_are_reported_and_the_rest_plays() {
    let mut rig = Rig::new("bad");
    let takes: Vec<Id> = (0..5).map(|_| rig.take(&[vec![0.125; 4000]])).collect();
    for (i, &take) in takes.iter().enumerate() {
        rig.clip(i, None, take, 0);
    }
    fs::remove_file(rig.path(takes[0])).unwrap();
    fs::write(rig.path(takes[1]), b"not audio").unwrap();
    // Fewer frames than the take says, and another channel count.
    rig.song.takes[2].frames = 5000;
    rig.song.takes[3].channels = 2;
    let (mut player, mut audio) = rig.open(config());
    let out = render(&mut player, &mut audio, 0, 4000, 256);
    assert_eq!(out[0], vec![0.125; 4000]);
    let kinds: Vec<ProblemKind> = player.problems().into_iter().map(|p| p.kind).collect();
    assert_eq!(kinds.len(), 4, "{kinds:?}");
    assert!(kinds.contains(&ProblemKind::Missing));
    assert!(kinds.contains(&ProblemKind::Short));
    assert!(kinds.contains(&ProblemKind::Changed));
    assert!(kinds
        .iter()
        .any(|k| matches!(k, ProblemKind::Unreadable(_))));
}

#[test]
fn a_small_open_file_limit_still_plays_every_overlapping_clip() {
    let mut rig = Rig::new("limit");
    for i in 0..40 {
        let take = rig.take(&[vec![1.0 / 64.0; 6000]]);
        rig.clip(i % 2, None, take, 0);
    }
    let limited = PlayerConfig {
        max_open_files: 3,
        ..config()
    };
    let (mut player, mut audio) = rig.open(limited);
    let out = render(&mut player, &mut audio, 0, 6000, 512);
    assert_eq!(out[0], vec![40.0 / 64.0; 6000]);
    assert_eq!(player.peak_open_files(), 3);
    assert!(player.problems().is_empty(), "{:?}", player.problems());
}

#[test]
fn a_replaced_file_plays_once_the_song_is_read_again() {
    let mut rig = Rig::new("reread");
    let take = rig.take(&[vec![0.25; 40_000]]);
    rig.clip(0, None, take, 0);
    let (mut player, mut audio) = rig.open(config());
    audio.play();
    // The old file is now open on the disk side.
    play(&mut player, &mut audio, 1000);
    let other = rig.take(&[vec![0.5; 40_000]]);
    fs::rename(rig.path(other), rig.path(take)).unwrap();
    player.update(&rig.song).unwrap();
    let got = play(&mut player, &mut audio, 1000);
    assert_eq!(got, vec![0.5; 1000]);
    assert!(player.problems().is_empty(), "{:?}", player.problems());
}
