//! Effects on lanes and parts: each sounds as its processor does by itself, on
//! its frame, in every block size, through edits, and until it has died away.

mod common;

use common::*;
use serde_json::{json, Value};
use tonewood_dsp::*;
use tonewood_project::{EffectKind, Id};

const RATE: SampleRate = SampleRate::Hz48000;
/// How late the saturation and the amp work.
const LATE: usize = 31;

type Set = &'static [(&'static str, i32)];

/// Every kind, set so that it does something to the test sounds.
const WORKING: [(EffectKind, Set); 13] = [
    (
        EffectKind::Eq,
        &[("gain_centi_db", 900), ("range_centi_db", -600)],
    ),
    (
        EffectKind::Compressor,
        &[("threshold_centi_db", -4000), ("makeup_centi_db", 300)],
    ),
    (EffectKind::DeEsser, &[("threshold_centi_db", -4000)]),
    (EffectKind::Saturation, &[("drive_centi_db", 1200)]),
    (EffectKind::Delay, &[("duck_centi_db", 0)]),
    (EffectKind::Reverb, &[("decay_ms", 300)]),
    (
        EffectKind::DrumGate,
        &[("threshold_centi_db", -300), ("most_centi_db", 600)],
    ),
    (
        EffectKind::TransientShaper,
        &[("attack_centi_db", 900), ("sustain_centi_db", 600)],
    ),
    (EffectKind::Amp, &[("gain", 2000)]),
    (EffectKind::Chorus, &[("depth", 900)]),
    (EffectKind::Phaser, &[("depth", 900)]),
    (EffectKind::Tremolo, &[("depth", 900)]),
    (
        EffectKind::Gain,
        &[("gain_centi_db", 900), ("trim_right_centi_db", 300)],
    ),
];

fn add(rig: &mut Rig, owner: Id, (kind, set): (EffectKind, Set)) -> Id {
    let set: Vec<(&str, Value)> = set.iter().map(|&(k, v)| (k, json!(v))).collect();
    rig.effect(owner, kind, &set)
}

/// A loud sound with something of everything in it.
fn busy(seed: u64, frames: usize) -> Vec<f32> {
    let mut random = Random::new(seed);
    let hiss = noise(&mut random, frames, 0.2);
    let tone = |i: usize| (i as f32 * 0.03).sin() * 0.4 * (1.0 + (i as f32 * 0.0007).sin());
    hiss.iter().enumerate().map(|(i, x)| x + tone(i)).collect()
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |p, x| p.max(x.abs()))
}

fn difference(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).fold(0.0, |p, (a, b)| p.max((a - b).abs()))
}

