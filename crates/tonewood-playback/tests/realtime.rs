//! The audio half never allocates, including while plans are swapped under it.
//! Under `RTSAN_ENABLE=1` the same calls are checked for locks and syscalls.

mod common;

use common::*;
use tonewood_dsp::ClearBand;
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};
use tonewood_playback::PlayerConfig;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn the_audio_half_never_allocates() {
    for worker_threads in [0, 2] {
        let mut rig = Rig::new("alloc");
        let take = rig.take(&[vec![0.25; 30_000], vec![0.125; 30_000]]);
        let lane = rig.lane(1, 700);
        rig.clip(0, None, take, 0);
        rig.clip(1, Some(lane), take, 10);
        rig.song.parts[1].distance = 700;
        rig.make_room(0, lane, ClearBand::Vocal, 600);
        let (mut player, mut audio) = rig.open(PlayerConfig {
            worker_threads,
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
                audio.position();
            });
        }
        assert!(spare[..3000].iter().all(|&x| x == 0.0));
    }
}
