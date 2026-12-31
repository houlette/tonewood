//! An instrument played from MIDI keyboards on the audio thread.

mod common;

use common::*;
use serde_json::json;
use tonewood_dsp::SampleRate;
use tonewood_kernel::session::{LiveAudio, LivePlace};
use tonewood_kernel::{assert_zero_allocations, BlockMidiEvent, CountingAllocator, MidiMessage};
use tonewood_kernel::{midi_input, ClockAnchor, PortId};
use tonewood_playback::{LiveKeys, LiveKeysAudio, LivePart, Loop};
use tonewood_project::model::{Curve, CurvePoint, Extra, Target};
use tonewood_project::InstrumentKind::{self, ElectricPiano, Organ, Synth};
use tonewood_project::{EffectKind, Id};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

const PEDAL: u8 = 64;
const WHEEL: u8 = 1;

/// A frame, a keyboard and what it sends.
type Played = (usize, u8, MidiMessage);

fn on(key: u8, velocity: u8) -> MidiMessage {
    MidiMessage::NoteOn {
        channel: 0,
        key,
        velocity,
    }
}

fn off(key: u8) -> MidiMessage {
    MidiMessage::NoteOff {
        channel: 0,
        key,
        velocity: 64,
    }
}

fn control(controller: u8, value: u8) -> MidiMessage {
    MidiMessage::ControlChange {
        channel: 0,
        controller,
        value,
    }
}

fn plays(part: Id) -> Option<LivePart> {
    Some(LivePart {
        part,
        or_piano: false,
    })
}

struct Live {
    keys: LiveKeys,
    audio: LiveKeysAudio,
    /// Frames played so far.
    at: usize,
    /// The song's frame, and whether it moves.
    song: (u64, bool),
}

impl Live {
    fn new(rig: &Rig, part: Id) -> Self {
        let (keys, audio) = LiveKeys::new(SampleRate::Hz48000);
        let mut live = Self {
            keys,
            audio,
            at: 0,
            song: (0, false),
        };
        live.set(rig, part);
        live
    }

    fn set(&mut self, rig: &Rig, part: Id) {
        let set = self.keys.set(Some(&rig.song), plays(part), None);
        set.expect("set");
    }

    /// Up to `until`, in blocks of `block`, with what is `played` on the way.
    fn play(&mut self, played: &[Played], until: usize, block: usize) -> [Vec<f32>; 2] {
        let mut out = [Vec::new(), Vec::new()];
        while self.at < until {
            let n = block.min(until - self.at);
            let here = played
                .iter()
                .filter(|p| (self.at..self.at + n).contains(&p.0));
            let events: Vec<_> = here
                .map(|&(frame, port, message)| BlockMidiEvent {
                    offset: (frame - self.at) as u32,
                    port: PortId(port),
                    message,
                    reset: false,
                })
                .collect();
            let (mut left, mut right) = (vec![0.0; n], vec![0.0; n]);
            let place = LivePlace {
                offset: 0,
                frame: self.song.0,
                moving: self.song.1,
            };
            self.audio.process(place, &events, &mut left, &mut right);
            self.at += n;
            self.song.0 += if self.song.1 { n as u64 } else { 0 };
            out[0].extend(left);
            out[1].extend(right);
        }
        out
    }
}

fn peak(audio: &[Vec<f32>; 2]) -> f32 {
    audio.iter().flatten().fold(0.0, |p, x| p.max(x.abs()))
}

fn tail(audio: &[Vec<f32>; 2], frames: usize) -> [Vec<f32>; 2] {
    [0, 1].map(|s| audio[s][audio[s].len() - frames..].to_vec())
}

fn latency(kind: InstrumentKind) -> usize {
    match kind {
        Organ => 31,
        ElectricPiano => 15,
        Synth | InstrumentKind::Sampler => 0,
    }
}

