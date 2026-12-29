//! "+ Make Room For...", as a player hears it.

mod common;

use common::*;
use tonewood_dsp::ClearBand::{Kick, Vocal};
use tonewood_dsp::{ClearBand, StudioRoom};
use tonewood_playback::PlayerConfig;
use tonewood_project::Id;

fn tone(hz: f64, level: f64, frames: usize) -> Vec<f32> {
    let step = std::f64::consts::TAU * hz / 48_000.0;
    (0..frames)
        .map(|i| (level * (step * i as f64).sin()) as f32)
        .collect()
}

fn db(x: &[f32], y: &[f32]) -> f64 {
    let e = |x: &[f32]| x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
    10.0 * (e(x) / e(y)).log10()
}

/// Guitar (part 1, left only) for two seconds, and a voice (a lane of part 0,
/// right only) for the first. Both at the centre of the vocal band.
fn duet(tag: &str) -> (Rig, Id) {
    let mut rig = Rig::new(tag);
    let silent = vec![0.0; 96_000];
    let guitar = rig.take(&[tone(1870.0, 0.25, 96_000), silent.clone()]);
    let voice = rig.take(&[silent[..48_000].to_vec(), tone(1870.0, 0.25, 48_000)]);
    let lead = rig.lane(0, 500);
    rig.clip(1, None, guitar, 0);
    rig.clip(0, Some(lead), voice, 0);
    (rig, lead)
}

const SUNG: std::ops::Range<usize> = 24_000..48_000;
const AFTER: std::ops::Range<usize> = 84_000..96_000;

#[test]
fn a_part_steps_back_only_while_the_other_is_heard() {
    let (mut rig, lead) = duet("sung");
    let plain = rig.render(config(), 512);
    for key in [lead, rig.part(0)] {
        rig.song.parts[1].make_room.clear();
        rig.make_room(1, key, Vocal, 600);
        let got = rig.render(config(), 512);
        let cut = db(&got[0][SUNG], &plain[0][SUNG]);
        assert!((cut + 7.96).abs() < 0.1, "{cut}");
        let after = db(&got[0][AFTER], &plain[0][AFTER]);
        assert!(after.abs() < 0.05, "{after}");
        assert_eq!(got[1], plain[1], "the voice itself changed");
    }
}

#[test]
fn what_is_not_heard_gets_no_room() {
    let (mut rig, lead) = duet("unheard");
    type Edit = fn(&mut Rig);
    let edits: [(&str, Edit); 5] = [
        ("muted", |r| r.song.parts[0].mute = true),
        ("not soloed", |r| r.song.parts[1].solo = true),
        ("fader down", |r| r.song.parts[0].level_centi_db = -12_000),
        ("lane down", |r| r.song.parts[0].lanes[0].blend = 0),
        ("no clips", |r| r.song.clips.retain(|c| c.lane.is_none())),
    ];
    let before = rig.song.clone();
    for (what, edit) in edits {
        rig.song = before.clone();
        edit(&mut rig);
        let want = rig.render(config(), 512);
        rig.make_room(1, lead, Vocal, 600);
        assert_same(&rig.render(config(), 512), &want, what);
    }
    // A quieter fader is still heard, and does not change how much room.
    rig.song = before;
    rig.song.parts[0].level_centi_db = -2000;
    let plain = rig.render(config(), 512);
    rig.make_room(1, lead, Vocal, 600);
    let cut = db(&rig.render(config(), 512)[0][SUNG], &plain[0][SUNG]);
    assert!((cut + 7.96).abs() < 0.1, "{cut}");
}

#[test]
fn amount_0_unknown_bands_and_removed_lanes_change_nothing() {
    let (mut rig, lead) = duet("nothing");
    let want = rig.render(config(), 512);
    rig.make_room(1, lead, Vocal, 0);
    rig.make_room(1, 999_999, Vocal, 600);
    rig.make_room(1, lead, Kick, 600);
    rig.song.parts[1].make_room[2].band = "cymbals".into();
    let (mut player, mut audio) = rig.open(config());
    let got = render(&mut player, &mut audio, 0, 96_000, 512);
    assert_same(
        &got,
        &[want[0][..96_000].to_vec(), want[1][..96_000].to_vec()],
        "nothing to do",
    );
    let notes = player.notes().join("\n");
    assert!(notes.contains("cymbals"), "{notes}");
}

/// Everything at once: two parts making room for each other, and one of them
/// in both bands, in the room.
fn busy(tag: &str) -> Rig {
    let mut rig = Rig::new(tag);
    let mut random = Random::new(5);
    for part in 0..3 {
        let take = rig.take(&[
            noise(&mut random, 40_000, 0.4),
            noise(&mut random, 40_000, 0.4),
        ]);
        let lane = (part > 0).then(|| rig.lane(part, 600));
        rig.clip(part, lane, take, 300 * part as i64);
    }
    let lane = rig.song.parts[2].lanes[0].id;
    let first = rig.part(0);
    rig.make_room(0, lane, Vocal, 500);
    rig.make_room(0, lane, Kick, 600);
    rig.make_room(2, first, Vocal, 300);
    rig.song.parts[2].distance = 400;
    rig
}

