//! Real-time audio engine kernel combining lock-free MPSC commands, atomic
//! parameter smoothing, 32-bit float track processing, 64-bit double master
//! bus summing, and lock-free SPSC metering feedback.

use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{FolkChordSynthesizer, MasterBusAccumulator64, PlanarAudioBuffer, SampleRate};

use crate::params::{
    ParamId, ParamSmootherBank, ParameterBank, DEFAULT_PARAM_COUNT, DEFAULT_SMOOTHING_MS,
    PARAM_MASTER_GAIN, PARAM_PARALLEL_BLEND, PARAM_TRACK_GAIN,
};
use crate::queue::{
    mpsc_channel, spsc_channel, MpscConsumer, MpscProducer, SpscConsumer, SpscProducer,
};

/// Default channel ceiling for the Phase 1.1 kernel engine.
pub const DEFAULT_MAX_CHANNELS: usize = 64;
/// Default lock-free command queue capacity.
pub const DEFAULT_COMMAND_QUEUE_CAPACITY: usize = 1024;
/// Default lock-free meter telemetry queue capacity.
pub const DEFAULT_METER_QUEUE_CAPACITY: usize = 256;
/// Maximum number of commands drained per audio callback block.
const MAX_COMMANDS_PER_BLOCK: usize = 256;

/// Construction parameters for [`build_engine`].
#[derive(Debug, Clone, Copy)]
pub struct EngineConfig {
    pub sample_rate: SampleRate,
    pub num_channels: usize,
    pub max_frames: usize,
    pub param_count: usize,
    pub command_queue_capacity: usize,
    pub meter_queue_capacity: usize,
    pub smoothing_ms: f32,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            sample_rate: SampleRate::Hz48000,
            num_channels: 2,
            max_frames: 512,
            param_count: DEFAULT_PARAM_COUNT,
            command_queue_capacity: DEFAULT_COMMAND_QUEUE_CAPACITY,
            meter_queue_capacity: DEFAULT_METER_QUEUE_CAPACITY,
            smoothing_ms: DEFAULT_SMOOTHING_MS,
        }
    }
}

/// Lock-free commands dispatched from UI/MIDI/CLI threads to the audio thread.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EngineCommand {
    SetTransportPlaying(bool),
    SetParamImmediate { id: ParamId, value: f32 },
    SetParamSmoothed { id: ParamId, value: f32 },
    SetBypass(bool),
    SetSyntheticChord(bool),
    ResetTransport,
}

/// Per-block metering telemetry sent back to non-RT threads via SPSC queue.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MeterSnapshot {
    pub transport_frame: u64,
    pub peak_linear: f32,
    pub rms_linear: f32,
    pub frames_processed: u32,
    pub playing: bool,
    pub bypassed: bool,
    pub commands_drained: u32,
}

/// Audio-thread-owned real-time processing engine.
pub struct KernelEngine {
    config: EngineConfig,
    commands: MpscConsumer<EngineCommand>,
    meters: SpscProducer<MeterSnapshot>,
    params: Arc<ParameterBank>,
    smoothers: ParamSmootherBank,
    dry_buffer: PlanarAudioBuffer,
    wet_buffer: PlanarAudioBuffer,
    master_bus: MasterBusAccumulator64,
    chord_synth: FolkChordSynthesizer,
    transport_frame: u64,
    playing: bool,
    bypassed: bool,
    synthetic_chord: bool,
}

/// Non-real-time controller handle used by UI, MIDI, FFI, and `daw-cli`.
pub struct KernelController {
    commands: MpscProducer<EngineCommand>,
    meters: SpscConsumer<MeterSnapshot>,
    params: Arc<ParameterBank>,
}

impl KernelController {
    /// Returns a cloneable lock-free command producer for additional threads.
    pub fn command_producer(&self) -> MpscProducer<EngineCommand> {
        self.commands.clone()
    }

    /// Enqueues an [`EngineCommand`] onto the lock-free MPSC ring buffer.
    #[inline]
    #[nonblocking]
    pub fn send_command(&self, cmd: EngineCommand) -> Result<(), EngineCommand> {
        self.commands.try_push(cmd)
    }

    /// Updates a parameter target directly in the shared atomic parameter bank.
    #[inline]
    #[nonblocking]
    pub fn set_param_target(&self, id: ParamId, value: f32) {
        self.params.set_target(id, value);
    }

    /// Reads the current atomic parameter target.
    #[inline]
    #[nonblocking]
    pub fn get_param_target(&self, id: ParamId) -> f32 {
        self.params.get_target(id)
    }

    /// Pops the next queued [`MeterSnapshot`] without blocking.
    #[inline]
    #[nonblocking]
    pub fn poll_meter(&mut self) -> Option<MeterSnapshot> {
        self.meters.try_pop()
    }
}

/// Pre-allocates all buffers, queues, smoothers, and synthesizers, returning
/// the split `(audio_thread_engine, control_handle)` pair.
pub fn build_engine(config: EngineConfig) -> (KernelEngine, KernelController) {
    let ch = config.num_channels.clamp(1, DEFAULT_MAX_CHANNELS);
    let max_frames = config.max_frames.max(1);
    let normalized = EngineConfig {
        num_channels: ch,
        max_frames,
        ..config
    };

    let (cmd_tx, cmd_rx) = mpsc_channel(normalized.command_queue_capacity);
    let (meter_tx, meter_rx) = spsc_channel(normalized.meter_queue_capacity);
    let params = Arc::new(ParameterBank::new(normalized.param_count));
    let smoothers =
        ParamSmootherBank::new(&params, normalized.smoothing_ms, normalized.sample_rate);

    let engine = KernelEngine {
        config: normalized,
        commands: cmd_rx,
        meters: meter_tx,
        params: Arc::clone(&params),
        smoothers,
        dry_buffer: PlanarAudioBuffer::new(ch, max_frames),
        wet_buffer: PlanarAudioBuffer::new(ch, max_frames),
        master_bus: MasterBusAccumulator64::new(ch, max_frames),
        chord_synth: FolkChordSynthesizer::new(normalized.sample_rate),
        transport_frame: 0,
        playing: false,
        bypassed: false,
        synthetic_chord: false,
    };

    let controller = KernelController {
        commands: cmd_tx,
        meters: meter_rx,
        params,
    };

    (engine, controller)
}

