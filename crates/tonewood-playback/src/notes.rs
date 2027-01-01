//! The notes of a source: what its instrument is told and when, worked out from
//! the song, and the instrument itself. Both stay off the audio thread. The
//! disk side adds what an instrument plays to what the source's clips play.
//!
//! Notes are played in **phrases**, which part where everything has died away.
//! The instrument starts afresh with each, so a phrase sounds the same wherever
//! playing started, and an edit puts the sound that follows exactly where the
//! old one was.

use std::collections::BTreeSet;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{
    ElectricPiano, KeyEvent, Manual, Organ, OrganEvent, RotarySpeaker, RotarySpeed, SampleRate,
    Synth, TempoMap,
};
use tonewood_kernel::MidiMessage;
use tonewood_project::instruments::Sound;
use tonewood_project::model::{Note, NoteClip, Part, MODULATION_WHEEL, SUSTAIN_PEDAL};
use tonewood_project::Song;
use tonewood_sampler::{SampleStreamer, Sampler};

use crate::library::Library;
use crate::mix::gain_from_centi_db;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum What {
    LetGo(u8),
    /// The sustain pedal.
    Pedal(bool),
    /// The rotary speaker's speed.
    Fast(bool),
    Strike {
        key: u8,
        velocity: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Event {
    /// When the instrument is told, earlier than it sounds by the instrument's
    /// latency.
    frame: i64,
    what: What,
}

/// From a strike out of silence to silence.
#[derive(Debug, Clone, PartialEq)]
struct Phrase {
    start: i64,
    /// Where the last note has died away.
    end: i64,
    /// Its events, from this one to that of the next phrase.
    first: usize,
    /// How the pedal and the rotary speaker stand at its start.
    pedal: bool,
    fast: Option<bool>,
    /// How many keys were struck before it.
    turn: u32,
}

/// Everything a source's instrument plays.
#[derive(Debug, PartialEq)]
pub(crate) struct NoteTrack {
    sound: Sound,
    /// What a sampler plays.
    library: Option<Library>,
    /// Seconds until it has died away once all is let go.
    tail_secs: f64,
    level_centi_db: i32,
    rate: SampleRate,
    events: Vec<Event>,
    phrases: Vec<Phrase>,
    /// Where the first note sounds.
    pub start: i64,
}

/// What a song asks of an instrument that it does not have.
#[derive(Debug, Default, PartialEq)]
struct Unplayed {
    notes: usize,
    controllers: BTreeSet<u8>,
}

/// How long the instrument takes to die away once all is let go, if only these
/// `keys` were played.
pub(crate) fn tail_secs(
    sound: &Sound,
    library: Option<&Library>,
    keys: impl Fn(u8) -> bool,
) -> f64 {
    match sound {
        // Its preamp takes out the offset that drive makes by 27 dB in a tenth
        // of a second.
        Sound::Organ { settings, .. } if settings.drive > 0.0 => 0.5,
        Sound::Organ { .. } => 0.1,
        // The lowest key takes a third of a second for each 60 dB.
        Sound::ElectricPiano(_) => 0.8,
        Sound::Synth(s) => s.envelope.release * 5.0 / 3.0 + 0.01,
        Sound::Sampler { .. } => library.map_or(0.0, |l| l.ring_secs(keys)),
    }
}

/// What is asked in one frame, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Asked {
    LetGo(u8),
    ClipEnd,
    Control { controller: u8, value: u8 },
    Strike { key: u8, velocity: u8 },
}

impl Asked {
    fn rank(self) -> u8 {
        match self {
            Self::LetGo(_) => 0,
            Self::ClipEnd => 1,
            Self::Control { .. } => 2,
            Self::Strike { .. } => 3,
        }
    }
}

impl NoteTrack {
    /// `clips` with the ticks they start at. `None` if there is nothing to hear.
    fn new(
        sound: Sound,
        library: Option<Library>,
        level_centi_db: i32,
        clips: &[(&NoteClip, i64)],
        map: &TempoMap,
    ) -> (Option<Self>, Unplayed) {
        let rate = map.sample_rate();
        let mut unplayed = Unplayed::default();
        // The clip's number tells whose pedal it is, and keeps the controls of
        // one clip in their order.
        let mut asked: Vec<(i64, usize, Asked)> = Vec::new();
        let [low, high] = sound.keys();
        let organ = matches!(sound, Sound::Organ { .. });
        let turns = matches!(
            sound,
            Sound::Organ {
                rotary: Some(_),
                ..
            }
        );
        // The piece each goes on from, and the one after it.
        let before = |&(b, at): &(&NoteClip, i64)| {
            clips
                .iter()
                .position(|(a, start)| b.continues(a, at - start))
        };
        let befores: Vec<Option<usize>> = clips.iter().map(before).collect();
        // From the first piece on, so that what one holds is known to the next.
        let mut order: Vec<usize> = (0..clips.len()).collect();
        order.sort_by_key(|&i| clips[i].1);
        // Pieces that meet are one clip: this is its number, where it ends, and
        // the keys still held where the piece itself does.
        let mut whole: Vec<usize> = (0..clips.len()).collect();
        let mut ends: Vec<i64> = clips.iter().map(|(c, at)| at + c.length_ticks).collect();
        let mut held: Vec<BTreeSet<u8>> = vec![BTreeSet::new(); clips.len()];
        for &i in &order {
            let (clip, _) = clips[i];
            if let Some(b) = befores[i] {
                whole[i] = whole[b];
            }
            let on = |n: &&Note| n.tick.saturating_add(n.length_ticks) > clip.length_ticks;
            let sounding = clip.notes.iter().filter(on).filter(|n| {
                n.tick < clip.length_ticks
                    && (!n.tied || befores[i].map_or(true, |b| held[b].contains(&n.key)))
            });
            held[i] = sounding.map(|n| n.key).collect();
        }
        for &i in order.iter().rev() {
            if let Some(b) = befores[i] {
                ends[b] = ends[i];
            }
        }
        for &i in &order {
            let (clip, at) = clips[i];
            let number = whole[i];
            let frame = |tick: i64| map.sample_of(at + tick);
            let last = ends[i] - at;
            for note in clip.notes.iter().filter(|n| n.tick < clip.length_ticks) {
                // The piece before holds it all along.
                if note.tied && befores[i].is_some_and(|b| held[b].contains(&note.key)) {
                    continue;
                }
                let key = note.key;
                if !(low..=high).contains(&key) {
                    unplayed.notes += 1;
                    continue;
                }
                let velocity = note.velocity;
                let start = frame(note.tick);
                let end = note.tick.saturating_add(note.length_ticks);
                // However short, it is struck before it is let go.
                let end = frame(end.min(last)).max(start + 1);
                asked.push((start, number, Asked::Strike { key, velocity }));
                asked.push((end, number, Asked::LetGo(key)));
            }
            for control in clip.controls.iter().filter(|c| c.tick < clip.length_ticks) {
                let (controller, value) = (control.controller, control.value);
                let known = match controller {
                    SUSTAIN_PEDAL => !organ || turns,
                    MODULATION_WHEEL => turns,
                    _ => false,
                };
                if known {
                    let what = Asked::Control { controller, value };
                    asked.push((frame(control.tick), number, what));
                } else {
                    unplayed.controllers.insert(controller);
                }
            }
            if last == clip.length_ticks {
                asked.push((frame(last), number, Asked::ClipEnd));
            }
        }
        // Stable, and strikes from the lowest key up, softest first.
        asked.sort_by_key(|&(frame, _, asked)| {
            let strike = matches!(asked, Asked::Strike { .. }).then_some(asked);
            (frame, asked.rank(), strike)
        });

        let latency = Machine::new(&sound, library.as_ref(), rate).0.latency() as i64;
        let struck = |key| {
            let strikes =
                |a: &(i64, usize, Asked)| matches!(a.2, Asked::Strike { key: k, .. } if k == key);
            asked.iter().any(strikes)
        };
        let mut track = Self {
            tail_secs: tail_secs(&sound, library.as_ref(), struck),
            sound,
            library,
            level_centi_db,
            rate,
            events: Vec::new(),
            phrases: Vec::new(),
            start: 0,
        };
        track.play(&asked, clips.len(), latency, organ);
        let track = (!track.phrases.is_empty()).then_some(track);
        (track, unplayed)
    }

    /// Turns what is asked for into phrases.
    fn play(&mut self, asked: &[(i64, usize, Asked)], clips: usize, latency: i64, organ: bool) {
        let tail = (self.tail_secs * self.rate.as_f64()).ceil() as i64 + latency;
        // How many notes hold each key, and which clips hold the pedal.
        let mut holders = [0_u32; 128];
        let mut keys = 0;
        let mut pedals = vec![false; clips];
        let mut pedals_down = 0;
        let mut fast = None;
        // Held by a key or the pedal, or else silent from `quiet_at` on.
        let mut ringing = false;
        let mut quiet_at = i64::MIN;
        let mut turn = 0;
        for (i, &(frame, clip, asked_for)) in asked.iter().enumerate() {
            let frame = frame - latency;
            let inside = ringing || frame < quiet_at;
            let what = match asked_for {
                Asked::LetGo(key) => {
                    let holders = &mut holders[usize::from(key)];
                    *holders -= 1;
                    if *holders > 0 {
                        continue;
                    }
                    keys -= 1;
                    What::LetGo(key)
                }
                Asked::Control { value, .. } if organ => {
                    if fast == Some(value >= 64) {
                        continue;
                    }
                    fast = Some(value >= 64);
                    What::Fast(value >= 64)
                }
                Asked::ClipEnd | Asked::Control { .. } => {
                    let down = matches!(asked_for, Asked::Control { value: 64.., .. });
                    let before = pedals_down > 0;
                    if std::mem::replace(&mut pedals[clip], down) != down {
                        pedals_down = if down {
                            pedals_down + 1
                        } else {
                            pedals_down - 1
                        };
                    }
                    if before == (pedals_down > 0) {
                        continue;
                    }
                    What::Pedal(down)
                }
                Asked::Strike { key, velocity } => {
                    let holders = &mut holders[usize::from(key)];
                    *holders += 1;
                    keys += i32::from(*holders == 1);
                    // Of several at once, the hardest.
                    let same = |&&(at, _, next): &&(i64, usize, Asked)| {
                        at == frame + latency
                            && matches!(next, Asked::Strike { key: next, .. } if next == key)
                    };
                    if asked.get(i + 1).as_ref().is_some_and(same) {
                        continue;
                    }
                    if !inside {
                        self.phrases.push(Phrase {
                            start: frame,
                            end: frame,
                            first: self.events.len(),
                            pedal: pedals_down > 0,
                            fast,
                            turn,
                        });
                        if self.phrases.len() == 1 {
                            self.start = frame + latency;
                        }
                    }
                    ringing = true;
                    turn = turn.wrapping_add(1);
                    What::Strike { key, velocity }
                }
            };
            if !inside && !matches!(what, What::Strike { .. }) {
                continue;
            }
            self.events.push(Event { frame, what });
            // The pedal also catches what is still dying away.
            ringing |= what == What::Pedal(true);
            if ringing && keys == 0 && pedals_down == 0 {
                ringing = false;
                quiet_at = frame + tail;
                if let Some(phrase) = self.phrases.last_mut() {
                    phrase.end = quiet_at;
                }
            }
        }
    }

    /// Where the last phrase has died away.
    pub fn end(&self) -> i64 {
        self.phrases.last().map_or(self.start, |p| p.end)
    }

    /// Whether something sounds just before `frame` and goes on after it.
    pub fn sounds_across(&self, frame: i64) -> bool {
        // It is told that much before it sounds.
        let latency = self.phrases.first().map_or(0, |p| self.start - p.start);
        self.phrases
            .iter()
            .any(|p| p.start + latency < frame && p.end > frame)
    }

    /// The number of the event after `phrase`'s last.
    fn last_event(&self, phrase: usize) -> usize {
        let next = self.phrases.get(phrase + 1);
        next.map_or(self.events.len(), |p| p.first)
    }
}

/// The instrument of a part or lane with these note clips, and what it leaves
/// out, in plain words.
pub(crate) fn track(
    part: &Part,
    lane: Option<usize>,
    clips: &[(&NoteClip, i64)],
    map: &TempoMap,
    library: Option<Library>,
    said: &mut Vec<String>,
) -> Option<NoteTrack> {
    let lane = lane.map(|i| &part.lanes[i]);
    let place = lane.map_or(&part.name, |l| &l.name);
    let instrument = lane.map_or(&part.instrument, |l| &l.instrument);
    let Some(instrument) = instrument else {
        said.push(format!(
            "{place:?} has notes and no instrument to play them"
        ));
        return None;
    };
    let kind = instrument.known_kind().ok()?.name();
    let sound = instrument.sound()?;
    if matches!(sound, Sound::Sampler { .. }) && library.is_none() {
        return None;
    }
    let level = instrument.level_centi_db();
    let (track, unplayed) = NoteTrack::new(sound, library, level, clips, map);
    if unplayed.notes > 0 {
        let [low, high] = instrument.sound()?.keys();
        said.push(format!(
            "{place:?}: the {kind} has the keys {low} to {high}; {} of its notes are outside them \
             and not played",
            unplayed.notes
        ));
    }
    if !unplayed.controllers.is_empty() {
        let numbers: Vec<_> = unplayed.controllers.iter().map(u8::to_string).collect();
        said.push(format!(
            "{place:?}: the {kind} does not follow controller {}",
            numbers.join(", ")
        ));
    }
    track
}

/// Instruments and settings of the song that this version does not have.
pub(crate) fn notes(song: &Song) -> Vec<String> {
    let mut notes = Vec::new();
    for part in &song.parts {
        let lanes = part.lanes.iter().map(|l| (&l.name, &l.instrument));
        for (place, instrument) in std::iter::once((&part.name, &part.instrument)).chain(lanes) {
            let Some(instrument) = instrument else {
                continue;
            };
            let unknown = instrument.unknown_settings();
            match instrument.known_kind() {
                Err(kind) => notes.push(format!(
                    "{place:?} has an instrument this version does not have, {kind:?}; its notes \
                     are not played"
                )),
                Ok(kind) if !unknown.is_empty() => notes.push(format!(
                    "{place:?}: this version does not have these settings of the {}: {}",
                    kind.name(),
                    unknown.join(", ")
                )),
                Ok(_) => {}
            }
        }
    }
    notes
}

pub(crate) enum Machine {
    Organ {
        organ: Box<Organ>,
        manual: Manual,
        /// The speaker, and its speed until it is told another.
        rotary: Option<(Box<RotarySpeaker>, RotarySpeed)>,
    },
    ElectricPiano(Box<ElectricPiano>),
    Synth(Box<Synth>),
    Sampler(Box<Sampler>),
    Nothing,
}

#[nonblocking]
fn speed(fast: bool) -> RotarySpeed {
    if fast {
        RotarySpeed::Fast
    } else {
        RotarySpeed::Slow
    }
}

impl Machine {
    /// For a sampler also the half that reads its disk, which has to be served
    /// while it plays. Without its library it is silent for good.
    pub fn new(
        sound: &Sound,
        library: Option<&Library>,
        rate: SampleRate,
    ) -> (Self, Option<SampleStreamer>) {
        let machine = match sound {
            Sound::Sampler { .. } => {
                let Some(library) = library else {
                    return (Self::Nothing, None);
                };
                let (sampler, disk) = library.sampler(rate, MOST_FILES);
                return (Self::Sampler(Box::new(sampler)), Some(disk));
            }
            Sound::Organ {
                manual,
                settings,
                rotary,
            } => Self::Organ {
                organ: Box::new(Organ::new(rate, *settings)),
                manual: *manual,
                rotary: rotary.map(|speed| (Box::new(RotarySpeaker::new(rate)), speed)),
            },
            Sound::ElectricPiano(s) => Self::ElectricPiano(Box::new(ElectricPiano::new(rate, *s))),
            Sound::Synth(s) => Self::Synth(Box::new(Synth::new(rate, *s))),
        };
        (machine, None)
    }

    /// How many frames after it is told of a note the note sounds.
    pub fn latency(&self) -> usize {
        match self {
            Self::Organ { organ, .. } => organ.latency_frames(),
            Self::ElectricPiano(piano) => piano.latency_frames(),
            Self::Synth(_) | Self::Sampler(_) | Self::Nothing => 0,
        }
    }

    /// Silent and as new, with the pedal and the speaker as they should be. The
    /// round robins of a sampler are as after `turn` strikes: a drum that is hit
    /// now and then is not to sound the same each time.
    #[nonblocking]
    pub fn reset(&mut self, pedal: bool, fast: Option<bool>, turn: u32) {
        match self {
            Self::Organ { organ, rotary, .. } => {
                organ.reset();
                if let Some((speaker, start)) = rotary {
                    speaker.set_speed(fast.map_or(*start, speed));
                    speaker.reset();
                }
            }
            Self::ElectricPiano(piano) => piano.reset(),
            Self::Synth(synth) => synth.reset(),
            Self::Sampler(sampler) => sampler.reset(turn),
            Self::Nothing => {}
        }
        if pedal {
            self.tell(What::Pedal(true));
        }
    }

    /// Whether [`Self::set`] can turn `from` into `to` under held keys.
    pub fn adjusts(from: &Sound, to: &Sound) -> bool {
        match (from, to) {
            (
                Sound::Organ { manual, rotary, .. },
                Sound::Organ {
                    manual: to_manual,
                    rotary: to_rotary,
                    ..
                },
            ) => manual == to_manual && rotary.is_some() == to_rotary.is_some(),
            (Sound::ElectricPiano(from), Sound::ElectricPiano(to)) => from.kind == to.kind,
            (Sound::Synth(_), Sound::Synth(_)) => true,
            _ => from == to,
        }
    }

    /// Glides to the settings of `sound`, which it [`adjusts`](Self::adjusts)
    /// to. What is held goes on.
    #[nonblocking]
    pub fn set(&mut self, sound: &Sound) {
        match (self, sound) {
            (
                Self::Organ { organ, rotary, .. },
                Sound::Organ {
                    settings,
                    rotary: to,
                    ..
                },
            ) => {
                organ.set(*settings);
                if let (Some((speaker, start)), Some(to)) = (rotary, *to) {
                    if *start != to {
                        *start = to;
                        speaker.set_speed(to);
                    }
                }
            }
            (Self::ElectricPiano(piano), Sound::ElectricPiano(settings)) => piano.set(*settings),
            (Self::Synth(synth), Sound::Synth(settings)) => synth.set(*settings),
            _ => {}
        }
    }

    #[nonblocking]
    pub fn tell(&mut self, what: What) {
        let key_event = match what {
            What::LetGo(key) => KeyEvent::NoteOff { key },
            What::Strike { key, velocity } => KeyEvent::NoteOn { key, velocity },
            What::Pedal(down) => KeyEvent::Sustain(down),
            What::Fast(fast) => {
                if let Self::Organ {
                    rotary: Some((speaker, _)),
                    ..
                } = self
                {
                    speaker.set_speed(speed(fast));
                }
                return;
            }
        };
        match self {
            Self::Organ { organ, manual, .. } => {
                let manual = *manual;
                match what {
                    What::LetGo(key) => organ.event(OrganEvent::NoteOff { manual, key }),
                    What::Strike { key, .. } => organ.event(OrganEvent::NoteOn { manual, key }),
                    _ => {}
                }
            }
            Self::ElectricPiano(piano) => piano.event(key_event),
            Self::Synth(synth) => synth.event(key_event),
            Self::Sampler(sampler) => sampler.tell(match what {
                What::Strike { key, velocity } => MidiMessage::NoteOn {
                    channel: 0,
                    key,
                    velocity,
                },
                What::LetGo(key) => MidiMessage::NoteOff {
                    channel: 0,
                    key,
                    velocity: 64,
                },
                What::Pedal(_) | What::Fast(_) => MidiMessage::ControlChange {
                    channel: 0,
                    controller: SUSTAIN_PEDAL,
                    value: if what == What::Pedal(true) { 127 } else { 0 },
                },
            }),
            Self::Nothing => {}
        }
    }

    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        match self {
            Self::Organ { organ, rotary, .. } => {
                organ.process(left, right, &[]);
                if let Some((speaker, _)) = rotary {
                    speaker.process(left, right);
                }
            }
            Self::ElectricPiano(piano) => piano.process(left, right, &[]),
            Self::Synth(synth) => synth.process(left, right, &[]),
            Self::Sampler(sampler) => sampler.process(left, right, &[]),
            Self::Nothing => {
                left.fill(0.0);
                right.fill(0.0);
            }
        }
    }
}