/// What the processors make of `x` by themselves.
fn alone(kind: EffectKind, x: &[Vec<f32>; 2]) -> [Vec<f32>; 2] {
    let [mut l, mut r] = x.clone();
    match kind {
        EffectKind::Eq => {
            let mut eq = ParametricEq::new(RATE);
            let mut band = Band::new(BandKind::Bell, 1000.0, 9.0, 0.707);
            band.dynamics = Some(Dynamics {
                threshold_db: 0.0,
                ratio: 2.0,
                range_db: -6.0,
                attack_ms: 10.0,
                release_ms: 100.0,
            });
            eq.set_band(0, band);
            eq.reset();
            eq.process(&mut l, &mut r);
        }
        EffectKind::Compressor => {
            let set = Compression {
                threshold_db: -40.0,
                makeup_db: 3.0,
                ..Character::Vca.starting_point()
            };
            Compressor::new(RATE, set).process(&mut l, &mut r);
        }
        EffectKind::DeEsser => {
            let set = DeEssing {
                threshold_db: -40.0,
                ..Default::default()
            };
            DeEsser::new(RATE, set).process(&mut l, &mut r);
        }
        EffectKind::Saturation => {
            let set = Saturation {
                drive_db: 12.0,
                ..Default::default()
            };
            for x in [&mut l, &mut r] {
                x.extend([0.0; LATE]);
            }
            Saturator::new(RATE, set).process(&mut l, &mut r);
            l.drain(..LATE);
            r.drain(..LATE);
        }
        EffectKind::Delay => {
            let set = DelaySettings {
                duck_db: 0.0,
                ..Default::default()
            };
            ChannelDelay::new(RATE, set, 120.0).process(&mut l, &mut r);
        }
        EffectKind::Reverb => {
            let set = ReverbSettings {
                decay_secs: 0.3,
                ..Default::default()
            };
            ChannelReverb::new(RATE, set).process(&mut l, &mut r);
        }
        EffectKind::DrumGate => {
            let set = Gating {
                threshold_db: -3.0,
                most_db: 6.0,
                ..Default::default()
            };
            DrumGate::new(RATE, set).process(&mut l, &mut r);
        }
        EffectKind::TransientShaper => {
            let set = Shaping {
                attack_db: 9.0,
                sustain_db: 6.0,
                ..Default::default()
            };
            TransientShaper::new(RATE, set).process(&mut l, &mut r);
        }
        EffectKind::Amp => {
            let set = AmpSettings {
                gain: 2.0,
                ..Default::default()
            };
            for x in [&mut l, &mut r] {
                x.extend([0.0; LATE]);
            }
            Amp::new(RATE, set).process(&mut l, &mut r);
            l.drain(..LATE);
            r.drain(..LATE);
        }
        EffectKind::Chorus | EffectKind::Phaser | EffectKind::Tremolo => {
            let set = ModulationSettings {
                depth: 0.9,
                ..ModulationSettings::of(match kind {
                    EffectKind::Chorus => ModKind::Chorus,
                    EffectKind::Phaser => ModKind::Phaser,
                    _ => ModKind::Tremolo,
                })
            };
            Modulation::new(RATE, set, 120.0).process(&mut l, &mut r);
        }
        EffectKind::Gain => {
            let set = GainSettings {
                gain_db: 9.0,
                trim_db: [0.0, 3.0],
                ..Default::default()
            };
            Gain::new(RATE, set).process(&mut l, &mut r);
        }
    }
    [l, r]
}

#[test]
fn each_effect_sounds_as_its_processor_does_on_a_lane_and_on_a_part() {
    let x = [busy(1, 40_000), busy(2, 40_000)];
    for on_part in [false, true] {
        for working in WORKING {
            let mut rig = Rig::new("fx_alone");
            let take = rig.take(&x);
            let lane = rig.lane(0, 500);
            rig.clip(0, Some(lane), take, 0);
            let dry = rig.render(config(), 512);
            let owner = if on_part { rig.part(0) } else { lane };
            add(&mut rig, owner, working);
            let got = rig.render(config(), 512);
            let want = alone(working.0, &x);
            for side in 0..2 {
                let got = &got[side][..40_000];
                assert_eq!(difference(got, &want[side]), 0.0, "{:?}", working.0);
                assert!(difference(got, &dry[side]) > 0.01, "{:?}", working.0);
            }
        }
    }
}

/// Bypassed, or with nothing of it blended in, an effect leaves the song bit
/// for bit, however late it works and wherever it is.
#[test]
fn bypassed_or_blended_out_nothing_changes_at_all() {
    let mut rig = Rig::new("fx_null");
    let a = rig.take(&[busy(1, 30_000), busy(2, 30_000)]);
    let b = rig.take(&[busy(3, 20_000)]);
    let lanes = [rig.lane(0, 640), rig.lane(0, 333)];
    rig.clip(0, Some(lanes[0]), a, 3);
    rig.clip(0, Some(lanes[1]), b, 100);
    rig.clip(1, None, a, 40);
    rig.song.parts[0].pan = -300;
    rig.song.parts[1].distance = 400;
    rig.make_room(1, lanes[1], ClearBand::Vocal, 600);
    let vocals = rig.part(0);
    rig.make_room(1, vocals, ClearBand::Kick, 600);
    let dry = rig.render(config(), 700);
    let owners = [lanes[0], lanes[1], rig.part(0), rig.part(1)];
    let mut ids = Vec::new();
    for (i, &owner) in owners.iter().enumerate() {
        // Differently late everywhere.
        for working in WORKING.iter().chain(&vec![WORKING[3]; i]) {
            ids.push(add(&mut rig, owner, *working));
        }
    }
    for bypass in [true, false] {
        for &id in &ids {
            let effect = rig.effect_mut(id);
            effect.bypass = bypass;
            effect.blend = if bypass { 700 } else { 0 };
        }
        assert!(rig.render(config(), 700) == dry, "bypassed: {bypass}");
    }
}

