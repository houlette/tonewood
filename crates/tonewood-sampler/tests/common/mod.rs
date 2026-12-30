//! Small samples and instruments, made in code.
#![allow(dead_code)]

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use tonewood_dsp::SampleRate;
use tonewood_kernel::MidiMessage;
use tonewood_sampler::{
    render, Instrument, LoadError, LoadOptions, SampleStreamer, Sampler, SamplerConfig,
    SamplerEvent, SamplerStats,
};

/// A folder of its own for one test, removed at the end.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("tonewood_sampler_{}_{n}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).expect("folder");
        Self(path)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        path
    }

    pub fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(name);
        std::fs::write(&path, bytes).expect("write");
        path
    }

    pub fn wav(&self, name: &str, wav: &Wav) -> PathBuf {
        self.write(name, wav.bytes())
    }

    pub fn load(&self, sfz: &str) -> Result<Arc<Instrument>, LoadError> {
        let file = self.write("test.sfz", sfz);
        Instrument::load(file, &LoadOptions::default()).map(Arc::new)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A file to write: 16, 24 or, for floats, 32 bits.
#[derive(Clone)]
pub struct Wav {
    pub bits: u16,
    pub channels: usize,
    pub rate: u32,
    /// Interleaved.
    pub audio: Vec<f32>,
    /// Root note, and the first and last frame of a loop.
    pub smpl: Option<(u32, Option<[u32; 2]>)>,
}

impl Wav {
    pub fn new(audio: Vec<f32>) -> Self {
        Self {
            bits: 32,
            channels: 1,
            rate: 48_000,
            audio,
            smpl: None,
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        let bytes = self.bits / 8;
        let mut data = Vec::new();
        for x in &self.audio {
            match self.bits {
                16 => data.extend(((x * 32_768.0).round() as i16).to_le_bytes()),
                24 => data.extend(&((x * 8_388_607.0).round() as i32).to_le_bytes()[..3]),
                _ => data.extend(x.to_le_bytes()),
            }
        }
        let align = bytes * self.channels as u16;
        let mut out = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        out.extend((if self.bits == 32 { 3_u16 } else { 1 }).to_le_bytes());
        out.extend((self.channels as u16).to_le_bytes());
        out.extend(self.rate.to_le_bytes());
        out.extend((self.rate * u32::from(align)).to_le_bytes());
        out.extend(align.to_le_bytes());
        out.extend(self.bits.to_le_bytes());
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(&data);
        out.resize(out.len().next_multiple_of(2), 0);
        if let Some((root, points)) = self.smpl {
            let mut words = [0_u32; 9];
            words[3] = root;
            words[7] = u32::from(points.is_some());
            let mut words = words.to_vec();
            if let Some([first, last]) = points {
                words.extend([0, 0, first, last, 0, 0]);
            }
            out.extend(b"smpl");
            out.extend((4 * words.len() as u32).to_le_bytes());
            out.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        }
        let size = out.len() as u32 - 8;
        out[4..8].copy_from_slice(&size.to_le_bytes());
        out
    }
}

pub fn sine(hz: f64, rate: u32, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (0.5 * (TAU * hz * i as f64 / f64::from(rate)).sin()) as f32)
        .collect()
}

/// Never zero, and different everywhere.
pub fn noise(samples: usize) -> Vec<f32> {
    let mut state = 0x0bad_5eed_u32;
    (0..samples)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1 << 24) as f32 - 0.499_99
        })
        .collect()
}

/// A sample that is the same all along, so that the output tells which of them
/// play.
pub fn level(value: f32, frames: usize) -> Wav {
    Wav::new(vec![value; frames])
}

pub fn on(key: u8, velocity: u8) -> MidiMessage {
    MidiMessage::NoteOn {
        channel: 0,
        key,
        velocity,
    }
}

pub fn off(key: u8) -> MidiMessage {
    MidiMessage::NoteOff {
        channel: 0,
        key,
        velocity: 64,
    }
}

pub fn cc(controller: u8, value: u8) -> MidiMessage {
    MidiMessage::ControlChange {
        channel: 0,
        controller,
        value,
    }
}

pub fn bend(value: u16) -> MidiMessage {
    MidiMessage::PitchBend { channel: 0, value }
}

pub fn make(instrument: &Arc<Instrument>, voices: usize) -> (Sampler, SampleStreamer) {
    let config = SamplerConfig {
        voices,
        ..SamplerConfig::default()
    };
    Sampler::new(Arc::clone(instrument), config)
}

pub fn play(
    instrument: &Arc<Instrument>,
    events: &[(u64, MidiMessage)],
    frames: usize,
) -> ([Vec<f32>; 2], SamplerStats) {
    let (mut sampler, mut streamer) = make(instrument, 64);
    let audio = render(&mut sampler, &mut streamer, events, frames);
    (audio, sampler.stats().read())
}

/// Like [`play`], in blocks of another size.
pub fn play_in_blocks(
    instrument: &Arc<Instrument>,
    events: &[(u64, MidiMessage)],
    frames: usize,
    block: usize,
    voices: usize,
) -> ([Vec<f32>; 2], SamplerStats) {
    let (mut sampler, mut streamer) = make(instrument, voices);
    let mut audio = [vec![0.0; frames], vec![0.0; frames]];
    let [left, right] = &mut audio;
    for (i, (l, r)) in left
        .chunks_mut(block)
        .zip(right.chunks_mut(block))
        .enumerate()
    {
        let start = (i * block) as u64;
        let here: Vec<SamplerEvent> = events
            .iter()
            .filter(|e| (start..start + l.len() as u64).contains(&e.0))
            .map(|e| SamplerEvent {
                offset: (e.0 - start) as u32,
                message: e.1,
            })
            .collect();
        sampler.process(l, r, &here);
        streamer.fill();
    }
    (audio, sampler.stats().read())
}

pub fn largest_step(audio: &[f32]) -> f32 {
    audio
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max)
}

pub fn config(rate: SampleRate) -> SamplerConfig {
    SamplerConfig {
        rate,
        ..SamplerConfig::default()
    }
}

pub fn failure(result: Result<Arc<Instrument>, LoadError>) -> String {
    match result {
        Ok(_) => panic!("loaded"),
        Err(e) => e.to_string(),
    }
}

pub fn load(path: &Path, options: &LoadOptions) -> Result<Arc<Instrument>, LoadError> {
    Instrument::load(path, options).map(Arc::new)
}
