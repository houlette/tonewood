//! Notes played by a song's instruments.

mod common;

use std::time::Instant;

use common::*;
use serde_json::json;
use tonewood_dsp::{
    KeyEvent, Manual, OrganEvent, OrganSettings, PianoKind, PianoSettings, RotarySpeaker,
    SampleRate, SynthPreset, SynthSettings, TimedKeyEvent, TimedOrganEvent,
};
use tonewood_playback::PlayerConfig;
use tonewood_project::model::{ControlChange, Instrument, Piece, TempoPoint};
use tonewood_project::InstrumentKind::{self, ElectricPiano, Organ, Synth};
use tonewood_project::{EffectKind, Op, Position, Project};

/// What `kind`'s processor plays by itself: `events` are frames, keys and
/// velocities, 0 to let go. Key 128 is the pedal.
fn bare(kind: InstrumentKind, events: &[(usize, u8, u8)], frames: usize) -> [Vec<f32>; 2] {
    let rate = SampleRate::Hz48000;
    let mut out = [vec![0.0; frames], vec![0.0; frames]];
    let [l, r] = &mut out;
    let key_events: Vec<TimedKeyEvent> = events
        .iter()
        .map(|&(offset, key, velocity)| TimedKeyEvent {
            offset: offset as u32,
            event: match (key, velocity) {
                (128, _) => KeyEvent::Sustain(velocity > 0),
                (_, 0) => KeyEvent::NoteOff { key },
                _ => KeyEvent::NoteOn { key, velocity },
            },
        })
        .collect();
    match kind {
        Organ => {
            let events: Vec<TimedOrganEvent> = events
                .iter()
                .map(|&(offset, key, velocity)| TimedOrganEvent {
                    offset: offset as u32,
                    event: match velocity {
                        0 => OrganEvent::NoteOff {
                            manual: Manual::Upper,
                            key,
                        },
                        _ => OrganEvent::NoteOn {
                            manual: Manual::Upper,
                            key,
                        },
                    },
                })
                .collect();
            tonewood_dsp::Organ::new(rate, OrganSettings::default()).process(l, r, &events);
            RotarySpeaker::new(rate).process(l, r);
        }
        ElectricPiano => {
            let settings = PianoSettings::of(PianoKind::Tine);
            tonewood_dsp::ElectricPiano::new(rate, settings).process(l, r, &key_events);
        }
        Synth => {
            let mut settings = SynthSettings::of(SynthPreset::Saw);
            // As the song has it.
            for oscillator in &mut settings.oscillators {
                oscillator.position = 0.667;
            }
            tonewood_dsp::Synth::new(rate, settings).process(l, r, &key_events);
        }
        InstrumentKind::Sampler => unreachable!("it has tests of its own"),
    }
    out
}

/// `audio` starting `by` frames earlier, `frames` of it.
fn earlier(audio: &[Vec<f32>; 2], by: usize, frames: usize) -> [Vec<f32>; 2] {
    [0, 1].map(|s| audio[s][by..by + frames].to_vec())
}

fn between(audio: &[Vec<f32>; 2], from: i64, to: i64) -> [Vec<f32>; 2] {
    [0, 1].map(|s| audio[s][from as usize..to as usize].to_vec())
}

fn peak(audio: &[Vec<f32>; 2]) -> f32 {
    audio.iter().flatten().fold(0.0, |p, x| p.max(x.abs()))
}

fn latency(kind: InstrumentKind) -> usize {
    match kind {
        Organ => 31,
        ElectricPiano => 15,
        Synth | InstrumentKind::Sampler => 0,
    }
}

/// A part with an instrument and a phrase of two chords, then a rest, then a
/// note that outlasts its clip.
fn song(kind: InstrumentKind) -> Rig {
    let mut rig = Rig::new("notes");
    let part = rig.part(0);
    rig.instrument(part, kind, json!({}));
    let notes = [
        (0, 960, 60, 100),
        (0, 480, 64, 70),
        (480, 960, 67, 90),
        (3840, 9999, 55, 80),
    ];
    rig.notes(0, None, 960, 4800, &notes);
    rig
}

