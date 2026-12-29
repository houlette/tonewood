//! Distance and the shared studio room, as a player hears them.

mod common;

use common::*;
use tonewood_dsp::{SampleRate, StudioRoom};
use tonewood_playback::distance_gains;

const HZ: f64 = 48_000.0;

fn select(rig: &mut Rig, room: StudioRoom) {
    rig.song.header.studio_room = Some(room.name().into());
}

fn tone(hz: f64, frames: usize) -> Vec<f32> {
    let step = std::f64::consts::TAU * hz / HZ;
    (0..frames)
        .map(|i| 0.5 * (step * i as f64).sin() as f32)
        .collect()
}

fn energy(x: &[f32]) -> f64 {
    x.iter().map(|&x| f64::from(x).powi(2)).sum()
}

/// One noise clip per part for `parts` parts, a second long.
fn band(tag: &str, parts: usize) -> Rig {
    let mut rig = Rig::new(tag);
    let mut random = Random::new(9);
    for part in 0..parts {
        let take = rig.take(&[
            noise(&mut random, 48_000, 0.2),
            noise(&mut random, 48_000, 0.2),
        ]);
        rig.clip(part, None, take, 100 * part as i64);
    }
    rig
}

#[test]
fn with_every_part_close_no_room_is_heard_at_all() {
    let mut rig = band("dry", 3);
    let want = Reference::new(&rig).play(0, 60_000);
    let end = rig.open(config()).0.extent();
    for room in StudioRoom::ALL {
        select(&mut rig, room);
        let (mut player, mut audio) = rig.open(config());
        assert_eq!(player.extent(), end, "{room:?}");
        let got = render(&mut player, &mut audio, 0, 60_000, 512);
        assert_same(&got, &want, room.name());
    }
}

#[test]
fn direct_sound_stays_on_its_frame_and_the_room_follows_it() {
    let mut rig = Rig::new("impulse");
    let mut hit = vec![0.0; 100];
    hit[0] = 1.0;
    let take = rig.take(&[hit]);
    rig.clip(0, None, take, 40);
    let at = 40 * TICK as usize;
    for room in StudioRoom::ALL {
        select(&mut rig, room);
        for distance in [1, 500, 1000] {
            rig.song.parts[0].distance = distance;
            let out = rig.render(config(), 333);
            for side in &out {
                assert!(side[..at].iter().all(|&x| x == 0.0), "{room:?}: early");
                assert_eq!(side[at], distance_gains(distance)[0], "{room:?} {distance}");
                // The shortest reflection comes well after it.
                assert!(side[at + 1..at + 40].iter().all(|&x| x == 0.0));
                assert!(energy(&side[at + 40..]) > 0.0, "{room:?} {distance}");
            }
        }
    }
}

#[test]
fn further_back_is_less_direct_and_more_room() {
    let mut rig = Rig::new("ratio");
    let mut hit = vec![0.0; 100];
    hit[0] = 1.0;
    let take = rig.take(&[hit]);
    rig.clip(0, None, take, 0);
    let mut last = 0.0;
    for distance in [100, 300, 600, 1000] {
        rig.song.parts[0].distance = distance;
        let out = rig.render(config(), 512);
        let ratio = energy(&out[0][1..]) / energy(&out[0][..1]);
        assert!(ratio > 2.0 * last, "{distance}: {ratio} after {last}");
        last = ratio;
    }
}

#[test]
fn mud_and_sibilance_get_no_room() {
    let mut rig = Rig::new("bands");
    let takes = [60.0, 1000.0, 12_000.0].map(|hz| rig.take(&[tone(hz, 48_000)]));
    rig.clip(0, None, takes[0], 0);
    rig.song.parts[0].distance = 1000;
    for room in StudioRoom::ALL {
        select(&mut rig, room);
        // What rings on after the tone has ended, faded so as not to click.
        // The fades themselves spread it a little; the filter's own curve is
        // measured in `tonewood-dsp`.
        let tail = takes.map(|take| {
            let clip = &mut rig.song.clips[0];
            clip.take = take;
            clip.fade_in_frames = 4_800;
            clip.fade_out_frames = 4_800;
            energy(&rig.render(config(), 512)[0][48_000..])
        });
        assert!(tail[0] < tail[1] / 300.0, "{room:?} at 60 Hz: {tail:?}");
        assert!(tail[2] < tail[1] / 30.0, "{room:?} at 12 kHz: {tail:?}");
    }
}

