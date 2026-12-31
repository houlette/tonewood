//! Headphone section cues ("Bridge — 2, 3, 4", Spec Section 4): in the last bar
//! before a section, its name on the downbeat and a count on each further beat.
//!
//! Cues are for the performer only: [`SectionCues::mix_into_cue`] is handed the
//! headphone cue bus, and what [`CueVoice`] makes goes to the monitor engine's
//! `cues`, which reach the headphones alone. They are off until enabled.
//!
//! Everything is placed in samples when this is built, and rendering depends
//! only on the position, so block size and jumps cannot change it. A
//! [`CueVoice`] adds short fades where the transport stops or jumps.

use std::sync::Arc;

use rtsan_standalone::nonblocking;

use crate::sample_rate::SampleRate;
use crate::tempo_map::TempoMap;

/// Longest fade of a sound that does not fit before the next beat.
const FADE_SECS: f64 = 0.03;
/// Fade of a sound cut off, or entered in its middle, by the transport.
const JUMP_SECS: f64 = 0.005;

/// Preloaded mono speech at the map's sample rate. What is missing plays as the
/// built-in chime.
#[derive(Debug, Clone, Default)]
pub struct SpokenCues {
    /// The name of each section, in the order given to [`SectionCues::new`].
    pub names: Vec<Option<Arc<[f32]>>>,
    /// "2", "3", "4" and so on: `counts[0]` is said on beat 2.
    pub counts: Vec<Option<Arc<[f32]>>>,
}

struct Slot {
    start: i64,
    /// The next beat with a sound of its own, or the section: silent from here.
    end: i64,
    sound: Arc<[f32]>,
}

/// The cues of one arrangement. Holds the speech buffers, so drop it off the
/// audio thread.
pub struct SectionCues {
    /// In order, not overlapping.
    slots: Box<[Slot]>,
    rate: SampleRate,
    fade: i64,
    enabled: bool,
}

/// Decaying partials with a short attack, unlike the click's hard onset.
fn chime(rate: SampleRate, partials: &[f64], secs: f64, level: f64) -> Arc<[f32]> {
    let sr = rate.as_f64();
    let len = (secs * sr).round() as usize;
    let attack = 0.004 * sr;
    // Down to -60 dB by the end.
    let decay = (0.001_f64.ln() / len as f64).exp();
    let mut amp = level / partials.len() as f64;
    (0..len)
        .map(|i| {
            let t = i as f64 / sr;
            let wave: f64 = partials
                .iter()
                .map(|hz| (std::f64::consts::TAU * hz * t).sin())
                .sum();
            let sample = wave * amp * (i as f64 / attack).min(1.0);
            amp *= decay;
            sample as f32
        })
        .collect()
}

impl SectionCues {
    /// `section_starts` are the ticks where the arrangement's sections begin,
    /// in order. The first section gets no cue. With `spoken` absent every cue
    /// is a chime. A name too long for its beat goes on instead of the count.
    pub fn new(map: &TempoMap, section_starts: &[i64], spoken: Option<&SpokenCues>) -> Self {
        let rate = map.sample_rate();
        let name_chime = chime(rate, &[880.0, 1318.5], 0.4, 0.4);
        let count_chime = chime(rate, &[659.25], 0.12, 0.25);
        let mut slots: Vec<Slot> = Vec::new();
        for (section, &start) in section_starts.iter().enumerate().skip(1) {
            // The bar that ends where the section starts, short or not.
            let mut tick = map.beat_at(start - 1).bar_tick;
            // Until when a long name is being said.
            let mut busy = i64::MIN;
            while tick < start {
                let beat = map.beat_at(tick);
                let said = spoken.and_then(|s| {
                    let list = if beat.beat == 1 { &s.names } else { &s.counts };
                    let index = match beat.beat {
                        1 => section,
                        n => n as usize - 2,
                    };
                    list.get(index).cloned().flatten()
                });
                let chimed = if beat.beat == 1 {
                    &name_chime
                } else {
                    &count_chime
                };
                let next = beat.next_tick.min(start);
                let (from, end) = (map.sample_of(tick), map.sample_of(next));
                match slots.last_mut() {
                    Some(name) if from < busy => name.end = end,
                    _ => {
                        let sound = said.unwrap_or_else(|| chimed.clone());
                        if beat.beat == 1 {
                            busy = from.saturating_add(sound.len() as i64);
                        }
                        slots.push(Slot {
                            start: from,
                            end,
                            sound,
                        });
                    }
                }
                tick = next;
            }
        }
        Self {
            slots: slots.into_boxed_slice(),
            rate,
            fade: (FADE_SECS * rate.as_f64()) as i64,
            enabled: false,
        }
    }