/// Tick, length, key, velocity: two chords, a rest and another note.
const NOTES: [(i64, i64, u8, u8); 4] = [
    (0, 960, 60, 100),
    (0, 480, 64, 70),
    (480, 960, 67, 90),
    (3840, 700, 55, 80),
];
const PEDALS: [(i64, bool); 2] = [(200, true), (1200, false)];
const FROM: i64 = 960;

fn frame(tick: i64) -> usize {
    ((FROM + tick) * TICK) as usize
}

/// [`NOTES`] as they would come from a keyboard.
fn by_hand() -> Vec<Played> {
    let mut played: Vec<(u8, Played)> = Vec::new();
    for (tick, length, key, velocity) in NOTES {
        played.push((2, (frame(tick), 0, on(key, velocity))));
        played.push((0, (frame(tick + length), 0, off(key))));
    }
    for (tick, down) in PEDALS {
        played.push((
            1,
            (frame(tick), 0, control(PEDAL, if down { 127 } else { 0 })),
        ));
    }
    played.sort_by_key(|&(rank, (frame, ..))| (frame, rank));
    played.into_iter().map(|p| p.1).collect()
}

/// A lane's instrument with everything around it set to something.
fn dressed(kind: InstrumentKind) -> (Rig, usize) {
    let mut rig = Rig::new("live");
    let part = rig.part(0);
    let lane = rig.lane(0, 700);
    rig.song.parts[0].lanes[0].pan = Some(-300);
    rig.instrument(lane, kind, json!({"level_centi_db": -300}));
    rig.effect(lane, EffectKind::Saturation, &[]);
    rig.effect(lane, EffectKind::Compressor, &[]);
    rig.effect(part, EffectKind::Eq, &[("gain_centi_db", 600.into())]);
    rig.effect(part, EffectKind::Amp, &[]);
    rig.effect(part, EffectKind::Delay, &[]);
    rig.effect(part, EffectKind::Reverb, &[]);
    rig.song.parts[0].level_centi_db = -450;
    rig.song.parts[0].pan = 400;
    rig.song.parts[0].distance = 600;
    let clip = rig.notes(0, Some(lane), FROM, 5000, &NOTES);
    clip.controls = PEDALS.map(|(tick, down)| pedal(tick, down)).to_vec();
    // The instrument, the saturation and the amp.
    let late = latency(kind) + 2 * 31;
    (rig, late)
}

/// The loudest of `got` less `want`, in dBFS.
fn residual(got: &[Vec<f32>; 2], want: &[Vec<f32>; 2]) -> f64 {
    let pairs = got.iter().zip(want).flat_map(|(g, w)| g.iter().zip(w));
    let most = pairs.fold(0.0_f64, |m, (g, w)| {
        m.max((f64::from(*g) - f64::from(*w)).abs())
    });
    20.0 * most.max(1.0e-20).log10()
}

#[test]
fn what_is_played_sounds_as_the_same_notes_in_the_song() {
    for kind in InstrumentKind::MODELED {
        let (rig, late) = dressed(kind);
        let song = rig.render(config(), 512);
        let frames = frame(4540) + 48_000;
        for moving in [true, false] {
            let mut live = Live::new(&rig, rig.part(0));
            live.song.1 = moving;
            let got = live.play(&by_hand(), frames + late, 128);
            assert!(got[0][..frame(0)].iter().all(|&x| x == 0.0));
            let got = got.map(|side| side[late..].to_vec());
            let want = [0, 1].map(|s| song[s][..frames].to_vec());
            assert!(peak(&want) > 0.01, "{kind:?} is silent");
            let db = residual(&got, &want);
            assert!(db < -130.0, "{kind:?}, moving: {moving}: {db} dBFS");
        }
    }
}

