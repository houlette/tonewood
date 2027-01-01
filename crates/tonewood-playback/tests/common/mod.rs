//! Songs built in memory over a real audio pool, and a reference mixer that
//! computes what playback should produce with everything held in memory.
#![allow(dead_code)]

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use tonewood_dsp::{
    read_bwf_wav, write_bwf_wav, ClearBand, OnePoleSmoother, SampleRate, WavBitDepth, WavSpec,
};
use tonewood_playback::{Player, PlayerAudio, PlayerConfig};
use tonewood_project::effects::Settings;
use tonewood_project::model::{
    Clip, ControlChange, Document, Effect, Extra, Instrument, Lane, MakeRoom, Note, NoteClip,
    Section, Take,
};
use tonewood_project::{EffectKind, Id, InstrumentKind, Position, Song, Timeline, PPQ};

/// Frames per tick at 48 kHz and the default 120 BPM.
pub const TICK: i64 = 25;
/// Small enough that rings wrap often.
pub const RING: usize = 4096;
pub const MAX_BLOCK: usize = 1024;
/// Frames in a transport fade: 10 ms at 48 kHz.
pub const FADE: usize = 480;

pub fn config() -> PlayerConfig {
    PlayerConfig {
        max_frames: MAX_BLOCK,
        ring_frames: RING,
        ..PlayerConfig::default()
    }
}

/// xorshift64*: seeded, so a failure can be repeated.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// From `low` to `high`, both included.
    pub fn range(&mut self, low: i64, high: i64) -> i64 {
        low + (self.next() % (high - low + 1) as u64) as i64
    }
}

