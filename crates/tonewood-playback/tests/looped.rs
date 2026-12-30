//! Some frames of the song played over and over.

mod common;

use common::*;
use serde_json::json;
use tonewood_kernel::session::SongAudio;
use tonewood_playback::{Loop, PlayerConfig};
use tonewood_project::model::{Curve, CurvePoint, Extra};
use tonewood_project::{InstrumentKind, Target};

/// Where a loop cuts into a sound it is faded over 2 ms.
const EDGE: usize = 96;

fn looping(from: i64, to: i64) -> PlayerConfig {
    PlayerConfig {
        looped: Loop::new(from, to),
        ..config()
    }
}

/// `whole` with `from..to` repeated until there are `frames`.
fn unrolled(whole: &[Vec<f32>; 2], from: usize, to: usize, frames: usize) -> [Vec<f32>; 2] {
    let place = |n: usize| match n.checked_sub(to) {
        None => n,
        Some(over) => from + over % (to - from),
    };
    [0, 1].map(|side| (0..frames).map(|n| whole[side][place(n)]).collect())
}

fn played(rig: &Rig, config: PlayerConfig, frames: i64, block: usize) -> [Vec<f32>; 2] {
    let (mut player, mut audio) = rig.open(config);
    render(&mut player, &mut audio, 0, frames, block)
}

/// A clip, a lane that is turned and a level that moves, all of it at rest
/// where the loop starts over.
#[test]
fn every_pass_is_the_same_frame_for_frame() {
    let mut rig = Rig::new("loop");
    let mut random = Random::new(3);
    let take = rig.take(&[
        noise(&mut random, 9_000, 0.4),
        noise(&mut random, 9_000, 0.4),
    ]);
    let lane = rig.lane(1, 700);
    rig.clip(0, None, take, 100);
    rig.clip(1, Some(lane), take, 440);
    let (id, owner) = (rig.id(), rig.part(0));
    rig.song.curves.push(Curve {
        id,
        arrangement: rig.song.arrangements[0].id,
        section: None,
        target: Target::new(Some(owner), "level"),
        points: [(200, 0), (300, -1_200), (420, 0)]
            .map(|(tick, value)| CurvePoint {
                tick,
                value,
                extra: Extra::new(),
            })
            .into(),
        extra: Extra::new(),
    });
    // The second clip starts on the loop's last tick but one third.
    let whole = played(&rig, config(), 40_000, 512);
    // Shorter than a block, than a ring and than neither, and off the grid of
    // either.
    for (from, to) in [(2_500, 11_000), (2_501, 10_499), (1_000, 24_001)] {
        let mut rig_out = Vec::new();
        for block in [64, 333, 1024] {
            rig_out.push(played(&rig, looping(from, to), 60_000, block));
        }
        assert_same(&rig_out[1], &rig_out[0], "blocks of 333");
        assert_same(&rig_out[2], &rig_out[0], "blocks of 1024");
        let want = unrolled(&whole, from as usize, to as usize, 60_000);
        let (from, to) = (from as usize, to as usize);
        let mut compared = 0;
        for n in 0..60_000_usize {
            let near = match n.checked_sub(to) {
                None => to - n > EDGE,
                Some(over) => {
                    let into = over % (to - from);
                    into >= EDGE && to - from - into > EDGE
                }
            };
            if near {
                compared += 1;
                for side in 0..2 {
                    assert_eq!(rig_out[0][side][n], want[side][n], "{from}..{to} at {n}");
                }
            }
        }
        assert!(compared > 50_000);
    }
}

/// A sound that ends with the loop and one that begins with it are left alone;
/// one that goes on across either end is faded, so that it does not click.
#[test]
fn only_a_sound_that_is_cut_is_faded() {
    let mut rig = Rig::new("loop_edge");
    let short = rig.take(&[vec![0.5; 5_000]]);
    rig.clip(0, None, short, 200);
    let out = played(&rig, looping(5_000, 10_000), 20_000, 512);
    assert!(out[0][5_000..].iter().all(|&x| x == 0.5));

    let long = rig.take(&[vec![0.5; 20_000]]);
    rig.song.clips.clear();
    rig.clip(0, None, long, 0);
    let out = played(&rig, looping(5_000, 10_000), 20_000, 512);
    // Not where it only passes the start.
    assert!(out[0][..10_000 - EDGE].iter().all(|&x| x == 0.5));
    for end in [10_000, 15_000] {
        assert!(out[0][end - 1] < 0.05 && out[0][end] == 0.0);
    }
    let steepest = out[0].windows(2).map(|w| (w[1] - w[0]).abs());
    assert!(steepest.fold(0.0, f32::max) < 0.05);
}

#[test]
fn an_instrument_starts_afresh_with_every_pass() {
    let mut rig = Rig::new("loop_notes");
    let part = rig.part(0);
    rig.instrument(part, InstrumentKind::Organ, json!({}));
    // One chord on the loop's first frame and one that rings out before it ends.
    let chord = [(0, 200, 60, 100), (0, 200, 67, 100), (400, 200, 64, 100)];
    rig.notes(0, None, 400, 800, &chord);
    let (from, to) = (10_000_i64, 60_000_i64);
    let once = played(&rig, config(), to, 512);
    let out = played(&rig, looping(from, to), 160_000, 512);
    let first = &once[0][from as usize..to as usize];
    assert!(first.iter().any(|&x| x.abs() > 0.01));
    for pass in out[0][from as usize..].chunks(first.len()) {
        assert!(pass.len() == first.len());
        let differs = pass.iter().zip(first).position(|(a, b)| a != b);
        assert!(
            differs.is_none_or(|n| n >= first.len() - EDGE),
            "{differs:?}"
        );
    }
}

#[test]
fn positions_go_on_counting_and_have_a_place_in_the_song() {
    let mut rig = Rig::new("loop_place");
    let take = rig.take(&[vec![0.25; 9_000]]);
    rig.clip(0, None, take, 0);
    let (mut player, mut audio) = rig.open(looping(2_000, 5_000));
    audio.play();
    while audio.position() < 9_500 {
        step(&mut player, &mut audio, 500);
    }
    let song: &dyn SongAudio = &audio;
    assert_eq!(song.position(), 9_500);
    assert_eq!(song.place(1_000), (1_000, 4_000));
    assert_eq!(song.place(4_999), (4_999, 1));
    assert_eq!(song.place(5_000), (2_000, 3_000));
    assert_eq!(song.place(9_500), (3_500, 1_500));
    assert!(Loop::new(5, 5).is_none());
    assert!(Loop::new(i64::MIN, i64::MAX).is_none());

    let (_player, plain) = rig.open(config());
    assert_eq!(SongAudio::place(&plain, 9_500).0, 9_500);
}
