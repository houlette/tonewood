//! Cost per block, measurement only: run with `--release --ignored
//! --nocapture`. Nothing here asserts on time.

mod common;

use std::time::{Duration, Instant};

use common::*;
use tonewood_dsp::ClearBand;
use tonewood_playback::PlayerConfig;
use tonewood_project::model::{Curve, CurvePoint, Extra, Target};

/// Six parts, all in the studio room and two of them making room, and `sources` lanes, each with back-to-back crossfaded clips.
fn song(sources: usize) -> Rig {
    let mut rig = Rig::new("timing");
    for part in &mut rig.song.parts {
        part.distance = 300;
    }
    let mut random = Random::new(1);
    let take = rig.take(&[
        noise(&mut random, 96_000, 0.1),
        noise(&mut random, 96_000, 0.1),
    ]);
    for s in 0..sources {
        let lane = rig.lane(s % 6, 500);
        for i in 0..6 {
            let clip = rig.clip(s % 6, Some(lane), take, i * 1800);
            clip.fade_in_frames = 3000;
            clip.fade_out_frames = 3000;
            clip.gain_centi_db = -100;
        }
    }
    for (part, band) in [(1, ClearBand::Vocal), (4, ClearBand::Kick)] {
        let key = rig.part(0);
        rig.make_room(part, key, band, 400);
    }
    rig
}

/// A curve for every control there is, none of them ever at rest.
fn move_everything(rig: &mut Rig) {
    let parts = rig.song.parts.iter().flat_map(|p| {
        let controls = ["level", "pan", "distance"].map(|c| (p.id, c));
        let lanes = p.lanes.iter().map(|l| (l.id, "blend"));
        controls.into_iter().chain(lanes)
    });
    let targets: Vec<_> = parts.collect();
    for (owner, control) in targets {
        let id = rig.id();
        let point = |tick, value| CurvePoint {
            tick,
            value,
            extra: Extra::new(),
        };
        rig.song.curves.push(Curve {
            id,
            arrangement: rig.song.arrangements[0].id,
            section: None,
            target: Target::new(Some(owner), control),
            points: vec![point(0, 100), point(50_000, 900)],
            extra: Extra::new(),
        });
    }
}

#[test]
#[ignore = "measurement only"]
fn cost_per_block() {
    for (sources, moving) in [(20, false), (128, false), (128, true)] {
        let mut rig = song(sources);
        if moving {
            move_everything(&mut rig);
        }
        for block in [64, 128, 512] {
            let (mut player, mut audio) = rig.open(PlayerConfig::default());
            audio.play();
            let (mut left, mut right) = (vec![0.0_f32; block], vec![0.0_f32; block]);
            let (mut mixing, mut worst) = (Duration::ZERO, Duration::ZERO);
            let mut disk = Duration::ZERO;
            let blocks = 192_000 / block;
            for _ in 0..blocks {
                let started = Instant::now();
                player.fill();
                disk += started.elapsed();
                let started = Instant::now();
                audio.process(&mut [&mut left, &mut right], block);
                let took = started.elapsed();
                mixing += took;
                worst = worst.max(took);
            }
            assert_eq!(audio.underrun_frames(), 0);
            let period = block as f64 / 48_000.0;
            let mean = mixing.as_secs_f64() / blocks as f64;
            println!(
                "{sources:>3} sources{}, {block:>3} frames: audio thread {:6.1} us mean, {:6.1} us \
                 worst, {:4.1}% of the period; disk side {:4.1}% of real time",
                if moving { ", all automated" } else { "" },
                mean * 1e6,
                worst.as_secs_f64() * 1e6,
                100.0 * mean / period,
                100.0 * disk.as_secs_f64() / (blocks as f64 * period),
            );
        }
    }
}