/// A bundle folder and the song it would hold.
pub struct Rig {
    pub dir: PathBuf,
    pub song: Song,
    next_id: Id,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    pub fn new(tag: &str) -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("tonewood_play_{tag}_{}_{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Audio")).expect("temp dir");
        let doc = Document::new(tag);
        Self {
            dir,
            song: doc.song,
            next_id: doc.next_id,
        }
    }

    pub fn id(&mut self) -> Id {
        self.next_id += 1;
        self.next_id
    }

    pub fn part(&self, index: usize) -> Id {
        self.song.parts[index].id
    }

    pub fn lane(&mut self, part: usize, blend: i32) -> Id {
        let id = self.id();
        self.song.parts[part].lanes.push(Lane {
            id,
            name: format!("Lane {id}"),
            blend,
            voice: None,
            pan: None,
            turned_over: false,
            shift_frames: 0,
            instrument: None,
            effects: Vec::new(),
            extra: Extra::new(),
        });
        id
    }

    /// Puts an effect last on part or lane `owner`, with these settings and
    /// the kind's own for the rest. For an EQ they are those of its one band.
    pub fn effect(&mut self, owner: Id, kind: EffectKind, set: &[(&str, Value)]) -> Id {
        let given: Settings = set
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        let mut settings = kind.starting_settings(&given);
        let mut bands = Vec::new();
        if kind.bands() > 0 {
            settings.insert("on".into(), true.into());
            bands.push(std::mem::take(&mut settings));
        }
        let id = self.id();
        self.chain(owner).push(Effect {
            id,
            kind: kind.name().into(),
            bypass: false,
            blend: kind.starting_blend(),
            settings,
            bands,
            extra: Extra::new(),
        });
        id
    }

    /// Gives part or lane `owner` this instrument, with these settings and the
    /// kind's own for the rest.
    pub fn instrument(&mut self, owner: Id, kind: InstrumentKind, set: Value) {
        let given: Settings = serde_json::from_value(set).expect("settings");
        let instrument = Instrument {
            kind: kind.name().into(),
            settings: kind.starting_settings(None, &given).expect("settings"),
            extra: Extra::new(),
        };
        let parts = self.song.parts.iter_mut();
        let mut places = parts.flat_map(|p| {
            let lanes = p.lanes.iter_mut().map(|l| (l.id, &mut l.instrument));
            std::iter::once((p.id, &mut p.instrument)).chain(lanes)
        });
        *places.find(|(id, _)| *id == owner).expect("owner").1 = Some(instrument);
    }

    /// Places notes, each a tick, a length, a key and a velocity.
    pub fn notes(
        &mut self,
        part: usize,
        lane: Option<Id>,
        tick: i64,
        length_ticks: i64,
        notes: &[(i64, i64, u8, u8)],
    ) -> &mut NoteClip {
        let id = self.id();
        let part = self.part(part);
        self.song.note_clips.push(NoteClip {
            id,
            part,
            lane,
            at: Position::in_song(tick),
            length_ticks,
            notes: notes
                .iter()
                .map(|&(tick, length, key, velocity)| Note::new(tick, length, key, velocity))
                .collect(),
            controls: Vec::new(),
            piece: None,
            extra: Extra::new(),
        });
        self.song.note_clips.last_mut().expect("clip")
    }

    pub fn chain(&mut self, owner: Id) -> &mut Vec<Effect> {
        let part = self.song.parts.iter_mut();
        part.flat_map(|p| {
            let lanes = p.lanes.iter_mut().map(|l| (l.id, &mut l.effects));
            std::iter::once((p.id, &mut p.effects)).chain(lanes)
        })
        .find(|(id, _)| *id == owner)
        .expect("owner")
        .1
    }

    pub fn effect_mut(&mut self, id: Id) -> &mut Effect {
        let part = self.song.parts.iter_mut();
        part.flat_map(|p| {
            let lanes = p.lanes.iter_mut().flat_map(|l| &mut l.effects);
            p.effects.iter_mut().chain(lanes)
        })
        .find(|e| e.id == id)
        .expect("effect")
    }

    /// Has the part at `index` step back for part or lane `key`.
    pub fn make_room(&mut self, index: usize, key: Id, band: ClearBand, amount: i32) {
        self.song.parts[index].make_room.push(MakeRoom {
            key,
            band: band.name().into(),
            amount,
            extra: Default::default(),
        });
    }

    /// Adds a section to the active arrangement.
    pub fn section(&mut self, length_ticks: i64) -> Id {
        let id = self.id();
        self.song.sections.push(Section {
            id,
            name: format!("Section {id}"),
            length_ticks,
            time_signature: None,
            tempo: Vec::new(),
            signatures: Vec::new(),
            extra: Extra::new(),
        });
        self.song.arrangements[0].order.push(id);
        id
    }

    pub fn path(&self, take: Id) -> PathBuf {
        self.dir.join(&self.song.take(take).expect("take").file)
    }

    pub fn take_at(&mut self, channels: &[Vec<f32>], depth: WavBitDepth, rate: SampleRate) -> Id {
        let id = self.id();
        let file = format!("Audio/take-{id}.wav");
        let spec = WavSpec::new(rate, channels.len() as u16, depth);
        let planar: Vec<&[f32]> = channels.iter().map(Vec::as_slice).collect();
        write_bwf_wav(self.dir.join(&file), &spec, &planar).expect("write take");
        self.song.takes.push(Take {
            id,
            file,
            name: format!("Take {id}"),
            frames: channels[0].len() as u64,
            sample_rate: rate.as_hz(),
            channels: channels.len() as u16,
            home: None,
            more_homes: Vec::new(),
            extra: Extra::new(),
        });
        id
    }

    pub fn take(&mut self, channels: &[Vec<f32>]) -> Id {
        self.take_at(channels, WavBitDepth::Float32, SampleRate::Hz48000)
    }

    /// Places all of `take` at `at`, with no fades.
    pub fn clip_at(&mut self, part: usize, lane: Option<Id>, take: Id, at: Position) -> &mut Clip {
        let id = self.id();
        let length = self.song.take(take).expect("take").frames;
        let part = self.part(part);
        self.song.clips.push(Clip {
            id,
            part,
            lane,
            take,
            at,
            source_offset_frames: 0,
            length_frames: length,
            fade_in_frames: 0,
            fade_out_frames: 0,
            gain_centi_db: 0,
            extra: Extra::new(),
        });
        self.song.clips.last_mut().expect("clip")
    }

    pub fn clip(&mut self, part: usize, lane: Option<Id>, take: Id, tick: i64) -> &mut Clip {
        self.clip_at(part, lane, take, Position::in_song(tick))
    }

    pub fn open(&self, config: PlayerConfig) -> (Player, PlayerAudio) {
        Player::open(&self.dir, &self.song, config).expect("open")
    }

    /// The whole song, rendered.
    pub fn render(&self, config: PlayerConfig, block: usize) -> [Vec<f32>; 2] {
        let (mut player, mut audio) = self.open(config);
        let (from, to) = player.extent();
        render(&mut player, &mut audio, from, to, block)
    }
}