    #[nonblocking]
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn sample_rate(&self) -> SampleRate {
        self.rate
    }

    /// Adds the cues from sample `frame` on to every channel of the headphone
    /// cue bus.
    #[nonblocking]
    pub fn mix_into_cue(&self, frame: i64, cue: &mut [&mut [f32]]) {
        for channel in cue.iter_mut() {
            self.mix(frame, channel, |_| 1.0);
        }
    }

    /// Adds the cues from sample `frame` on, each frame of `out` times `gain`
    /// of its index.
    #[nonblocking]
    fn mix(&self, frame: i64, out: &mut [f32], gain: impl Fn(usize) -> f32) {
        if !self.enabled {
            return;
        }
        let end = frame.saturating_add(out.len() as i64);
        let first = self.slots.partition_point(|s| s.end <= frame);
        let slots = self.slots.get(first..).unwrap_or_default();
        for slot in slots.iter().take_while(|s| s.start < end) {
            let length = slot.sound.len() as i64;
            let cut = slot.start + length > slot.end;
            let fade = self.fade.min((slot.end - slot.start) / 2).max(1);
            let from = slot.start.max(frame);
            let to = end.min(slot.end).min(slot.start + length);
            for now in from..to {
                let i = (now - frame) as usize;
                let sound = slot.sound.get((now - slot.start) as usize);
                if let (Some(out), Some(sound)) = (out.get_mut(i), sound) {
                    // Reaches zero on the slot's last sample.
                    let faded = if cut {
                        ((slot.end - 1 - now) as f32 / fade as f32).min(1.0)
                    } else {
                        1.0
                    };
                    *out += sound * faded * gain(i);
                }
            }
        }
    }
}

/// Follows the transport through the cues on the audio thread, and fades what
/// a stop or a jump cuts off.
pub struct CueVoice {
    /// The frame that comes next if the transport just goes on.
    next: Option<i64>,
    /// Up to 1 since the last start or jump.
    level: f32,
    /// What is fading out: its next frame and its level.
    leaving: Option<(i64, f32)>,
    step: f32,
}

impl CueVoice {
    pub fn new(rate: SampleRate) -> Self {
        Self {
            next: None,
            level: 0.0,
            leaving: None,
            step: (1.0 / (JUMP_SECS * rate.as_f64())) as f32,
        }
    }

    /// Adds the cues for a transport that moves from `frame` through `out`.
    #[nonblocking]
    pub fn render(&mut self, cues: Option<&SectionCues>, frame: i64, out: &mut [f32]) {
        if out.is_empty() {
            return;
        }
        if self.next != Some(frame) {
            self.leave();
        }
        self.fade_out(cues, out);
        let (level, step) = (self.level, self.step);
        if let Some(cues) = cues {
            cues.mix(frame, out, |i| (level + step * (i + 1) as f32).min(1.0));
        }
        self.level = (level + step * out.len() as f32).min(1.0);
        self.next = Some(frame.saturating_add(out.len() as i64));
    }

    /// Adds what is left of the cues for a transport that stands still.
    #[nonblocking]
    pub fn rest(&mut self, cues: Option<&SectionCues>, out: &mut [f32]) {
        if out.is_empty() {
            return;
        }
        self.leave();
        self.fade_out(cues, out);
    }

    #[nonblocking]
    fn leave(&mut self) {
        if let Some(next) = self.next.take() {
            self.leaving = Some((next, self.level));
        }
        self.level = 0.0;
    }

    #[nonblocking]
    fn fade_out(&mut self, cues: Option<&SectionCues>, out: &mut [f32]) {
        let Some((frame, level)) = self.leaving else {
            return;
        };
        let step = self.step;
        if let Some(cues) = cues {
            cues.mix(frame, out, |i| (level - step * (i + 1) as f32).max(0.0));
        }
        let left = level - step * out.len() as f32;
        self.leaving = (left > 0.0).then(|| (frame.saturating_add(out.len() as i64), left));
    }
}
