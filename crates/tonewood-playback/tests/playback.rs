//! Timing, the mix, transport, edits and what is reported.

mod common;

use common::*;
use tonewood_dsp::{ExportResampler, SampleRate, WavBitDepth};
use tonewood_playback::{PlaybackError, Player, PlayerConfig};
use tonewood_project::model::{
    Adjustment, Curve, CurvePoint, Extra, FadeOut, MixSnapshot, SnapshotValue, TempoPoint,
};
use tonewood_project::{Position, Target, PPQ};

fn stereo(seed: u64, frames: usize) -> Vec<Vec<f32>> {
    let mut random = Random::new(seed);
    vec![
        noise(&mut random, frames, 0.4),
        noise(&mut random, frames, 0.4),
    ]
}

#[test]
fn an_untouched_one_clip_song_plays_its_take_bit_for_bit() {
    for (channels, depth) in [
        (2, WavBitDepth::Float32),
        (2, WavBitDepth::Pcm24),
        (1, WavBitDepth::Float32),
    ] {
        let mut rig = Rig::new("null");
        let audio = stereo(1, 20_000)[..channels].to_vec();
        let take = rig.take_at(&audio, depth, SampleRate::Hz48000);
        rig.clip(0, None, take, 0);
        let file = tonewood_dsp::read_bwf_wav(rig.path(take)).unwrap();
        let out = rig.render(config(), 333);
        let want = [
            file.channels[0].clone(),
            file.channels[channels - 1].clone(),
        ];
        assert_same(&out, &want, "null");
    }
}

#[test]
fn clips_start_on_the_timelines_sample_for_their_section_and_tempo() {
    let mut rig = Rig::new("timing");
    let mut click = vec![0.0_f32; 8];
    click[0] = 0.5;
    let take = rig.take(&[click]);
    // One bar at 120, one at 60, then a bar at the song tempo again.
    let verse = rig.section(bar());
    let slow = rig.section(bar());
    let out = rig.section(bar());
    rig.song.sections[1].tempo = vec![TempoPoint::new(0, 60_000, None)];
    // A pickup before the song, two clips in the slow bar, one in the last
    // section, one counted from the song start, and one past the end.
    rig.clip_at(0, None, take, Position::in_section(verse, -PPQ));
    rig.clip_at(0, None, take, Position::in_section(slow, 0));
    rig.clip_at(0, None, take, Position::in_section(slow, PPQ));
    rig.clip_at(0, None, take, Position::in_section(out, PPQ));
    rig.clip(0, None, take, PPQ);
    rig.clip_at(0, None, take, Position::in_section(out, 8 * PPQ));
    let (mut player, mut audio) = rig.open(config());
    let (from, to) = player.extent();
    // 24000 frames a quarter at 120 BPM, 48000 at 60.
    let onsets = [-24_000, 24_000, 96_000, 144_000, 312_000, 480_000];
    assert_eq!((from, to), (-24_000, 480_008));
    let rendered = render(&mut player, &mut audio, from, to, 4096);
    let heard: Vec<i64> = (0..rendered[0].len())
        .filter(|&i| rendered[0][i] != 0.0)
        .map(|i| i as i64 + from)
        .collect();
    assert_eq!(heard, onsets);

    // A section that is not in the arrangement does not play.
    rig.song.arrangements[0].order.retain(|&s| s != slow);
    let other = rig.id();
    rig.song
        .arrangements
        .push(tonewood_project::model::Arrangement {
            id: other,
            name: "B".into(),
            order: vec![slow],
            fade_out: None,
            extra: Extra::new(),
        });
    player.update(&rig.song).unwrap();
    let (from, to) = player.extent();
    let rendered = render(&mut player, &mut audio, from, to, 4096);
    let heard = rendered[0].iter().filter(|&&x| x != 0.0).count();
    assert_eq!(heard, 4);
}

#[test]
fn a_clip_keeps_its_recorded_length_past_the_end_of_its_section() {
    let mut rig = Rig::new("overhang");
    let take = rig.take(&[vec![0.25; 30_000]]);
    let section = rig.section(PPQ / 4);
    rig.clip_at(0, None, take, Position::in_section(section, 0));
    let out = rig.render(config(), 512);
    assert_eq!(out[0], vec![0.25; 30_000]);
}

