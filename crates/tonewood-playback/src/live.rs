//! A part's instrument, played from the MIDI keyboards as they are played.
//!
//! A song's own notes are played ahead of time on the disk side, which is too
//! late for this. So there is a second instrument on the audio thread, with a
//! copy of everything its lane and part do to its sound: the effects, blend,
//! pan, level and studio room, set and changed as theirs are. It is added to
//! the song rather than mixed into the part, so playing, stopping and locating
//! the song, which fade the song out and empty its effects, do not touch it.
//!
//! What it plays is what the same notes in the song would play, later by
//! what the instrument and its effects need: a song tells them early instead.
//! Three things are the song's alone: its fade-out, room made for other parts,
//! and what an effect such as a compressor does to live and written notes
//! together.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{RotarySpeed, SampleRate, TempoMap};
use tonewood_kernel::session::{LiveAudio, LivePlace};
use tonewood_kernel::{
    swap_channel, BlockMidiEvent, MidiMessage, SwapPublisher, SwapReceiver, DEFAULT_SWAP_CAPACITY,
    MAX_MIDI_PORTS, RESET_CONTROLLERS,
};
use tonewood_project::instruments::Sound;
use tonewood_project::model::{Instrument, Part, MODULATION_WHEEL, SUSTAIN_PEDAL};
use tonewood_project::{EffectKind, Id, InstrumentKind, Song};
use tonewood_sampler::{SampleThread, Sampler};

use crate::automation::StripCurves;
use crate::effects::{Chain, Setting, SharedEffect};
use crate::envelope::Envelope;
use crate::library::{self, Library, Place};
use crate::looped::{place, Loop};
use crate::mix::{blend_at, gain_from_centi_db, transport_gain, FADE_MS};
use crate::notes::{tail_secs, Machine, What};
use crate::plan::{Control, Moving, Sides, Strip, STRIP};
use crate::player::Mix;
use crate::room::SharedRoom;
use crate::schedule::{library_place, PlaybackError};

/// Frames processed at once.
const CHUNK: usize = 64;
/// How long effects go on after their sound has died away before they are taken
/// to be as new: a compressor may still be letting go.
const SETTLE_SECS: f64 = 5.0;
/// Files that a sampler keeps open.
const MOST_FILES: usize = 32;
/// MIDI channel 10, where drum kits play: its keys are not pitches.
const DRUMS: u8 = 9;

const ALL_SOUND_OFF: u8 = 120;
const ALL_NOTES_OFF: u8 = 123;

type Block = [f32; CHUNK];

/// Which instrument plays the keyboards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LivePart {
    pub part: Id,
    /// Whether an electric piano plays it if the part has no instrument.
    pub or_piano: bool,
}

/// Follows the song and says what is played. Never used on the audio thread.
pub struct LiveKeys {
    rate: SampleRate,
    room: Arc<SharedRoom>,
    publisher: SwapPublisher<Option<Voice>>,
    /// What the audio thread has had no room for yet.
    pending: Option<Option<Voice>>,
    tunings: SwapPublisher<Option<Tuning>>,
    pending_tuning: Option<Tuning>,
    now: Option<Handle>,
    /// The last number given to something that moves.
    revision: u64,
    samples: Samples,
}

/// The samples for the next instrument. A thread of its own reads them and
/// makes the sampler, as both take too long for this side.
enum Samples {
    Unasked,
    Reading(Place, JoinHandle<Option<Ready>>),
    Ready(Ready),
    /// They cannot be played.
    Failed(Place),
}

struct Ready {
    library: Library,
    sampler: Box<Sampler>,
    disk: SampleThread,
}

/// Other settings for an instrument that goes on playing.
struct Tuning {
    /// Changes with every one there is.
    revision: u64,
    /// The instrument it is for: another may come before or after it.
    voice: u64,
    sound: Sound,
    tail: i64,
}

/// What another instrument is needed for, but for what [`Machine::adjusts`]
/// says of its sound. All else is changed in place.
#[derive(Debug, PartialEq)]
struct Identity {
    part: Id,
    lane: Option<Id>,
    sound: Sound,
    library: Option<Library>,
    /// Of the lane and of the part.
    effects: [Vec<(Id, EffectKind)>; 2],
    /// Set if an effect follows it.
    tempo: Option<TempoMap>,
    /// Set if it makes a difference.
    looped: Option<Loop>,
}