pub fn render(
    player: &mut Player,
    audio: &mut PlayerAudio,
    from: i64,
    to: i64,
    block: usize,
) -> [Vec<f32>; 2] {
    let mut out = [Vec::new(), Vec::new()];
    player
        .render(audio, from, to, block, |l, r| -> Result<(), ()> {
            out[0].extend_from_slice(l);
            out[1].extend_from_slice(r);
            Ok(())
        })
        .expect("render");
    assert_eq!(audio.underrun_frames(), 0, "offline render underran");
    out
}

/// One block, with the disk side brought up first.
pub fn step(player: &mut Player, audio: &mut PlayerAudio, frames: usize) -> [Vec<f32>; 2] {
    let mut out = [vec![0.0; frames], vec![0.0; frames]];
    player.maintain();
    player.fill();
    let [l, r] = &mut out;
    audio.process(&mut [l, r], frames);
    out
}

/// One block without letting the disk side run.
pub fn process(audio: &mut PlayerAudio, frames: usize) -> [Vec<f32>; 2] {
    let mut out = [vec![0.0; frames], vec![0.0; frames]];
    let [l, r] = &mut out;
    audio.process(&mut [l, r], frames);
    out
}

pub fn noise(random: &mut Random, frames: usize, amplitude: f32) -> Vec<f32> {
    (0..frames)
        .map(|_| (random.range(-1_000_000, 1_000_000) as f32 / 1_000_000.0) * amplitude)
        .collect()
}

// ---- The reference -----------------------------------------------------

struct ReferenceClip {
    start: i64,
    id: Id,
    /// Stereo, clip gain and fades applied.
    audio: Vec<[f64; 2]>,
}

/// A lane (or none) and its clips.
type ReferenceSource = (Option<Id>, Vec<ReferenceClip>);

/// Mixes the song from memory, keeping the same ramps a player would.
#[derive(Default)]
pub struct Reference {
    takes: HashMap<Id, Vec<Vec<f32>>>,
    /// Parts in order, each with its sources' lane (or none) and clips.
    parts: Vec<(Id, Vec<ReferenceSource>)>,
    targets: HashMap<(Id, u8), f32>,
    ramps: HashMap<(Id, u8), OnePoleSmoother>,
}

fn fade(at: i64, length: u64) -> f64 {
    let x = at as f64 / length as f64;
    (x * x * (3.0 - 2.0 * x)).sqrt()
}

impl Reference {
    pub fn new(rig: &Rig) -> Self {
        let mut reference = Self::default();
        reference.update(rig);
        reference
    }