#[test]
fn an_instrument_in_a_song_is_the_processor_by_itself() {
    for kind in InstrumentKind::MODELED {
        let rig = song(kind);
        let got = rig.render(config(), 512);
        let start = 960 * TICK as usize;
        // Every note sounds on its frame, however late the instrument is.
        let ahead = latency(kind);
        let at = |tick: i64| (tick * TICK) as usize;
        let first = [
            (0, 60, 100),
            (0, 64, 70),
            (at(480), 64, 0),
            (at(480), 67, 90),
            (at(960), 60, 0),
            (at(1440), 67, 0),
        ];
        let rest = at(3840);
        assert_eq!(peak(&between(&got, 0, start as i64 - ahead as i64)), 0.0);
        let want = bare(kind, &first, rest);
        let frames = at(1440) + 4000;
        assert_same(
            &between(&got, start as i64, (start + frames) as i64),
            &earlier(&want, ahead, frames),
            "the first phrase",
        );
        // The next begins afresh, and is let go where its clip ends.
        let want = bare(kind, &[(0, 55, 80), (at(960), 55, 0)], at(960) + 9000);
        let frames = at(960) + 4000;
        let from = (start + rest) as i64;
        assert_same(
            &between(&got, from, from + frames as i64),
            &earlier(&want, ahead, frames),
            "the second phrase",
        );
    }
}

/// What is cut where a phrase is taken to have died away cannot be heard.
#[test]
fn a_phrase_has_died_away_where_it_ends() {
    for (kind, set, key) in [
        (Organ, json!({"upper": "888888888", "click": 1000}), 36),
        (Organ, json!({"drive": 1000, "vibrato": "c3"}), 96),
        (Organ, json!({"drive": 1000, "upper": "888888888"}), 36),
        (Organ, json!({"drive": 1, "rotary": false}), 60),
        (ElectricPiano, json!({"tremolo": 1000}), 28),
        (ElectricPiano, json!({"model": "reed"}), 33),
        (ElectricPiano, json!({"bark": 1000}), 100),
        (Synth, json!({}), 24),
        (Synth, json!({"release_us": 3_000_000}), 60),
        (Synth, json!({"release_us": 5_000, "sustain": 1000}), 90),
    ] {
        let mut rig = Rig::new("tail");
        let part = rig.part(0);
        rig.instrument(part, kind, set.clone());
        rig.notes(0, None, 0, 960, &[(0, 960, key, 127)]);
        let got = rig.render(config(), 1024);
        let frames = got[0].len();
        assert!(frames < (24_000 + 48_000 * 6), "{frames}");
        assert!(peak(&between(&got, 0, 24_000)) > 0.01, "{kind:?} {set}");
        let last = peak(&between(&got, frames as i64 - 64, frames as i64));
        let db = 20.0 * last.max(1.0e-20).log10();
        assert!(db < -130.0, "{kind:?} {set}: {db} dBFS");
    }
}

/// Locating, any block and any ring give the same sound as playing through.
#[test]
fn where_playing_starts_does_not_change_the_sound() {
    for kind in InstrumentKind::MODELED {
        let mut rig = song(kind);
        let down = [pedal(100, true), pedal(1000, false), pedal(1010, true)];
        rig.song.note_clips[0].controls = down.to_vec();
        let whole = rig.render(config(), 512);
        assert_same(&rig.render(config(), 7), &whole, "blocks of 7");
        let large = PlayerConfig {
            ring_frames: 1 << 16,
            ..config()
        };
        assert_same(&rig.render(large, 1024), &whole, "a larger ring");
        let (mut player, mut audio) = rig.open(config());
        let (_, end) = player.extent();
        let mut random = Random::new(5);
        for _ in 0..12 {
            let from = random.range(0, end - 1);
            let to = (from + 5000).min(end);
            let got = render(&mut player, &mut audio, from, to, 300);
            assert_same(
                &got,
                &between(&whole, from, to),
                &format!("{kind:?} from {from}"),
            );
        }
    }
}