#[test]
fn a_render_goes_on_until_the_room_has_died_away() {
    let mut rig = band("tail", 2);
    let dry = rig.open(config()).0.extent();
    for room in StudioRoom::ALL {
        select(&mut rig, room);
        // Of the two clips only the first, which ends sooner, is in the room.
        rig.song.parts[0].distance = 1000;
        let tail = room.tail_frames(SampleRate::Hz48000) as i64;
        let (mut player, mut audio) = rig.open(config());
        assert_eq!(player.extent(), (0, dry.1.max(48_000 + tail)));
        let out = render(&mut player, &mut audio, 0, 48_000 + tail, 512);
        let last = &out[0][out[0].len() - 480..];
        assert!(last.iter().all(|x| x.abs() < 1e-4), "{room:?}: cut off");
        // Dragged back to the front, there is nothing to wait for.
        rig.song.parts[0].distance = 0;
        player.update_mix(&rig.song);
        assert_eq!(player.extent(), dry);
    }
}

#[test]
fn the_room_is_shared_and_follows_the_faders() {
    let mut rig = band("shared", 2);
    select(&mut rig, StudioRoom::Booth);
    rig.song.parts[0].distance = 800;
    rig.song.parts[1].distance = 300;
    let whole = |rig: &Rig| {
        let (mut player, mut audio) = rig.open(config());
        render(&mut player, &mut audio, 0, 70_000, 512)
    };
    let both = whole(&rig);
    let alone = [0, 1].map(|part| {
        rig.song.parts[part].solo = true;
        let out = whole(&rig);
        rig.song.parts[part].solo = false;
        out
    });
    // One linear room: together is the sum of each alone.
    for side in 0..2 {
        for i in 0..70_000 {
            let sum = alone[0][side][i] + alone[1][side][i];
            assert!((both[side][i] - sum).abs() < 1e-5, "side {side} frame {i}");
        }
    }
    for part in &mut rig.song.parts {
        part.mute = true;
    }
    assert!(whole(&rig).iter().flatten().all(|&x| x == 0.0));
}

#[test]
fn block_sizes_and_workers_do_not_change_the_room() {
    let mut rig = band("blocks", 4);
    for (part, distance) in [250, 0, 1000, 600].into_iter().enumerate() {
        rig.song.parts[part].distance = distance;
        rig.song.parts[part].pan = 300 * part as i32 - 450;
    }
    let whole = rig.render(config(), 4096);
    for (block, worker_threads) in [(64, 1), (333, 3), (1, 0)] {
        let config = tonewood_playback::PlayerConfig {
            worker_threads,
            ..config()
        };
        assert_same(
            &rig.render(config, block),
            &whole,
            &format!("blocks of {block}, {worker_threads} worker(s)"),
        );
    }
}

/// Plays `rig` in blocks, calling `edit` before each with its index.
fn play_with(
    rig: &mut Rig,
    blocks: usize,
    mut edit: impl FnMut(usize, &mut Rig) -> bool,
) -> [Vec<f32>; 2] {
    let (mut player, mut audio) = rig.open(config());
    audio.play();
    let mut out = [Vec::new(), Vec::new()];
    for block in 0..blocks {
        if edit(block, rig) {
            player.update(&rig.song).expect("update");
        }
        for (out, got) in out.iter_mut().zip(step(&mut player, &mut audio, 500)) {
            out.extend(got);
        }
    }
    assert_eq!(audio.underrun_frames(), 0);
    out
}