    /// Takes in the song as it now is.
    pub fn update(&mut self, rig: &Rig) {
        let song = &rig.song;
        let timeline = Timeline::new(song, song.header.active_arrangement, SampleRate::Hz48000)
            .expect("timeline");
        for take in &song.takes {
            self.takes.entry(take.id).or_insert_with(|| {
                read_bwf_wav(rig.dir.join(&take.file))
                    .expect("read")
                    .channels
            });
        }
        let any_solo = song.parts.iter().any(|p| p.solo);
        self.parts.clear();
        self.targets.clear();
        for part in &song.parts {
            let mut sources = Vec::new();
            for lane in std::iter::once(None).chain(part.lanes.iter().map(Some)) {
                let id = lane.map(|l| l.id);
                let mut clips: Vec<ReferenceClip> = song
                    .clips
                    .iter()
                    .filter(|c| c.part == part.id && c.lane == id)
                    .filter_map(|c| {
                        let shift = lane.map_or(0, |l| i64::from(l.shift_frames));
                        let start = timeline.map().sample_of(timeline.tick_of(&c.at)?) + shift;
                        let take = &self.takes[&c.take];
                        let gain = 10.0_f64.powf(f64::from(c.gain_centi_db) / 2000.0) as f32;
                        let over = lane.is_some_and(|l| l.turned_over);
                        let gain = if over { -gain } else { gain };
                        let length = c.length_frames as i64;
                        let audio = (0..length)
                            .map(|i| {
                                let mut g = f64::from(gain);
                                if (i as u64) < c.fade_in_frames {
                                    g *= fade(i, c.fade_in_frames);
                                }
                                if ((length - i) as u64) < c.fade_out_frames {
                                    g *= fade(length - i, c.fade_out_frames);
                                }
                                let at = c.source_offset_frames as usize + i as usize;
                                let right = take.len().min(2) - 1;
                                [f64::from(take[0][at]) * g, f64::from(take[right][at]) * g]
                            })
                            .collect();
                        Some(ReferenceClip {
                            start,
                            id: c.id,
                            audio,
                        })
                    })
                    .collect();
                if clips.is_empty() {
                    continue;
                }
                clips.sort_by_key(|c| (c.start, c.id));
                if let Some(lane) = lane {
                    self.targets.insert((lane.id, 0), lane.blend as f32 / 500.0);
                    let pan = f64::from(lane.pan.unwrap_or(0)) / 1000.0;
                    for (side, x) in [(3, 1.0 - pan), (4, 1.0 + pan)] {
                        self.targets.insert((lane.id, side), x.sqrt() as f32);
                    }
                }
                sources.push((id, clips));
            }
            if sources.is_empty() {
                continue;
            }
            let audible = !part.mute && (part.solo || !any_solo);
            let level = if !audible || part.level_centi_db <= -12_000 {
                0.0
            } else {
                10.0_f64.powf(f64::from(part.level_centi_db) / 2000.0) as f32
            };
            let pan = f64::from(part.pan) / 1000.0;
            self.targets
                .insert((part.id, 1), level * (1.0 - pan).sqrt() as f32);
            self.targets
                .insert((part.id, 2), level * (1.0 + pan).sqrt() as f32);
            self.parts.push((part.id, sources));
        }
        let targets = &self.targets;
        self.ramps.retain(|key, _| targets.contains_key(key));
        for (&key, &value) in targets {
            self.ramps
                .entry(key)
                .or_insert_with(|| OnePoleSmoother::new(value, 5.0, SampleRate::Hz48000));
        }
    }

    /// What a stopped block does to the faders.
    pub fn snap(&mut self) {
        for (key, ramp) in &mut self.ramps {
            ramp.set_target_immediate(self.targets[key]);
        }
    }

    fn ramp(&mut self, key: (Id, u8)) -> f32 {
        let target = self.targets[&key];
        self.ramps.get_mut(&key).expect("ramp").next_value(target)
    }

    /// The `frames` frames from `from`, as playing them should sound.
    pub fn play(&mut self, from: i64, frames: usize) -> [Vec<f32>; 2] {
        let mut master = vec![[0.0_f64; 2]; frames];
        for p in 0..self.parts.len() {
            let part = self.parts[p].0;
            let mut bus = vec![[0.0_f64; 2]; frames];
            for s in 0..self.parts[p].1.len() {
                let (lane, clips) = &self.parts[p].1[s];
                let lane = *lane;
                let mut sum = vec![[0.0_f64; 2]; frames];
                for clip in clips {
                    let begin = clip.start.max(from);
                    let end = (clip.start + clip.audio.len() as i64).min(from + frames as i64);
                    for at in begin..end {
                        let x = clip.audio[(at - clip.start) as usize];
                        let out = &mut sum[(at - from) as usize];
                        out[0] += x[0];
                        out[1] += x[1];
                    }
                }
                for (out, x) in bus.iter_mut().zip(sum) {
                    let gains = lane.map(|lane| {
                        let blend = self.ramp((lane, 0));
                        [3, 4].map(|side| blend * self.ramp((lane, side)))
                    });
                    for side in 0..2 {
                        let sample = x[side] as f32;
                        out[side] += f64::from(gains.map_or(sample, |g| sample * g[side]));
                    }
                }
            }
            for (out, x) in master.iter_mut().zip(bus) {
                let gains = [self.ramp((part, 1)), self.ramp((part, 2))];
                for side in 0..2 {
                    out[side] += f64::from(x[side] as f32 * gains[side]);
                }
            }
        }
        [0, 1].map(|side| master.iter().map(|x| x[side] as f32).collect())
    }
}