#[test]
fn a_bare_instrument_is_bit_for_bit_the_songs() {
    for kind in InstrumentKind::MODELED {
        let mut rig = Rig::new("live_bare");
        let part = rig.part(0);
        rig.instrument(part, kind, json!({}));
        let clip = rig.notes(0, None, FROM, 5000, &NOTES);
        clip.controls = PEDALS.map(|(tick, down)| pedal(tick, down)).to_vec();
        let want = rig.render(config(), 512);
        let (frames, late) = (want[0].len(), latency(kind));
        let got = Live::new(&rig, part).play(&by_hand(), frames + late, 32);
        let got = got.map(|side| side[late..].to_vec());
        assert_same(&got, &want, &format!("{kind:?}"));
    }
}

#[test]
fn the_block_size_makes_no_difference() {
    for kind in InstrumentKind::MODELED {
        let (mut rig, _) = dressed(kind);
        rig.effect(
            rig.part(0),
            EffectKind::Tremolo,
            &[("note", "eighth".into())],
        );
        for moving in [true, false] {
            let whole = |block| {
                let mut live = Live::new(&rig, rig.part(0));
                live.song.1 = moving;
                live.play(&by_hand(), frame(6000), block)
            };
            let want = whole(512);
            assert!(peak(&want) > 0.01);
            for block in [1, 32, 77, 4096] {
                assert_same(&whole(block), &want, &format!("{kind:?} in {block}"));
            }
        }
    }
}

/// Keys that are down when the instrument goes are let go, and their note-offs
/// mean nothing to the next one.
#[test]
fn another_part_or_none_lets_go_of_every_key() {
    for kind in InstrumentKind::MODELED {
        let mut rig = Rig::new("live_change");
        let (first, second) = (rig.part(0), rig.part(1));
        rig.instrument(first, kind, json!({}));
        rig.instrument(second, Synth, json!({}));
        let mut live = Live::new(&rig, first);
        let held = live.play(&[(0, 0, on(60, 100)), (0, 0, on(64, 100))], 9_600, 64);
        assert!(peak(&tail(&held, 960)) > 0.01);
        live.set(&rig, second);
        let after = live.play(&[], 9_600 + 4_800, 64);
        // Faded, not cut.
        assert!(peak(&[0, 1].map(|s| after[s][..64].to_vec())) > 0.005);
        assert_eq!(
            peak(&tail(&after, 4_800 - FADE - 64)),
            0.0,
            "{kind:?} hangs"
        );
        // The key is still down, and struck again by another hand.
        let next = [
            (14_400, 1, on(60, 100)),
            (15_000, 0, off(60)),
            (24_000, 1, off(60)),
        ];
        let sounds = live.play(&next, 24_000, 64);
        assert!(peak(&tail(&sounds, 960)) > 0.01, "let go by the wrong hand");
        live.play(&next, 72_000, 64);
        assert_eq!(peak(&live.play(&[], 73_000, 64)), 0.0);

        live.play(&[(73_000, 0, on(60, 100))], 74_000, 64);
        live.keys.set(None, None, None).expect("set");
        live.play(&[], 75_000, 64);
        assert_eq!(peak(&live.play(&[(75_000, 0, on(60, 9))], 76_000, 64)), 0.0);
    }
}

/// Several changes at once, faster than they fade, and back again.
#[test]
fn changes_in_a_hurry_end_with_the_last() {
    let mut rig = Rig::new("live_hurry");
    let parts = [rig.part(0), rig.part(1), rig.part(2)];
    for part in parts {
        rig.instrument(part, Synth, json!({}));
    }
    rig.song.parts[2].mute = true;
    let mut live = Live::new(&rig, parts[0]);
    for i in 0..60 {
        live.play(&[(live.at, 0, on(60, 100))], live.at + 32, 32);
        live.set(&rig, parts[i % 3]);
    }
    // The last was the muted one.
    for _ in 0..20 {
        live.keys.maintain();
        live.play(&[], live.at + 960, 32);
    }
    let at = live.at;
    assert_eq!(
        peak(&live.play(&[(at, 0, on(60, 100))], at + 4_800, 32)),
        0.0
    );
}

