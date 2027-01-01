//! Sample libraries as the instrument of a part, in the song and live.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use serde_json::json;
use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_kernel::session::{LiveAudio, LivePlace};
use tonewood_kernel::{
    assert_zero_allocations, BlockMidiEvent, CountingAllocator, MidiMessage, PortId,
};
use tonewood_playback::{LiveKeys, LiveKeysAudio, LivePart, Player, ProblemKind};
use tonewood_project::{EffectKind, InstrumentKind};
use tonewood_sampler::{render as render_sampler, Instrument, LoadOptions, Sampler, SamplerConfig};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

const RATE: SampleRate = SampleRate::Hz48000;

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

fn pedal_to(value: u8) -> MidiMessage {
    MidiMessage::ControlChange {
        channel: 0,
        controller: 64,
        value,
    }
}

fn peak(audio: &[Vec<f32>; 2]) -> f32 {
    audio
        .iter()
        .flatten()
        .fold(0.0, |most, x| x.abs().max(most))
}

fn write(dir: &Path, name: &str, audio: &[f32]) {
    let spec = WavSpec::new(RATE, 1, WavBitDepth::Float32);
    write_bwf_wav(dir.join(name), &spec, &[audio]).expect("wav");
}

/// A pitched sample longer than what stays in memory, one that loops, a noise
/// at the end of each note, and a drum of three takes.
fn library(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).expect("folder");
    let mut random = Random::new(7);
    let mut noise = |frames: usize, level: f32| -> Vec<f32> {
        let one = |_| random.range(-1_000, 1_000) as f32 / 1_000.0 * level;
        (0..frames).map(one).collect()
    };
    write(dir, "long.wav", &noise(60_000, 0.2));
    write(dir, "loop.wav", &noise(20_000, 0.2));
    write(dir, "off.wav", &noise(3_000, 0.05));
    for n in 1..=3 {
        write(dir, &format!("hit{n}.wav"), &vec![0.1 * n as f32; 2_000]);
    }
    let sfz = "\
        <group> lokey=48 hikey=63 pitch_keycenter=60 ampeg_release=0.2 <region> sample=long.wav
        <group> lokey=64 hikey=80 pitch_keycenter=67 ampeg_release=0.3 loop_mode=loop_sustain
        loop_start=9000 loop_end=18000 <region> sample=loop.wav
        <group> lokey=48 hikey=80 trigger=release pitch_keytrack=0 <region> sample=off.wav
        <group> key=36 loop_mode=one_shot seq_length=3 amp_veltrack=0
        <region> sample=hit1.wav seq_position=1
        <region> sample=hit2.wav seq_position=2
        <region> sample=hit3.wav seq_position=3";
    let path = dir.join("band.sfz");
    std::fs::write(&path, sfz).expect("sfz");
    path
}

fn sampled(tag: &str) -> (Rig, PathBuf) {
    let mut rig = Rig::new(tag);
    let path = library(&rig.dir.join("Library"));
    let part = rig.part(0);
    rig.instrument(part, InstrumentKind::Sampler, json!({ "library": path }));
    (rig, path)
}

/// Tick, length, key, velocity: a phrase, a rest and another note.
const NOTES: [(i64, i64, u8, u8); 4] = [
    (0, 1_900, 60, 100),
    (0, 480, 67, 70),
    (480, 960, 55, 90),
    (4_800, 1_500, 64, 80),
];
const PEDALS: [(i64, bool); 2] = [(200, true), (1_200, false)];
const FROM: i64 = 960;

fn frame(tick: i64) -> usize {
    ((FROM + tick) * TICK) as usize
}

/// [`NOTES`] as they would come from a keyboard.
fn by_hand() -> Vec<(usize, MidiMessage)> {
    let mut played = Vec::new();
    for (tick, length, key, velocity) in NOTES {
        played.push((2, frame(tick), on(key, velocity)));
        played.push((0, frame(tick + length), off(key)));
    }
    for (tick, down) in PEDALS {
        played.push((1, frame(tick), pedal_to(if down { 127 } else { 0 })));
    }
    // As a song has them: of keys struck at once, the lowest first.
    let key = |m: &MidiMessage| match m {
        MidiMessage::NoteOn { key, .. } => *key,
        _ => 0,
    };
    played.sort_by_key(|(rank, frame, m)| (*frame, *rank, key(m)));
    played.into_iter().map(|p| (p.1, p.2)).collect()
}

