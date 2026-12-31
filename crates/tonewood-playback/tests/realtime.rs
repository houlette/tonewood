//! The audio half never allocates, including while plans are swapped under it.
//! Under `RTSAN_ENABLE=1` the same calls are checked for locks and syscalls.

mod common;

use common::*;
use tonewood_dsp::ClearBand;
use tonewood_kernel::session::SongAudio;
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};
use tonewood_playback::{Loop, PlayerConfig};
use tonewood_project::model::{Adjustment, Curve, CurvePoint, Extra, FadeOut, Target};
use tonewood_project::EffectKind;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn the_audio_half_never_allocates() {
    let looped = Loop::new(400, 2_900);
    for (worker_threads, looped) in [(0, None), (2, None), (0, looped), (2, looped)] {
        let mut rig = Rig::new("alloc");
        let take = rig.take(&[vec![0.25; 30_000], vec![0.125; 30_000]]);
        let lane = rig.lane(1, 700);
        rig.clip(0, None, take, 0);
        rig.clip(1, Some(lane), take, 10);
        rig.song.parts[1].distance = 700;
        rig.make_room(0, lane, ClearBand::Vocal, 600);
        let (mut player, mut audio) = rig.open(PlayerConfig {
            worker_threads,
            looped,
            ..config()
        });
        let mut left = vec![0.0_f32; 3000];
        let mut right = vec![0.0_f32; 3000];
        let mut spare = vec![1.0_f32; 3000];
        for turn in 0..40 {
            // Every few turns the song changes shape, then shrinks again.
            if turn % 8 == 3 {
                rig.clip(2, None, take, turn);
                player.update(&rig.song).unwrap();
            }
            if turn % 8 == 7 {
                rig.song.clips.pop();
                rig.song.parts[0].level_centi_db -= 100;
                let whole = rig.part(0);
                if turn % 16 == 7 {
                    rig.make_room(1, whole, ClearBand::Kick, 300);
                } else {
                    rig.song.parts[1].make_room.clear();
                }
                let room = tonewood_dsp::StudioRoom::ALL[turn as usize / 8 % 3];
                rig.song.header.studio_room = Some(room.name().into());
                player.update(&rig.song).unwrap();
            }
            player.maintain();
            // Sometimes late, so that underruns are covered too.
            if turn % 5 != 0 {
                player.fill();
            }
            assert_zero_allocations("playback", || {
                if turn % 6 == 1 {
                    audio.stop();
                } else {
                    audio.play();
                }
                if turn % 9 == 2 {
                    audio.locate(turn * 100 - 500);
                }
                let frames = [1, 64, 700, 3000][turn as usize % 4];
                let mut outputs = [&mut left[..], &mut right[..], &mut spare[..]];
                audio.process(&mut outputs, frames);
                audio.is_primed();
                audio.underrun_frames();
                audio.place(audio.position() as u64);
            });
        }
        assert!(spare[..3000].iter().all(|&x| x == 0.0));
    }
}

/// The same with everything that can move moving, and edits swapping it.
#[test]
fn settings_that_change_over_the_song_never_allocate() {
    for worker_threads in [0, 2] {
        let mut rig = Rig::new("alloc_moving");
        let take = rig.take(&[vec![0.25; 60_000], vec![0.125; 60_000]]);
        let lane = rig.lane(1, 700);
        rig.clip(0, None, take, 0);
        rig.clip(1, Some(lane), take, 10);
        let (vocals, guitar) = (rig.part(0), rig.part(1));
        rig.make_room(1, vocals, ClearBand::Vocal, 600);
        let sections: Vec<_> = (0..8).map(|_| rig.section(300)).collect();
        let arrangement = rig.song.arrangements[0].id;
        for (i, &section) in sections.iter().enumerate() {
            let adjusted = [
                (vocals, "mute", i as i64 % 2),
                (vocals, "distance", 100 * i as i64),
                (lane, "blend", -90 * i as i64),
            ];
            for (owner, control, value) in adjusted {
                let id = rig.id();
                rig.song.adjustments.push(Adjustment {
                    id,
                    arrangement,
                    section,
                    target: Target::new(Some(owner), control),
                    value,
                    extra: Extra::new(),
                });
            }
        }
        for control in ["level", "pan"] {
            let id = rig.id();
            let point = |i: i64| CurvePoint {
                tick: 40 * i,
                value: -700 * (i % 2),
                extra: Extra::new(),
            };
            rig.song.curves.push(Curve {
                id,
                arrangement,
                section: None,
                target: Target::new(Some(guitar), control),
                points: (0..60).map(point).collect(),
                extra: Extra::new(),
            });
        }
        let (mut player, mut audio) = rig.open(PlayerConfig {
            worker_threads,
            ..config()
        });
        let mut left = vec![0.0_f32; 3000];
        let mut right = vec![0.0_f32; 3000];
        let mut heard = 0.0_f32;
        for turn in 0..60 {
            if turn % 4 == 1 {
                rig.song.arrangements[0].order.rotate_left(1);
                rig.song.curves[0].points[turn as usize % 60].value += 50;
                rig.song.arrangements[0].fade_out = (turn % 8 == 1).then(|| FadeOut {
                    start_ticks_before_end: 1800,
                    end_ticks_before_end: 200,
                    shape: "exponential".into(),
                    extra: Extra::new(),
                });
                player.update(&rig.song).unwrap();
            }
            if turn % 4 == 3 {
                rig.song.parts[0].level_centi_db -= 10;
                player.update_mix(&rig.song);
            }
            player.maintain();
            player.fill();
            assert_zero_allocations("automation", || {
                audio.play();
                if turn % 20 == 10 {
                    audio.locate(turn * 700);
                }
                if turn % 20 == 15 {
                    audio.stop();
                }
                let frames = [1, 64, 700, 1500][turn as usize % 4];
                audio.process(&mut [&mut left[..], &mut right[..]], frames);
            });
            heard = left.iter().fold(heard, |p, x| p.max(x.abs()));
        }
        assert!(heard > 0.1, "nothing was played");
    }
}