#[test]
fn an_unplugged_keyboard_lets_go_and_leaves_the_others_alone() {
    let mut rig = Rig::new("live_unplug");
    let part = rig.part(0);
    rig.instrument(part, Organ, json!({}));
    let mut live = Live::new(&rig, part);
    let (mut inputs, mut merger) = midi_input(2, 64, 256, 48_000);
    let mut run = |live: &mut Live, blocks: usize| {
        let mut last = [vec![0.0; 256], vec![0.0; 256]];
        for _ in 0..blocks {
            let anchor = ClockAnchor {
                host_ns: 0,
                sample_time: 0,
            };
            let events = merger.collect(anchor, live.at as u64, 256);
            last = [vec![0.0; 256], vec![0.0; 256]];
            let [left, right] = &mut last;
            let place = LivePlace {
                offset: 0,
                frame: 0,
                moving: false,
            };
            live.audio.process(place, events, left, right);
            live.at += 256;
        }
        last
    };
    inputs[0].push(0, on(60, 100));
    inputs[0].push(0, control(PEDAL, 127));
    inputs[1].push(0, on(67, 100));
    assert!(peak(&run(&mut live, 40)) > 0.01);
    inputs[0].reset_handle().request_reset();
    assert!(peak(&run(&mut live, 100)) > 0.01, "the other one stopped");
    inputs[1].reset_handle().request_reset();
    assert_eq!(peak(&run(&mut live, 200)), 0.0, "a key hangs");
}

/// All notes off, all sound off, and a reset of the controllers.
#[test]
fn a_panic_button_silences_what_hangs() {
    let mut rig = Rig::new("live_panic");
    let part = rig.part(0);
    rig.instrument(part, ElectricPiano, json!({}));
    for (stops, silent) in [
        (vec![control(123, 0)], false),
        (vec![control(123, 0), control(121, 0)], true),
        (vec![control(120, 0)], true),
        (vec![MidiMessage::SystemReset], true),
    ] {
        let mut live = Live::new(&rig, part);
        let mut played = vec![(0, 0, control(PEDAL, 127)), (0, 0, on(40, 100))];
        played.extend(stops.iter().map(|&stop| (4_800, 0, stop)));
        let got = live.play(&played, 52_000, 256);
        assert_eq!(peak(&tail(&got, 960)) == 0.0, silent, "{stops:?}");
    }
}

/// The wheel and the pedal both turn an organ's speaker, as in a song.
#[test]
fn the_wheel_changes_the_speed_of_the_rotary_speaker() {
    for controller in [WHEEL, PEDAL] {
        let mut rig = Rig::new("live_rotary");
        let part = rig.part(0);
        rig.instrument(part, Organ, json!({}));
        let clip = rig.notes(0, None, FROM, 5000, &[(0, 4000, 60, 100)]);
        clip.controls = [(960, 127), (2880, 0)]
            .map(|(tick, value)| {
                tonewood_project::model::ControlChange::new(tick, controller, value)
            })
            .to_vec();
        let want = rig.render(config(), 512);
        let played = [
            (frame(0), 0, on(60, 100)),
            (frame(960), 0, control(controller, 127)),
            (frame(2880), 0, control(controller, 0)),
            (frame(4000), 0, off(60)),
        ];
        let got = Live::new(&rig, part).play(&played, want[0].len() + 31, 64);
        let got = got.map(|side| side[31..].to_vec());
        assert_same(&got, &want, "turning");
    }
}