#[test]
fn an_edit_elsewhere_does_not_disturb_the_ringing_room() {
    let mut rig = band("swap", 1);
    rig.song.parts[0].distance = 1000;
    let want = play_with(&mut rig, 160, |_, _| false);
    // Frame 48000 is the end of the clip: from there only the room sounds.
    assert!(energy(&want[0][50_000..60_000]) > 0.0);
    let take = rig.song.takes[0].id;
    let got = play_with(&mut rig, 160, |block, rig| {
        if block % 10 == 5 {
            // Far beyond what is played.
            rig.clip(block % 6, None, take, 100_000 + block as i64);
            return true;
        }
        false
    });
    assert_same(&got, &want, "edited while ringing");
}

#[test]
fn moving_a_part_or_changing_the_room_while_playing_does_not_click() {
    let mut rig = Rig::new("moves");
    let take = rig.take(&[tone(220.0, 96_000)]);
    rig.clip(0, None, take, 0).fade_in_frames = 4_800;
    let steepest = |out: &[Vec<f32>; 2]| {
        out.iter()
            .flat_map(|s| s.windows(2).map(|w| (w[1] - w[0]).abs()))
            .fold(0.0_f32, f32::max)
    };
    let mut steady = 0.0_f32;
    for room in StudioRoom::ALL {
        for distance in [0, 1000] {
            select(&mut rig, room);
            rig.song.parts[0].distance = distance;
            steady = steady.max(steepest(&play_with(&mut rig, 180, |_, _| false)));
        }
    }
    let moved = play_with(&mut rig, 180, |block, rig| {
        match block % 20 {
            0 => select(rig, StudioRoom::ALL[block / 20 % 3]),
            7 => rig.song.parts[0].distance = 1000,
            14 => rig.song.parts[0].distance = 0,
            _ => return false,
        }
        true
    });
    assert!(
        steepest(&moved) < 2.0 * steady,
        "a step of {} against {steady}",
        steepest(&moved)
    );
}

#[test]
fn nothing_rings_on_after_a_locate_or_a_stop() {
    let mut rig = band("locate", 1);
    rig.song.parts[0].distance = 1000;
    let (mut player, mut audio) = rig.open(config());
    fade_in(&mut player, &mut audio);
    for _ in 0..20 {
        step(&mut player, &mut audio, 1000);
    }
    // To where the song is silent.
    audio.locate(200_000);
    step(&mut player, &mut audio, FADE);
    let after = step(&mut player, &mut audio, 4000);
    assert!(after.iter().flatten().all(|&x| x == 0.0), "after a locate");

    // Playing on from a stop starts with an empty room, just as playing from
    // there does the first time.
    let resumed = |player: &mut _, audio: &mut tonewood_playback::PlayerAudio| {
        audio.play();
        // No more at a time than the ring holds when primed.
        let mut out = [Vec::new(), Vec::new()];
        for _ in 0..6 {
            for (out, got) in out.iter_mut().zip(step(player, audio, 1000)) {
                out.extend(got);
            }
        }
        out
    };
    audio.locate(10_000);
    for _ in 0..6 {
        step(&mut player, &mut audio, 1000);
    }
    audio.stop();
    step(&mut player, &mut audio, 1000);
    let at = audio.position();
    let got = resumed(&mut player, &mut audio);
    let (mut player, mut audio) = rig.open(config());
    audio.locate(at);
    let want = resumed(&mut player, &mut audio);
    assert_same(&got, &want, "after a stop");
}

#[test]
fn a_second_render_is_the_same_as_the_first() {
    let mut rig = band("again", 2);
    rig.song.parts[1].distance = 900;
    let (mut player, mut audio) = rig.open(config());
    // Ends in the middle of the sound.
    let first = render(&mut player, &mut audio, 0, 30_000, 512);
    let second = render(&mut player, &mut audio, 0, 30_000, 512);
    assert_same(&second, &first, "second render");
}