/// Every effect on lanes and parts, one listening to another, while they are
/// put in, set, moved and taken out.
#[test]
fn effects_never_allocate() {
    for worker_threads in [0, 2] {
        let mut rig = Rig::new("alloc_effects");
        let take = rig.take(&[vec![0.25; 90_000], vec![0.125; 90_000]]);
        let lane = rig.lane(1, 700);
        rig.clip(0, None, take, 0);
        rig.clip(1, Some(lane), take, 10);
        rig.song.parts[1].distance = 700;
        rig.make_room(0, lane, ClearBand::Vocal, 600);
        let owners = [rig.part(0), rig.part(1), lane];
        for owner in owners {
            for kind in EffectKind::ALL {
                rig.effect(owner, kind, &[]);
            }
        }
        let (mut player, mut audio) = rig.open(PlayerConfig {
            worker_threads,
            ..config()
        });
        let mut left = vec![0.0_f32; 3000];
        let mut right = vec![0.0_f32; 3000];
        let mut heard = 0.0_f32;
        for turn in 0..160_usize {
            let owner = owners[turn % 3];
            match turn % 8 {
                1 => {
                    let kind = EffectKind::ALL[turn / 8 % EffectKind::ALL.len()];
                    rig.effect(owner, kind, &[]);
                }
                2 => rig.chain(owner).rotate_left(1),
                3 => rig.chain(owner)[0].bypass ^= true,
                4 => rig.chain(owner)[1].blend = 10 * turn as i32,
                5 => drop(rig.chain(owner).remove(2)),
                6 => rig.song.header.tempo_milli_bpm += 1000,
                _ => {}
            }
            player.update(&rig.song).unwrap();
            player.maintain();
            player.fill();
            assert_zero_allocations("effects", || {
                audio.play();
                if turn % 20 == 10 {
                    audio.locate(turn as i64 * 700);
                }
                if turn % 20 == 15 {
                    audio.stop();
                }
                let frames = [1, 64, 700, 1500][turn / 3 % 4];
                audio.process(&mut [&mut left[..], &mut right[..]], frames);
            });
            heard = left.iter().fold(heard, |p, x| p.max(x.abs()));
        }
        assert!(heard > 0.1, "nothing was played");
    }
}

/// Lanes that move and step back, with and without effects.
#[test]
fn a_vocal_stack_never_allocates() {
    for worker_threads in [0, 2] {
        let mut rig = Rig::new("alloc_stack");
        let take = rig.take(&[vec![0.25; 60_000]]);
        let lanes = [0, 1, 2].map(|_| rig.lane(0, 500));
        for (i, lane) in lanes.into_iter().enumerate() {
            rig.song.parts[0].lanes[i].voice = Some(["double", "high", "low"][i].into());
            rig.clip(0, Some(lane), take, 0);
        }
        rig.effect(lanes[1], EffectKind::Compressor, &[]);
        let (mut player, mut audio) = rig.open(PlayerConfig {
            worker_threads,
            ..config()
        });
        let mut left = vec![0.0_f32; 1500];
        let mut right = vec![0.0_f32; 1500];
        for turn in 0..40 {
            if turn % 3 == 1 {
                let recording = (turn % 2 == 0).then_some(lanes[turn % 3]);
                player.set_recording(&rig.song, recording);
            }
            if turn % 5 == 2 {
                rig.song.parts[0].lanes[0].pan = (turn % 2 == 0).then_some(turn as i32 * 20);
                player.update(&rig.song).unwrap();
            }
            player.maintain();
            player.fill();
            assert_zero_allocations("vocal stack", || {
                audio.play();
                let frames = [1, 64, 700, 1500][turn % 4];
                audio.process(&mut [&mut left[..], &mut right[..]], frames);
            });
        }
        assert!(left[0].abs() > 0.05, "nothing was played");
    }
}