impl KernelEngine {
    #[inline]
    #[nonblocking]
    pub fn config(&self) -> EngineConfig {
        self.config
    }

    #[inline]
    #[nonblocking]
    pub fn transport_frame(&self) -> u64 {
        self.transport_frame
    }

    #[inline]
    #[nonblocking]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    #[inline]
    #[nonblocking]
    pub fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    #[inline]
    #[nonblocking]
    fn drain_commands(&mut self) -> u32 {
        let mut drained = 0_u32;
        for _ in 0..MAX_COMMANDS_PER_BLOCK {
            let Some(cmd) = self.commands.try_pop() else {
                break;
            };
            drained += 1;
            match cmd {
                EngineCommand::SetTransportPlaying(playing) => {
                    self.playing = playing;
                }
                EngineCommand::SetParamImmediate { id, value } => {
                    self.params.set_target(id, value);
                    self.smoothers.snap_param(id, value);
                }
                EngineCommand::SetParamSmoothed { id, value } => {
                    self.params.set_target(id, value);
                }
                EngineCommand::SetBypass(bypassed) => {
                    self.bypassed = bypassed;
                }
                EngineCommand::SetSyntheticChord(enabled) => {
                    self.synthetic_chord = enabled;
                }
                EngineCommand::ResetTransport => {
                    self.transport_frame = 0;
                    self.chord_synth.reset();
                }
            }
        }
        drained
    }

    /// Real-time audio callback entry point.
    ///
    /// Strictly zero heap allocation, zero locks, zero syscalls, and guarded by
    /// Clang/LLVM RealtimeSanitizer (`#[rtsan_standalone::nonblocking]`).
    #[nonblocking]
    pub fn process_block(
        &mut self,
        inputs: &[&[f32]],
        outputs: &mut [&mut [f32]],
        num_frames: usize,
    ) {
        let frames = num_frames.min(self.config.max_frames);
        let commands_drained = self.drain_commands();
        let ch_count = self.config.num_channels;

        // 1. Capture dry input signal (32-bit float).
        self.dry_buffer.copy_from_slices(inputs, frames);

        // Optionally mix in deterministic Open-G chord synthesizer for headless testing.
        if self.synthetic_chord && frames > 0 {
            for frame in 0..frames {
                let (l, r) = self.chord_synth.next_stereo();
                for ch in 0..ch_count {
                    let s = match ch {
                        0 => l,
                        1 => r,
                        _ => 0.5 * (l + r),
                    };
                    self.dry_buffer.channel_mut(ch, frames)[frame] += s;
                }
            }
        }

        // 2. Process into master bus (64-bit double-precision summing).
        self.master_bus.clear(frames);

        if self.bypassed {
            for ch in 0..ch_count {
                let dry = self.dry_buffer.channel(ch, frames);
                self.master_bus.accumulate_scaled(ch, dry, 1.0_f64);
            }
        } else {
            for frame in 0..frames {
                let track_gain = self.smoothers.next_smoothed(PARAM_TRACK_GAIN, &self.params);
                let blend = self
                    .smoothers
                    .next_smoothed(PARAM_PARALLEL_BLEND, &self.params)
                    .clamp(0.0, 1.0) as f64;
                let master_gain =
                    self.smoothers
                        .next_smoothed(PARAM_MASTER_GAIN, &self.params) as f64;

                for ch in 0..ch_count {
                    let dry_sample = self.dry_buffer.channel(ch, frames)[frame];
                    let wet_sample = dry_sample * track_gain;
                    self.wet_buffer.channel_mut(ch, frames)[frame] = wet_sample;
                    self.master_bus.accumulate_parallel_blend_sample(
                        ch,
                        frame,
                        dry_sample,
                        wet_sample,
                        blend,
                        master_gain,
                    );
                }
            }
        }

        // 3. Downcast 64f master bus to 32f outputs and compute metering telemetry.
        let mut peak = 0.0_f64;
        let mut sum_sq = 0.0_f64;
        let mut total_samples = 0_usize;

        for (ch, dst) in outputs.iter_mut().enumerate().take(ch_count) {
            let n = dst.len().min(frames);
            self.master_bus.write_to_f32(ch, &mut dst[..n]);
            for &s in dst[..n].iter() {
                let v = s as f64;
                let a = v.abs();
                if a > peak {
                    peak = a;
                }
                sum_sq += v * v;
            }
            total_samples += n;
        }
        // Zero any extra caller output buffers beyond engine channel count.
        for dst in outputs.iter_mut().skip(ch_count) {
            let n = dst.len().min(frames);
            dst[..n].fill(0.0);
        }

        if self.playing {
            self.transport_frame = self.transport_frame.wrapping_add(frames as u64);
        }

        let rms = if total_samples > 0 {
            (sum_sq / total_samples as f64).sqrt()
        } else {
            0.0
        };

        // Never block if telemetry consumer falls behind.
        let _ = self.meters.try_push(MeterSnapshot {
            transport_frame: self.transport_frame,
            peak_linear: peak as f32,
            rms_linear: rms as f32,
            frames_processed: frames as u32,
            playing: self.playing,
            bypassed: self.bypassed,
            commands_drained,
        });
    }
}
