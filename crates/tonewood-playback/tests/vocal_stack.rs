//! Voices of a stack between left and right, and stepping back while another
//! is recorded.

mod common;

use common::*;
use tonewood_playback::{
    gain_from_centi_db, pan_gains, Player, PlayerAudio, PlayerConfig, STEP_BACK_CENTI_DB,
};
use tonewood_project::{EffectKind, Id, Voice};

const FRAMES: usize = 24_000;

/// Lead, two doubles and a high and a low harmony.
const STACK: [Voice; 5] = [
    Voice::Lead,
    Voice::Double,
    Voice::Double,
    Voice::High,
    Voice::Low,
];

fn stack(tag: &str) -> (Rig, Vec<Id>) {
    let mut rig = Rig::new(tag);
    let lanes = STACK.iter().map(|voice| {
        let lane = rig.lane(0, 500);
        let index = rig.song.parts[0].lanes.len() - 1;
        rig.song.parts[0].lanes[index].voice = Some(voice.name().into());
        lane
    });
    let lanes = lanes.collect();
    (rig, lanes)
}

/// The same with a steady 0.1 on each lane in `sung`.
fn sung(tag: &str, sung: &[usize]) -> (Rig, Vec<Id>) {
    let (mut rig, lanes) = stack(tag);
    let take = rig.take(&[vec![0.1; FRAMES]]);
    for &i in sung {
        rig.clip(0, Some(lanes[i]), take, 0);
    }
    (rig, lanes)
}

/// Blocks of 1000 frames, in one piece.
fn steps(player: &mut Player, audio: &mut PlayerAudio, blocks: usize) -> [Vec<f32>; 2] {
    let mut out = [Vec::new(), Vec::new()];
    for _ in 0..blocks {
        for (out, side) in out.iter_mut().zip(step(player, audio, 1000)) {
            out.extend(side);
        }
    }
    out
}

fn close(got: f32, want: f32, what: &str) {
    assert!((got - want).abs() < 1e-6, "{what}: {got}, not {want}");
}

#[test]
fn each_voice_is_heard_where_it_belongs() {
    for (i, pan) in [0, -800, 800, -500, 500].into_iter().enumerate() {
        let (rig, _) = sung("place", &[i]);
        let out = rig.render(config(), 512);
        for (side, gain) in out.iter().zip(pan_gains(pan)) {
            assert!(side.iter().all(|&x| x == 0.1 * gain), "lane {i}");
        }
    }
}

#[test]
fn a_song_without_voices_or_in_the_middle_is_untouched() {
    let (mut rig, lanes) = stack("null");
    let mut random = Random::new(5);
    let audio = [0, 1].map(|_| noise(&mut random, FRAMES, 0.3));
    let take = rig.take(&audio);
    rig.clip(0, Some(lanes[0]), take, 0);
    let out = rig.render(config(), 700);
    assert_same(&out, &audio, "the lead");
    for lane in &mut rig.song.parts[0].lanes {
        lane.voice = None;
    }
    assert_same(&rig.render(config(), 700), &audio, "no voice");
}

#[test]
fn others_step_back_while_a_harmony_is_recorded() {
    let back = gain_from_centi_db(STEP_BACK_CENTI_DB);
    assert_eq!(STEP_BACK_CENTI_DB, -900);
    // Which lane is recorded, and who steps back.
    for (recorded, stepped) in [
        (0, [0, 0, 0, 0, 0]),
        (1, [0, 0, 1, 1, 1]),
        (3, [0, 1, 1, 0, 1]),
        (4, [0, 1, 1, 1, 0]),
    ] {
        for (i, stepped) in stepped.into_iter().enumerate() {
            let (rig, lanes) = sung("back", &[i]);
            let plain = rig.render(config(), 512);
            let recording = Some(lanes[recorded]);
            let out = rig.render(
                PlayerConfig {
                    recording,
                    ..config()
                },
                512,
            );
            let gain = if stepped == 1 { back } else { 1.0 };
            for (got, plain) in out.iter().zip(&plain) {
                let what = format!("{i} while {recorded} is recorded");
                close(got[100], plain[100] * gain, &what);
                assert!(got.iter().all(|x| *x == got[0]), "{what}");
            }
        }
    }
}

