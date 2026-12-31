//! The control side: turns a song into plans, and runs the disk side.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tonewood_dsp::{ClearBand, SampleRate, StudioRoom, TempoMap};
use tonewood_kernel::{
    swap_channel, ParallelScheduler, SchedulerConfig, SwapPublisher, WorkgroupHandle,
    DEFAULT_SWAP_CAPACITY,
};
use tonewood_project::model::Part;
use tonewood_project::{Id, Song, Timeline};

use crate::audio::{PlayerAudio, Underruns};
use crate::automation::{Automation, SongFade, StripCurves};
use crate::carve::SharedCarve;
use crate::disk::{Disk, DiskShared, Producer};
use crate::effects::{merge, Chain, Late, Setting, Stage, MAX_AHEAD};
use crate::envelope::Envelope;
use crate::library::Library;
use crate::looped::Loop;
use crate::mix::{
    blend_gain, distance_gains, gain_from_centi_db, level_gain, pan_gains, strip_gains, FADE_MS,
    STEP_BACK_CENTI_DB,
};
use crate::plan::{
    Control, Moving, Plan, PlanCarve, PlanSource, PlanStrip, Sides, Strip, Tap, STRIP,
};
use crate::ring::{Cursor, Ring};
use crate::room::SharedRoom;
use crate::schedule::{schedule, PlaybackError, Problem, Schedule, SongSchedule, SourceKey};

#[derive(Debug, Clone, Copy)]
pub struct PlayerConfig {
    /// `None` takes the takes' own rate, or 48 kHz with none.
    pub sample_rate: Option<SampleRate>,
    /// Largest block mixed at once; longer ones are split.
    pub max_frames: usize,
    /// Frames buffered per source, raised to four blocks or four transport
    /// fades if smaller, or to what effects may be read ahead.
    pub ring_frames: usize,
    /// Audio files the disk side may hold open. The default leaves room under
    /// the macOS limit of 256.
    pub max_open_files: usize,
    /// Extra DSP workers, as for the graph engine.
    pub worker_threads: usize,
    pub workgroup: Option<WorkgroupHandle>,
    /// How long [`Player::update`] waits for a running disk thread to buffer
    /// changed sources before switching to them regardless.
    pub prime_timeout: Duration,
    /// Whether playback applies the song fade-out. Switch it off to apply
    /// [`Player::song_fade`] after a limiter, as it has to come last.
    pub song_fade: bool,
    /// Play this Band Part's stem: its direct sound and what the studio room
    /// makes of it, and nothing of the others. Everything else is as in the
    /// mix, so room made for another part is still made, mute and solo still
    /// apply, and a render covers the same frames. The stems of all parts add
    /// up to the mix, to rounding.
    pub stem: Option<Id>,
    /// The lane being recorded: see [`Player::set_recording`].
    pub recording: Option<Id>,
    /// Play these frames over and over once they are reached.
    pub looped: Option<Loop>,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            sample_rate: None,
            max_frames: 1024,
            ring_frames: 32_768,
            max_open_files: 160,
            worker_threads: 0,
            workgroup: None,
            prime_timeout: Duration::from_secs(2),
            song_fade: true,
            stem: None,
            recording: None,
            looped: None,
        }
    }
}

enum DiskSide {
    /// Driven by [`Player::fill`].
    Inline(Box<Disk>),
    Thread {
        add: Sender<Producer>,
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    },
}

type Sources = BTreeMap<SourceKey, (Arc<Schedule>, Arc<Ring>)>;