/// The settings of a [`Voice`].
#[derive(Clone)]
struct Controls {
    /// The lane's, `None` without one.
    lane: Option<(Arc<Control>, Sides)>,
    blend_curve: Option<Arc<Moving<Envelope>>>,
    strip: Strip,
    curves: Option<Arc<Moving<StripCurves>>>,
    /// The instrument's own level.
    level: Arc<Control>,
    /// Frames until the effects are as new.
    rest: Arc<AtomicI64>,
}

/// The published instrument, as this side sees it.
struct Handle {
    voice: u64,
    identity: Identity,
    controls: Controls,
    effects: [Vec<Arc<SharedEffect>>; 2],
}

impl Identity {
    /// Whether the instrument can go on, with other settings at most.
    fn goes_on_as(&self, new: &Self) -> bool {
        Machine::adjusts(&self.sound, &new.sound)
            && (self.part, self.lane) == (new.part, new.lane)
            && self.library == new.library
            && self.effects == new.effects
            && self.tempo == new.tempo
            && self.looped == new.looped
    }
}

/// The instrument of `part` and, if that is a lane's, the lane.
fn instrument(part: &Part) -> Option<(Option<Id>, &Instrument)> {
    let own = part.instrument.as_ref().map(|i| (None, i));
    own.or_else(|| {
        let mut lanes = part.lanes.iter();
        lanes.find_map(|l| Some((Some(l.id), l.instrument.as_ref()?)))
    })
}

impl LiveKeys {
    /// Plays nothing until [`Self::set`]. The other half is for
    /// [`tonewood_kernel::session::SessionController::set_live`].
    pub fn new(rate: SampleRate) -> (Self, LiveKeysAudio) {
        let room = Arc::new(SharedRoom::new(Default::default(), rate));
        let (publisher, swaps) = swap_channel(DEFAULT_SWAP_CAPACITY);
        let (tunings, tuned) = swap_channel(DEFAULT_SWAP_CAPACITY);
        let audio = LiveKeysAudio {
            swaps,
            tuned,
            tuning: Box::new(None),
            now: Box::new(None),
            leaving: Box::new(None),
            level: 0,
            fade: (rate.as_f64() * FADE_MS / 1000.0).round() as usize,
            hands: Hands::default(),
            room: Arc::clone(&room),
            room_left: 0,
            rate,
        };
        let keys = Self {
            rate,
            room,
            publisher,
            pending: None,
            tunings,
            pending_tuning: None,
            now: None,
            revision: 0,
            samples: Samples::Unasked,
        };
        (keys, audio)
    }