#[test]
fn other_parts_and_a_lane_that_is_gone_change_nothing() {
    let (mut rig, lanes) = sung("elsewhere", &[0, 1, 2, 3, 4]);
    let other = rig.lane(1, 500);
    rig.song.parts[1].lanes[0].voice = Some("high".into());
    let plain = rig.render(config(), 512);
    for recording in [Some(other), Some(999), Some(rig.part(0)), None] {
        let out = rig.render(
            PlayerConfig {
                recording,
                ..config()
            },
            512,
        );
        assert_same(&out, &plain, &format!("{recording:?}"));
    }
    // It is not in the song, so neither is it in the next player.
    let (mut player, _audio) = rig.open(config());
    player.set_recording(&rig.song, Some(lanes[3]));
    assert_same(&rig.render(config(), 512), &plain, "a new player");
}

#[test]
fn stepping_back_glides_and_lasts_through_edits() {
    for effects in [false, true] {
        let (mut rig, lanes) = sung("glide", &[1]);
        if effects {
            // The graph then applies the gains, after the effect.
            rig.effect(lanes[1], EffectKind::Eq, &[]);
        }
        let (mut player, mut audio) = rig.open(config());
        fade_in(&mut player, &mut audio);
        let settled = |out: &[Vec<f32>; 2], gain: f32| {
            for (side, pan) in out.iter().zip(pan_gains(-800)) {
                close(side[side.len() - 1], 0.1 * pan * gain, "settled");
            }
        };
        let back = gain_from_centi_db(STEP_BACK_CENTI_DB);
        let mut last = step(&mut player, &mut audio, 64)[0][63];
        let mut smooth = |out: &[Vec<f32>; 2]| {
            for &x in &out[0] {
                // 5 ms to settle: at most 1/240 of the way in a frame.
                assert!((x - last).abs() < 0.1 * 1.4 / 200.0, "{last} to {x}");
                last = x;
            }
        };
        player.set_recording(&rig.song, Some(lanes[3]));
        let out = steps(&mut player, &mut audio, 6);
        smooth(&out);
        settled(&out, back);

        rig.song.header.title = "Another".into();
        player.update(&rig.song).unwrap();
        let out = steps(&mut player, &mut audio, 1);
        smooth(&out);
        settled(&out, back);

        player.set_recording(&rig.song, None);
        let out = steps(&mut player, &mut audio, 6);
        smooth(&out);
        settled(&out, 1.0);
        assert_eq!(audio.underrun_frames(), 0);
    }
}

#[test]
fn the_same_at_any_block_size_with_workers_and_in_stems() {
    let (mut rig, lanes) = stack("blocks");
    let mut random = Random::new(9);
    for &lane in &lanes {
        let take = rig.take(&[noise(&mut random, FRAMES, 0.1)]);
        rig.clip(0, Some(lane), take, random.range(0, 40));
    }
    let settings = [
        ("frequency_centi_hz", 300_000.into()),
        ("gain_centi_db", 600.into()),
    ];
    rig.effect(lanes[3], EffectKind::Eq, &settings);
    let recording = Some(lanes[4]);
    let config = PlayerConfig {
        recording,
        ..config()
    };
    let want = rig.render(config, 512);
    for (worker_threads, block) in [(0, 1), (0, 1000), (2, 64), (2, 1024)] {
        let config = PlayerConfig {
            worker_threads,
            ..config
        };
        assert_same(&rig.render(config, block), &want, &format!("{block}"));
    }
    let stem = Some(rig.part(0));
    let config = PlayerConfig { stem, ..config };
    assert_same(&rig.render(config, 512), &want, "the only stem");
}

#[test]
fn a_voice_from_a_later_version_is_in_the_middle_and_said() {
    let (mut rig, _) = sung("later", &[3]);
    rig.song.parts[0].lanes[3].voice = Some("whistle".into());
    let (player, _audio) = rig.open(config());
    let notes = player.notes();
    assert!(
        notes.len() == 1 && notes[0].contains("whistle"),
        "{notes:?}"
    );
    let out = rig.render(config(), 512);
    assert_eq!((out[0][5], out[1][5]), (0.1, 0.1));
    rig.song.parts[0].lanes[3].pan = Some(100);
    let (player, _audio) = rig.open(config());
    assert!(player.notes().is_empty(), "{:?}", player.notes());
}