/// One click through lanes and parts that work differently late, a carve and
/// the studio room: everything arrives on the same frame.
#[test]
fn nothing_moves_by_a_single_frame() {
    let mut click = vec![0.0_f32; 4000];
    click[1500] = 0.5;
    let mut rig = Rig::new("fx_pdc");
    let take = rig.take(&[click]);
    let lanes = [rig.lane(0, 500), rig.lane(0, 500), rig.lane(1, 500)];
    for (lane, part) in lanes.into_iter().zip([0, 0, 1]) {
        rig.clip(part, Some(lane), take, 0);
    }
    rig.clip(2, None, take, 0);
    let mut late = |owner, count| {
        for _ in 0..count {
            let id = rig.effect(owner, EffectKind::Saturation, &[]);
            rig.effect_mut(id).blend = 0;
        }
    };
    late(lanes[0], 3);
    late(lanes[2], 1);
    let [vocals, guitar] = [rig.part(0), rig.part(1)];
    let mut late = |owner, count| {
        for _ in 0..count {
            let id = rig.effect(owner, EffectKind::Saturation, &[]);
            rig.effect_mut(id).blend = 0;
        }
    };
    late(vocals, 2);
    late(guitar, 16);
    for from in [0, 1000, 1499, 1500] {
        let (mut player, mut audio) = rig.open(config());
        let [left, _] = render(&mut player, &mut audio, from, 4000, 64);
        for (i, &x) in left.iter().enumerate() {
            let want = if i as i64 + from == 1500 { 2.0 } else { 0.0 };
            assert_eq!(x, want, "frame {i} from {from}");
        }
    }
}

/// What a part makes room for is compared with it frame by frame, so the carve
/// is the same whether the other part's effects work late or not.
#[test]
fn room_is_made_in_time_for_a_part_that_works_late() {
    let song = |late_lane: usize, late_part: usize, for_part: bool| {
        let mut rig = Rig::new("fx_carve");
        let vocal: Vec<f32> = (0..30_000)
            .map(|i| {
                let on = (i / 3000) % 2 == 1;
                (i as f32 * 0.26).sin() * if on { 0.5 } else { 0.0 }
            })
            .collect();
        let vocal = rig.take(&[vocal]);
        let guitar = rig.take(&[busy(5, 30_000)]);
        let lane = rig.lane(0, 500);
        rig.clip(0, Some(lane), vocal, 0);
        rig.clip(1, None, guitar, 0);
        let part = rig.part(0);
        rig.song.parts[0].pan = -1000;
        rig.make_room(1, if for_part { part } else { lane }, ClearBand::Vocal, 600);
        for (owner, count) in [(lane, late_lane), (part, late_part)] {
            for _ in 0..count {
                let id = rig.effect(owner, EffectKind::Saturation, &[]);
                rig.effect_mut(id).blend = 0;
            }
        }
        rig.render(config(), 333)
    };
    for for_part in [false, true] {
        let plain = song(0, 0, for_part);
        for (lane, part) in [(4, 0), (0, 4), (3, 5)] {
            let late = song(lane, part, for_part);
            // The guitar alone is on the right.
            let away = difference(&plain[1], &late[1]);
            assert!(away < 1.0e-7, "{lane} {part}: {away}");
        }
    }
}