#[test]
fn a_crossfade_keeps_constant_power() {
    let mut rig = Rig::new("crossfade");
    // The outgoing take on the left only, the incoming on the right only, so
    // both gains can be read from the output.
    let n = 6000_usize;
    let leaving = rig.take(&[vec![0.5; 2 * n], vec![0.0; 2 * n]]);
    let coming = rig.take(&[vec![0.0; 2 * n], vec![0.5; 2 * n]]);
    rig.clip(0, None, leaving, 0).fade_out_frames = n as u64;
    rig.clip(0, None, coming, n as i64 / TICK).fade_in_frames = n as u64;
    let out = rig.render(config(), 64);
    for i in 0..2 * n {
        let power = out[0][i].powi(2) + out[1][i].powi(2);
        assert!((power - 0.25).abs() < 1e-6, "frame {i}: {power}");
    }
    assert_eq!((out[0][n], out[1][n]), (0.5, 0.0));
    assert!(out[1][n + n / 2] > 0.35 && out[0][n + n / 2] > 0.35);
    assert_eq!((out[0][2 * n], out[1][2 * n]), (0.0, 0.5));
}

/// Two parts, lanes and overlapping, faded clips, with nothing at unity.
fn busy(rig: &mut Rig) {
    let mut random = Random::new(7);
    let near = rig.lane(1, 320);
    let far = rig.lane(1, 680);
    for i in 0..12 {
        let take = rig.take(&stereo(10 + i, 9000));
        let (part, lane) = [(0, None), (1, Some(near)), (1, Some(far))][i as usize % 3];
        let clip = rig.clip(part, lane, take, random.range(0, 900));
        clip.fade_in_frames = 700;
        clip.fade_out_frames = 2100;
        clip.gain_centi_db = -300;
    }
    rig.song.parts[0].level_centi_db = -450;
    rig.song.parts[0].pan = -600;
    rig.song.parts[1].pan = 250;
}

#[test]
fn block_size_and_worker_count_do_not_change_the_audio() {
    let mut rig = Rig::new("blocks");
    busy(&mut rig);
    let whole = rig.render(config(), 4096);
    assert!(whole[0].iter().any(|&x| x != 0.0));
    let mut reference = Reference::new(&rig);
    assert_same(&whole, &reference.play(0, whole[0].len()), "reference");
    for block in [1, 63, 1024, 5000] {
        assert_same(&rig.render(config(), block), &whole, "block size");
    }
    for worker_threads in [1, 3] {
        let workers = PlayerConfig {
            worker_threads,
            ..config()
        };
        assert_same(&rig.render(workers, 256), &whole, "workers");
    }
}

#[test]
fn mix_changes_ramp_the_same_at_any_block_size() {
    let mut rig = Rig::new("ramps");
    let lane = rig.lane(0, 500);
    let steady = rig.take(&[vec![0.5; 40_000]]);
    rig.clip(0, Some(lane), steady, 0);
    rig.clip(1, None, steady, 0);

    // The same changes at the same frames, in blocks of `block`.
    let run = |rig: &mut Rig, block: usize| {
        let before = rig.song.clone();
        let (mut player, mut audio) = rig.open(config());
        // Past the fade-in by whole disk chunks, so a block can be a ring long.
        audio.play();
        step(&mut player, &mut audio, RING / 8);
        let mut out = [Vec::new(), Vec::new()];
        let mut at = 0;
        for change in 0..6 {
            match change {
                1 => rig.song.parts[0].lanes[0].blend = 1000,
                2 => rig.song.parts[0].level_centi_db = -12_000,
                3 => rig.song.parts[1].solo = true,
                4 => rig.song.parts[1].pan = 1000,
                5 => rig.song.parts[1].mute = true,
                _ => {}
            }
            player.update(&rig.song).unwrap();
            let end = at + 4096;
            while at < end {
                let n = block.min(end - at);
                let part = step(&mut player, &mut audio, n);
                out[0].extend_from_slice(&part[0]);
                out[1].extend_from_slice(&part[1]);
                at += n;
            }
        }
        rig.song = before;
        out
    };
    let out = run(&mut rig, 4096);
    for block in [1, 77, 1500] {
        assert_same(&run(&mut rig, block), &out, "ramps");
    }
    // Settled values: both at unity, then blend doubled, then part 1 gone, then
    // part 2 alone, panned right, then muted.
    let at = |i: usize| [out[0][i], out[1][i]];
    assert_eq!(at(4095), [1.0, 1.0]);
    assert_eq!(at(8191), [1.5, 1.5]);
    assert_eq!(at(12_287), [0.5, 0.5]);
    assert_eq!(at(16_383), [0.5, 0.5]);
    assert_eq!(at(20_479), [0.0, 0.5 * std::f32::consts::SQRT_2]);
    assert_eq!(at(24_575), [0.0, 0.0]);
    // No step anywhere: the largest is the first of a 1.0 ramp over 5 ms.
    for side in &out {
        let jump = side
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(jump < 0.005, "a step of {jump}");
    }
}

