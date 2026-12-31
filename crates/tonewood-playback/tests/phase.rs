//! Which lanes of a song are compared, and where.

mod common;

use common::{noise, Random, Rig, TICK};
use tonewood_dsp::PhaseVerdict;
use tonewood_playback::{phase_check, PhaseCheck, PhasePair, ProblemKind};
use tonewood_project::{Id, Op};

const FRAMES: usize = 200_000;

fn check(rig: &Rig) -> PhaseCheck {
    phase_check(&rig.dir, &rig.song).expect("check")
}

/// What was heard, `late` frames late and times `gain`.
fn heard(x: &[f32], late: usize, gain: f32) -> Vec<f32> {
    let silence = std::iter::repeat(0.0).take(late);
    let sound = x.iter().map(|x| x * gain);
    silence.chain(sound).take(x.len()).collect()
}

/// A part with two lanes that recorded the same.
fn two_mics(tag: &str, late: usize, gain: f32) -> (Rig, [Id; 2], [Id; 2]) {
    let mut rig = Rig::new(tag);
    let played = noise(&mut Random::new(1), FRAMES, 0.3);
    let lanes = [rig.lane(1, 500), rig.lane(1, 500)];
    let takes = [
        rig.take(std::slice::from_ref(&played)),
        rig.take(&[heard(&played, late, gain)]),
    ];
    (rig, lanes, takes)
}

fn only(check: &PhaseCheck) -> &PhasePair {
    assert_eq!(check.problems.len(), 0);
    assert_eq!(check.pairs.len(), 1, "{check:?}");
    &check.pairs[0]
}

#[test]
fn it_goes_by_where_the_clips_lie() {
    let (mut rig, lanes, takes) = two_mics("place", 100, -1.0);
    rig.clip(1, Some(lanes[0]), takes[0], 400);
    rig.clip(1, Some(lanes[1]), takes[1], 400);
    let found = check(&rig);
    let pair = only(&found);
    assert_eq!((pair.lanes, pair.takes), (lanes, takes));
    assert_eq!(pair.part, rig.part(1));
    assert_eq!(pair.from, 400 * TICK);
    let report = pair.report.expect("enough");
    assert!((report.late - 100.0).abs() < 0.01 && report.flipped);
    assert_eq!(report.verdict(), PhaseVerdict::TurnOverAndLineUp);

    // Moved to where it belongs: by ticks, and by frames of the take.
    rig.song.clips[1].at.tick -= 100 / TICK;
    let report = only(&check(&rig)).report.expect("enough");
    assert!(report.late.abs() < 0.01, "{report:?}");
    assert_eq!(report.verdict(), PhaseVerdict::TurnOver);
    rig.song.clips[1].at.tick += 100 / TICK;
    rig.song.clips[1].source_offset_frames = 100;
    rig.song.clips[1].length_frames -= 100;
    let report = only(&check(&rig)).report.expect("enough");
    assert_eq!(report.verdict(), PhaseVerdict::TurnOver);
}

#[test]
fn its_remedy_puts_the_song_right() {
    let (mut rig, lanes, takes) = two_mics("remedy", 60, -1.0);
    rig.clip(1, Some(lanes[0]), takes[0], 40);
    rig.clip(1, Some(lanes[1]), takes[1], 40);
    // Whatever was set before counts too.
    rig.song.parts[1].lanes[1].shift_frames = 25;
    let power = |rig: &Rig| {
        let [left, _] = rig.render(common::config(), 512);
        left.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>()
    };
    let before = power(&rig);
    let remedy = only(&check(&rig)).remedy(&rig.song);
    let lane = lanes[1];
    let turn = Op::SetLaneTurnedOver {
        lane,
        turned_over: true,
    };
    let line_up = Op::SetLaneShift { lane, frames: -60 };
    assert_eq!(remedy, [turn, line_up]);
    let second = &mut rig.song.parts[1].lanes[1];
    (second.turned_over, second.shift_frames) = (true, -60);
    let found = check(&rig);
    let report = only(&found).report.expect("enough");
    assert_eq!(report.verdict(), PhaseVerdict::InStep);
    assert!(report.lost_db < 0.01, "{report:?}");
    assert_eq!(only(&found).remedy(&rig.song), []);
    // Noise of the two used to add up at random; now it doubles.
    let gained = 10.0 * (power(&rig) / before).log10();
    assert!((gained - 3.0).abs() < 0.3, "{gained}");

    // Too far to move as a whole.
    rig.song.parts[1].lanes[1].shift_frames = -9_600;
    rig.song.clips[1].at.tick += 9_600 / TICK;
    let pair = only(&check(&rig)).clone();
    assert_eq!(pair.remedy(&rig.song), []);
}

#[test]
fn a_shifted_lane_plays_all_of_itself_and_the_song_starts_where_it_did() {
    let (mut rig, lanes, takes) = two_mics("start", 0, 1.0);
    rig.clip(1, Some(lanes[1]), takes[1], 4);
    let plain = rig.render(common::config(), 512)[0].clone();
    let lane = &mut rig.song.parts[1].lanes[1];
    (lane.shift_frames, lane.turned_over) = (30, true);
    let moved = rig.render(common::config(), 512)[0].clone();
    let at = 4 * TICK as usize;
    for (i, x) in plain[at..at + FRAMES].iter().enumerate() {
        assert_eq!(moved[at + 30 + i], -x, "{i}");
    }
    // Pulled over the start of the song, what is before it is not heard.
    rig.song.parts[1].lanes[1].shift_frames = -120;
    let early = rig.render(common::config(), 512)[0].clone();
    assert_eq!(early[0], -plain[120]);
}