    /// Has the instrument of `live` in `song` play the keyboards, or with
    /// `None`, or if that part has none, nothing. A part whose lanes have the
    /// instruments plays the first of those. Call it after each edit too.
    ///
    /// What only sets a level, blend, pan, distance, room, effect or the
    /// instrument itself glides, so it can be called while a control is dragged.
    /// Anything else that changes the sound lets go of all keys, with a short
    /// fade: another instrument, tines for reeds, or an organ's rotary speaker
    /// coming or going.
    ///
    /// A sampler is made on a thread of its own: see [`Self::maintain`]. Until
    /// it is ready, nothing plays, or after an edit what played before.
    ///
    /// `looped` is what the song is played with. On an error nothing changes.
    pub fn set(
        &mut self,
        song: Option<&Song>,
        live: Option<LivePart>,
        looped: Option<Loop>,
    ) -> Result<(), PlaybackError> {
        let part = song.zip(live).and_then(|(song, live)| {
            let part = song.part(live.part)?;
            let found = instrument(part).map(|(lane, i)| (lane, i.sound(), i.level_centi_db()));
            let (lane, sound, level) = match found {
                Some(found) => found,
                None if live.or_piano => (None, piano(), 0),
                None => return None,
            };
            Some((song, part, lane, sound?, level))
        });
        let place = part.as_ref().and_then(|p| library_place(&p.3));
        let library = place.as_ref().and_then(library::loaded);
        match &place {
            None => self.samples = Samples::Unasked,
            Some(place) if library.is_none() => self.read(place),
            Some(_) => {}
        }
        let part = part.filter(|p| library.is_some() || !matches!(p.3, Sound::Sampler { .. }));
        let Some((song, part, lane, sound, level_centi_db)) = part else {
            if self.now.take().is_some() {
                self.pending = Some(None);
            }
            self.hand_over();
            return Ok(());
        };
        let mut mix = Mix::of(song, self.rate, None)?;
        self.room.select(mix.room);
        let settings = [lane, Some(part.id)].map(|owner| {
            let chain = owner.and_then(|owner| mix.effects.remove(&owner));
            chain.unwrap_or_default()
        });
        let follows = settings.iter().flatten().any(|(_, s)| s.follows_tempo());
        let curves = mix.automation.parts.remove(&part.id);
        let blend_curve = lane.and_then(|lane| mix.automation.lanes.remove(&lane));
        let identity = Identity {
            part: part.id,
            lane,
            sound,
            library,
            effects: [0, 1].map(|i| settings[i].iter().map(|(id, s)| (*id, s.kind)).collect()),
            tempo: mix.tempo.take().filter(|_| follows),
            looped: looped.filter(|_| follows || blend_curve.is_some()),
        };
        let owners = [lane, Some(part.id)].into_iter().flatten();
        let tails = owners.map(|owner| mix.tails.get(&owner).copied().unwrap_or(0));
        let mut rest = tails.sum::<i64>();
        if settings.iter().any(|chain| !chain.is_empty()) {
            rest += (SETTLE_SECS * self.rate.as_f64()) as i64;
        }

        let level = gain_from_centi_db(level_centi_db);
        let tail = tail_secs(&identity.sound, identity.library.as_ref(), |_| true);
        let tail = (tail * self.rate.as_f64()).ceil() as i64;

        let same = self.now.as_mut().filter(|now| {
            now.identity.goes_on_as(&identity)
                && now.controls.curves.as_ref().map(|m| &m.curve) == curves.as_ref()
                && now.controls.blend_curve.as_ref().map(|m| &m.curve) == blend_curve.as_ref()
        });
        if let Some(now) = same {
            if now.identity.sound != identity.sound {
                self.revision += 1;
                self.pending_tuning = Some(Tuning {
                    revision: self.revision,
                    voice: now.voice,
                    sound: identity.sound.clone(),
                    tail,
                });
                now.identity.sound = identity.sound;
            }
            let effects = now.effects.iter().flatten();
            for (effect, (_, setting)) in effects.zip(settings.iter().flatten()) {
                effect.set(setting);
            }
            let controls = &now.controls;
            controls.rest.store(rest, Ordering::Relaxed);
            controls.level.set(level);
            for (control, &gain) in controls.strip.iter().zip(&mix.strips[&part.id]) {
                control.set(gain);
            }
            if let (Some((blend, sides)), Some(lane)) = (&controls.lane, lane) {
                blend.set(mix.blends[&lane]);
                for (control, &gain) in sides.iter().zip(&mix.sides[&lane]) {
                    control.set(gain);
                }
            }
            self.hand_over();
            return Ok(());
        }

        let made = match (&place, &identity.library) {
            (Some(place), Some(library)) => {
                let Some(ready) = self.ready(library) else {
                    self.read(place);
                    // The same samples may go on, but not another part's.
                    let goes_on = |now: &mut Handle| {
                        let now = &now.identity;
                        (now.part, now.lane) == (identity.part, identity.lane)
                            && now.library == identity.library
                    };
                    if self.now.take_if(|now| !goes_on(now)).is_some() {
                        self.pending = Some(None);
                    }
                    self.hand_over();
                    return Ok(());
                };
                Some((Machine::Sampler(ready.sampler), Some(ready.disk)))
            }
            _ => None,
        };
        let curves = curves.map(|curve| self.moving(curve));
        let blend_curve = blend_curve.map(|curve| self.moving(curve));
        let rate = self.rate;
        let control = |gain| Arc::new(Control::new(gain, 0, rate));
        let controls = Controls {
            lane: lane.map(|lane| (control(mix.blends[&lane]), mix.sides[&lane].map(control))),
            blend_curve,
            strip: mix.strips[&part.id].map(control),
            curves,
            level: control(level),
            rest: Arc::new(AtomicI64::new(rest)),
        };
        let effects = settings.map(|chain| {
            let new = |(_, s): &(Id, Setting)| Arc::new(SharedEffect::new(*s, false, rate));
            chain.iter().map(new).collect::<Vec<_>>()
        });
        let tempo = identity.tempo.clone().map(Arc::new);
        let chain = |effects: &Vec<_>| Chain::new(effects.clone(), tempo.clone(), identity.looped);
        let (machine, disk) =
            made.unwrap_or_else(|| (Machine::new(&identity.sound, None, rate).0, None));
        self.revision += 1;
        let voice = self.revision;
        self.pending = Some(Some(Voice {
            number: voice,
            tuning: 0,
            tail: tail + machine.latency() as i64,
            machine,
            _disk: disk,
            strikes: 0,
            keys: identity.sound.keys(),
            organ: matches!(identity.sound, Sound::Organ { .. }),
            turns: matches!(
                identity.sound,
                Sound::Organ {
                    rotary: Some(_),
                    ..
                }
            ),
            fast: None,
            speed: match identity.sound {
                Sound::Organ { rotary, .. } => rotary,
                _ => None,
            },
            chains: [chain(&effects[0]), chain(&effects[1])],
            looped: identity.looped,
            controls: controls.clone(),
            next: None,
            jumped: 0,
            ringing: false,
            machine_left: 0,
            rest_left: 0,
        }));
        self.now = Some(Handle {
            voice,
            identity,
            controls,
            effects,
        });
        self.hand_over();
        Ok(())
    }