#[test]
fn block_sizes_and_workers_do_not_matter_and_a_second_render_is_the_same() {
    let rig = busy("blocks");
    let whole = rig.render(config(), 4096);
    for (block, worker_threads) in [(64, 1), (333, 3), (1, 0)] {
        let config = PlayerConfig {
            worker_threads,
            ..config()
        };
        let what = format!("blocks of {block}, {worker_threads} worker(s)");
        assert_same(&rig.render(config, block), &whole, &what);
    }
    let (mut player, mut audio) = rig.open(config());
    let first = render(&mut player, &mut audio, 0, 30_000, 512);
    let second = render(&mut player, &mut audio, 0, 30_000, 512);
    assert_same(&second, &first, "second render");
}

/// Plays `rig` in blocks of 500 frames, calling `edit` before each.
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
fn an_edit_elsewhere_does_not_disturb_it() {
    let mut rig = busy("swap");
    let want = play_with(&mut rig, 100, |_, _| false);
    let take = rig.song.takes[0].id;
    let got = play_with(&mut rig, 100, |block, rig| {
        if block % 10 == 5 {
            // Far beyond what is played, some of it in new parts.
            rig.clip(block % 6, None, take, 100_000 + block as i64);
        }
        block % 10 == 5
    });
    assert_same(&got, &want, "edited while carving");
}

#[test]
fn turning_it_on_and_off_while_playing_does_not_click() {
    // Low tones, so that a click stands out against their own slope.
    for (band, hz) in [(Kick, 74.0), (Vocal, 220.0)] {
        let mut rig = Rig::new("clicks");
        let bass = rig.take(&[tone(hz, 0.5, 96_000)]);
        let [low, high] = ClearBand::range_hz(band);
        let key = rig.take(&[tone((low * high).sqrt(), 0.5, 96_000)]);
        rig.clip(4, None, bass, 0);
        rig.clip(5, None, key, 0);
        let drums = rig.part(5);
        rig.song.parts[5].pan = 1000;
        let steepest = |out: &[f32]| {
            let steps = out.windows(2).map(|w| (w[1] - w[0]).abs());
            steps.fold(0.0_f32, f32::max)
        };
        let steady = steepest(&play_with(&mut rig, 180, |_, _| false)[0]);
        let mut cut = 0;
        let edited = play_with(&mut rig, 180, |block, rig| {
            match block % 20 {
                3 => rig.make_room(4, drums, band, 600),
                13 => rig.song.parts[4].make_room.clear(),
                _ => return false,
            }
            cut += 1;
            true
        });
        assert_eq!(cut, 18);
        let got = steepest(&edited[0]);
        assert!(got < 1.05 * steady, "{band:?}: {got} against {steady}");
    }
}

#[test]
fn stop_and_locate_start_afresh() {
    let rig = busy("locate");
    let (mut player, mut audio) = rig.open(config());
    let mut play = |from: i64| {
        audio.locate(from);
        step(&mut player, &mut audio, FADE);
        audio.play();
        let mut out = [Vec::new(), Vec::new()];
        for _ in 0..6 {
            for (out, got) in out.iter_mut().zip(step(&mut player, &mut audio, 1000)) {
                out.extend(got);
            }
        }
        audio.stop();
        step(&mut player, &mut audio, FADE);
        out
    };
    let first = play(9_000);
    play(20_000);
    assert_same(&play(9_000), &first, "played again");
}

#[test]
fn the_direct_sound_is_not_delayed_and_the_studio_room_hears_the_carved_part() {
    let (mut rig, lead) = duet("wet");
    rig.song.header.studio_room = Some(StudioRoom::Booth.name().into());
    rig.song.parts[1].distance = 1000;
    let mut hit = vec![0.0; 96_000];
    hit[30_000] = 1.0;
    let guitar = rig.take(&[hit]);
    rig.song.clips[0].take = guitar;
    rig.song.parts[0].pan = 0;
    let voice = rig.song.clips[1].clone();
    let alone = |rig: &mut Rig, carve: bool| {
        rig.song.parts[1].make_room.clear();
        if carve {
            rig.make_room(1, lead, Vocal, 600);
        }
        // Only the left side: the voice is on the right.
        rig.render(config(), 512)[0].clone()
    };
    let (dry, carved) = (alone(&mut rig, false), alone(&mut rig, true));
    let first = |x: &[f32]| x.iter().position(|&x| x != 0.0);
    assert_eq!((first(&dry), first(&carved)), (Some(30_000), Some(30_000)));
    let tail = 30_100..40_000;
    let room = db(&carved[tail.clone()], &dry[tail]);
    assert!(room < -1.0, "the room is as loud as before: {room} dB");
    assert_eq!(voice.length_frames, 48_000);
}