/// Owns everything about playing one song except the audio thread's half.
/// Never used on the audio thread.
pub struct Player {
    bundle: PathBuf,
    config: PlayerConfig,
    rate: SampleRate,
    ring_frames: usize,
    cursor: Arc<Cursor>,
    disk_shared: Arc<DiskShared>,
    disk: DiskSide,
    publisher: SwapPublisher<Plan>,
    /// A plan the audio thread has had no room for yet.
    pending: Option<Plan>,
    sources: Sources,
    /// The order of the sources in the latest plan.
    order: Vec<SourceKey>,
    blends: HashMap<Id, Arc<Control>>,
    sides: HashMap<Id, Sides>,
    strips: HashMap<Id, Strip>,
    /// Every carve of a part in the latest plan, and what it listens to. One
    /// that the song no longer asks for stays, at amount 0, so that it can let
    /// go without a click; it then costs a copy.
    carves: BTreeMap<CarveKey, PlayerCarve>,
    /// The effects of each part and lane in the latest plan.
    chains: HashMap<Id, Vec<Stage>>,
    /// The tempo that the latest plan's effects follow, if any does.
    tempo: Option<Arc<TempoMap>>,
    /// Whether the audio half may be sounding.
    sounding: Arc<AtomicBool>,
    room: Arc<SharedRoom>,
    moving: MovingParts,
    /// The last number given to something that moves.
    revision: u64,
    start: i64,
    end: i64,
    /// When the effects, and the room, have died away after the last clip.
    ring_end: i64,
    problems: BTreeSet<Problem>,
    notes: Vec<String>,
    /// Kept in memory for as long as the song has them.
    libraries: Vec<Library>,
}

/// What a carve listens to, how late if at all, and the carve.
type PlayerCarve = (Tap, Option<Arc<Late>>, Arc<SharedCarve>);

/// The controls of a plan, which the next one takes over.
struct Assembled {
    blends: HashMap<Id, Arc<Control>>,
    sides: HashMap<Id, Sides>,
    strips: HashMap<Id, Strip>,
    carves: BTreeMap<CarveKey, PlayerCarve>,
    chains: HashMap<Id, Vec<Stage>>,
    tempo: Option<Arc<TempoMap>>,
    moving: MovingParts,
}

/// What changes over the song in the latest plan.
#[derive(Default)]
struct MovingParts {
    strips: HashMap<Id, Arc<Moving<StripCurves>>>,
    blends: HashMap<Id, Arc<Moving<Envelope>>>,
    fade: Option<Moving<SongFade>>,
}

/// `new` as a plan holds it: the old one if it is the same, else under a new
/// number, with a note that something has changed.
fn renew<T: PartialEq>(
    old: &HashMap<Id, Arc<Moving<T>>>,
    new: HashMap<Id, T>,
    revision: &mut u64,
    changed: &mut bool,
) -> HashMap<Id, Arc<Moving<T>>> {
    *changed |= old.keys().any(|id| !new.contains_key(id));
    let renewed = new.into_iter().map(|(id, curve)| {
        if let Some(old) = old.get(&id).filter(|old| old.curve == curve) {
            return (id, Arc::clone(old));
        }
        *changed = true;
        *revision += 1;
        let revision = *revision;
        (id, Arc::new(Moving { revision, curve }))
    });
    renewed.collect()
}

/// One "+ Make Room For..." of a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct CarveKey {
    /// The part that steps back.
    part: Id,
    band: ClearBand,
    /// The part or lane it steps back for.
    key: Id,
}

/// What a song's mix settings ask for.
pub(crate) struct Mix {
    /// Per lane.
    pub blends: HashMap<Id, f32>,
    /// Per lane, on top of its blend.
    pub sides: HashMap<Id, [f32; 2]>,
    /// Per part, as in [`Strip`].
    pub strips: HashMap<Id, [f32; STRIP]>,
    /// The amount of each carve, 0 while what it is for is not heard.
    carves: BTreeMap<CarveKey, f32>,
    /// Which carves make room for a part that the song silences at times.
    at_times: BTreeMap<CarveKey, Id>,
    pub room: StudioRoom,
    /// Parts that are ever heard in the room, muted or not.
    distant: BTreeSet<Id>,
    /// The effects of each part and lane that has any this version knows.
    pub effects: HashMap<Id, Vec<(Id, Setting)>>,
    /// How many frames the effects of each part and lane go on sounding.
    pub tails: HashMap<Id, i64>,
    /// Set if an effect follows the tempo.
    pub tempo: Option<TempoMap>,
    pub automation: Automation,
}

