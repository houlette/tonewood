//! The metronome following a [`TempoMap`]: one click on every beat of the
//! signature's unit, accented on the downbeat, voiced like
//! [`ClickGenerator`](crate::ClickGenerator).
//!
//! What it renders depends only on the map and the position, never on what was
//! rendered before, so block size and jumps cannot change it. A jump into the
//! middle of a click plays the rest of that click.

use rtsan_standalone::nonblocking;

use crate::click::{burst_table, ClickConfig};
use crate::tempo_map::TempoMap;

/// Allocation-free while rendering; the two clicks are prepared up front.
pub struct MapClick {
    accent: Box<[f32]>,
    beat: Box<[f32]>,
}

impl MapClick {
    /// Takes the voicing from `config`, ignoring its tempo and beats per bar:
    /// those come from the map. Its sample rate must be the map's.
    pub fn new(config: ClickConfig) -> Self {
        Self {
            accent: burst_table(&config, true),
            beat: burst_table(&config, false),
        }
    }

    /// Overwrites `out` with the mono click from sample `frame` on. Negative
    /// frames are before the song starts (count-in).
    #[nonblocking]
    pub fn render(&self, map: &TempoMap, frame: i64, out: &mut [f32]) {
        out.fill(0.0);
        let end = frame.saturating_add(out.len() as i64);
        let mut now = frame;
        while now < end {
            let beat = map.beat_at(map.tick_at(now));
            let onset = map.sample_of(beat.tick);
            let next = map.sample_of(beat.next_tick);
            if next <= now {
                // Only at the far ends of the map, where ticks are clamped.
                break;
            }
            let click = if beat.beat == 1 {
                &self.accent
            } else {
                &self.beat
            };
            let until = next.min(end);
            let skip = usize::try_from(now - onset).unwrap_or(0);
            let room = (until - now) as usize;
            let at = (now - frame) as usize;
            let tail = click.get(skip..).unwrap_or(&[]);
            let n = room.min(tail.len());
            out[at..at + n].copy_from_slice(&tail[..n]);
            now = until;
        }
    }
}