/// A song with every effect at work.
fn full(tag: &str) -> Rig {
    let mut rig = Rig::new(tag);
    let a = rig.take(&[busy(1, 50_000), busy(2, 50_000)]);
    let b = rig.take(&[busy(3, 30_000)]);
    let lanes = [rig.lane(0, 600), rig.lane(0, 300)];
    rig.clip(0, Some(lanes[0]), a, 0);
    rig.clip(0, Some(lanes[1]), b, 300);
    rig.clip(1, None, a, 150);
    rig.song.parts[1].distance = 500;
    rig.make_room(1, lanes[0], ClearBand::Vocal, 600);
    let [vocals, guitar] = [rig.part(0), rig.part(1)];
    for (i, working) in WORKING.into_iter().enumerate() {
        for (owner, blend) in [(lanes[i % 2], 700), (vocals, 1000), (guitar, 450)] {
            let id = add(&mut rig, owner, working);
            rig.effect_mut(id).blend = blend;
        }
    }
    rig
}

#[test]
fn block_sizes_and_workers_do_not_matter_and_a_second_render_is_the_same() {
    let rig = full("fx_blocks");
    let (mut player, mut audio) = rig.open(config());
    let (from, to) = player.extent();
    let to = to.min(90_000);
    let want = render(&mut player, &mut audio, from, to, 512);
    assert!(peak(&want[0]) > 0.1);
    assert_eq!(render(&mut player, &mut audio, from, to, 512), want);
    for (block, worker_threads) in [(1, 0), (37, 2), (1024, 1), (5000, 0)] {
        let (mut player, mut audio) = rig.open(tonewood_playback::PlayerConfig {
            worker_threads,
            ..config()
        });
        let got = render(&mut player, &mut audio, from, to, block);
        assert!(got == want, "blocks of {block}, {worker_threads} workers");
    }
}

/// Each part keeps its own effects, room made and share of the studio room in
/// its stem, and all stems cover the same frames.
#[test]
fn stems_of_parts_with_effects_add_up_to_the_mix() {
    let rig = full("fx_stems");
    let (mut player, mut audio) = rig.open(config());
    let (from, to) = player.extent();
    let end = to.min(90_000);
    let mix = render(&mut player, &mut audio, from, end, 512);
    let mut sum = [vec![0.0; mix[0].len()], vec![0.0; mix[1].len()]];
    for part in [rig.part(0), rig.part(1)] {
        let (mut player, mut audio) = rig.open(tonewood_playback::PlayerConfig {
            stem: Some(part),
            ..config()
        });
        assert_eq!(player.extent(), (from, to));
        let stem = render(&mut player, &mut audio, from, end, 512);
        assert!(peak(&stem[0]) > 0.05);
        for (sum, stem) in sum.iter_mut().zip(&stem) {
            for (sum, x) in sum.iter_mut().zip(stem) {
                *sum += x;
            }
        }
    }
    for (sum, mix) in sum.iter().zip(&mix) {
        let off = 20.0 * difference(sum, mix).log10();
        assert!(off < -130.0, "{off} dBFS");
    }
}

/// From any frame on, effects without a memory longer than a moment sound as
/// they do when the song is played through.
#[test]
fn it_sounds_the_same_from_any_place() {
    let mut rig = Rig::new("fx_locate");
    let take = rig.take(&[busy(1, 30_000)]);
    let lane = rig.lane(0, 700);
    rig.clip(0, Some(lane), take, 0);
    let part = rig.part(0);
    add(&mut rig, lane, WORKING[3]);
    add(&mut rig, part, WORKING[3]);
    let whole = rig.render(config(), 512);
    for from in [1, 7777, 20_000] {
        let (mut player, mut audio) = rig.open(config());
        let got = render(&mut player, &mut audio, from, 30_000, 256);
        // A curve's offset filter settles within half a second at most.
        let skip = 200;
        let want = &whole[0][from as usize + skip..];
        let away = difference(&got[0][skip..], want);
        assert!(away < 0.02, "from {from}: {away}");
        let first = difference(&got[0][..1], &whole[0][from as usize..]);
        assert!(first < 0.3, "from {from} it starts with {first}");
    }
}