/// The slowest tempo of the active arrangement, in quarter notes per minute.
fn slowest_bpm(song: &Song) -> f64 {
    let order = song.arrangement(song.header.active_arrangement);
    let sections = order.map_or(&[][..], |a| &a.order).iter();
    let sections = sections.filter_map(|&id| song.section(id));
    let of_song = song.header.tempo_milli_bpm;
    let slowest = sections
        .map(|s| s.tempo.iter().map(|p| p.milli_bpm).min().unwrap_or(of_song))
        .min();
    f64::from(slowest.unwrap_or(of_song)) / 1000.0
}

impl Mix {
    /// `recording` is as in [`PlayerConfig`].
    pub fn of(song: &Song, rate: SampleRate, recording: Option<Id>) -> Result<Self, PlaybackError> {
        let automation = Automation::of(song, rate).map_err(PlaybackError::Timeline)?;
        let any_solo = song.parts.iter().any(|p| p.solo);
        let level = |part: &Part| {
            if !part.mute && (part.solo || !any_solo) {
                level_gain(part.level_centi_db)
            } else {
                0.0
            }
        };
        let mut at_times = BTreeMap::new();
        let mut carves = BTreeMap::new();
        let made = song.parts.iter().flat_map(|part| {
            part.make_room.iter().filter_map(move |m| {
                let key = CarveKey {
                    part: part.id,
                    band: m.known_band().ok()?,
                    key: m.key,
                };
                Some((key, m.amount as f32 / 1000.0))
            })
        });
        for (key, amount) in made {
            let part = song.part_of(key.key);
            let curves = part.and_then(|p| Some((p.id, automation.parts.get(&p.id)?)));
            let heard = match curves {
                Some((id, curves)) => {
                    if curves.can_be_silent() {
                        at_times.insert(key, id);
                    }
                    curves.is_audible()
                }
                None => part.is_some_and(|p| level(p) > 0.0),
            };
            carves.insert(key, if heard { amount } else { 0.0 });
        }
        let strips = song.parts.iter().map(|part| {
            let distance = distance_gains(part.distance);
            (
                part.id,
                strip_gains(level(part), pan_gains(part.pan), distance),
            )
        });
        let mut sides = HashMap::new();
        for part in &song.parts {
            let back = recording.map(|lane| part.stepping_back_for(lane));
            let back = back.unwrap_or_default();
            for (lane, pan) in part.lane_pans() {
                let step = match back.contains(&lane) {
                    true => gain_from_centi_db(STEP_BACK_CENTI_DB),
                    false => 1.0,
                };
                sides.insert(lane, pan_gains(pan).map(|g| g * step));
            }
        }
        let lanes = song.parts.iter().flat_map(|p| &p.lanes);
        let ever_distant = |p: &Part| match automation.parts.get(&p.id) {
            Some(curves) => curves.is_ever_distant(),
            None => p.distance > 0,
        };
        let effects: HashMap<Id, Vec<(Id, Setting)>> = song
            .effect_chains()
            .map(|(owner, chain)| {
                let known = chain.iter().filter_map(|e| Some((e.id, Setting::of(e)?)));
                (owner, known.collect::<Vec<_>>())
            })
            .filter(|(_, chain)| !chain.is_empty())
            .collect();
        let slowest = slowest_bpm(song);
        let tails = effects.iter().map(|(&owner, chain)| {
            let secs: f64 = chain.iter().map(|(_, s)| s.tail_secs(slowest)).sum();
            (owner, (secs * rate.as_f64()).ceil() as i64)
        });
        let tails = tails.collect();
        let mut all = effects.values().flatten();
        let tempo = if all.any(|(_, s)| s.follows_tempo()) {
            let timeline = Timeline::new(song, song.header.active_arrangement, rate);
            Some(timeline.map_err(PlaybackError::Timeline)?.map().clone())
        } else {
            None
        };
        Ok(Self {
            effects,
            tails,
            tempo,
            blends: lanes.map(|l| (l.id, blend_gain(l.blend))).collect(),
            sides,
            strips: strips.collect(),
            carves,
            at_times,
            room: song.studio_room().unwrap_or_default(),
            distant: song
                .parts
                .iter()
                .filter(|p| ever_distant(p))
                .map(|p| p.id)
                .collect(),
            automation,
        })
    }
}

