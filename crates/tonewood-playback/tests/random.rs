//! Random songs played with random block sizes, locates and edits, against the
//! reference mixer.

mod common;

use common::*;
use tonewood_dsp::{SampleRate, WavBitDepth};
use tonewood_project::{Id, Position, PPQ};

/// A clip's trim, fades, gain and place, all within its take.
fn shape(rig: &mut Rig, random: &mut Random, index: usize, section: Id) {
    let take = rig.song.clips[index].take;
    let frames = rig.song.take(take).unwrap().frames as i64;
    let length = random.range(1, frames);
    let fade_in = random.range(0, length);
    let clip = &mut rig.song.clips[index];
    clip.source_offset_frames = random.range(0, frames - length) as u64;
    clip.length_frames = length as u64;
    clip.fade_in_frames = fade_in as u64;
    clip.fade_out_frames = random.range(0, length - fade_in) as u64;
    clip.gain_centi_db = [0, random.range(-2400, 600) as i32][random.range(0, 1) as usize];
    clip.at = match random.range(0, 1) {
        0 => Position::in_song(random.range(0, 1200)),
        _ => Position::in_section(section, random.range(-200, 1000)),
    };
}

fn add_clip(rig: &mut Rig, random: &mut Random, lanes: &[Id], takes: &[Id], section: Id) {
    // Part 0 has loose clips only, part 1 lanes only, part 2 both.
    let (part, lane) = [
        (0, None),
        (1, Some(lanes[0])),
        (1, Some(lanes[1])),
        (2, None),
        (2, Some(lanes[2])),
    ][random.range(0, 4) as usize];
    let take = takes[random.range(0, takes.len() as i64 - 1) as usize];
    rig.clip(part, lane, take, 0);
    let index = rig.song.clips.len() - 1;
    shape(rig, random, index, section);
}

fn change(rig: &mut Rig, random: &mut Random, lanes: &[Id], takes: &[Id], section: Id) {
    let clips = rig.song.clips.len() as i64;
    let part = random.range(0, 2) as usize;
    match random.range(0, 10) {
        0 => add_clip(rig, random, lanes, takes, section),
        1 if clips > 0 => {
            rig.song.clips.remove(random.range(0, clips - 1) as usize);
        }
        2 if clips > 0 => {
            let index = random.range(0, clips - 1) as usize;
            shape(rig, random, index, section);
        }
        3 => rig.song.parts[part].level_centi_db = random.range(-12_000, 600) as i32,
        4 => rig.song.parts[part].pan = random.range(-1000, 1000) as i32,
        5 => rig.song.parts[part].mute = !rig.song.parts[part].mute,
        6 => rig.song.parts[part].solo = random.range(0, 3) == 0,
        7 => {
            let part = 1 + random.range(0, 1) as usize;
            for lane in &mut rig.song.parts[part].lanes {
                lane.blend = random.range(0, 1000) as i32;
                lane.pan = (random.range(0, 2) > 0).then(|| random.range(-1000, 1000) as i32);
            }
        }
        9 => {
            for lane in &mut rig.song.parts[1].lanes {
                lane.turned_over = random.range(0, 1) == 0;
                lane.shift_frames = random.range(-300, 300) as i32;
            }
        }
        // Every clip in or after the section moves.
        8 => rig.song.header.tempo_milli_bpm = random.range(80_000, 160_000) as u32,
        _ => {
            // Two changes in one edit.
            add_clip(rig, random, lanes, takes, section);
            rig.song.parts[part].level_centi_db = 0;
        }
    }
}

#[test]
fn playback_matches_a_mixer_that_holds_the_whole_song_in_memory() {
    for seed in 0..24_u64 {
        let mut random = Random::new(seed);
        let mut rig = Rig::new("random");
        let section = rig.section(16 * PPQ);
        let lanes = [rig.lane(1, 500), rig.lane(1, 250), rig.lane(2, 900)];
        let takes: Vec<Id> = (0..5)
            .map(|_| {
                let frames = random.range(200, 12_000) as usize;
                let channels: Vec<Vec<f32>> = (0..random.range(1, 2))
                    .map(|_| noise(&mut random, frames, 0.3))
                    .collect();
                let depth = [WavBitDepth::Float32, WavBitDepth::Pcm24];
                let depth = depth[random.range(0, 1) as usize];
                rig.take_at(&channels, depth, SampleRate::Hz48000)
            })
            .collect();
        for _ in 0..random.range(0, 40) {
            add_clip(&mut rig, &mut random, &lanes, &takes, section);
        }
        let (mut player, mut audio) = rig.open(config());
        let mut reference = Reference::new(&rig);
        audio.play();
        let mut transport = Transport::default();
        transport.play();
        for turn in 0..60 {
            match random.range(0, 9) {
                0 => {
                    let to = random.range(-6000, 32_000);
                    audio.locate(to);
                    transport.locate(to);
                }
                1 | 2 => {
                    change(&mut rig, &mut random, &lanes, &takes, section);
                    player.update(&rig.song).unwrap();
                    reference.update(&rig);
                }
                3 => {
                    // Often shorter than the fade-out.
                    audio.stop();
                    transport.stop();
                    let frames = random.range(0, 1000) as usize;
                    let got = step(&mut player, &mut audio, frames);
                    let want = transport.play_block(&mut reference, frames);
                    assert_same(&got, &want, &format!("seed {seed} turn {turn} stopping"));
                    audio.play();
                    transport.play();
                }
                _ => {}
            }
            let frames = random.range(1, 3000) as usize;
            let got = step(&mut player, &mut audio, frames);
            let position = transport.position;
            let want = transport.play_block(&mut reference, frames);
            assert_same(
                &got,
                &want,
                &format!("seed {seed} turn {turn} at {position}"),
            );
            assert_eq!(audio.position(), transport.position);
        }
        assert_eq!(audio.underrun_frames(), 0, "seed {seed}");
        assert!(player.problems().is_empty(), "{:?}", player.problems());
    }
}