#[test]
fn a_render_goes_on_until_echoes_and_reverbs_have_died_away() {
    let mut rig = Rig::new("fx_tail");
    let take = rig.take(&[busy(1, 5000)]);
    let lane = rig.lane(0, 500);
    rig.clip(0, Some(lane), take, 0);
    let extent = |rig: &Rig| rig.open(config()).0.extent();
    assert_eq!(extent(&rig), (0, 5000));
    let delay = rig.effect(
        lane,
        EffectKind::Delay,
        &[("note", json!("quarter")), ("feel", json!("straight"))],
    );
    let echoes = extent(&rig).1;
    // 24 000 frames to each of nine echoes.
    assert!((200_000..300_000).contains(&echoes), "{echoes}");
    let part = rig.part(0);
    let reverb = add(&mut rig, part, WORKING[5]);
    let both = extent(&rig).1;
    assert!(both > echoes + 20_000);
    let [left, _] = rig.render(config(), 1024);
    assert!(peak(&left[60_000..]) > 1.0e-4);
    assert!(peak(&left[left.len() - 4800..]) < 1.0e-4);
    // Slower songs echo for longer; what is switched off does not.
    rig.song.header.tempo_milli_bpm = 60_000;
    assert!(extent(&rig).1 > both + 150_000);
    rig.effect_mut(delay).bypass = true;
    rig.effect_mut(reverb).blend = 0;
    assert_eq!(extent(&rig), (0, 5000));
}

#[test]
fn echoes_follow_the_tempo_map() {
    let mut rig = Rig::new("fx_tempo");
    let mut click = vec![0.0_f32; 200_000];
    click[0] = 0.5;
    click[100_000] = 0.5;
    let take = rig.take(&[click]);
    let section = rig.section(960 * 40);
    let point = tonewood_project::model::TempoPoint::new;
    // 90 000 frames at 120, then 60.
    rig.song.sections[0].tempo = vec![point(0, 120_000, None), point(3600, 60_000, None)];
    rig.clip_at(
        0,
        None,
        take,
        tonewood_project::Position::in_section(section, 0),
    );
    let part = rig.part(0);
    let set = [
        ("note", json!("quarter")),
        ("feel", json!("straight")),
        ("feedback", json!(0)),
    ];
    let id = rig.effect(part, EffectKind::Delay, &set);
    rig.effect_mut(id).blend = 500;
    let (mut player, mut audio) = rig.open(config());
    let [left, _] = render(&mut player, &mut audio, 0, 200_000, 512);
    let loudest = |from: usize| {
        let at = |a: &usize, b: &usize| left[*a].abs().total_cmp(&left[*b].abs());
        (from..from + 60_000).max_by(at).expect("frame")
    };
    // The delay's high cut rounds the click off by the same bit each time.
    let mut bare = [vec![0.0_f32; 30_000], vec![0.0_f32; 30_000]];
    bare[0][0] = 0.5;
    bare[1][0] = 0.5;
    let set = DelaySettings {
        time: DelayTime::Note(NoteLength::Quarter, NoteFeel::Straight),
        feedback: 0.0,
        ..Default::default()
    };
    let [l, r] = &mut bare;
    ChannelDelay::new(RATE, set, 120.0).process(l, r);
    let first = (1000..30_000).max_by(|&a, &b| l[a].abs().total_cmp(&l[b].abs()));
    let rounding = first.expect("frame") - 24_000;
    assert!(rounding < 4);
    assert_eq!(loudest(1000), 24_000 + rounding);
    assert_eq!(loudest(100_100), 148_000 + rounding);
}

/// The amp works late and leaves the mixing to its place in the song, so the
/// direct sound has to wait for it.
#[test]
fn an_amp_is_blended_with_the_same_frames_of_the_direct_sound() {
    let x = [busy(1, 30_000), busy(2, 30_000)];
    let mut rig = Rig::new("fx_amp_blend");
    let take = rig.take(&x);
    rig.clip(0, None, take, 0);
    let part = rig.part(0);
    let dry = rig.render(config(), 512);
    let id = add(&mut rig, part, WORKING[8]);
    let wet = rig.render(config(), 512);
    rig.effect_mut(id).blend = 400;
    let got = rig.render(config(), 100);
    for side in 0..2 {
        let mixed = dry[side].iter().zip(&wet[side]);
        let mixed: Vec<f32> = mixed.map(|(d, w)| 0.6 * d + 0.4 * w).collect();
        let away = difference(&got[side], &mixed);
        assert!(away < 1.0e-6, "{away}");
    }
}