/// Files that each sampler of a song keeps open. It waits for its disk, so this
/// can be few: an app may have 256 open at once.
const MOST_FILES: usize = 8;
/// Frames a sampler plays between two visits to its disk.
const IN_STEP: usize = 64;

/// An instrument playing a [`NoteTrack`], always the same one.
pub(crate) struct NotePlayer {
    machine: Machine,
    /// Reads for a sampler, in step with it.
    disk: Option<SampleStreamer>,
    gain: f64,
    /// The next frame to play. `None` after a jump.
    at: Option<i64>,
    /// The phrase `at` is in or before, and whether it has begun.
    phrase: usize,
    begun: bool,
    /// The next event.
    event: usize,
    out: [Vec<f32>; 2],
}

impl NotePlayer {
    pub fn new(track: &NoteTrack) -> Self {
        let (machine, disk) = Machine::new(&track.sound, track.library.as_ref(), track.rate);
        Self {
            machine,
            disk,
            gain: f64::from(gain_from_centi_db(track.level_centi_db)),
            at: None,
            phrase: 0,
            begun: false,
            event: 0,
            out: [Vec::new(), Vec::new()],
        }
    }

    /// The next frame may be any.
    pub fn jump(&mut self) {
        self.at = None;
    }

    /// Plays unheard towards `frame`, at most `most` frames, and says whether it
    /// is there. After a jump it starts with the phrase that sounds at `frame`,
    /// or if that began more than `reach` before it, there, with the keys that
    /// are held struck again.
    pub fn catch_up(&mut self, track: &NoteTrack, frame: i64, most: usize, reach: i64) -> bool {
        let at = match self.at {
            Some(at) => at,
            None => self.start(track, frame, reach),
        };
        let to = frame.min(at + most as i64);
        self.play(track, at, to, None);
        to == frame
    }