#[test]
fn locating_gives_the_audio_that_playing_through_does() {
    let mut rig = Rig::new("locate");
    busy(&mut rig);
    let pickup = rig.take(&stereo(3, 5000));
    let section = rig.section(8 * bar());
    rig.clip_at(2, None, pickup, Position::in_section(section, -100));
    let whole = rig.render(config(), 512);
    let (mut player, mut audio) = rig.open(config());
    let (from, to) = player.extent();
    assert_eq!(from, -100 * TICK);
    audio.play();
    let mut transport = Transport::default();
    transport.play();
    let mut random = Random::new(4);
    for _ in 0..60 {
        // Backwards, forwards, onto the same frame, before the pickup.
        let at = random.range(from - 3000, to + 1000);
        audio.locate(at);
        transport.locate(at);
        assert_eq!(audio.position(), at);
        // The fade-out, then, in the next block, the new place.
        for n in [random.range(1, 600), random.range(1, 3000)] {
            let got = step(&mut player, &mut audio, n as usize);
            let frames = transport.block(n as usize);
            let want = [0, 1].map(|side| {
                let sound = |(frame, gain): (i64, f32)| {
                    let i = usize::try_from(frame - from).ok();
                    gain * i.and_then(|i| whole[side].get(i)).copied().unwrap_or(0.0)
                };
                frames.iter().map(|f| f.map_or(0.0, sound)).collect()
            });
            assert_same(&got, &want, "located");
            assert_eq!(audio.position(), transport.position);
        }
    }
    assert_eq!(audio.underrun_frames(), 0);
}

#[test]
fn stop_holds_the_position_and_priming_is_reported() {
    let mut rig = Rig::new("transport");
    let take = rig.take(&[vec![0.5; 50_000]]);
    rig.clip(0, None, take, 0);
    let (mut player, mut audio) = rig.open(config());
    assert!(!audio.is_primed());
    player.fill();
    assert!(audio.is_primed());
    assert_eq!(process(&mut audio, 100)[0], vec![0.0; 100]);
    assert_eq!(audio.position(), 0);
    audio.play();
    process(&mut audio, FADE);
    assert_eq!(process(&mut audio, 100)[0], vec![0.5; 100]);
    audio.stop();
    assert!(!audio.is_playing());
    let after = FADE as i64 + 100;
    process(&mut audio, FADE);
    assert_eq!(audio.position(), after);
    assert_eq!(process(&mut audio, 100)[0], vec![0.0; 100]);
    assert_eq!(audio.position(), after);
    audio.locate(-7);
    assert!(!audio.is_primed());
    player.fill();
    assert!(audio.is_primed());
    assert_eq!(audio.underrun_frames(), 0);
}

#[test]
fn an_edit_swaps_in_without_touching_the_other_sources() {
    let mut rig = Rig::new("edit");
    busy(&mut rig);
    let (mut player, mut audio) = rig.open(config());
    let mut reference = Reference::new(&rig);
    let mut transport = Transport::default();
    audio.play();
    transport.play();
    assert_same(
        &step(&mut player, &mut audio, 1000),
        &transport.play_block(&mut reference, 1000),
        "before",
    );
    // Move and re-gain one clip of the first part.
    let clip = rig
        .song
        .clips
        .iter_mut()
        .find(|c| c.lane.is_none())
        .unwrap();
    clip.at = Position::in_song(clip.at.tick + 37);
    clip.gain_centi_db = 200;
    player.update(&rig.song).unwrap();
    reference.update(&rig);
    // The disk does not run again: the changed source must have been buffered
    // by the update, and the others still hold what they had.
    let got = process(&mut audio, 2500);
    assert_same(&got, &reference.play(1000, 2500), "after");
    assert_eq!(audio.underrun_frames(), 0);
}

#[test]
fn edits_faster_than_the_audio_thread_takes_them_end_on_the_last() {
    let mut rig = Rig::new("backpressure");
    let take = rig.take(&[vec![0.5; 50_000]]);
    rig.clip(0, None, take, 0);
    let (mut player, mut audio) = rig.open(config());
    for gain in 1..=40 {
        rig.song.clips[0].gain_centi_db = -gain * 100;
        player.update(&rig.song).unwrap();
    }
    // The queue was full, so the last edit goes out once there is room.
    fade_in(&mut player, &mut audio);
    let got = step(&mut player, &mut audio, 64);
    assert_eq!(got[0], vec![0.005; 64]);

    // Removing everything leaves silence.
    rig.song.clips.clear();
    player.update(&rig.song).unwrap();
    assert_eq!(step(&mut player, &mut audio, 64)[0], vec![0.0; 64]);
}