/// Tremolo set to a note, `behind` an amp that is blended out, on a steady
/// level: what comes out is the wave itself.
fn wave(tag: &str, behind: bool) -> Rig {
    let mut rig = Rig::new(tag);
    let take = rig.take(&[vec![0.5; 400_000]]);
    rig.clip(0, None, take, 0);
    let part = rig.part(0);
    if behind {
        let id = add(&mut rig, part, WORKING[8]);
        rig.effect_mut(id).blend = 0;
    }
    let set = [("note", json!("quarter")), ("depth", json!(1000))];
    rig.effect(part, EffectKind::Tremolo, &set);
    rig
}

/// How loud a wave of a quarter note is, `beat` quarter notes into the song.
fn at_beat(beat: f64) -> f32 {
    (0.25 + 0.25 * (std::f64::consts::TAU * beat).cos()) as f32
}

#[test]
fn a_wave_set_to_a_note_is_on_the_beat_from_any_place() {
    for behind in [false, true] {
        let rig = wave("fx_wave", behind);
        for from in [0, 1, 6000, 100_001] {
            let (mut player, mut audio) = rig.open(config());
            let [left, _] = render(&mut player, &mut audio, from, from + 60_000, 333);
            for (i, &x) in left.iter().enumerate() {
                let away = (x - at_beat((from as f64 + i as f64) / 24_000.0)).abs();
                assert!(away < 5.0e-4, "{behind}, frame {i} from {from}: {away}");
            }
        }
    }
}

#[test]
fn a_wave_follows_the_tempo_map_and_edits_of_it() {
    let mut rig = wave("fx_wave_tempo", true);
    rig.section(960 * 40);
    let point = tonewood_project::model::TempoPoint::new;
    // 90 000 frames at 120, then 60.
    rig.song.sections[0].tempo = vec![point(0, 120_000, None), point(3600, 60_000, None)];
    let (mut player, mut audio) = rig.open(config());
    let [left, _] = render(&mut player, &mut audio, 0, 250_000, 512);
    let beat = |frame: usize| 3.75 + (frame as f64 - 90_000.0) / 48_000.0;
    // It glides over to the new tempo within a moment.
    for (frame, x) in left.iter().enumerate().skip(95_000) {
        let away = (x - at_beat(beat(frame))).abs();
        assert!(away < 2.0e-3, "frame {frame}: {away}");
    }
    assert!(sharpest(&left) < 1.0e-4);

    // The same song, 120 throughout until an edit while it plays.
    let mut rig = wave("fx_wave_edit", false);
    let out = play_with(&mut rig, 1500, |rig, block| {
        if block == 700 {
            rig.song.header.tempo_milli_bpm = 90_000;
        }
        block == 700
    });
    let first = out[0].iter().position(|&x| x != 0.0).expect("sound");
    for frame in 90_000..140_000 {
        let away = (out[0][first + frame] - at_beat(frame as f64 / 32_000.0)).abs();
        assert!(away < 2.0e-3, "frame {frame}: {away}");
    }
    assert!(sharpest(&out[0][2000..]) < 1.0e-4);
}

/// Two and a quarter beats over and over: the wave starts on the beat again
/// each time, without a click.
#[test]
fn a_wave_finds_the_beat_again_in_a_loop() {
    for behind in [false, true] {
        let rig = wave("fx_wave_loop", behind);
        let (mut player, mut audio) = rig.open(tonewood_playback::PlayerConfig {
            looped: tonewood_playback::Loop::new(24_000, 78_000),
            ..config()
        });
        let [left, _] = render(&mut player, &mut audio, 0, 200_000, 300);
        for pass in 0..2 {
            let start = 24_000 + pass * 54_000;
            assert!(sharpest(&left[start + 100..start + 53_900]) < 1.0e-4);
            // The player fades what a loop cuts into over its last 2 ms.
            for i in 6000..53_900 {
                let away = (left[start + i] - at_beat(1.0 + i as f64 / 24_000.0)).abs();
                assert!(away < 2.0e-3, "pass {pass}, frame {i}: {away}");
            }
        }
    }
}

