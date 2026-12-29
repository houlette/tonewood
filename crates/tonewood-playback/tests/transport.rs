//! Play, stop and locate do not click, and say where they are.

mod common;

use common::*;
use tonewood_playback::{Player, PlayerAudio};

const LEVEL: f32 = 0.9;

/// Ten seconds as loud as it gets, on both sides.
fn steady(tag: &str) -> Rig {
    let mut rig = Rig::new(tag);
    let take = rig.take(&[vec![LEVEL; 480_000]]);
    rig.clip(0, None, take, 0);
    rig
}

#[derive(Clone, Copy)]
enum Do {
    Play,
    Stop,
    Locate(i64),
}

/// Runs `script`, whose times are output frames, in blocks of `block`.
fn perform(
    player: &mut Player,
    audio: &mut PlayerAudio,
    script: &[(usize, Do)],
    frames: usize,
    block: usize,
) -> [Vec<f32>; 2] {
    let mut out = [Vec::new(), Vec::new()];
    let mut script = script.iter().peekable();
    while out[0].len() < frames {
        let at = out[0].len();
        while let Some((_, what)) = script.next_if(|(when, _)| *when == at) {
            match *what {
                Do::Play => audio.play(),
                Do::Stop => audio.stop(),
                Do::Locate(frame) => audio.locate(frame),
            }
        }
        let next = script.peek().map_or(frames, |(when, _)| *when);
        let got = step(player, audio, block.min(next - at));
        for (side, got) in out.iter_mut().zip(got) {
            side.extend(got);
        }
    }
    out
}

/// Starts, stops and restarts, some in the middle of a fade.
const STOPS: [(usize, Do); 10] = [
    (100, Do::Play),
    (2000, Do::Stop),
    (3000, Do::Play),
    // Stopped 200 frames into a fade-in.
    (3200, Do::Stop),
    (4000, Do::Play),
    // Played again 50 frames into a fade-out.
    (6000, Do::Stop),
    (6050, Do::Play),
    (8000, Do::Stop),
    (8010, Do::Play),
    (8020, Do::Stop),
];

#[test]
fn no_step_on_a_loud_sustained_level_is_larger_than_the_fade_allows() {
    let rig = steady("clicks");
    let mut script = STOPS.to_vec();
    script.extend([
        (9000, Do::Play),
        (10_000, Do::Locate(200_000)),
        // Again during its fade-out, and then during the fade-in.
        (10_100, Do::Locate(100_000)),
        (10_700, Do::Locate(300_000)),
        (12_000, Do::Locate(5)),
        (12_001, Do::Stop),
        (12_002, Do::Locate(7000)),
        (13_000, Do::Play),
    ]);
    for block in [1, 64, 333, 5000] {
        let (mut player, mut audio) = rig.open(config());
        let out = perform(&mut player, &mut audio, &script, 15_000, block);
        let mut last = 0.0;
        let mut largest = 0.0_f32;
        for &x in &out[0] {
            largest = largest.max((x - last).abs());
            last = x;
        }
        let allowed = 1.5 * LEVEL / FADE as f32;
        assert!(largest <= allowed * 1.001, "{largest} in blocks of {block}");
        // It did play, and untouched once faded in.
        assert!(out[0].iter().filter(|&&x| x == LEVEL).count() > 5000);
        assert_eq!(out[0], out[1]);
        assert_eq!(audio.underrun_frames(), 0);
    }
}

#[test]
fn stopping_and_starting_sound_the_same_at_any_block_size() {
    let mut rig = Rig::new("stops");
    let mut random = Random::new(5);
    let take = rig.take(&[
        noise(&mut random, 30_000, 0.5),
        noise(&mut random, 30_000, 0.5),
    ]);
    rig.clip(0, None, take, 0);
    let run = |block| {
        let (mut player, mut audio) = rig.open(config());
        let out = perform(&mut player, &mut audio, &STOPS, 9000, block);
        (out, audio.position())
    };
    let (whole, end) = run(9000);
    for block in [1, 63, 480, 1024] {
        let (out, position) = run(block);
        assert_same(&out, &whole, "stops");
        assert_eq!(position, end);
    }
}