impl Player {
    /// Reads the active arrangement of `song`, whose bundle is at `bundle`.
    /// The song must be valid, as one from `tonewood-project` is. Nothing is
    /// read from the audio pool but file headers until the disk side runs:
    /// see [`Self::fill`] and [`Self::start_disk_thread`].
    pub fn open(
        bundle: impl AsRef<Path>,
        song: &Song,
        config: PlayerConfig,
    ) -> Result<(Self, PlayerAudio), PlaybackError> {
        let bundle = bundle.as_ref().to_path_buf();
        let spec = schedule(&bundle, song, config.sample_rate)?;
        let max_frames = config.max_frames.max(1);
        let fade = (spec.rate.as_f64() * FADE_MS / 1000.0).round() as usize;
        // Priming fills half a ring, which leaves room for a fade-out past it.
        let ring_frames = config
            .ring_frames
            .max(4 * max_frames)
            .max(4 * fade)
            .max(2 * (MAX_AHEAD + 2 * fade))
            .next_power_of_two();
        let cursor = Arc::new(Cursor::new());
        let underruns = Arc::new(Underruns::default());
        let disk_shared = Arc::new(DiskShared {
            cursor: Arc::clone(&cursor),
            problems: Mutex::new(BTreeSet::new()),
            peak_open: AtomicUsize::new(0),
        });
        let mut mix = Mix::of(song, spec.rate, config.recording)?;
        let room = Arc::new(SharedRoom::new(mix.room, spec.rate));
        let disk = Disk::new(
            Arc::clone(&disk_shared),
            config.max_open_files,
            config.looped,
            spec.rate,
        );
        let (publisher, swaps) = swap_channel(DEFAULT_SWAP_CAPACITY);
        let mut player = Self {
            bundle,
            config: PlayerConfig {
                max_frames,
                ..config
            },
            rate: spec.rate,
            ring_frames,
            cursor: Arc::clone(&cursor),
            disk_shared,
            disk: DiskSide::Inline(Box::new(disk)),
            publisher,
            pending: None,
            sources: BTreeMap::new(),
            order: Vec::new(),
            blends: HashMap::new(),
            sides: HashMap::new(),
            strips: HashMap::new(),
            carves: BTreeMap::new(),
            chains: HashMap::new(),
            tempo: None,
            sounding: Arc::new(AtomicBool::new(false)),
            room: Arc::clone(&room),
            moving: MovingParts::default(),
            revision: 0,
            start: 0,
            end: 0,
            ring_end: 0,
            problems: BTreeSet::new(),
            notes: Vec::new(),
            libraries: Vec::new(),
        };
        let (plan, _) = player.plan(spec, &mut mix, true)?;
        player.set_mix(&mix);
        let plan = plan.expect("the first plan is always built");
        let scheduler = ParallelScheduler::new(SchedulerConfig {
            worker_threads: config.worker_threads,
            workgroup: config.workgroup,
            ..SchedulerConfig::default()
        });
        let audio = PlayerAudio {
            plan: Box::new(plan),
            swaps,
            leaving: None,
            crossed: 0,
            scheduler,
            cursor,
            room,
            song_fade: Control::new(1.0, 0, player.rate),
            underruns,
            generation: 1,
            looped: config.looped,
            position: 0,
            playing: false,
            fade,
            level: 0,
            tail: None,
            moved: false,
            sounding: Arc::clone(&player.sounding),
        };
        Ok((player, audio))
    }

    /// Says which lane is being recorded, if any. If that is a double or a
    /// harmony, the other ones of its part step back by
    /// [`STEP_BACK_CENTI_DB`] until told otherwise, so that whoever sings hears
    /// the lead and their own voice. The gains glide, as for
    /// [`Self::update_mix`], which this does with `song`.
    ///
    /// This player's sound changes wherever it goes, so call it only while the
    /// speakers are off, as they are with a microphone armed.
    pub fn set_recording(&mut self, song: &Song, lane: Option<Id>) {
        self.config.recording = lane;
        self.update_mix(song);
    }