    fn moving<T>(&mut self, curve: T) -> Arc<Moving<T>> {
        self.revision += 1;
        let revision = self.revision;
        Arc::new(Moving { revision, curve })
    }

    /// The sampler that was made for `library`, if there is one.
    fn ready(&mut self, library: &Library) -> Option<Ready> {
        match std::mem::replace(&mut self.samples, Samples::Unasked) {
            Samples::Ready(ready) if ready.library == *library => Some(ready),
            other => {
                self.samples = other;
                None
            }
        }
    }

    /// Has a sampler made for the samples at `place`, unless that is under way
    /// or has failed and they are still not in memory.
    fn read(&mut self, place: &Place) {
        match &self.samples {
            Samples::Reading(at, _) if at == place => return,
            Samples::Failed(at) if at == place && library::loaded(place).is_none() => return,
            _ => {}
        }
        let (at, rate) = (place.clone(), self.rate);
        let make = move || {
            let library = library::load(&at).ok()?;
            let (sampler, disk) = library.sampler(rate, MOST_FILES);
            Some(Ready {
                library,
                sampler: Box::new(sampler),
                disk: disk.spawn().ok()?,
            })
        };
        let thread = std::thread::Builder::new().name("tw-samples".to_string());
        self.samples = match thread.spawn(make) {
            Ok(thread) => Samples::Reading(place.clone(), thread),
            Err(_) => Samples::Failed(place.clone()),
        };
    }

    /// Frees what the audio thread has finished with and hands over what it had
    /// no room for. Call it now and then. If it returns true, a sampler is
    /// ready or can be made now, and [`Self::set`] has to be called again.
    pub fn maintain(&mut self) -> bool {
        self.hand_over();
        if !matches!(&self.samples, Samples::Reading(_, thread) if thread.is_finished()) {
            return false;
        }
        let done = std::mem::replace(&mut self.samples, Samples::Unasked);
        let Samples::Reading(place, thread) = done else {
            return false;
        };
        let ready = thread.join().ok().flatten();
        // If they turned up since, for the song, it is worth another try.
        let again = ready.is_some() || library::loaded(&place).is_some();
        self.samples = ready.map_or(Samples::Failed(place), Samples::Ready);
        again
    }

    fn hand_over(&mut self) {
        self.publisher.collect_garbage();
        if let Some(voice) = self.pending.take() {
            self.pending = self.publisher.publish(voice).err();
        }
        self.tunings.collect_garbage();
        if let Some(tuning) = self.pending_tuning.take() {
            self.pending_tuning = self.tunings.publish(Some(tuning)).err().flatten();
        }
    }
}

/// A new electric piano, as a song starts one.
fn piano() -> Option<Sound> {
    let kind = InstrumentKind::ElectricPiano;
    let settings = kind.starting_settings(None, &Default::default()).ok()?;
    let piano = Instrument {
        kind: kind.name().into(),
        settings,
        extra: Default::default(),
    };
    piano.sound()
}

/// What is held down on the keyboards. A key counts for the instrument it was
/// struck on, a pedal for whichever there is.
struct Hands {
    /// A bit per key, for each channel of each port.
    held: [[u128; 16]; MAX_MIDI_PORTS],
    /// How many of those hold each key.
    holders: [u16; 128],
    /// How many keys are held.
    keys: u32,
    /// A bit per channel, for each port.
    pedals: [u16; MAX_MIDI_PORTS],
}

impl Default for Hands {
    fn default() -> Self {
        Self {
            held: [[0; 16]; MAX_MIDI_PORTS],
            holders: [0; 128],
            keys: 0,
            pedals: [0; MAX_MIDI_PORTS],
        }
    }
}

impl Hands {
    #[nonblocking]
    fn pedal(&self) -> bool {
        self.pedals.iter().any(|&p| p != 0)
    }

    #[nonblocking]
    fn strike(&mut self, port: usize, channel: usize, key: u8) {
        let bit = 1 << key;
        if self.held[port][channel] & bit == 0 {
            self.held[port][channel] |= bit;
            let holders = &mut self.holders[usize::from(key)];
            *holders += 1;
            self.keys += u32::from(*holders == 1);
        }
    }