fn with_notes(rig: &mut Rig) {
    let clip = rig.notes(0, None, FROM, 7_000, &NOTES);
    clip.controls = PEDALS.map(|(tick, down)| pedal(tick, down)).to_vec();
}

#[test]
fn a_library_in_a_song_is_the_sampler_by_itself() {
    let (mut rig, path) = sampled("sampler_bare");
    with_notes(&mut rig);
    let got = rig.render(config(), 512);
    let instrument = Arc::new(Instrument::load(path, &LoadOptions::default()).expect("library"));
    let (mut sampler, mut disk) = Sampler::new(instrument, SamplerConfig::default());
    // Up to the rest, after which it starts afresh.
    let start = frame(0);
    let events: Vec<_> = by_hand()
        .into_iter()
        .filter(|e| e.0 < frame(4_800))
        .map(|(at, m)| ((at - start) as u64, m))
        .collect();
    let want = render_sampler(&mut sampler, &mut disk, &events, frame(4_800) - start);
    let phrase = [0, 1].map(|s| got[s][start..frame(4_800)].to_vec());
    assert!(peak(&want) > 0.1);
    assert_same(&phrase, &want, "phrase");
    assert_eq!(peak(&[0, 1].map(|s| got[s][..start].to_vec())), 0.0);
    // It rings until the end of the song, and not beyond.
    assert!(peak(&[0, 1].map(|s| got[s][frame(6_300)..].to_vec())) > 0.0);
    assert!(got[0][got[0].len() - 64..].iter().all(|&x| x == 0.0));
}

#[test]
fn it_sounds_the_same_from_wherever_playing_starts() {
    let (mut rig, _) = sampled("sampler_anywhere");
    with_notes(&mut rig);
    let whole = rig.render(config(), 512);
    let (mut player, mut audio) = Player::open(&rig.dir, &rig.song, config()).expect("open");
    let (from, end) = (frame(700) as i64, whole[0].len() as i64);
    let heard = common::render(&mut player, &mut audio, from, end, 512);
    let want = [0, 1].map(|s| whole[s][from as usize..].to_vec());
    assert_same(&heard, &want, "from the middle of a phrase");
}

/// A drum hit now and then goes on to its next take each time.
#[test]
fn round_robins_go_on_over_rests() {
    let (mut rig, _) = sampled("sampler_turns");
    let hits = [0, 1, 2, 3].map(|n| (n * 1_920, 100, 36, 100));
    rig.notes(0, None, 0, 9_000, &hits);
    let out = rig.render(config(), 256);
    let levels = [0, 1, 2, 3].map(|n| (out[0][n * 48_000 + 1_000] * 10.0).round() as i32);
    assert_eq!(levels, [1, 2, 3, 1]);
}

struct Live {
    keys: LiveKeys,
    audio: LiveKeysAudio,
    part: LivePart,
}

impl Live {
    fn new(rig: &Rig) -> Self {
        let (keys, audio) = LiveKeys::new(RATE);
        let part = LivePart {
            part: rig.part(0),
            or_piano: false,
        };
        let mut live = Self { keys, audio, part };
        live.set(rig);
        live
    }

    fn set(&mut self, rig: &Rig) {
        let set = self.keys.set(Some(&rig.song), Some(self.part), None);
        set.expect("set");
    }

    /// Waits until the samples have been read.
    fn wait(&mut self, rig: &Rig) {
        let start = Instant::now();
        while !self.keys.maintain() {
            assert!(start.elapsed() < Duration::from_secs(20), "never read");
            std::thread::sleep(Duration::from_millis(1));
        }
        self.set(rig);
        assert!(!self.keys.maintain(), "read twice");
    }

