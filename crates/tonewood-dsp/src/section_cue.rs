//! Headphone section cues ("Bridge — 2, 3, 4", Spec Section 4): in the last bar
//! before a section, its name on the downbeat and a count on each further beat.
//!
//! Cues are for the performer only, so the one way to hear them is
//! [`SectionCues::mix_into_cue`], which is handed the headphone cue bus. They
//! are off until enabled.
//!
//! Everything is placed in samples when this is built, and rendering depends
//! only on the position, so block size and jumps cannot change it.

use std::sync::Arc;

use rtsan_standalone::nonblocking;

use crate::sample_rate::SampleRate;
use crate::tempo_map::TempoMap;

/// Longest fade of a sound that does not fit before the next beat.
const FADE_SECS: f64 = 0.03;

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
    /// The next beat, or the section: the sound is silent from here.
    end: i64,
    sound: Arc<[f32]>,
}

/// The cues of one arrangement. Holds the speech buffers, so drop it off the
/// audio thread.
pub struct SectionCues {
    /// In order, not overlapping.
    slots: Box<[Slot]>,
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
    /// is a chime.
    pub fn new(map: &TempoMap, section_starts: &[i64], spoken: Option<&SpokenCues>) -> Self {
        let rate = map.sample_rate();
        let name_chime = chime(rate, &[880.0, 1318.5], 0.4, 0.4);
        let count_chime = chime(rate, &[659.25], 0.12, 0.25);
        let mut slots: Vec<Slot> = Vec::new();
        for (section, &start) in section_starts.iter().enumerate().skip(1) {
            // The bar that ends where the section starts, short or not.
            let mut tick = map.beat_at(start - 1).bar_tick;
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
                slots.push(Slot {
                    start: map.sample_of(tick),
                    end: map.sample_of(next),
                    sound: said.unwrap_or_else(|| chimed.clone()),
                });
                tick = next;
            }
        }
        Self {
            slots: slots.into_boxed_slice(),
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

    /// Adds the cues from sample `frame` on to every channel of the headphone
    /// cue bus.
    #[nonblocking]
    pub fn mix_into_cue(&self, frame: i64, cue: &mut [&mut [f32]]) {
        if !self.enabled {
            return;
        }
        for channel in cue.iter_mut() {
            let end = frame.saturating_add(channel.len() as i64);
            let first = self.slots.partition_point(|s| s.end <= frame);
            for slot in self.slots[first..].iter().take_while(|s| s.start < end) {
                let length = slot.sound.len() as i64;
                let cut = slot.start + length > slot.end;
                let fade = self.fade.min((slot.end - slot.start) / 2).max(1);
                let from = slot.start.max(frame);
                let to = end.min(slot.end).min(slot.start + length);
                for now in from..to {
                    // Reaches zero on the slot's last sample.
                    let gain = if cut {
                        ((slot.end - 1 - now) as f32 / fade as f32).min(1.0)
                    } else {
                        1.0
                    };
                    channel[(now - frame) as usize] +=
                        slot.sound[(now - slot.start) as usize] * gain;
                }
            }
        }
    }
}