/// Edited while it plays, the sound goes on where it was.
#[test]
fn an_edit_ahead_leaves_what_plays_alone() {
    for kind in InstrumentKind::MODELED {
        let mut rig = song(kind);
        let before = rig.render(config(), 512);
        rig.song.note_clips[0].notes[3].key = 57;
        let after = rig.render(config(), 512);
        rig.song.note_clips[0].notes[3].key = 55;
        let (mut player, mut audio) = rig.open(config());
        audio.play();
        let mut got = [Vec::new(), Vec::new()];
        while (got[0].len() as i64) < player.extent().1 {
            // In the middle of the first phrase.
            if got[0].len() == 512 * 60 {
                rig.song.note_clips[0].notes[3].key = 57;
                player.update(&rig.song).unwrap();
            }
            let more = step(&mut player, &mut audio, 512);
            (0..2).for_each(|s| got[s].extend(&more[s]));
        }
        let frames = after[0].len() as i64;
        assert_same(
            &between(&got, 480, frames),
            &between(&after, 480, frames),
            "edited",
        );
        assert_ne!(before[0], after[0]);
    }
}

/// `cargo test --release -p tonewood-playback --test notes -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, not a check"]
fn time_instruments() {
    let everything = json!({"unison_voices": 7, "osc1_wave": "vocal", "osc2_wave": "vocal"});
    for (name, kind, set) in [
        ("organ", Organ, json!({"vibrato": "c3", "drive": 500})),
        ("electric piano", ElectricPiano, json!({"tremolo": 500})),
        ("synth", Synth, json!({})),
        ("synth, all of it", Synth, everything),
    ] {
        let mut rig = Rig::new("time");
        let part = rig.part(0);
        rig.instrument(part, kind, set);
        // Ten keys for 20 seconds.
        let notes: Vec<_> = (0..10).map(|i| (0, 40 * 960, 40 + 4 * i, 100)).collect();
        rig.notes(0, None, 0, 40 * 960, &notes);
        let (mut player, _audio) = rig.open(PlayerConfig {
            ring_frames: 1 << 20,
            ..config()
        });
        player.fill();
        let start = Instant::now();
        rig.song.note_clips[0].notes[0].velocity = 99;
        player.update(&rig.song).unwrap();
        let secs = start.elapsed().as_secs_f64();
        let played = f64::from(1 << 20) / 48_000.0;
        println!("{name}: {:.0} times as fast as it sounds", played / secs);
    }
}

/// A key is let go when nothing holds it any more, and struck at each start.
#[test]
fn overlaps_and_the_pedal_hold_a_key() {
    let at = |tick: i64| (tick * TICK) as usize;
    for kind in [ElectricPiano, Synth] {
        let mut rig = Rig::new("hold");
        let part = rig.part(0);
        rig.instrument(part, kind, json!({}));
        // Two clips over each other, with a pedal each.
        let first = rig.notes(0, None, 0, 1000, &[(0, 500, 60, 90), (300, 1, 72, 90)]);
        first.controls = vec![pedal(100, true)];
        let second = rig.notes(0, None, 200, 1000, &[(0, 600, 60, 50), (0, 600, 60, 40)]);
        second.controls = vec![pedal(700, true), pedal(1900, false)];
        // Louder at the same time, touching the note before, and no longer
        // than nothing.
        rig.notes(0, None, 1200, 500, &[(0, 100, 60, 99), (400, 1, 61, 80)]);
        let got = rig.render(config(), 512);
        let events = [
            (0, 60, 90),
            (at(100), 128, 1),
            (at(200), 60, 50),
            (at(300), 72, 90),
            (at(301), 72, 0),
            (at(800), 60, 0),
            // The first clip ends, but the second holds the pedal until it
            // ends as well.
            (at(1200), 128, 0),
            (at(1200), 60, 99),
            (at(1300), 60, 0),
            (at(1600), 61, 80),
            (at(1601), 61, 0),
        ];
        let frames = at(1601) + 2000;
        let want = bare(kind, &events, frames + 100);
        assert_same(
            &between(&got, 0, frames as i64),
            &earlier(&want, latency(kind), frames),
            "held",
        );
    }
}