/// Plays `rig` in blocks, with `edit` made before block `at`.
fn play_with(
    rig: &mut Rig,
    blocks: usize,
    mut edit: impl FnMut(&mut Rig, usize) -> bool,
) -> [Vec<f32>; 2] {
    let (mut player, mut audio) = rig.open(config());
    audio.play();
    let mut out = [Vec::new(), Vec::new()];
    for block in 0..blocks {
        if edit(rig, block) {
            player.update(&rig.song).expect("update");
        }
        let heard = step(&mut player, &mut audio, 100 + block % 3);
        for (out, heard) in out.iter_mut().zip(heard) {
            out.extend(heard);
        }
    }
    assert_eq!(audio.underrun_frames(), 0);
    out
}

/// The largest bend of the wave, which is where a click shows.
fn sharpest(x: &[f32]) -> f32 {
    let bends = x.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs());
    bends.fold(0.0, f32::max)
}

/// Every edit of a chain while a steady low note plays through it: put in at
/// each place, moved, set, bypassed, blended and taken out.
#[test]
fn editing_a_chain_while_it_sounds_does_not_click() {
    let note = |hz: f64, frames: usize| -> Vec<f32> {
        let step = std::f64::consts::TAU * hz / 48_000.0;
        (0..frames)
            .map(|i| (i as f64 * step).sin() as f32 * 0.4)
            .collect()
    };
    for on_part in [false, true] {
        for (kind, set) in WORKING {
            let mut rig = Rig::new("fx_edit");
            let take = rig.take(&[note(100.0, 150_000)]);
            let lane = rig.lane(0, 500);
            let other = rig.lane(0, 500);
            rig.clip(0, Some(lane), take, 0);
            rig.clip(0, Some(other), take, 0);
            let owner = if on_part { rig.part(0) } else { lane };
            // Something with a memory on each side of it.
            add(&mut rig, owner, WORKING[0]);
            let last = add(&mut rig, owner, WORKING[5]);
            rig.effect_mut(last).blend = 500;
            let mut id = 0;
            let out = play_with(&mut rig, 1000, |rig, block| {
                match block {
                    200 => {
                        id = add(rig, owner, (kind, set));
                        let chain = rig.chain(owner);
                        chain.swap(1, 2);
                    }
                    300 => rig.effect_mut(id).blend = 300,
                    400 => rig.chain(owner).swap(1, 2),
                    500 => rig.effect_mut(id).bypass = true,
                    600 => rig.effect_mut(id).bypass = false,
                    700 => rig.chain(owner).rotate_left(1),
                    800 => rig.chain(owner).retain(|e| e.id != id),
                    900 => rig.chain(owner).clear(),
                    _ => return false,
                }
                true
            });
            // The note itself bends by 7e-5 of its level a frame, driven or
            // turned up a few times that. A click is a jump.
            let worst = sharpest(&out[0][2000..]);
            assert!(worst < 2.0e-3, "{kind:?} on part {on_part}: {worst}");
        }
    }
}

/// Another part, the studio room and what they share are not touched by it.
#[test]
fn editing_one_chain_leaves_the_rest_bit_for_bit() {
    let song = || {
        let mut rig = Rig::new("fx_rest");
        let take = rig.take(&[busy(1, 90_000)]);
        rig.clip(0, None, take, 0);
        rig.clip(1, None, take, 7);
        rig.song.parts[0].pan = -1000;
        rig.song.parts[1].pan = 1000;
        rig.song.parts[1].distance = 0;
        let guitar = rig.part(1);
        for working in WORKING {
            add(&mut rig, guitar, working);
        }
        rig
    };
    let plain = play_with(&mut song(), 600, |_, _| false);
    let mut ids = Vec::new();
    let edited = play_with(&mut song(), 600, |rig, block| {
        let vocals = rig.part(0);
        match block {
            100 => ids.extend(WORKING.map(|w| add(rig, vocals, w))),
            200 => rig.chain(vocals).reverse(),
            300 => rig.chain(vocals).clear(),
            _ => return false,
        }
        true
    });
    assert!(plain[0] != edited[0]);
    assert!(plain[1] == edited[1]);
}