    /// Whether nothing holds `key` any more, and something did.
    #[nonblocking]
    fn let_go(&mut self, port: usize, channel: usize, key: u8) -> bool {
        let bit = 1 << key;
        if self.held[port][channel] & bit == 0 {
            return false;
        }
        self.held[port][channel] &= !bit;
        let holders = &mut self.holders[usize::from(key)];
        *holders -= 1;
        self.keys -= u32::from(*holders == 0);
        *holders == 0
    }

    #[nonblocking]
    fn forget_keys(&mut self) {
        self.held = [[0; 16]; MAX_MIDI_PORTS];
        self.holders = [0; 128];
        self.keys = 0;
    }
}

/// One instrument with all that is done to its sound.
struct Voice {
    number: u64,
    /// The last [`Tuning`] it took.
    tuning: u64,
    machine: Machine,
    /// Reads for a sampler.
    _disk: Option<SampleThread>,
    /// How many keys were struck.
    strikes: u32,
    keys: [u8; 2],
    organ: bool,
    /// Has a rotary speaker.
    turns: bool,
    /// The speed the pedal or wheel last gave the rotary speaker, and the one it
    /// has without them.
    fast: Option<bool>,
    speed: Option<RotarySpeed>,
    /// The lane's and the part's.
    chains: [Chain; 2],
    looped: Option<Loop>,
    controls: Controls,
    /// The frame of the song that comes next if nobody moves it.
    next: Option<i64>,
    /// 1 after every other jump, so that a control that follows the song takes
    /// it for an edit and glides.
    jumped: u64,
    /// Held by a key or the pedal.
    ringing: bool,
    /// Else, frames until the instrument has died away.
    machine_left: i64,
    /// And then frames until the effects have.
    rest_left: i64,
    /// How long the instrument takes to die away.
    tail: i64,
}

impl Voice {
    #[nonblocking]
    fn machine_sounds(&self) -> bool {
        self.ringing || self.machine_left > 0
    }

    #[nonblocking]
    fn sounds(&self) -> bool {
        self.machine_sounds() || self.rest_left > 0
    }

    /// Takes over other settings, if they are for this instrument and new.
    #[nonblocking]
    fn tune(&mut self, tuning: &Tuning) {
        if tuning.voice != self.number || tuning.revision == self.tuning {
            return;
        }
        self.tuning = tuning.revision;
        self.machine.set(&tuning.sound);
        if let Sound::Organ {
            rotary: Some(speed),
            ..
        } = tuning.sound
        {
            // Chosen since the pedal or wheel last moved.
            if self.speed != Some(speed) {
                (self.speed, self.fast) = (Some(speed), None);
            }
        }
        self.tail = tuning.tail + self.machine.latency() as i64;
        // It may now take longer to die away.
        if self.machine_left > 0 {
            self.machine_left = self.machine_left.max(self.tail);
        }
    }

    /// Tells the instrument, as a song's notes would: it starts afresh with each
    /// strike out of silence.
    #[nonblocking]
    fn tell(&mut self, what: What, hands: &Hands) {
        let pedal = !self.organ && hands.pedal();
        if !self.machine_sounds() {
            if !matches!(what, What::Strike { .. }) {
                return;
            }
            self.machine.reset(pedal, self.fast, self.strikes);
            if !self.sounds() {
                self.settle();
            }
        }
        self.machine.tell(what);
        self.strikes = self
            .strikes
            .wrapping_add(matches!(what, What::Strike { .. }).into());
        // The pedal also catches what is still dying away.
        self.ringing |= matches!(what, What::Strike { .. } | What::Pedal(true));
        if self.ringing && hands.keys == 0 && !pedal {
            self.ringing = false;
            self.machine_left = self.tail;
        }
    }

    /// Puts every control where it is set, before anything sounds.
    #[nonblocking]
    fn settle(&mut self) {
        self.next = None;
        let controls = &self.controls;
        // SAFETY, throughout: only the audio thread has a voice.
        unsafe { controls.level.snap(0) };
        for control in &controls.strip {
            unsafe { control.snap(self.revision(controls.curves.as_ref())) };
        }
        if let Some((blend, sides)) = &controls.lane {
            unsafe { blend.snap(self.revision(controls.blend_curve.as_ref())) };
            for side in sides {
                unsafe { side.snap(0) };
            }
        }
    }

    #[nonblocking]
    fn revision<T>(&self, moving: Option<&Arc<Moving<T>>>) -> u64 {
        moving.map_or(0, |m| 2 * m.revision + self.jumped)
    }