#[test]
fn notes_follow_the_tempo_and_their_section() {
    let mut rig = Rig::new("tempo");
    let part = rig.part(0);
    rig.instrument(part, Synth, json!({}));
    rig.section(2 * bar());
    let second = rig.section(2 * bar());
    rig.song.sections[0].tempo = [(0, 90_000), (bar(), 150_000)]
        .map(|(tick, milli_bpm)| TempoPoint {
            tick,
            milli_bpm,
            bend: Default::default(),
            extra: Default::default(),
        })
        .to_vec();
    let clip = rig.notes(
        0,
        None,
        0,
        4000,
        &[(333, 200, 60, 90), (2000, 1000, 65, 70)],
    );
    clip.at = Position::in_section(second, -500);
    let timeline = tonewood_project::Timeline::new(
        &rig.song,
        rig.song.header.active_arrangement,
        SampleRate::Hz48000,
    )
    .unwrap();
    let start = 2 * bar() - 500;
    let frame = |tick: i64| timeline.map().sample_of(start + tick);
    let zero = frame(333);
    let at = |tick: i64| (frame(tick) - zero) as usize;
    assert_ne!(zero, (start + 333) * TICK);
    let events = [(0, 60, 90), (at(533), 60, 0)];
    let frames = at(533) + 5000;
    let got = rig.render(config(), 512);
    assert_eq!(peak(&between(&got, 0, zero)), 0.0);
    let want = bare(Synth, &events, frames);
    assert_same(&between(&got, zero, zero + frames as i64), &want, "tempo");
    // The second note begins a phrase of its own.
    let second = frame(2000);
    assert_eq!(peak(&between(&got, second - 64, second)), 0.0);
    assert!(peak(&between(&got, second, second + 2000)) > 0.01);
}

/// What an instrument plays is a source like any other: a lane has its blend,
/// a part its fader and effects, and the stems add up.
#[test]
fn notes_go_through_the_mix_as_clips_do() {
    let mut rig = Rig::new("mix");
    let lane = rig.lane(0, 250);
    let part = rig.part(0);
    rig.instrument(lane, Synth, json!({"level_centi_db": -600}));
    rig.notes(0, Some(lane), 0, 960, &[(0, 960, 60, 100)]);
    let got = rig.render(config(), 512);
    let frames = got[0].len();
    let bare = bare(Synth, &[(0, 60, 100), (24_000, 60, 0)], frames);
    let gain = 0.5 * 10.0_f32.powf(-0.3);
    for side in 0..2 {
        for (i, (x, y)) in got[side].iter().zip(&bare[side]).enumerate() {
            assert!((x - y * gain).abs() < 1.0e-6, "{side} {i}: {x} {y}");
        }
    }

    // The same as a take of the notes in its place, through effects as well.
    rig.song.parts[0].level_centi_db = -300;
    rig.song.parts[0].pan = 200;
    rig.effect(lane, EffectKind::Compressor, &[]);
    rig.effect(part, EffectKind::Saturation, &[]);
    let notes = rig.render(config(), 512);
    let clips = std::mem::take(&mut rig.song.note_clips);
    let level = 10.0_f64.powf(-0.3) as f32;
    let take = rig.take(&bare.clone().map(|x| x.iter().map(|x| x * level).collect()));
    rig.clip(0, Some(lane), take, 0);
    let clip = rig.render(config(), 512);
    let same = notes[0].len().min(clip[0].len());
    for side in 0..2 {
        for i in 0..same {
            assert!(
                (notes[side][i] - clip[side][i]).abs() < 1.0e-5,
                "{side} {i}"
            );
        }
    }

    // Both at once, and another part, each in its own stem.
    rig.song.note_clips = clips;
    let other = rig.part(1);
    rig.instrument(other, Organ, json!({}));
    rig.notes(1, None, 0, 960, &[(0, 960, 60, 100)]);
    let whole = rig.render(config(), 512);
    let stems = [part, other].map(|stem| {
        let stem = Some(stem);
        rig.render(PlayerConfig { stem, ..config() }, 512)
    });
    for side in 0..2 {
        for (i, x) in whole[side].iter().enumerate() {
            let sum = stems[0][side][i] + stems[1][side][i];
            assert!((x - sum).abs() < 1.0e-6);
        }
        assert!(peak(&stems[0]) > 0.01 && peak(&stems[1]) > 0.01);
    }
    rig.song.parts[0].mute = true;
    assert_same(&rig.render(config(), 512), &stems[1], "muted");
}