/// An effect that was taken out leaves the song exactly as if it had never been
/// there, even one that works late.
#[test]
fn a_removed_effect_leaves_nothing_behind() {
    let song = || {
        let mut rig = Rig::new("fx_gone");
        let take = rig.take(&[busy(1, 90_000)]);
        rig.clip(0, None, take, 0);
        rig
    };
    let plain = play_with(&mut song(), 600, |_, _| false);
    let edited = play_with(&mut song(), 600, |rig, block| {
        let vocals = rig.part(0);
        match block {
            100 => {
                for working in WORKING {
                    add(rig, vocals, working);
                }
            }
            200 => rig.chain(vocals).clear(),
            // Any later edit takes what has faded out of the plan.
            400 => rig.song.parts[1].level_centi_db -= 1,
            _ => return false,
        }
        true
    });
    assert!(plain[0][..9000] == edited[0][..9000]);
    assert!(plain[0][30_000..] == edited[0][30_000..]);
    assert!(plain[0][15_000..19_000] != edited[0][15_000..19_000]);
}

#[test]
fn nothing_rings_on_after_a_locate_or_a_stop() {
    let mut rig = Rig::new("fx_stop");
    let take = rig.take(&[busy(1, 10_000)]);
    rig.clip(0, None, take, 0);
    let part = rig.part(0);
    for i in [3, 4, 5] {
        add(&mut rig, part, WORKING[i]);
    }
    let (mut player, mut audio) = rig.open(config());
    audio.play();
    for _ in 0..12 {
        step(&mut player, &mut audio, 1000);
    }
    audio.locate(100_000);
    step(&mut player, &mut audio, 1000);
    for _ in 0..10 {
        let heard = step(&mut player, &mut audio, 1000);
        assert_eq!(peak(&heard[0]), 0.0);
    }
    // And it plays from the start as it did at first.
    let fresh = play_with(&mut rig, 90, |_, _| false);
    audio.stop();
    step(&mut player, &mut audio, 1000);
    audio.locate(0);
    audio.play();
    let mut again: Vec<f32> = Vec::new();
    while again.len() < 9000 {
        again.extend(step(&mut player, &mut audio, 100)[0].iter());
    }
    // It may start a block later.
    let start = again.iter().position(|&x| x != 0.0).expect("sound");
    let first = fresh[0].iter().position(|&x| x != 0.0).expect("sound");
    let n = 8000;
    assert!(again[start..start + n] == fresh[0][first..first + n]);
}

#[test]
fn what_a_newer_version_wrote_is_left_out_and_said() {
    let mut rig = Rig::new("fx_newer");
    let take = rig.take(&[busy(1, 5000)]);
    let lane = rig.lane(0, 500);
    rig.clip(0, Some(lane), take, 0);
    let dry = rig.render(config(), 512);
    let id = rig.effect(lane, EffectKind::Compressor, &[]);
    rig.effect_mut(id).kind = "shimmer".into();
    assert!(rig.render(config(), 512) == dry);
    let part = rig.part(0);
    let id = rig.effect(
        part,
        EffectKind::Saturation,
        &[("character", json!("fuzz"))],
    );
    let got = rig.render(config(), 512);
    let settings = &mut rig.effect_mut(id).settings;
    settings.insert("character".into(), json!("tape"));
    assert!(rig.render(config(), 512) == got, "played as the default");
    let settings = &mut rig.effect_mut(id).settings;
    settings.insert("character".into(), json!("fuzz"));
    let (player, _) = rig.open(config());
    let notes = player.notes().join("\n");
    assert!(notes.contains("\"shimmer\""), "{notes}");
    assert!(notes.contains("character = \"fuzz\""), "{notes}");
    assert_eq!(player.notes().len(), 2, "{notes}");
}