    /// For how many frames, up to `n`, it goes on as it is.
    #[nonblocking]
    fn run(&self, n: usize) -> usize {
        let left = match (self.ringing, self.machine_left, self.rest_left) {
            (true, ..) | (_, 0, 0) => return n,
            (_, 0, rest) => rest,
            (_, machine, _) => machine,
        };
        usize::try_from(left).map_or(n, |left| n.min(left))
    }

    /// Writes the next `n` frames, at most [`CHUNK`] and [`Self::run`], as
    /// a part's fader gives them out, if there are any.
    #[nonblocking]
    fn render(&mut self, frame: i64, moving: bool, out: &mut [Block; STRIP], n: usize) -> bool {
        let [left, right, sends @ ..] = out;
        let (left, right) = (&mut left[..n], &mut right[..n]);
        if self.machine_sounds() {
            self.machine.process(left, right);
            let mut ramp = [0.0; CHUNK];
            // SAFETY: only the audio thread has a voice.
            unsafe { self.controls.level.ramp(&mut ramp[..n]) };
            for side in [&mut *left, &mut *right] {
                for (x, gain) in side.iter_mut().zip(&ramp) {
                    *x *= gain;
                }
            }
            if !self.ringing {
                self.machine_left -= n as i64;
            }
            self.rest_left = self.controls.rest.load(Ordering::Relaxed);
        } else if self.rest_left > 0 {
            left.fill(0.0);
            right.fill(0.0);
            self.rest_left -= n as i64;
        } else {
            return false;
        }
        if self.next.is_some_and(|next| next != frame) {
            self.jumped ^= 1;
        }
        self.next = Some(if moving { frame + n as i64 } else { frame });

        let [lane, part] = &self.chains;
        let after_lane = frame + part.latency as i64;
        // SAFETY, throughout: only the audio thread has a voice.
        unsafe { run(lane, after_lane + lane.latency as i64, moving, left, right) };
        if let Some((blend, sides)) = &self.controls.lane {
            let mut gains = [0.0; CHUNK];
            let gains = &mut gains[..n];
            match &self.controls.blend_curve {
                Some(curve) => {
                    let mut done = 0;
                    while done < n {
                        // Effects may read it past the end of a loop.
                        let ahead = if moving { done as i64 } else { 0 };
                        let (at, stretch) = place(self.looped, after_lane + ahead);
                        let end = match moving {
                            true => n.min(done.saturating_add(stretch as usize)),
                            false => n,
                        };
                        let gains = &mut gains[done..end];
                        if moving {
                            curve.curve.fill(at, gains, blend_at);
                        } else {
                            curve.curve.fill(at, &mut gains[..1], blend_at);
                            gains.fill(gains[0]);
                        }
                        done = end;
                    }
                    unsafe { blend.follow(self.revision(Some(curve)), gains) };
                }
                None => unsafe { blend.ramp(gains) },
            }
            for (side, control) in [&mut *left, &mut *right].into_iter().zip(sides) {
                let mut ramp = [0.0; CHUNK];
                unsafe { control.ramp(&mut ramp[..n]) };
                for ((x, gain), side) in side.iter_mut().zip(&*gains).zip(ramp) {
                    *x *= gain * side;
                }
            }
        }
        unsafe { run(part, after_lane, moving, left, right) };

        let mut ramps = [[0.0; CHUNK]; STRIP];
        let mut sides = ramps.each_mut().map(|ramp| &mut ramp[..n]);
        if let Some(curves) = &self.controls.curves {
            if moving {
                curves.curve.fill(frame, &mut sides);
            } else {
                let mut first = sides.each_mut().map(|side| &mut side[..1]);
                curves.curve.fill(frame, &mut first);
                for side in &mut sides {
                    side.fill(side[0]);
                }
            }
        }
        for (control, side) in self.controls.strip.iter().zip(sides) {
            match &self.controls.curves {
                Some(curves) => unsafe { control.follow(self.revision(Some(curves)), side) },
                None => unsafe { control.ramp(side) },
            }
        }
        for ((send, dry), ramp) in sends.iter_mut().zip([&*left, &*right]).zip(&ramps[2..]) {
            for ((send, x), gain) in send.iter_mut().zip(dry).zip(ramp) {
                *send = x * gain;
            }
        }
        for (dry, ramp) in [left, right].into_iter().zip(&ramps) {
            for (x, gain) in dry.iter_mut().zip(ramp) {
                *x *= gain;
            }
        }
        if !self.sounds() {
            for chain in &self.chains {
                unsafe { chain.clear() };
            }
        }
        true
    }
}