#[test]
fn a_locate_sounds_the_same_at_any_block_size_but_for_the_wait() {
    let mut rig = Rig::new("jumps");
    let mut random = Random::new(6);
    // No zeros in it, so silence is the wait and nothing else.
    let audio: Vec<f32> = (0..60_000)
        .map(|_| random.range(1000, 9000) as f32 / 10_000.0)
        .collect();
    let take = rig.take(std::slice::from_ref(&audio));
    rig.clip(0, None, take, 0);
    let script = [(0, Do::Play), (3000, Do::Locate(40_000))];
    for block in [1, 64, 479, 480, 481, 4096] {
        let (mut player, mut half) = rig.open(config());
        let out = perform(&mut player, &mut half, &script, 12_000, block);
        let out = &out[0];
        // The old place to the end of the fade-out, and never after it.
        for i in 0..3000 + FADE {
            let level = if i < 3000 { i } else { 2999 + FADE - i };
            assert_eq!(out[i], audio[i] * fade_level(level), "{block}: {i}");
        }
        // Then silence for less than a block, and the new place from its start.
        let rest = &out[3000 + FADE..];
        let played = (half.position() - 40_000) as usize;
        let wait = rest.len() - played;
        assert!(wait < block.max(2), "waited {wait} in blocks of {block}");
        assert!(rest[..wait].iter().all(|&x| x == 0.0));
        for (i, &x) in rest[wait..].iter().enumerate() {
            assert_eq!(x, audio[40_000 + i] * fade_level(i), "{block}: {i}");
        }
    }
}

#[test]
fn the_position_holds_through_a_fade_out_and_the_wait_for_the_disk() {
    let rig = steady("position");
    let (mut player, mut audio) = rig.open(config());
    // Not primed yet: it waits instead of playing silence past the start.
    audio.play();
    process(&mut audio, 1000);
    assert_eq!((audio.position(), audio.is_playing()), (0, true));
    // It moves with the audio through a fade-in.
    step(&mut player, &mut audio, 100);
    assert_eq!(audio.position(), 100);
    step(&mut player, &mut audio, 900);
    audio.stop();
    process(&mut audio, 100);
    assert_eq!((audio.position(), audio.is_playing()), (1000, false));
    // A locate is reported at once, though the fade-out is still sounding, and
    // the disk side is only sent there after it.
    audio.locate(50_000);
    assert_eq!(audio.position(), 50_000);
    player.fill();
    assert!(!audio.is_primed());
    assert!(process(&mut audio, FADE - 101)[0].iter().all(|&x| x > 0.0));
    assert!(!audio.is_primed());
    process(&mut audio, 1);
    player.fill();
    assert!(audio.is_primed());
    assert_eq!(audio.position(), 50_000);
    // Nothing of any of this counts as the disk being late.
    assert_eq!(audio.underrun_frames(), 0);
}

#[test]
fn a_render_has_no_fades_whatever_the_transport_was_doing() {
    let rig = steady("render");
    let (mut player, mut audio) = rig.open(config());
    let want = vec![LEVEL; 3000];
    for before in 0..4 {
        match before {
            0 => {}
            1 => fade_in(&mut player, &mut audio),
            2 => {
                // In a fade-out with a locate waiting behind it.
                fade_in(&mut player, &mut audio);
                audio.locate(9000);
                process(&mut audio, 10);
            }
            _ => audio.locate(77),
        }
        let out = render(&mut player, &mut audio, 1000, 4000, 256);
        assert_eq!(out[0], want, "{before}");
        // And nothing of it is left to sound.
        assert!(!audio.is_playing());
        assert_eq!(process(&mut audio, 1000)[0], vec![0.0; 1000]);
        assert_eq!(audio.position(), 4000);
    }
}

#[test]
fn an_edit_during_a_fade_out_is_heard_in_it_and_after_it() {
    let mut rig = steady("edit_fade");
    let (mut player, mut audio) = rig.open(config());
    fade_in(&mut player, &mut audio);
    audio.stop();
    process(&mut audio, 80);
    rig.song.clips[0].gain_centi_db = -2000;
    player.update(&rig.song).unwrap();
    let got = process(&mut audio, FADE - 80);
    for (i, &x) in got[0].iter().enumerate() {
        let want = LEVEL * 0.1 * fade_level(FADE - 81 - i);
        assert!((x - want).abs() < 1e-6, "{i}: {x} not {want}");
    }
    fade_in(&mut player, &mut audio);
    assert!((process(&mut audio, 1)[0][0] - LEVEL * 0.1).abs() < 1e-6);
    assert_eq!(audio.position(), 2 * FADE as i64 + 1);
    assert_eq!(audio.underrun_frames(), 0);
}