#[test]
fn a_song_plays_at_its_first_takes_rate_unless_asked_for_another() {
    let mut rig = Rig::new("rates");
    let a = rig.take_at(&[vec![0.1; 100]], WavBitDepth::Float32, SampleRate::Hz44100);
    let b = rig.take_at(&[vec![0.1; 100]], WavBitDepth::Float32, SampleRate::Hz48000);
    let open = |rig: &Rig, sample_rate| {
        let config = PlayerConfig {
            sample_rate,
            ..config()
        };
        Player::open(&rig.dir, &rig.song, config).map(|(p, _)| p.sample_rate())
    };
    // Unused takes do not matter.
    assert_eq!(open(&rig, None), Ok(SampleRate::Hz48000));
    rig.clip(0, None, a, 0);
    assert_eq!(open(&rig, None), Ok(SampleRate::Hz44100));
    rig.clip(0, None, b, 500);
    assert_eq!(open(&rig, None), Ok(SampleRate::Hz44100));
    assert_eq!(
        open(&rig, Some(SampleRate::Hz96000)),
        Ok(SampleRate::Hz96000)
    );

    // An edit that brings in a rate from elsewhere is refused and changes
    // nothing.
    let (mut player, _audio) = rig.open(config());
    let end = player.extent();
    rig.song.takes[1].sample_rate = 32_000;
    let Err(PlaybackError::Rate(why)) = player.update(&rig.song) else {
        panic!("took 32 kHz");
    };
    assert!(why.contains("\"Take ") && why.contains("32000 Hz"), "{why}");
    assert_eq!(player.extent(), end);
}

fn at_rate(sample_rate: SampleRate) -> PlayerConfig {
    PlayerConfig {
        sample_rate: Some(sample_rate),
        ..config()
    }
}

fn assert_close(got: &[f32], want: &[f32], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}");
    for (i, (got, want)) in got.iter().zip(want).enumerate() {
        assert!((got - want).abs() < 1e-6, "{what} {i}: {got} {want}");
    }
}

#[test]
fn a_take_plays_at_any_rate_as_if_it_had_been_converted_first() {
    for (from, to) in [
        (SampleRate::Hz48000, SampleRate::Hz44100),
        (SampleRate::Hz44100, SampleRate::Hz48000),
        (SampleRate::Hz96000, SampleRate::Hz44100),
        (SampleRate::Hz44100, SampleRate::Hz96000),
    ] {
        for channels in [1, 2] {
            let audio = stereo(3, 20_000)[..channels].to_vec();
            let mut converter = ExportResampler::new(from, to, channels);
            let mut want = vec![Vec::new(); channels];
            let planar: Vec<&[f32]> = audio.iter().map(Vec::as_slice).collect();
            converter.push(&planar, &mut want);
            converter.finish(&mut want);

            let mut rig = Rig::new("converted");
            let take = rig.take_at(&audio, WavBitDepth::Float32, from);
            // A whole second in, which is a frame at every rate.
            rig.clip(0, None, take, 2 * PPQ);
            let out = rig.render(at_rate(to), 333);
            let start = to.as_hz() as usize;
            for (side, out) in out.iter().enumerate() {
                assert!(out[..start].iter().all(|&x| x == 0.0), "early");
                let what = format!("{from:?} to {to:?}, side {side}");
                assert_close(&out[start..], &want[side.min(channels - 1)], &what);
            }

            // From the middle it sounds the same as played through.
            let (mut player, mut audio) = rig.open(at_rate(to));
            let from = start as i64 + 5_001;
            let part = render(&mut player, &mut audio, from, from + 3_000, 256);
            for side in 0..2 {
                assert_eq!(part[side], out[side][from as usize..][..3_000]);
            }
        }
    }
}

#[test]
fn pieces_of_a_take_meet_without_a_seam_at_another_rate() {
    let whole = |pieces: &[u64]| {
        let mut rig = Rig::new("seam");
        let take = rig.take_at(&stereo(4, 30_000), WavBitDepth::Pcm24, SampleRate::Hz48000);
        // Every tick is 25 frames at 48 kHz, but not a whole number at 44.1.
        let mut from = 0;
        for &to in pieces {
            let clip = rig.clip(0, None, take, 7 + from as i64 / TICK);
            clip.source_offset_frames = from;
            clip.length_frames = to - from;
            from = to;
        }
        rig.render(at_rate(SampleRate::Hz44100), 512)
    };
    let uncut = whole(&[30_000]);
    assert!(uncut[0].iter().any(|&x| x != 0.0));
    assert_same(
        &whole(&[25, 11_025, 11_050, 20_000, 30_000]),
        &uncut,
        "seam",
    );
}

