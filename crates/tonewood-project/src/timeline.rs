//! Where an arrangement's musical positions fall in time: builds the
//! [`TempoMap`] the audio side reads. Run off the audio thread, and again after
//! an edit.

use tonewood_dsp::{MeterChange, SampleRate, TempoChange, TempoMap};

use crate::model::{Id, Position, Section, Song};

/// A section as it lies in the arrangement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub section: Id,
    pub start_tick: i64,
    pub length_ticks: i64,
}

#[derive(Debug, Clone)]
pub struct Timeline {
    map: TempoMap,
    sections: Vec<Placed>,
}

/// The tempo of one section starting at `start`.
fn tempo_of(section: &Section, start: i64, song_milli_bpm: u32, out: &mut Vec<TempoChange>) {
    let hold = |tick, milli_bpm| TempoChange {
        tick,
        milli_bpm,
        bend: None,
    };
    let Some(first) = section.tempo.first() else {
        out.push(hold(start, song_milli_bpm));
        return;
    };
    if first.tick > 0 {
        out.push(hold(start, first.milli_bpm));
    }
    let last = section.tempo.len() - 1;
    out.extend(section.tempo.iter().enumerate().map(|(i, p)| TempoChange {
        tick: start + p.tick,
        milli_bpm: p.milli_bpm,
        // Never towards the next section's tempo.
        bend: p.bend.filter(|_| i < last),
    }));
}

impl Timeline {
    /// The timeline of one arrangement of a valid song. With no sections it is
    /// the song's tempo and signature throughout.
    pub fn new(song: &Song, arrangement: Id, rate: SampleRate) -> Result<Self, String> {
        let header = &song.header;
        let order = &song
            .arrangement(arrangement)
            .ok_or_else(|| format!("no arrangement {arrangement}"))?
            .order;
        let mut sections = Vec::with_capacity(order.len());
        let mut tempo = Vec::new();
        let mut meters = Vec::new();
        let mut start = 0_i64;
        for &id in order {
            let section = song.section(id).ok_or_else(|| format!("no section {id}"))?;
            sections.push(Placed {
                section: id,
                start_tick: start,
                length_ticks: section.length_ticks,
            });
            tempo_of(section, start, header.tempo_milli_bpm, &mut tempo);
            let first = section
                .time_signature
                .as_ref()
                .unwrap_or(&header.time_signature);
            meters.push(MeterChange {
                tick: start,
                beats: first.beats,
                unit: first.unit,
            });
            meters.extend(section.signatures.iter().map(|c| MeterChange {
                tick: start + c.tick,
                beats: c.beats,
                unit: c.unit,
            }));
            start = start.saturating_add(section.length_ticks);
        }
        if order.is_empty() {
            tempo.push(TempoChange {
                tick: 0,
                milli_bpm: header.tempo_milli_bpm,
                bend: None,
            });
            meters.push(MeterChange {
                tick: 0,
                beats: header.time_signature.beats,
                unit: header.time_signature.unit,
            });
        }
        let map = TempoMap::new(rate, &tempo, &meters).map_err(|e| e.to_string())?;
        Ok(Self { map, sections })
    }

    pub fn map(&self) -> &TempoMap {
        &self.map
    }

    /// The sections in playing order.
    pub fn sections(&self) -> &[Placed] {
        &self.sections
    }

    /// Ticks where the sections start, as section cues want them.
    pub fn section_starts(&self) -> Vec<i64> {
        self.sections.iter().map(|s| s.start_tick).collect()
    }

    /// The tick just after the last section.
    pub fn end_tick(&self) -> i64 {
        self.sections
            .last()
            .map_or(0, |s| s.start_tick.saturating_add(s.length_ticks))
    }

    /// `tick` counted from the start of the section it is in, so that it moves
    /// with it; from the song's start outside all sections.
    pub fn position_of(&self, tick: i64) -> Position {
        self.sections
            .iter()
            .find(|s| (s.start_tick..s.start_tick.saturating_add(s.length_ticks)).contains(&tick))
            .map_or(Position::in_song(tick), |s| {
                Position::in_section(s.section, tick - s.start_tick)
            })
    }

    /// Ticks from the song start to `at`; `None` if its section is not in this
    /// arrangement. Negative before the song starts.
    pub fn tick_of(&self, at: &Position) -> Option<i64> {
        match at.section {
            None => Some(at.tick),
            Some(id) => self
                .sections
                .iter()
                .find(|s| s.section == id)
                .map(|s| s.start_tick.saturating_add(at.tick)),
        }
    }
}