#[test]
fn an_organ_takes_the_wheel_or_the_pedal_for_its_speaker() {
    let mut rig = Rig::new("rotary");
    let part = rig.part(0);
    let mut render = |set, controls: &[(i64, u8, u8)]| {
        rig.instrument(part, Organ, set);
        rig.song.note_clips.clear();
        let clip = rig.notes(0, None, 0, 9600, &[(960, 960, 60, 1), (5000, 960, 60, 1)]);
        clip.controls = controls
            .iter()
            .map(|&(tick, controller, value)| ControlChange::new(tick, controller, value))
            .collect();
        rig.render(config(), 512)
    };
    let slow = render(json!({}), &[]);
    let fast = render(json!({"rotary_speed": "fast"}), &[]);
    assert_ne!(slow[0], fast[0]);
    // Long before a phrase it is already at its speed there.
    let turned = render(json!({}), &[(0, 1, 127)]);
    assert_same(&turned, &fast, "from the start");
    let turned = render(json!({}), &[(1200, 64, 64), (3000, 1, 63)]);
    let change = 1200 * TICK - 31;
    assert_same(
        &between(&turned, 0, change),
        &between(&slow, 0, change),
        "before",
    );
    let second = 5000 * TICK - 31;
    let end = slow[0].len() as i64;
    assert_same(
        &between(&turned, second, end),
        &between(&slow, second, end),
        "back",
    );
    assert_ne!(turned[0], slow[0]);
    let none = render(json!({"rotary": false}), &[]);
    assert_eq!(none[0], none[1], "without the speaker it is mono");
}