    /// Takes in level, pan, distance, blend, mute, solo, the studio room, the
    /// amounts of room made and the effects, which the audio thread ramps to,
    /// and what changes any of the mix over the song. Cheap enough to call
    /// while a control is dragged. Other edits take [`Self::update`].
    pub fn update_mix(&mut self, song: &Song) {
        // Neither fails for a valid song; if one did, playback goes on as is.
        let Ok(mut mix) = Mix::of(song, self.rate, self.config.recording) else {
            return;
        };
        let (order, sources) = (self.order.clone(), self.sources.clone());
        let Ok((plan, assembled)) = self.assemble(&order, &sources, &mut mix, false) else {
            return;
        };
        self.adopt(assembled);
        self.set_mix(&mix);
        if let Some(plan) = plan {
            self.pending = Some(plan);
            self.maintain();
        }
    }

    fn adopt(&mut self, new: Assembled) {
        self.blends = new.blends;
        self.sides = new.sides;
        self.strips = new.strips;
        self.carves = new.carves;
        self.chains = new.chains;
        self.tempo = new.tempo;
        self.moving = new.moving;
    }

    fn set_mix(&mut self, mix: &Mix) {
        self.room.select(mix.room);
        let room = mix.room.tail_frames(self.rate) as i64;
        let ends = self.sources.iter().filter_map(|(key, (schedule, _))| {
            let tail = |owner| mix.tails.get(&owner).copied().unwrap_or(0);
            let effects = tail(key.part) + key.lane.map_or(0, tail);
            let room = match mix.distant.contains(&key.part) {
                true => room,
                false => 0,
            };
            (effects + room > 0).then(|| schedule.end().map(|end| end + effects + room))?
        });
        self.ring_end = ends.max().unwrap_or(i64::MIN);
        for (key, (_, _, carve)) in &self.carves {
            carve.set(mix.carves.get(key).copied().unwrap_or(0.0));
        }
        for stage in self.chains.values().flatten() {
            stage.effect.set(&stage.setting);
        }
        for (id, control) in &self.blends {
            if let Some(&gain) = mix.blends.get(id) {
                control.set(gain);
            }
        }
        for (id, sides) in &self.sides {
            if let Some(gains) = mix.sides.get(id) {
                for (control, &gain) in sides.iter().zip(gains) {
                    control.set(gain);
                }
            }
        }
        for (id, strip) in &self.strips {
            if let Some(gains) = mix.strips.get(id) {
                for (control, &gain) in strip.iter().zip(gains) {
                    control.set(gain);
                }
            }
        }
    }

    /// Takes in `spec`. Returns a plan if anything the audio thread reads has
    /// changed, and the rings that are new in it.
    fn plan(
        &mut self,
        spec: SongSchedule,
        mix: &mut Mix,
        first: bool,
    ) -> Result<(Option<Plan>, Vec<Arc<Ring>>), PlaybackError> {
        let order: Vec<SourceKey> = spec.sources.iter().map(|(key, _)| *key).collect();
        let mut changed = first || order != self.order;
        let mut sources = BTreeMap::new();
        let mut producers = Vec::new();
        for (key, schedule) in spec.sources {
            match self.sources.get(&key) {
                Some((old, ring)) if **old == schedule => {
                    sources.insert(key, (Arc::clone(old), Arc::clone(ring)));
                }
                // A new ring, filled while the old one still plays.
                _ => {
                    changed = true;
                    let schedule = Arc::new(schedule);
                    let ring = Arc::new(Ring::new(self.ring_frames));
                    producers.push(Producer::new(Arc::clone(&ring), Arc::clone(&schedule)));
                    sources.insert(key, (schedule, ring));
                }
            }
        }
        let (plan, assembled) = self.assemble(&order, &sources, mix, changed)?;
        // Nothing above changed what is played, so an error leaves it as it was.
        let fresh = producers.iter().map(|p| Arc::clone(p.ring())).collect();
        for producer in producers {
            match &mut self.disk {
                DiskSide::Inline(disk) => disk.add(producer),
                DiskSide::Thread { add, .. } => {
                    // The thread only ends when the player does.
                    let _ = add.send(producer);
                }
            }
        }
        self.sources = sources;
        self.order = order;
        self.adopt(assembled);
        self.start = spec.start;
        self.end = spec.end;
        self.problems = spec.problems;
        self.notes = spec.notes;
        self.libraries = spec.libraries;
        Ok((plan, fresh))
    }