#[test]
fn fades_and_lane_shifts_keep_their_length_in_time_at_another_rate() {
    let mut rig = Rig::new("fades");
    let take = rig.take_at(
        &[vec![0.5; 48_000]],
        WavBitDepth::Float32,
        SampleRate::Hz48000,
    );
    let lane = rig.lane(0, 1000);
    rig.song.parts[0].lanes[0].shift_frames = 480;
    let clip = rig.clip(0, Some(lane), take, 0);
    clip.fade_in_frames = 4_800;
    clip.fade_out_frames = 9_600;
    let [out, _] = rig.render(at_rate(SampleRate::Hz44100), 512);
    // 10 ms late, and as long as it was.
    assert!(out[..441].iter().all(|&x| x == 0.0));
    let sounding = out.iter().rposition(|&x| x != 0.0).unwrap() + 1 - 441;
    assert!((44_098..=44_100).contains(&sounding), "{sounding}");
    let steady = out[22_050];
    let half = (0.5_f32).sqrt() * steady;
    assert!((out[441 + 2_205] - half).abs() < 1e-4, "fade-in");
    assert!((out[441 + 44_100 - 4_410] - half).abs() < 1e-4, "fade-out");
}

#[test]
fn what_is_not_evaluated_is_said_in_plain_words() {
    let mut rig = Rig::new("notes");
    let take = rig.take(&[vec![0.5; 100], vec![0.25; 100], vec![0.125; 100]]);
    let section = rig.section(bar());
    rig.clip(0, None, take, 0);
    let (player, _audio) = rig.open(config());
    assert_eq!(player.notes().len(), 1, "{:?}", player.notes());
    assert!(player.notes()[0].contains("only the first two"));
    let out = rig.render(config(), 64);
    assert_eq!((out[0][0], out[1][0]), (0.5, 0.25));

    let arrangement = rig.song.arrangements[0].id;
    let part = rig.part(0);
    // Distance is evaluated; a room from a later version is not.
    rig.song.parts[0].distance = 400;
    rig.song.header.studio_room = Some("cathedral".into());
    let id = rig.id();
    rig.song.adjustments.push(Adjustment {
        id,
        arrangement,
        section,
        target: Target::new(Some(part), "shimmer"),
        value: -600,
        extra: Extra::new(),
    });
    let id = rig.id();
    rig.song.curves.push(Curve {
        id,
        arrangement,
        section: None,
        target: Target::new(None, "level"),
        points: vec![CurvePoint {
            tick: 0,
            value: 0,
            extra: Extra::new(),
        }],
        extra: Extra::new(),
    });
    rig.song.arrangements[0].fade_out = Some(FadeOut {
        start_ticks_before_end: 960,
        end_ticks_before_end: 0,
        shape: "spiral".into(),
        extra: Extra::new(),
    });
    let (player, _audio) = rig.open(config());
    let notes = player.notes().join("; ");
    assert!(!notes.contains("distance"), "{notes}");
    for word in [
        "cathedral",
        "Wood Barn",
        "\"shimmer\" of \"Vocals\"",
        "adjustment",
        "\"level\" of the master",
        "curve",
        "fade-out",
        "spiral",
    ] {
        assert!(notes.contains(word), "{word}: {notes}");
    }

    // What it does evaluate is not mentioned, nor what is not in use: another
    // arrangement's, or a snapshot no section has.
    rig.song.header.studio_room = None;
    rig.song.arrangements[0].fade_out = None;
    rig.song.adjustments[0].target.control = "level".into();
    rig.song.curves[0].target.owner = Some(part);
    let id = rig.id();
    rig.song.mix_snapshots.push(MixSnapshot {
        id,
        name: "Spare".into(),
        values: vec![SnapshotValue {
            target: Target::new(Some(part), "shimmer"),
            value: 1,
            extra: Extra::new(),
        }],
        extra: Extra::new(),
    });
    let (player, _audio) = rig.open(config());
    assert_eq!(player.notes().len(), 1, "{:?}", player.notes());

    // A curve drawn with something newer is played without it, and says so.
    let points = &mut rig.song.curves[0].points;
    points[0].extra.insert("bend".into(), 500.into());
    let (player, _audio) = rig.open(config());
    assert!(player.notes()[0].contains("settings this version does not know"));
}