/// Two keyboards on one key: it sounds until both let go. Drum pads do not.
#[test]
fn every_keyboard_plays_and_drum_pads_do_not() {
    let mut rig = Rig::new("live_two");
    let part = rig.part(0);
    rig.instrument(part, Synth, json!({"sustain": 1000}));
    let mut live = Live::new(&rig, part);
    let pad = MidiMessage::NoteOn {
        channel: 9,
        key: 38,
        velocity: 127,
    };
    assert_eq!(peak(&live.play(&[(0, 0, pad)], 4_800, 64)), 0.0);
    let played = [
        (4_800, 0, on(60, 100)),
        (5_800, 1, on(60, 100)),
        (6_800, 0, off(60)),
        (24_000, 1, off(60)),
    ];
    let both = live.play(&played, 24_000, 64);
    assert!(peak(&tail(&both, 480)) > 0.01);
    live.play(&played, 96_000, 64);
    assert_eq!(peak(&live.play(&[], 97_000, 64)), 0.0);
}

/// A fader moves the sound without a new strike or a step, and mute and solo
/// apply.
#[test]
fn the_parts_controls_glide_while_a_key_is_held() {
    let mut rig = Rig::new("live_glide");
    let part = rig.part(0);
    rig.instrument(part, Organ, json!({"rotary": false}));
    let gain = rig.effect(part, EffectKind::Gain, &[]);
    let mut live = Live::new(&rig, part);
    // The same key with nothing touched, over the same frames.
    let mut plain = Live::new(&rig, part);
    let strike = [(0, 0, on(60, 100))];
    let before = live.play(&strike, 24_000, 64);
    plain.play(&strike, 24_000, 64);
    let steepest = |audio: &[Vec<f32>; 2]| {
        let steps = audio.iter().flat_map(|side| side.windows(2));
        steps.fold(0.0_f32, |most, w| most.max((w[1] - w[0]).abs()))
    };
    let limit = 1.2 * steepest(&tail(&before, 4_800));
    let mut next = |live: &mut Live| {
        let until = live.at + 24_000;
        let got = live.play(&[], until, 64);
        assert!(steepest(&got) <= limit, "a step");
        let untouched = plain.play(&[], until, 64);
        peak(&tail(&got, 4_800)) / peak(&tail(&untouched, 4_800))
    };
    rig.song.parts[0].level_centi_db = -600;
    live.set(&rig, part);
    let ratio = next(&mut live);
    assert!((ratio - 0.5012).abs() < 0.001, "{ratio}");
    let gain = rig.effect_mut(gain);
    gain.settings.insert("gain_centi_db".into(), 600.into());
    live.set(&rig, part);
    let ratio = next(&mut live);
    assert!((ratio - 1.0).abs() < 0.001, "{ratio}");
    rig.song.parts[1].solo = true;
    live.set(&rig, part);
    assert!(next(&mut live) < 1.0e-5);
}

/// What the song changes over time applies where the song stands, and a jump
/// glides.
#[test]
fn a_curve_applies_where_the_song_is() {
    let mut rig = Rig::new("live_curve");
    let part = rig.part(0);
    rig.section(4 * bar());
    rig.instrument(part, Organ, json!({"rotary": false}));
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
        target: Target::new(Some(part), "level"),
        points: vec![point(0, 0), point(bar(), 0), point(bar() + 10, -2_000)],
        extra: Extra::new(),
    });
    let mut live = Live::new(&rig, part);
    let loud = live.play(&[(0, 0, on(60, 100))], 24_000, 64);
    let loud = tail(&loud, 4_800);
    live.song.0 = (2 * bar() * TICK) as u64;
    let quiet = live.play(&[], 48_000, 64);
    let steepest = |audio: &[Vec<f32>; 2]| {
        let steps = audio.iter().flat_map(|side| side.windows(2));
        steps.fold(0.0_f32, |most, w| most.max((w[1] - w[0]).abs()))
    };
    assert!(steepest(&quiet) <= 1.2 * steepest(&loud), "a step");
    let ratio = peak(&tail(&quiet, 4_800)) / peak(&loud);
    assert!((ratio - 0.1).abs() < 0.01, "{ratio}");
}