    /// The controls for `sources` in `order`, and a plan of it all if they are
    /// `changed` or anything else is.
    fn assemble(
        &mut self,
        order: &[SourceKey],
        sources: &Sources,
        mix: &mut Mix,
        mut changed: bool,
    ) -> Result<(Option<Plan>, Assembled), PlaybackError> {
        let automation = std::mem::take(&mut mix.automation);
        let old = &self.moving;
        let revision = &mut self.revision;
        let mut fade = old.fade.as_ref().map(|f| f.revision);
        if old.fade.as_ref().map(|f| f.curve) != automation.fade {
            changed = true;
            *revision += 1;
            fade = Some(*revision);
        }
        let fade = automation
            .fade
            .zip(fade)
            .map(|(curve, revision)| Moving { revision, curve });
        let moving = MovingParts {
            strips: renew(&old.strips, automation.parts, revision, &mut changed),
            blends: renew(&old.blends, automation.lanes, revision, &mut changed),
            fade,
        };
        let tempo = match (&self.tempo, mix.tempo.take()) {
            (Some(old), Some(new)) if **old == new => Some(Arc::clone(old)),
            (old, new) => {
                changed |= old.is_some() || new.is_some();
                new.map(Arc::new)
            }
        };
        let looped = self.config.looped;
        let at_rest = !self.sounding.load(Ordering::Relaxed);
        let mut chains: HashMap<Id, Vec<Stage>> = HashMap::new();
        let mut chain = |owner: Id, sounding: bool, changed: &mut bool| {
            let old = self.chains.get(&owner).map_or(&[][..], Vec::as_slice);
            let wanted = mix.effects.get(&owner).map_or(&[][..], Vec::as_slice);
            let (stages, new) = merge(old, wanted, sounding, at_rest, self.rate);
            *changed |= new;
            if stages.is_empty() {
                return None;
            }
            let effects = stages.iter().map(|s| Arc::clone(&s.effect)).collect();
            chains.insert(owner, stages);
            Some(Arc::new(Chain::new(effects, tempo.clone(), looped)))
        };
        // Only what the plan uses has controls, so a source that appears
        // later starts at its settings instead of ramping to them.
        let mut blends = HashMap::new();
        let mut all_sides = HashMap::new();
        let mut strips = HashMap::new();
        let mut parts: Vec<PlanStrip> = Vec::new();
        let mut planned = Vec::with_capacity(order.len());
        let mut part = None;
        let mut part_index = BTreeMap::new();
        for key in order {
            if part != Some(key.part) {
                part = Some(key.part);
                part_index.insert(key.part, parts.len());
                let curves = moving.strips.get(&key.part).cloned();
                let strip = self.strips.get(&key.part).cloned().unwrap_or_else(|| {
                    let revision = Moving::revision(curves.as_ref());
                    let new = |g| Arc::new(Control::new(g, revision, self.rate));
                    mix.strips[&key.part].map(new)
                });
                let sounding = self.strips.contains_key(&key.part);
                let chain = chain(key.part, sounding, &mut changed);
                strips.insert(key.part, strip.clone());
                parts.push(PlanStrip {
                    controls: strip,
                    curves,
                    chain,
                    in_mix: self.config.stem.is_none() || self.config.stem == Some(key.part),
                });
            }
            let blend_curve = key.lane.and_then(|l| moving.blends.get(&l).cloned());
            let blend = key.lane.map(|lane| {
                let control = self.blends.get(&lane).cloned().unwrap_or_else(|| {
                    let revision = Moving::revision(blend_curve.as_ref());
                    Arc::new(Control::new(mix.blends[&lane], revision, self.rate))
                });
                blends.insert(lane, Arc::clone(&control));
                control
            });
            let sides = key.lane.map(|lane| {
                let sides = self.sides.get(&lane).cloned().unwrap_or_else(|| {
                    let new = |gain| Arc::new(Control::new(gain, 0, self.rate));
                    mix.sides[&lane].map(new)
                });
                all_sides.insert(lane, sides.clone());
                sides
            });
            let chain = key.lane.and_then(|lane| {
                let sounding = self.blends.contains_key(&lane);
                chain(lane, sounding, &mut changed)
            });
            planned.push(PlanSource {
                key: *key,
                chain,
                notes: sources[key].0.notes.is_some(),
                ring: Arc::clone(&sources[key].1),
                blend,
                blend_curve,
                sides,
                looped: self.config.looped,
                part: parts.len() - 1,
            });
        }
        let mut carves = BTreeMap::new();
        let mut carved = Vec::new();
        for key in self.carves.keys().chain(mix.carves.keys()) {
            if !part_index.contains_key(&key.part) || carves.contains_key(key) {
                continue;
            }
            let source = order.iter().position(|s| s.lane == Some(key.key));
            let tap = match (source, part_index.get(&key.key)) {
                (Some(source), _) => Tap::Source(source),
                (None, Some(&part)) => Tap::Part(part),
                (None, None) => Tap::Silent,
            };
            // A part is on time after its effects, but its lanes are early.
            let early = source.map_or(0, |s| {
                let chain = parts[planned[s].part].chain.as_ref();
                chain.map_or(0, |c| c.latency)
            });
            let old = self.carves.get(key);
            let late = old.and_then(|(_, late, _)| late.clone());
            let late = late.filter(|late| late.frames == early);
            let late = late.or_else(|| (early > 0).then(|| Arc::new(Late::new(early))));
            let carve = match old {
                Some((old, _, carve)) => {
                    changed |= *old != tap;
                    Arc::clone(carve)
                }
                None => {
                    changed = true;
                    // On a part that may be sounding it starts from nothing.
                    let sounding = self.strips.contains_key(&key.part);
                    let amount = if sounding { 0.0 } else { mix.carves[key] };
                    Arc::new(SharedCarve::new(key.band, amount, self.rate))
                }
            };
            carves.insert(*key, (tap, late, carve));
        }
        for (key, (tap, late, carve)) in &carves {
            carved.push(PlanCarve {
                carve: Arc::clone(carve),
                part: part_index[&key.part],
                tap: *tap,
                late: late.clone(),
                heard: mix
                    .at_times
                    .get(key)
                    .and_then(|part| moving.strips.get(part).cloned()),
            });
        }
        let plan = if changed {
            let fade = moving.fade.as_ref().filter(|_| self.config.song_fade);
            let fade = fade.map(|f| Moving { ..*f });
            let max_frames = self.config.max_frames;
            let plan = Plan::new(planned, parts, carved, fade, &self.room, max_frames);
            Some(plan.map_err(PlaybackError::Graph)?)
        } else {
            None
        };
        let assembled = Assembled {
            blends,
            sides: all_sides,
            strips,
            carves,
            chains,
            tempo,
            moving,
        };
        Ok((plan, assembled))
    }

