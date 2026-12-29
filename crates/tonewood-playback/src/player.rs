//! The control side: turns a song into plans, and runs the disk side.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tonewood_dsp::{ClearBand, SampleRate, StudioRoom};
use tonewood_kernel::{
    swap_channel, ParallelScheduler, SchedulerConfig, SwapPublisher, WorkgroupHandle,
    DEFAULT_SWAP_CAPACITY,
};
use tonewood_project::model::Part;
use tonewood_project::{Id, Song};

use crate::audio::{PlayerAudio, Underruns};
use crate::carve::SharedCarve;
use crate::disk::{Disk, DiskShared, Producer};
use crate::mix::{blend_gain, distance_gains, level_gain, pan_gains, FADE_MS};
use crate::plan::{Control, Plan, PlanCarve, PlanSource, Strip, Tap, STRIP};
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
    /// fades if smaller.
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
    sources: BTreeMap<SourceKey, (Arc<Schedule>, Arc<Ring>)>,
    /// The order of the sources in the latest plan.
    order: Vec<SourceKey>,
    blends: HashMap<Id, Arc<Control>>,
    strips: HashMap<Id, Strip>,
    /// Every carve of a part in the latest plan, and what it listens to. One
    /// that the song no longer asks for stays, at amount 0, so that it can let
    /// go without a click; it then costs a copy.
    carves: BTreeMap<CarveKey, (Tap, Arc<SharedCarve>)>,
    room: Arc<SharedRoom>,
    start: i64,
    end: i64,
    /// When the room has died away after the last part in it.
    room_end: i64,
    problems: BTreeSet<Problem>,
    notes: Vec<String>,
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
struct Mix {
    /// Per lane.
    blends: HashMap<Id, f32>,
    /// Per part, as in [`Strip`].
    strips: HashMap<Id, [f32; STRIP]>,
    /// The amount of each carve, 0 while what it is for is not heard.
    carves: BTreeMap<CarveKey, f32>,
    room: StudioRoom,
    /// Parts that are heard in the room, muted or not.
    distant: BTreeSet<Id>,
}