/// Sends frames through `chain` whose first is the song's from position `at`.
///
/// # Safety
/// One thread at a time.
#[nonblocking]
unsafe fn run(chain: &Chain, at: i64, moving: bool, left: &mut [f32], right: &mut [f32]) {
    // SAFETY: as the caller promises.
    unsafe {
        chain.start_at(at);
        if moving {
            chain.run(usize::MAX, left, right);
        } else {
            chain.run_at_rest(left, right);
        }
    }
}

/// The audio thread's half of [`LiveKeys`]. **Drop it off that thread.**
///
/// Every keyboard plays the one instrument, except on channel 10, where drum
/// kits play. It follows the sustain pedal and, for an organ's rotary speaker,
/// the pedal and the modulation wheel.
pub struct LiveKeysAudio {
    swaps: SwapReceiver<Option<Voice>>,
    tuned: SwapReceiver<Option<Tuning>>,
    /// The latest. It may be for an instrument that is still to come.
    tuning: Box<Option<Tuning>>,
    now: Box<Option<Voice>>,
    /// The one before, fading out from `level`, or silent for good at 0.
    leaving: Box<Option<Voice>>,
    level: usize,
    /// Length of a whole fade.
    fade: usize,
    hands: Hands,
    room: Arc<SharedRoom>,
    /// Frames until the studio room has died away.
    room_left: i64,
    rate: SampleRate,
}

impl LiveKeysAudio {
    /// Swaps in the latest instrument, once the one before the present one has
    /// faded out.
    #[nonblocking]
    fn take(&mut self) {
        self.tuned.take_latest(&mut self.tuning);
        self.take_voice();
        if let (Some(voice), Some(tuning)) = (self.now.as_mut(), self.tuning.as_ref()) {
            voice.tune(tuning);
        }
    }

    #[nonblocking]
    fn take_voice(&mut self) {
        if self.level > 0 || self.swaps.is_empty() {
            return;
        }
        std::mem::swap(&mut self.now, &mut self.leaving);
        self.swaps.take_latest(&mut self.now);
        if (*self.leaving).as_ref().is_some_and(Voice::sounds) {
            self.level = self.fade;
        }
        self.hands.forget_keys();
    }

    #[nonblocking]
    fn hear(&mut self, event: &BlockMidiEvent) {
        let port = usize::from(event.port.0).min(MAX_MIDI_PORTS - 1);
        match event.message {
            MidiMessage::NoteOn {
                channel,
                key,
                velocity,
            } if channel != DRUMS => {
                let Some(voice) = self.now.as_mut() else {
                    return;
                };
                let [low, high] = voice.keys;
                if (low..=high).contains(&key) {
                    self.hands.strike(port, usize::from(channel & 15), key);
                    voice.tell(What::Strike { key, velocity }, &self.hands);
                }
            }
            MidiMessage::NoteOff { channel, key, .. } => self.let_go(port, channel, key),
            MidiMessage::ControlChange {
                channel,
                controller,
                value,
            } => self.control(port, channel, controller, value, event.reset),
            MidiMessage::SystemReset => {
                for channel in 0..16 {
                    self.pedal(port, channel, false);
                    self.let_go_of_all(port, channel);
                }
            }
            _ => {}
        }
    }

    #[nonblocking]
    fn control(&mut self, port: usize, channel: u8, controller: u8, value: u8, reset: bool) {
        match controller {
            SUSTAIN_PEDAL | MODULATION_WHEEL if channel != DRUMS => {
                if controller == SUSTAIN_PEDAL {
                    self.pedal(port, channel, value >= 64);
                }
                let fast = value >= 64;
                let voice = self.now.as_mut().as_mut();
                // A keyboard that is unplugged has not touched the speaker.
                let turning = voice.filter(|v| v.turns && v.fast != Some(fast) && !reset);
                if let Some(voice) = turning {
                    voice.fast = Some(fast);
                    voice.tell(What::Fast(fast), &self.hands);
                }
            }
            RESET_CONTROLLERS => self.pedal(port, channel, false),
            ALL_SOUND_OFF => {
                self.pedal(port, channel, false);
                self.let_go_of_all(port, channel);
            }
            ALL_NOTES_OFF..=127 => self.let_go_of_all(port, channel),
            _ => {}
        }
    }

    #[nonblocking]
    fn pedal(&mut self, port: usize, channel: u8, down: bool) {
        let before = self.hands.pedal();
        let bit = 1_u16 << (channel & 15);
        if down {
            self.hands.pedals[port] |= bit;
        } else {
            self.hands.pedals[port] &= !bit;
        }
        if before == self.hands.pedal() {
            return;
        }
        if let Some(voice) = self.now.as_mut().as_mut().filter(|v| !v.organ) {
            voice.tell(What::Pedal(down), &self.hands);
        }
    }