    fn play(&mut self, played: &[(usize, MidiMessage)], frames: usize) -> [Vec<f32>; 2] {
        let mut out = [vec![0.0; frames], vec![0.0; frames]];
        let [left, right] = &mut out;
        let blocks = left.chunks_mut(64).zip(right.chunks_mut(64));
        for (n, (left, right)) in blocks.enumerate() {
            let at = n * 64;
            // Faster than it sounds, but not than a disk reads.
            if at % 4_096 == 0 {
                std::thread::sleep(Duration::from_millis(20));
            }
            let here = played
                .iter()
                .filter(|p| (at..at + left.len()).contains(&p.0));
            let events: Vec<_> = here
                .map(|&(frame, message)| BlockMidiEvent {
                    offset: (frame - at) as u32,
                    port: PortId(0),
                    message,
                    reset: false,
                })
                .collect();
            let place = LivePlace {
                offset: 0,
                frame: 0,
                moving: false,
            };
            let audio = &mut self.audio;
            assert_zero_allocations("live", || audio.process(place, &events, left, right));
        }
        out
    }
}

#[test]
fn played_live_it_sounds_as_the_same_notes_in_the_song() {
    let (mut rig, path) = sampled("sampler_live");
    with_notes(&mut rig);
    let want = rig.render(config(), 512);
    let mut live = Live::new(&rig);
    // Nothing plays, and nothing waits, while the samples are read.
    assert_eq!(peak(&live.play(&[(0, on(60, 100))], 64)), 0.0);
    live.wait(&rig);
    let got = live.play(&by_hand(), want[0].len());
    assert_same(&got, &want, "live");
    // Its own level can be moved while a key is held.
    let before = live.play(&[(0, on(64, 100))], 9_600);
    rig.instrument(
        rig.part(0),
        InstrumentKind::Sampler,
        json!({ "library": path, "level_centi_db": -300 }),
    );
    live.set(&rig);
    let after = live.play(&[], 9_600);
    assert!(peak(&after) > 0.01 && peak(&after) < peak(&before));
    // An edit that needs another sampler leaves this one playing until then.
    rig.effect(rig.part(0), EffectKind::Gain, &[]);
    live.set(&rig);
    assert!(peak(&live.play(&[], 4_800)) > 0.01);
    live.wait(&rig);
    live.play(&[], 4_800);
    assert_eq!(peak(&live.play(&[], 640)), 0.0, "a key hangs");
    // The part's level can be moved while a key is held.
    live.play(&[(0, on(64, 100))], 4_800);
    rig.song.parts[0].level_centi_db = -600;
    live.set(&rig);
    let held = live.play(&[], 9_600);
    assert!(peak(&[0, 1].map(|s| held[s][4_800..].to_vec())) > 0.01);
}

#[test]
fn samples_that_are_gone_are_said_to_be_and_come_back() {
    let (mut rig, path) = sampled("sampler_gone");
    with_notes(&mut rig);
    let away = path.with_extension("away");
    std::fs::rename(&path, &away).expect("away");
    let (mut player, _audio) = Player::open(&rig.dir, &rig.song, config()).expect("open");
    let problems = player.problems();
    let [problem] = &problems[..] else {
        panic!("{problems:?}");
    };
    assert_eq!(problem.clip, rig.part(0));
    assert_eq!(Path::new(&problem.file), path);
    assert!(matches!(&problem.kind, ProblemKind::Library(why) if why == "it is not there"));
    let mut live = Live::new(&rig);
    assert_eq!(peak(&live.play(&[(0, on(60, 100))], 4_800)), 0.0);

    std::fs::rename(&away, &path).expect("back");
    player.update(&rig.song).expect("update");
    assert!(player.problems().is_empty());
    live.set(&rig);
    // The read that failed may only now be over: then there is another.
    let start = Instant::now();
    while peak(&live.play(&[(0, on(60, 100))], 1_280)) < 0.01 {
        assert!(start.elapsed() < Duration::from_secs(20), "never heard");
        if live.keys.maintain() {
            live.set(&rig);
        }
    }
}

#[test]
fn a_sampler_without_samples_is_silent_and_says_so() {
    let mut rig = Rig::new("sampler_none");
    let part = rig.part(0);
    rig.instrument(part, InstrumentKind::Sampler, json!({}));
    with_notes(&mut rig);
    let (player, _audio) = Player::open(&rig.dir, &rig.song, config()).expect("open");
    assert!(player.problems().is_empty());
    let said = player.notes().join("\n");
    assert!(said.contains("no samples chosen"), "{said}");
}