    /// Adds the next frames into `sum`.
    pub fn add(&mut self, track: &NoteTrack, sum: &mut [[f64; 2]]) {
        if let Some(at) = self.at {
            self.play(track, at, at + sum.len() as i64, Some(sum));
        }
    }

    /// Finds where to start for `frame`.
    fn start(&mut self, track: &NoteTrack, frame: i64, reach: i64) -> i64 {
        self.phrase = track.phrases.partition_point(|p| p.end <= frame);
        self.begun = false;
        let Some(phrase) = track.phrases.get(self.phrase) else {
            return frame;
        };
        if phrase.start >= frame.saturating_sub(reach) {
            return phrase.start.min(frame);
        }
        let from = frame - reach;
        // Keys in the order they were struck, and whether they are still held.
        let mut down: Vec<(u8, u8, bool)> = Vec::new();
        let (mut pedal, mut fast, mut turn) = (phrase.pedal, phrase.fast, phrase.turn);
        self.event = phrase.first;
        while let Some(event) = track.events.get(self.event).filter(|e| e.frame < from) {
            match event.what {
                What::Strike { key, velocity } => {
                    turn = turn.wrapping_add(1);
                    down.retain(|d| d.0 != key);
                    down.push((key, velocity, true));
                }
                What::LetGo(key) => {
                    for d in down.iter_mut().filter(|d| d.0 == key) {
                        d.2 = false;
                    }
                }
                What::Pedal(is_down) => pedal = is_down,
                What::Fast(is_fast) => fast = Some(is_fast),
            }
            down.retain(|d| d.2 || pedal);
            self.event += 1;
        }
        self.begun = true;
        self.machine.reset(pedal, fast, turn);
        for &(key, velocity, held) in &down {
            self.machine.tell(What::Strike { key, velocity });
            if !held {
                self.machine.tell(What::LetGo(key));
            }
        }
        from
    }