/// A live player does not go back for ever. Nobody can tell where a locate
/// begins, as long as what is held there sounds.
#[test]
fn a_locate_far_into_a_phrase_strikes_what_is_held() {
    let mut rig = Rig::new("far");
    let part = rig.part(0);
    rig.instrument(part, Synth, json!({}));
    let secs = |s: i64| s * 1920;
    let notes = [
        (0, secs(40), 48, 100),
        (0, secs(5), 60, 100),
        (0, secs(39), 55, 100),
    ];
    rig.notes(0, None, 0, secs(40), &notes);
    let far = 48_000 * 30;
    let whole = rig.render(config(), 1024);
    let (mut player, mut audio) = rig.open(config());
    player.start_disk_thread().unwrap();
    let wait = |audio: &mut tonewood_playback::PlayerAudio| {
        let start = Instant::now();
        while !audio.is_primed() {
            assert!(start.elapsed().as_secs() < 20, "never ready");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    wait(&mut audio);
    audio.locate(far);
    wait(&mut audio);
    audio.play();
    let got = process(&mut audio, 1024);
    let want = between(&whole, far, far + 1024);
    let rms = |x: &[f32]| (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).sqrt();
    let ratio = rms(&got[0][512..]) / rms(&want[0][512..]);
    assert!((0.5..2.0).contains(&ratio), "{ratio}");
}

#[test]
fn what_is_not_played_is_said() {
    let mut rig = Rig::new("said");
    let lane = rig.lane(0, 500);
    let part = rig.part(0);
    let nothing = rig.render(config(), 512);
    rig.notes(0, None, 0, 960, &[(0, 960, 60, 100)]);
    let said = |rig: &Rig| rig.open(config()).0.notes().to_vec();
    assert_eq!(said(&rig).len(), 1);
    assert!(said(&rig)[0].contains("no instrument"), "{:?}", said(&rig));
    // A lane's instrument is for its own notes.
    rig.instrument(lane, Synth, json!({}));
    assert_eq!(said(&rig).len(), 1);
    assert_eq!(rig.render(config(), 512), nothing);

    rig.instrument(part, Organ, json!({}));
    assert!(said(&rig).is_empty(), "{:?}", said(&rig));
    let clip = &mut rig.song.note_clips[0];
    clip.notes[0].key = 20;
    clip.controls = vec![ControlChange::new(0, 7, 1), ControlChange::new(0, 11, 1)];
    let now = said(&rig);
    assert_eq!(now.len(), 2, "{now:?}");
    assert!(now[0].contains("36 to 96; 1 of its notes"), "{now:?}");
    assert!(now[1].contains("controller 7, 11"), "{now:?}");
    assert_eq!(rig.render(config(), 512), nothing);

    let instrument = rig.song.parts[0].instrument.as_mut().unwrap();
    instrument.settings.insert("reeds".into(), 1.into());
    assert!(said(&rig)[0].contains("reeds"), "{:?}", said(&rig));
    rig.song.parts[0].instrument.as_mut().unwrap().kind = "kazoo".into();
    let now = said(&rig);
    assert!(now.len() == 1 && now[0].contains("kazoo"), "{now:?}");
    assert_eq!(rig.render(config(), 512), nothing);

    // Places that an older version removed.
    rig.instrument(part, Synth, json!({}));
    rig.song.note_clips[0].at = Position::in_section(999, 0);
    rig.notes(0, Some(998), 0, 960, &[(0, 960, 60, 100)]);
    assert!(said(&rig).is_empty());
    assert_eq!(rig.render(config(), 512), nothing);
}

/// The clips of a source are the same bits whether it has notes or not.
#[test]
fn clips_and_notes_add_up() {
    let mut rig = song(ElectricPiano);
    let notes = rig.render(config(), 512);
    let take = rig.take(&[noise(&mut Random::new(3), 60_000, 0.25)]);
    rig.clip(0, None, take, 0);
    let both = rig.render(config(), 512);
    let clips = std::mem::take(&mut rig.song.note_clips);
    let clip = rig.render(config(), 512);
    for side in 0..2 {
        for i in 0..60_000 {
            let sum = notes[side][i] + clip[side][i];
            assert!((both[side][i] - sum).abs() < 1.0e-6);
        }
    }
    let untouched = both[0].iter().zip(&clip[0]).take(960 * 25 - 15);
    assert!(untouched.clone().all(|(x, y)| x == y));
    drop(clips);
}

/// How far the sharpest bend in it goes. A click is a jump, which bends the
/// sound far more than a low, dull note does.
fn sharpest(x: &[f32]) -> f32 {
    let bends = x.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs());
    bends.fold(0.0, f32::max)
}

/// The left side of `blocks` blocks of a held low note, with `edit` told each block
/// and saying whether it changed the instrument.
fn held_note(
    kind: InstrumentKind,
    start: serde_json::Value,
    [blocks, block_frames]: [usize; 2],
    mut edit: impl FnMut(usize, &mut Option<Instrument>) -> bool,
) -> Vec<f32> {
    let mut rig = Rig::new("instrument_edit");
    let part = rig.part(0);
    rig.instrument(part, kind, start);
    rig.notes(0, None, 0, 64 * 960, &[(0, 64 * 960, 36, 90)]);
    let (mut player, mut audio) = rig.open(config());
    audio.play();
    let mut left = Vec::new();
    for block in 0..blocks {
        if edit(block, &mut rig.song.parts[0].instrument) {
            player.update(&rig.song).unwrap();
        }
        left.extend(&step(&mut player, &mut audio, block_frames)[0]);
    }
    left
}

/// Dragging a drawbar or a slider: another setting every few blocks, in the
/// middle of a note, both slower and faster than one fades over to the next.
#[test]
fn adjusting_an_instrument_while_it_sounds_does_not_click() {
    let organ = json!({"upper": "800000000", "click": 0, "rotary": false});
    let piano = json!({"bark": 0, "bell": 0});
    let synth = json!({"cutoff_centi_hz": 20_000});
    for (kind, start, setting, values) in [
        (
            Organ,
            organ,
            "upper",
            json!(["700000000", "300000000", "000000000", "800000000"]),
        ),
        (
            ElectricPiano,
            piano,
            "level_centi_db",
            json!([-300, -900, -2400, 0]),
        ),
        (
            Synth,
            synth,
            "cutoff_centi_hz",
            json!([18_000, 14_000, 10_000, 20_000]),
        ),
    ] {
        for (frames, every) in [(128, 5), (128, 1), (1000, 1)] {
            let left = held_note(kind, start.clone(), [160, frames], |block, instrument| {
                let edits = (100..140).contains(&block) && block % every == 0;
                if edits {
                    let settings = &mut instrument.as_mut().unwrap().settings;
                    settings.insert(setting.into(), values[block / every % 4].clone());
                }
                edits
            });
            let steady = sharpest(&left[60 * frames..100 * frames]);
            let edited = sharpest(&left[100 * frames..]);
            assert!(
                edited < steady * 3.0 + 2.0e-4,
                "{kind:?}, every {every} of {frames}: {edited}, and {steady} by itself"
            );
        }
    }
}

/// Taken away, given back and swapped for another in the middle of a note.
#[test]
fn choosing_an_instrument_while_it_sounds_does_not_click() {
    let organ = json!({"upper": "800000000", "click": 0, "rotary": false});
    let mut kept = None;
    let left = held_note(Organ, organ, [600, 128], |block, instrument| {
        match block {
            200 => kept = instrument.take(),
            300 => *instrument = kept.clone(),
            400 => {
                *instrument = Some(Instrument {
                    kind: "synth".into(),
                    settings: serde_json::from_value(json!({"cutoff_centi_hz": 20_000})).unwrap(),
                    extra: Default::default(),
                });
            }
            _ => return false,
        }
        true
    });
    let steady = sharpest(&left[100 * 128..200 * 128]);
    let edited = sharpest(&left[200 * 128..]);
    assert!(edited < steady * 3.0 + 2.0e-4, "{edited}, and {steady}");
    let loudest = |blocks: std::ops::Range<usize>| {
        let part = &left[blocks.start * 128..blocks.end * 128];
        part.iter().fold(0.0_f32, |a, x| a.max(x.abs()))
    };
    // The fade is over within four blocks.
    assert_eq!(loudest(205..300), 0.0);
    assert!(loudest(305..400) > 0.05 && loudest(405..600) > 0.05);
}

/// Sections moved apart and back together, or used in another order by another
/// arrangement, leave no trace in what plays where they meet.
#[test]
fn notes_that_were_cut_play_as_if_whole_where_they_meet() {
    for kind in InstrumentKind::MODELED {
        let mut rig = Rig::new("cut");
        let part = rig.part(0);
        rig.instrument(part, kind, json!({}));
        let folder = rig.dir.join("cut.songproj");
        let mut p = Project::create(folder, "x").unwrap();
        let arrangement = p.song().header.active_arrangement;
        let notes = [
            (0, 3 * bar(), 48, 90),
            (bar() - 1000, 2000, 60, 80),
            (bar() - 30, 400, 64, 100),
            (2 * bar() - 1000, 1100, 67, 70),
            (2 * bar() + 10, 9000, 70, 70),
        ];
        let clip = rig.notes(0, None, 0, 3 * bar() + 500, &notes).clone();
        let mut controls = vec![pedal(500, true), pedal(2 * bar() + 80, false)];
        controls.push(ControlChange::new(2 * bar() + 900, 64, 127));
        let owner = p.song().parts[0].id;
        let mut edits = vec![
            Op::SetInstrument {
                owner,
                kind,
                preset: None,
                settings: rig.song.instrument(part).unwrap().settings.clone(),
            },
            Op::AddNoteClip {
                part: owner,
                lane: None,
                at: clip.at,
                length_ticks: clip.length_ticks,
                notes: clip.notes,
                controls,
            },
        ];
        edits.extend((0..3).map(|index| Op::AddSection {
            arrangement,
            index,
            name: format!("S{index}"),
            length_ticks: bar(),
            time_signature: None,
        }));
        p.apply("Song", &edits).unwrap();
        rig.song = p.song().clone();
        let whole = rig.render(config(), 512);
        let second = p.song().arrangements[0].order[1];
        for to_index in [2, 1] {
            let edit = Op::MoveSection {
                arrangement,
                section: second,
                to_index,
            };
            p.arrange("Move", &[edit]).unwrap();
            rig.song = p.song().clone();
            let now = rig.render(config(), 512);
            if to_index == 2 {
                assert_ne!(now[0], whole[0]);
            } else {
                assert_eq!(rig.song.note_clips.len(), 3);
                assert!(now == whole, "{kind:?}: not as it was");
            }
        }
    }
}

/// Parted, a piece ends where it was cut, and what is held on is struck again.
#[test]
fn a_piece_that_follows_nothing_strikes_what_it_holds() {
    let piece = |tick| {
        Some(Piece {
            of: 999,
            tick,
            extra: Default::default(),
        })
    };
    let mut rig = Rig::new("parted");
    let part = rig.part(0);
    rig.instrument(part, Synth, json!({}));
    rig.notes(0, None, 0, 1000, &[(0, 5000, 60, 90)]).piece = piece(0);
    let rest = rig.notes(0, None, 2000, 2000, &[(0, 1500, 60, 90)]);
    rest.piece = piece(1000);
    rest.notes[0].tied = true;
    let at = |tick: i64| (tick * TICK) as usize;
    let events = [
        (0, 60, 90),
        (at(1000), 60, 0),
        (at(2000), 60, 90),
        (at(3500), 60, 0),
    ];
    let got = rig.render(config(), 512);
    let frames = at(3500);
    let want = bare(Synth, &events, frames);
    assert_same(&between(&got, 0, frames as i64), &want, "parted");
}