#[test]
fn blends_gains_fades_and_effects_do_not_matter() {
    let (mut rig, lanes, takes) = two_mics("mix", 40, 1.0);
    rig.clip(1, Some(lanes[0]), takes[0], 0);
    rig.clip(1, Some(lanes[1]), takes[1], 0);
    let plain = check(&rig);
    let clip = &mut rig.song.clips[1];
    (clip.gain_centi_db, clip.fade_in_frames) = (-1200, 50_000);
    rig.song.parts[1].lanes[0].blend = 0;
    rig.song.parts[1].lanes[1].pan = Some(1000);
    rig.effect(
        lanes[1],
        tonewood_project::EffectKind::Saturation,
        &[("drive_centi_db", 1200.into())],
    );
    assert_eq!(check(&rig), plain);
}

#[test]
fn a_split_leaves_one_pair_and_a_nudge_makes_another() {
    let (mut rig, lanes, takes) = two_mics("split", 0, 1.0);
    let half = FRAMES as u64 / 2;
    let second = (half as i64) / TICK;
    for (lane, take) in lanes.into_iter().zip(takes) {
        rig.clip(1, Some(lane), take, 0).length_frames = half;
        let clip = rig.clip(1, Some(lane), take, second);
        (clip.source_offset_frames, clip.length_frames) = (half, half);
    }
    let whole = check(&rig);
    let report = only(&whole).report.expect("enough");
    assert_eq!(report.verdict(), PhaseVerdict::InStep);

    // The last clip only, two ticks later.
    rig.song.clips[3].at.tick += 2;
    let found = check(&rig);
    let said: Vec<_> = found
        .pairs
        .iter()
        .map(|p| (p.from, p.report.expect("enough").late.round()))
        .collect();
    let there = second * TICK + 2 * TICK;
    assert_eq!(said, [(0, 0.0), (there, 2.0 * TICK as f64)]);
}

#[test]
fn only_lanes_that_can_share_a_performance_are_compared() {
    let (mut rig, lanes, takes) = two_mics("which", 0, 1.0);
    rig.clip(1, Some(lanes[0]), takes[0], 0);
    rig.clip(1, Some(lanes[1]), takes[1], 0);
    // In another part, in no lane, and after the others have ended.
    let elsewhere = rig.lane(2, 500);
    rig.clip(2, Some(elsewhere), takes[1], 0);
    rig.clip(1, None, takes[1], 0);
    let later = rig.lane(1, 500);
    rig.clip(1, Some(later), takes[1], FRAMES as i64 / TICK);
    only(&check(&rig));

    // Someone else's playing is compared, and told apart.
    let other = noise(&mut Random::new(2), FRAMES, 0.3);
    let other = rig.take(&[other]);
    let lane = rig.lane(1, 500);
    rig.clip(1, Some(lane), other, 0);
    let found = check(&rig);
    let verdicts: Vec<_> = found
        .pairs
        .iter()
        .map(|p| p.report.expect("enough").verdict())
        .collect();
    use PhaseVerdict::{InStep, Unrelated};
    assert_eq!(verdicts, [InStep, Unrelated, Unrelated]);

    // Voices are meant to differ.
    for lane in &mut rig.song.parts[1].lanes {
        lane.voice = Some("double".into());
    }
    assert_eq!(check(&rig), PhaseCheck::default());
}

#[test]
fn a_moment_together_is_too_little_and_a_lost_file_is_said() {
    let (mut rig, lanes, takes) = two_mics("little", 0, 1.0);
    rig.clip(1, Some(lanes[0]), takes[0], 0);
    rig.clip(1, Some(lanes[1]), takes[1], 0).length_frames = 9_000;
    assert_eq!(only(&check(&rig)).report, None);

    std::fs::remove_file(rig.path(takes[1])).expect("remove");
    let found = check(&rig);
    assert_eq!(found.pairs, []);
    let problem = found.problems.first().expect("a problem");
    assert_eq!(problem.kind, ProblemKind::Missing);
}

#[test]
fn a_long_recording_is_sampled_all_through() {
    let mut rig = Rig::new("long");
    let lanes = [rig.lane(5, 500), rig.lane(5, 500)];
    // Three times as long as what is looked at, with sound only at the end.
    let end = 20 * 48_000;
    let sound = noise(&mut Random::new(3), end, 0.3);
    let quiet = vec![0.0; 9 * end];
    for (lane, late) in lanes.into_iter().zip([0, 30]) {
        let take = rig.take(&[[quiet.clone(), heard(&sound, late, 1.0)].concat()]);
        rig.clip(5, Some(lane), take, 0);
    }
    let report = only(&check(&rig)).report.expect("enough");
    assert!((report.late - 30.0).abs() < 0.01, "{report:?}");
}