impl Mix {
    fn of(song: &Song) -> Self {
        let any_solo = song.parts.iter().any(|p| p.solo);
        let level = |part: &Part| {
            if !part.mute && (part.solo || !any_solo) {
                level_gain(part.level_centi_db)
            } else {
                0.0
            }
        };
        let carves = song.parts.iter().flat_map(|part| {
            part.make_room.iter().filter_map(move |m| {
                let key = CarveKey {
                    part: part.id,
                    band: m.known_band().ok()?,
                    key: m.key,
                };
                let heard = song.part_of(m.key).is_some_and(|p| level(p) > 0.0);
                let amount = if heard { m.amount as f32 / 1000.0 } else { 0.0 };
                Some((key, amount))
            })
        });
        let strips = song.parts.iter().map(|part| {
            let level = level(part);
            let [left, right] = pan_gains(part.pan).map(|g| level * g);
            let [direct, send] = distance_gains(part.distance);
            let gains = [left * direct, right * direct, left * send, right * send];
            (part.id, gains)
        });
        let lanes = song.parts.iter().flat_map(|p| &p.lanes);
        Self {
            blends: lanes.map(|l| (l.id, blend_gain(l.blend))).collect(),
            strips: strips.collect(),
            carves: carves.collect(),
            room: song.studio_room().unwrap_or_default(),
            distant: song
                .parts
                .iter()
                .filter(|p| p.distance > 0)
                .map(|p| p.id)
                .collect(),
        }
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
            .next_power_of_two();
        let cursor = Arc::new(Cursor::new());
        let underruns = Arc::new(Underruns::default());
        let disk_shared = Arc::new(DiskShared {
            cursor: Arc::clone(&cursor),
            problems: Mutex::new(BTreeSet::new()),
            peak_open: AtomicUsize::new(0),
        });
        let mix = Mix::of(song);
        let room = Arc::new(SharedRoom::new(mix.room, spec.rate));
        let disk = Disk::new(Arc::clone(&disk_shared), config.max_open_files);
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
            strips: HashMap::new(),
            carves: BTreeMap::new(),
            room: Arc::clone(&room),
            start: 0,
            end: 0,
            room_end: 0,
            problems: BTreeSet::new(),
            notes: Vec::new(),
        };
        let (plan, _) = player.plan(spec, &mix, true)?;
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
            scheduler,
            cursor,
            room,
            underruns,
            generation: 1,
            position: 0,
            playing: false,
            fade,
            level: 0,
            tail: None,
            moved: false,
        };
        Ok((player, audio))
    }

    /// Takes in level, pan, distance, blend, mute, solo, the studio room and
    /// the amounts of room made, which the audio thread ramps to. Cheap enough
    /// to call while a control is dragged. Making room for something new takes
    /// [`Self::update`].
    pub fn update_mix(&mut self, song: &Song) {
        self.set_mix(&Mix::of(song));
    }

    fn set_mix(&mut self, mix: &Mix) {
        self.room.select(mix.room);
        let distant = self.sources.iter().filter_map(|(key, (schedule, _))| {
            let heard = mix.distant.contains(&key.part);
            heard.then(|| schedule.end()).flatten()
        });
        let tail = mix.room.tail_frames(self.rate) as i64;
        self.room_end = distant.max().map_or(i64::MIN, |end| end + tail);
        for (key, (_, carve)) in &self.carves {
            carve.set(mix.carves.get(key).copied().unwrap_or(0.0));
        }
        for (id, control) in &self.blends {
            if let Some(&gain) = mix.blends.get(id) {
                control.set(gain);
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
        mix: &Mix,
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
        // Only what the plan uses has controls, so a source that appears
        // later starts at its settings instead of ramping to them.
        let mut blends = HashMap::new();
        let mut strips = HashMap::new();
        let mut parts: Vec<Strip> = Vec::new();
        let mut planned = Vec::with_capacity(order.len());
        let mut part = None;
        let mut part_index = BTreeMap::new();
        for key in &order {
            if part != Some(key.part) {
                part = Some(key.part);
                part_index.insert(key.part, parts.len());
                let strip = self.strips.get(&key.part).cloned().unwrap_or_else(|| {
                    mix.strips[&key.part].map(|g| Arc::new(Control::new(g, self.rate)))
                });
                strips.insert(key.part, strip.clone());
                parts.push(strip);
            }
            let blend = key.lane.map(|lane| {
                let control = self
                    .blends
                    .get(&lane)
                    .cloned()
                    .unwrap_or_else(|| Arc::new(Control::new(mix.blends[&lane], self.rate)));
                blends.insert(lane, Arc::clone(&control));
                control
            });
            planned.push(PlanSource {
                ring: Arc::clone(&sources[key].1),
                blend,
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
            let carve = match self.carves.get(key) {
                Some((old, carve)) => {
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
            carves.insert(*key, (tap, carve));
        }
        for (key, (tap, carve)) in &carves {
            carved.push(PlanCarve {
                carve: Arc::clone(carve),
                part: part_index[&key.part],
                tap: *tap,
            });
        }
        let plan = if changed {
            let plan = Plan::new(planned, parts, carved, &self.room, self.config.max_frames);
            Some(plan.map_err(PlaybackError::Graph)?)
        } else {
            None
        };
        // Nothing above changed the player, so an error leaves it as it was.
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
        self.blends = blends;
        self.strips = strips;
        self.carves = carves;
        self.start = spec.start;
        self.end = spec.end;
        self.problems = spec.problems;
        self.notes = spec.notes;
        Ok((plan, fresh))
    }

    /// Takes in an edited song. Mix changes ramp. Changed clips are buffered
    /// from the playhead and then swapped in at the next block, so the old
    /// audio plays until then; sources that did not change are not touched.
    ///
    /// With a disk thread this blocks until the new audio is buffered, at most
    /// [`PlayerConfig::prime_timeout`]. On an error nothing changes.
    pub fn update(&mut self, song: &Song) -> Result<(), PlaybackError> {
        let spec = schedule(&self.bundle, song, Some(self.rate))?;
        let mix = Mix::of(song);
        let (plan, fresh) = self.plan(spec, &mix, false)?;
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
        if let DiskSide::Inline(disk) = std::mem::replace(&mut self.disk, thread) {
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
    /// end and, after the last clip of a part with any distance, the time the
    /// studio room takes to die away.
    pub fn extent(&self) -> (i64, i64) {
        (self.start, self.end.max(self.room_end))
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
