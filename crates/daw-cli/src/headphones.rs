//! The headphone feed of a song: its click and section cues, as `daw-cli`
//! renders them offline.

use std::path::Path;

use tonewood_dsp::{
    mix_click, BwfStreamWriter, ClickConfig, ClickRouting, MapClick, SampleRate, SectionCues,
    WavBitDepth, WavSpec,
};
use tonewood_project::{Song, Timeline};

/// Frames rendered at a time when writing a file.
const BLOCK: usize = 4096;

pub struct Headphones {
    pub timeline: Timeline,
    click: MapClick,
    cues: SectionCues,
}

impl Headphones {
    /// For the song's active arrangement. Cues are chimes: the app has speech to
    /// hand in, but this does not.
    pub fn new(song: &Song, rate: SampleRate, cues: bool) -> Result<Self, String> {
        let timeline = Timeline::new(song, song.header.active_arrangement, rate)?;
        let click = MapClick::new(ClickConfig {
            sample_rate: rate,
            ..ClickConfig::default()
        });
        let mut section_cues = SectionCues::new(timeline.map(), &timeline.section_starts(), None);
        section_cues.set_enabled(cues);
        Ok(Self {
            timeline,
            click,
            cues: section_cues,
        })
    }

    /// Length of the arrangement in frames.
    pub fn frames(&self) -> i64 {
        self.timeline.map().sample_of(self.timeline.end_tick())
    }

    /// Adds the block at `frame` to the stereo mains and cue buses. The click
    /// is routed as the engine routes it by default.
    pub fn mix(&self, frame: i64, mains: &mut [&mut [f32]], cue: &mut [&mut [f32]]) {
        let len = cue.first().map_or(0, |c| c.len());
        let mut click = vec![0.0_f32; len];
        self.click.render(self.timeline.map(), frame, &mut click);
        mix_click(&click, ClickRouting::default(), mains, cue);
        self.cues.mix_into_cue(frame, cue);
    }

    /// Writes the cue bus of the whole arrangement as a stereo BWF.
    pub fn write_cue_bus(&self, path: &Path) -> Result<(), String> {
        let rate = self.timeline.map().sample_rate();
        let spec = WavSpec::new(rate, 2, WavBitDepth::Float32);
        let frames = self.frames();
        // Refused before anything is written: a WAV ends at 4 GiB.
        if frames.saturating_mul(8) > i64::from(u32::MAX) - 4096 {
            return Err("the arrangement is too long for a WAV file".to_string());
        }
        let text = |e: tonewood_dsp::WavError| format!("{}: {e}", path.display());
        let mut wav = BwfStreamWriter::create(path, &spec).map_err(text)?;
        let (mut left, mut right) = (vec![0.0_f32; BLOCK], vec![0.0_f32; BLOCK]);
        let mut interleaved = Vec::with_capacity(2 * BLOCK);
        let mut frame = 0;
        while frame < frames {
            let n = (frames - frame).min(BLOCK as i64) as usize;
            left.fill(0.0);
            right.fill(0.0);
            self.mix(frame, &mut [], &mut [&mut left[..n], &mut right[..n]]);
            interleaved.clear();
            interleaved.extend(
                left[..n]
                    .iter()
                    .zip(&right[..n])
                    .flat_map(|(&l, &r)| [l, r]),
            );
            wav.write_interleaved(&interleaved).map_err(text)?;
            frame += n as i64;
        }
        wav.finalize().map_err(text)?;
        Ok(())
    }
}