    #[nonblocking]
    fn let_go(&mut self, port: usize, channel: u8, key: u8) {
        if self
            .hands
            .let_go(port, usize::from(channel & 15), key & 127)
        {
            if let Some(voice) = self.now.as_mut() {
                voice.tell(What::LetGo(key), &self.hands);
            }
        }
    }

    #[nonblocking]
    fn let_go_of_all(&mut self, port: usize, channel: u8) {
        while self.hands.held[port][usize::from(channel & 15)] != 0 {
            let held = self.hands.held[port][usize::from(channel & 15)];
            self.let_go(port, channel, held.trailing_zeros() as u8);
        }
    }

    /// Adds the next frames, at most [`CHUNK`], and says how many it did.
    #[nonblocking]
    fn add(&mut self, frame: i64, moving: bool, left: &mut [f32], right: &mut [f32]) -> usize {
        let mut n = left.len().min(right.len()).min(CHUNK);
        if let Some(voice) = self.now.as_ref() {
            n = voice.run(n);
        }
        if self.level > 0 {
            n = n.min(self.level);
            if let Some(voice) = self.leaving.as_ref() {
                n = voice.run(n);
            }
        }
        if self.room_left > 0 {
            n = usize::try_from(self.room_left).map_or(n, |left| n.min(left));
        }
        let mut sum = [[0.0_f32; CHUNK]; STRIP];
        let mut out = [[0.0_f32; CHUNK]; STRIP];
        if let Some(voice) = self.now.as_mut() {
            voice.render(frame, moving, &mut sum, n);
        }
        if self.level > 0 {
            if let Some(voice) = self.leaving.as_mut() {
                if voice.render(frame, moving, &mut out, n) {
                    for (sum, out) in sum.iter_mut().zip(&out) {
                        for (i, (sum, x)) in sum[..n].iter_mut().zip(out).enumerate() {
                            *sum += x * transport_gain(self.level - 1 - i, self.fade);
                        }
                    }
                }
            }
            self.level -= n;
        }
        let [direct_left, direct_right, send_left, send_right] = &sum;
        for (to, from) in [(&mut *left, direct_left), (&mut *right, direct_right)] {
            for (to, from) in to.iter_mut().zip(&from[..n]) {
                *to += from;
            }
        }
        let feed = [&send_left[..n], &send_right[..n]];
        if feed.iter().any(|side| side.iter().any(|&x| x != 0.0)) {
            self.room_left = self.room.selected().tail_frames(self.rate) as i64;
        } else if self.room_left > 0 {
            self.room_left -= n as i64;
        } else {
            return n;
        }
        let [wet_left, wet_right, ..] = &mut out;
        let (wet_left, wet_right) = (&mut wet_left[..n], &mut wet_right[..n]);
        // SAFETY, both: only the audio thread has this half, and only it uses
        // the room.
        unsafe { self.room.run(feed, [wet_left, wet_right]) };
        for (to, from) in [(left, wet_left), (right, wet_right)] {
            for (to, from) in to.iter_mut().zip(from) {
                *to += *from;
            }
        }
        if self.room_left == 0 {
            unsafe { self.room.clear() };
        }
        n
    }
}

impl LiveAudio for LiveKeysAudio {
    #[nonblocking]
    fn late(&self) -> Option<usize> {
        let voice = self.now.as_ref().as_ref()?;
        let effects: usize = voice.chains.iter().map(|c| c.latency).sum();
        Some(voice.machine.latency() + effects)
    }

    #[nonblocking]
    fn process(
        &mut self,
        place: LivePlace,
        events: &[BlockMidiEvent],
        left: &mut [f32],
        right: &mut [f32],
    ) {
        self.take();
        let frames = left.len().min(right.len());
        let from = events.partition_point(|e| (e.offset as usize) < place.offset);
        let mut events = events[from..].iter().peekable();
        let frame = i64::try_from(place.frame).unwrap_or(i64::MAX / 2);
        let mut done = 0;
        while done < frames {
            while let Some(event) = events.next_if(|e| e.offset as usize <= place.offset + done) {
                self.hear(event);
            }
            let next = events.peek().map_or(frames, |e| {
                frames.min((e.offset as usize).saturating_sub(place.offset))
            });
            let at = frame + if place.moving { done as i64 } else { 0 };
            done += self.add(
                at,
                place.moving,
                &mut left[done..next],
                &mut right[done..next],
            );
        }
    }
}