    fn play(&mut self, track: &NoteTrack, mut at: i64, to: i64, mut into: Option<&mut [[f64; 2]]>) {
        let from = at;
        while let Some(phrase) = track.phrases.get(self.phrase).filter(|_| at < to) {
            if !self.begun {
                if phrase.start >= to {
                    break;
                }
                at = phrase.start;
                self.machine.reset(phrase.pedal, phrase.fast, phrase.turn);
                self.begun = true;
                self.event = phrase.first;
            }
            let last = track.last_event(self.phrase);
            let events = &track.events[..last];
            while let Some(event) = events.get(self.event).filter(|e| e.frame <= at) {
                self.machine.tell(event.what);
                self.event += 1;
            }
            let next = events.get(self.event).map_or(phrase.end, |e| e.frame);
            let until = next.min(phrase.end).min(to);
            let frames = (until - at) as usize;
            let [left, right] = &mut self.out;
            left.resize(frames, 0.0);
            right.resize(frames, 0.0);
            match &mut self.disk {
                Some(disk) => {
                    let blocks = left.chunks_mut(IN_STEP).zip(right.chunks_mut(IN_STEP));
                    for (left, right) in blocks {
                        self.machine.process(left, right);
                        disk.fill();
                    }
                }
                None => self.machine.process(left, right),
            }
            if let Some(sum) = &mut into {
                let sum = &mut sum[(at - from) as usize..];
                for (sum, (&l, &r)) in sum.iter_mut().zip(left.iter().zip(&*right)) {
                    sum[0] += f64::from(l) * self.gain;
                    sum[1] += f64::from(r) * self.gain;
                }
            }
            at = until;
            if at == phrase.end {
                self.phrase += 1;
                self.begun = false;
            }
        }
        self.at = Some(to);
    }
}
