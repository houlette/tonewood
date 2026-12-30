//! A simulated device for the session tests: planar audio in and out through
//! hardware-style buffers in any stream layout.

#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use tonewood_dsp::SampleRate;
use tonewood_kernel::session::{
    build_session, BlockTime, HalBuffer, SessionCallback, SessionConfig, SessionController,
};
use tonewood_kernel::{
    InputKind, MidiMerger, MonitorSettings, OutputRole, StreamVoice, MAX_MONITOR_CHANNELS,
};

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

pub fn temp_path(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "tonewood_session_{tag}_{}_{}.wav",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Splits `channels` into streams of random width.
pub fn random_layout(rng: &mut Rng, channels: usize) -> Vec<usize> {
    let mut left = channels;
    let mut layout = Vec::new();
    while left > 0 {
        let width = 1 + rng.below(left);
        layout.push(width);
        left -= width;
    }
    layout
}

/// Hardware-style buffers for one stream layout.
pub struct Streams {
    pub data: Vec<Vec<f32>>,
    pub buffers: Vec<HalBuffer>,
}

impl Streams {
    pub fn new(layout: &[usize], frames: usize, fill: f32) -> Self {
        let mut data: Vec<Vec<f32>> = layout.iter().map(|&w| vec![fill; w * frames]).collect();
        let buffers = data
            .iter_mut()
            .zip(layout)
            .map(|(d, &w)| HalBuffer {
                channels: w as u32,
                byte_size: (d.len() * 4) as u32,
                data: d.as_mut_ptr().cast(),
            })
            .collect();
        Self { data, buffers }
    }

    /// Writes planar `channels[..][from..from + frames]`.
    pub fn load(&mut self, channels: &[Vec<f32>], from: usize) {
        let mut first = 0;
        for (d, b) in self.data.iter_mut().zip(&self.buffers) {
            let width = b.channels as usize;
            for (f, frame) in d.chunks_mut(width).enumerate() {
                for (c, s) in frame.iter_mut().enumerate() {
                    *s = channels[first + c][from + f];
                }
            }
            first += width;
        }
    }

    /// Appends each channel's samples to `channels`.
    pub fn collect(&self, channels: &mut [Vec<f32>]) {
        let mut first = 0;
        for (d, b) in self.data.iter().zip(&self.buffers) {
            let width = b.channels as usize;
            for frame in d.chunks(width) {
                for (c, &s) in frame.iter().enumerate() {
                    channels[first + c].push(s);
                }
            }
            first += width;
        }
    }
}

pub struct Rig {
    pub callback: SessionCallback,
    pub ctl: SessionController,
    pub inputs: usize,
    pub outputs: usize,
    pub input_layout: Vec<usize>,
    pub output_layout: Vec<usize>,
    /// Frames processed.
    pub frames: u64,
    pub sleep_offset_ns: u64,
}

/// Input 0 is a mic, input 1 a line input; outputs 0 and 1 are mains, 2 and 3
/// headphones, the rest other.
pub fn settings(inputs: usize, outputs: usize) -> MonitorSettings {
    let mut s = MonitorSettings::new(inputs, outputs);
    for (i, input) in s.inputs.iter_mut().enumerate() {
        input.kind = if i == 0 {
            InputKind::Mic
        } else {
            InputKind::Line
        };
    }
    for (i, role) in s.outputs.iter_mut().enumerate() {
        *role = match i {
            0 | 1 => OutputRole::Mains,
            2 | 3 => OutputRole::Headphones,
            _ => OutputRole::Other,
        };
    }
    s
}

pub fn config(inputs: usize, outputs: usize, capture: &[usize]) -> SessionConfig {
    SessionConfig {
        capture_inputs: capture.to_vec(),
        chunk_frames: 64,
        ..SessionConfig::new(SampleRate::Hz48000, inputs, outputs)
    }
}

impl Rig {
    pub fn new(config: SessionConfig) -> Self {
        let s = settings(
            config.num_inputs.min(MAX_MONITOR_CHANNELS),
            config.num_outputs.min(MAX_MONITOR_CHANNELS),
        );
        Self::with(config, s, Vec::new(), None)
    }

    pub fn with(
        config: SessionConfig,
        settings: MonitorSettings,
        voices: Vec<StreamVoice>,
        midi: Option<MidiMerger>,
    ) -> Self {
        let (inputs, outputs) = (config.num_inputs, config.num_outputs);
        let (callback, ctl) = build_session(config, settings, voices, midi).expect("session");
        Self {
            callback,
            ctl,
            inputs,
            outputs,
            input_layout: vec![inputs],
            output_layout: vec![outputs],
            frames: 0,
            sleep_offset_ns: 0,
        }
    }

    pub fn time(&self) -> BlockTime {
        BlockTime {
            host_ns: self.frames * 1_000_000_000 / 48_000,
            sleep_offset_ns: self.sleep_offset_ns,
        }
    }

    /// One callback of `n` frames from `audio[..][from..]`, appending to `out`.
    pub fn block(&mut self, audio: &[Vec<f32>], from: usize, n: usize, out: &mut [Vec<f32>]) {
        let mut input = Streams::new(&self.input_layout, n, 0.0);
        input.load(audio, from);
        // Stale data in the output buffers must be overwritten.
        let mut output = Streams::new(&self.output_layout, n, 7.0);
        let time = self.time();
        // SAFETY: the buffers own their data and outlive the call.
        unsafe {
            self.callback
                .render(&input.buffers, &mut output.buffers, time)
        };
        self.frames += n as u64;
        output.collect(out);
    }

    /// Runs `frames` of silence in 64-frame callbacks and returns the outputs.
    pub fn silence(&mut self, frames: usize) -> Vec<Vec<f32>> {
        let audio = vec![vec![0.0; frames]; self.inputs];
        self.run(&audio, frames)
    }

    /// Runs the first `frames` of `audio` in 64-frame callbacks and returns the
    /// outputs.
    pub fn run(&mut self, audio: &[Vec<f32>], frames: usize) -> Vec<Vec<f32>> {
        let mut out = vec![Vec::new(); self.outputs];
        for from in (0..frames).step_by(64) {
            self.block(audio, from, (frames - from).min(64), &mut out);
        }
        out
    }
}