    /// Takes in an edited song. Mix changes ramp. Changed clips are buffered
    /// from the playhead and then swapped in at the next block, so the old
    /// audio plays until then; sources that did not change are not touched.
    ///
    /// With a disk thread this blocks until the new audio is buffered, at most
    /// [`PlayerConfig::prime_timeout`]. On an error nothing changes.
    pub fn update(&mut self, song: &Song) -> Result<(), PlaybackError> {
        let spec = schedule(&self.bundle, song, Some(self.rate))?;
        let mut mix = Mix::of(song, self.rate, self.config.recording)?;
        let (plan, fresh) = self.plan(spec, &mut mix, false)?;
        self.set_mix(&mix);
        if let Some(plan) = plan {
            self.prime(&fresh);
            self.pending = Some(plan);
        }
        self.maintain();
        Ok(())
    }

    fn prime(&mut self, rings: &[Arc<Ring>]) {
        match &mut self.disk {
            DiskSide::Inline(disk) => disk.fill(),
            DiskSide::Thread { .. } => {
                let deadline = Instant::now() + self.config.prime_timeout;
                while Instant::now() < deadline {
                    let (generation, position) = self.cursor.load();
                    let ready = rings
                        .iter()
                        .all(|r| r.holds(generation, position, r.capacity() / 2));
                    if ready {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    /// Frees what the audio thread has finished with and publishes a plan it
    /// had no room for. Call now and then while playing.
    pub fn maintain(&mut self) {
        self.publisher.collect_garbage();
        if let Some(plan) = self.pending.take() {
            self.pending = self.publisher.publish(plan).err();
        }
    }

    /// Buffers every source from the playhead, on this thread. For offline
    /// use; does nothing once the disk thread runs.
    pub fn fill(&mut self) {
        if let DiskSide::Inline(disk) = &mut self.disk {
            disk.fill();
        }
    }

    /// Moves the disk side to its own thread, for live playback.
    pub fn start_disk_thread(&mut self) -> std::io::Result<()> {
        if matches!(self.disk, DiskSide::Thread { .. }) {
            return Ok(());
        }
        let (add, added) = channel::<Producer>();
        let (give, given) = channel::<Box<Disk>>();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("tonewood-playback-disk".into())
            .spawn(move || {
                let Ok(mut disk) = given.recv() else { return };
                while !flag.load(Ordering::Acquire) {
                    while let Ok(producer) = added.try_recv() {
                        disk.add(producer);
                    }
                    if disk.service() == 0 {
                        std::thread::sleep(Duration::from_micros(500));
                    }
                }
            })?;
        // Handed over only once there is a thread to hold it.
        let thread = DiskSide::Thread {
            add,
            stop,
            handle: Some(handle),
        };
        if let DiskSide::Inline(mut disk) = std::mem::replace(&mut self.disk, thread) {
            disk.go_live(self.rate);
            let _ = give.send(disk);
        }
        Ok(())
    }

    /// Renders `from..to` in blocks of `block` frames, driving the disk side
    /// and `audio` in step: the same path as playing, with no underruns and no
    /// fade at either end. Each block goes to `sink` as left and right. Not
    /// for use with a disk thread.
    pub fn render<E>(
        &mut self,
        audio: &mut PlayerAudio,
        from: i64,
        to: i64,
        block: usize,
        mut sink: impl FnMut(&[f32], &[f32]) -> Result<(), E>,
    ) -> Result<(), E> {
        let block = block.max(1);
        let (mut left, mut right) = (vec![0.0_f32; block], vec![0.0_f32; block]);
        audio.play_unfaded(from);
        let mut frame = from;
        while frame < to {
            let n = (to - frame).min(block as i64) as usize;
            // A block may be longer than a ring.
            let mut done = 0;
            while done < n {
                let m = (n - done).min(self.config.max_frames);
                self.fill();
                let mut outputs = [&mut left[done..done + m], &mut right[done..done + m]];
                audio.process(&mut outputs, m);
                done += m;
            }
            sink(&left[..n], &right[..n])?;
            frame += n as i64;
        }
        audio.cut();
        Ok(())
    }

    pub fn sample_rate(&self) -> SampleRate {
        self.rate
    }

    /// The frames a render of the whole song covers: from the earlier of 0 and
    /// the first clip to the latest of the arrangement's end, the last clip's
    /// end and, after the last clip of a part or lane, the time its echoes and
    /// reverbs take to die away, and then the studio room if the part has any
    /// distance, but no further than the song fade-out.
    pub fn extent(&self) -> (i64, i64) {
        let end = self.end.max(self.ring_end);
        let faded = self.song_fade().map_or(end, |fade| fade.end().min(end));
        (self.start, faded.max(self.start))
    }

    /// The song fade-out, whether or not playback applies it.
    pub fn song_fade(&self) -> Option<SongFade> {
        self.moving.fade.as_ref().map(|f| f.curve)
    }

    /// Audio that could not be played, found when the song was read or while
    /// streaming.
    pub fn problems(&self) -> Vec<Problem> {
        let mut all = self.problems.clone();
        if let Ok(streaming) = self.disk_shared.problems.lock() {
            all.extend(streaming.iter().cloned());
        }
        all.into_iter().collect()
    }

    /// What the song asks for that playback does not do, in plain words.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// The most audio files the disk side has had open at once.
    pub fn peak_open_files(&self) -> usize {
        self.disk_shared.peak_open.load(Ordering::Relaxed)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let DiskSide::Thread { stop, handle, .. } = &mut self.disk {
            stop.store(true, Ordering::Release);
            if let Some(handle) = handle.take() {
                let _ = handle.join();
            }
        }
    }
}