/// The gain `level` frames into a transport fade.
pub fn fade_level(level: usize) -> f32 {
    let x = level.min(FADE) as f64 / FADE as f64;
    (x * x * (3.0 - 2.0 * x)) as f32
}

/// What the transport should do, worked out one frame at a time, for a disk
/// side that is brought up to date before every block.
#[derive(Default)]
pub struct Transport {
    pub position: i64,
    pub playing: bool,
    level: usize,
    /// The next frame of a fade-out.
    tail: Option<i64>,
    moved: bool,
    /// The song has no sources, so there is never a wait for the disk.
    empty: bool,
}

impl Transport {
    pub fn play(&mut self) {
        self.playing = true;
    }

    pub fn stop(&mut self) {
        self.playing = false;
        if self.level > 0 && self.tail.is_none() {
            self.tail = Some(self.position);
        }
    }

    pub fn locate(&mut self, frame: i64) {
        let playing = self.playing;
        self.stop();
        self.playing = playing;
        self.position = frame;
        self.moved = self.tail.is_some();
    }

    /// The song frame and gain of each frame of a block; `None` is silence.
    pub fn block(&mut self, frames: usize) -> Vec<Option<(i64, f32)>> {
        // A jump inside the block leaves nothing buffered until the next one.
        let mut ready = true;
        (0..frames)
            .map(|_| {
                if let Some(at) = self.tail {
                    self.level -= 1;
                    let gain = fade_level(self.level);
                    self.tail = Some(at + 1);
                    if self.level == 0 {
                        self.tail = None;
                        ready &= !std::mem::take(&mut self.moved) || self.empty;
                    }
                    return Some((at, gain));
                }
                if !self.playing || !ready {
                    return None;
                }
                let gain = fade_level(self.level);
                self.level = (self.level + 1).min(FADE);
                self.position += 1;
                Some((self.position - 1, gain))
            })
            .collect()
    }

    /// The block as `reference` mixes it.
    pub fn play_block(&mut self, reference: &mut Reference, frames: usize) -> [Vec<f32>; 2] {
        self.empty = reference.parts.is_empty();
        let plan = self.block(frames);
        let mut out = [Vec::new(), Vec::new()];
        while out[0].len() < frames {
            let rest = &plan[out[0].len()..];
            let Some((from, _)) = rest[0] else {
                reference.snap();
                out.iter_mut().for_each(|side| side.push(0.0));
                continue;
            };
            let run = rest
                .iter()
                .zip(from..)
                .take_while(|(x, at)| x.is_some_and(|(frame, _)| frame == *at))
                .count();
            let audio = reference.play(from, run);
            for (side, audio) in out.iter_mut().zip(audio) {
                side.extend(audio.iter().zip(rest).map(|(x, f)| x * f.unwrap().1));
            }
        }
        out
    }
}

/// Plays from the playhead until a fade-in there is over.
pub fn fade_in(player: &mut Player, audio: &mut PlayerAudio) {
    audio.play();
    step(player, audio, FADE);
}

/// Exact equality, saying where it first differs.
pub fn assert_same(got: &[Vec<f32>; 2], want: &[Vec<f32>; 2], what: &str) {
    for side in 0..2 {
        assert_eq!(got[side].len(), want[side].len(), "{what}: length");
        if let Some(i) = (0..got[side].len()).find(|&i| got[side][i] != want[side][i]) {
            panic!(
                "{what}: side {side} frame {i} is {} instead of {}",
                got[side][i], want[side][i]
            );
        }
    }
}

pub fn pedal(tick: i64, down: bool) -> ControlChange {
    ControlChange::new(tick, 64, if down { 127 } else { 0 })
}

pub fn bar() -> i64 {
    4 * PPQ
}