#[test]
fn a_part_without_an_instrument_is_silent_or_a_piano() {
    let mut rig = Rig::new("live_none");
    let part = rig.part(0);
    let strike = [(0, 0, on(60, 100))];
    assert_eq!(peak(&Live::new(&rig, part).play(&strike, 4_800, 64)), 0.0);
    let mut live = Live::new(&rig, part);
    let piano = LivePart {
        part,
        or_piano: true,
    };
    live.keys
        .set(Some(&rig.song), Some(piano), None)
        .expect("set");
    let got = live.play(&strike, 4_800, 64);
    rig.instrument(part, ElectricPiano, json!({}));
    let want = Live::new(&rig, part).play(&strike, 4_800, 64);
    assert_same(&got, &want, "a new electric piano");
}

/// Everything a hand can do, while the part and its settings change under it.
/// RTSan checks the same calls for locks and syscalls when enabled.
#[test]
fn playing_never_allocates() {
    for kind in InstrumentKind::MODELED {
        let (mut rig, _) = dressed(kind);
        rig.effect(
            rig.part(0),
            EffectKind::Tremolo,
            &[("note", "eighth".into())],
        );
        rig.instrument(rig.part(1), Synth, json!({}));
        rig.section(4 * bar());
        let (mut inputs, mut merger) = midi_input(2, 256, 512, 48_000);
        let (mut keys, mut audio) = LiveKeys::new(SampleRate::Hz48000);
        let (mut left, mut right) = (vec![0.0_f32; 700], vec![0.0_f32; 700]);
        let mut at = 0_u64;
        for turn in 0..300_usize {
            let part = rig.part(usize::from(turn % 40 > 30));
            rig.song.parts[0].level_centi_db = -(turn as i32 % 600);
            let looped = Loop::new(400, 2_900).filter(|_| turn % 90 > 60);
            keys.set(Some(&rig.song), plays(part), looped).expect("set");
            let n = [1, 32, 64, 700][turn % 4];
            assert_zero_allocations("live keys", || {
                let key = 40 + (turn % 30) as u8;
                inputs[turn % 2].push(0, on(key, 100));
                inputs[turn % 2].push(0, off(key.wrapping_sub(6)));
                inputs[0].push(0, control(PEDAL, (turn % 128) as u8));
                inputs[1].push(0, control(WHEEL, (turn * 3 % 128) as u8));
                if turn % 50 == 49 {
                    inputs[0].reset_handle().request_reset();
                }
                let anchor = ClockAnchor {
                    host_ns: 0,
                    sample_time: 0,
                };
                let events = merger.collect(anchor, at, n);
                let place = LivePlace {
                    offset: 0,
                    frame: (at * 7) % 90_000,
                    moving: turn % 3 > 0,
                };
                audio.process(place, events, &mut left[..n], &mut right[..n]);
            });
            assert!(left.iter().chain(&right).all(|x| x.is_finite()));
            left.fill(0.0);
            right.fill(0.0);
            at += n as u64;
        }
    }
}

/// `cargo test --release -p tonewood-playback --test live -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, not a check"]
fn time_playing() {
    use std::time::Instant;
    for kind in InstrumentKind::MODELED {
        let (rig, _) = dressed(kind);
        let start = Instant::now();
        let mut live = Live::new(&rig, rig.part(0));
        let made = start.elapsed();
        let chord: Vec<Played> = (0..10).map(|i| (0, 0, on(40 + 4 * i, 100))).collect();
        live.play(&chord, 32, 32);
        let mut times: Vec<f64> = (0..30_000)
            .map(|_| {
                let start = Instant::now();
                live.play(&[], live.at + 32, 32);
                start.elapsed().as_secs_f64() * 1e6
            })
            .collect();
        times.sort_by(f64::total_cmp);
        let of = |share: f64| times[(share * (times.len() - 1) as f64) as usize];
        println!(
            "{kind:?}: made in {made:?}; 32 frames (667 us) in {:.1} us, {:.1} at the 99.9th percentile",
            of(0.5),
            of(0.999)
        );
    }
}
