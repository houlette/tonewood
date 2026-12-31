//! Real-time-safe DSP primitives, 64-bit summing buses, Broadcast WAV (BWF)
//! I/O, deterministic signal generators, and automated null-cancellation
//! verification utilities for Tonewood.

pub mod amp;
pub mod buffer;
pub mod cabinet;
pub mod carve;
pub mod channel_delay;
pub mod channel_reverb;
pub mod click;
pub mod compressor;
pub mod convolution_reverb;
mod convolve;
pub mod correlation;
pub mod cue;
pub mod de_esser;
pub mod delay;
pub mod dither;
pub mod drum_gate;
pub mod electric_piano;
pub mod eq;
pub mod export_resample;
pub mod flac;
pub mod gain;
mod glide;
pub mod imager;
mod impulse;
pub mod keys;
pub mod limiter;
pub mod loudness;
pub mod map_click;
pub mod master_chain;
pub mod modulation;
pub mod mono_maker;
pub mod multiband;
pub mod organ;
mod oversample;
pub mod pcm_file;
pub mod phase;
pub mod rate_converter;
mod resample;
pub mod reverb;
pub mod rotary;
pub mod sample_rate;
pub mod saturation;
pub mod section_cue;
pub mod signal;
pub mod smoothing;
pub mod spectrum;
mod spoken;
pub mod studio_room;
pub mod synth;
pub mod tempo_map;
pub mod transient;
mod true_peak;
pub mod tuner;
pub mod verify;
pub mod wav;
pub mod wav_stream;
mod wavetable;

pub use amp::{Amp, AmpKind, AmpSettings, AMP_GAIN, AMP_OUTPUT_DB, AMP_TONE_DB};
pub use buffer::{MasterBusAccumulator64, PlanarAudioBuffer};
pub use cabinet::{
    Cabinet, CabinetError, CabinetIr, CabinetSettings, CAB_BLEND, CAB_OUTPUT_DB, MAX_CAB_IR_SECS,
};
pub use carve::{Carve, ClearBand};
pub use channel_delay::{
    ChannelDelay, DelaySettings, DelayTime, NoteFeel, NoteLength, DELAY_BLEND, DELAY_DUCK_DB,
    DELAY_DUCK_RELEASE_MS, DELAY_DUCK_THRESHOLD_DB, DELAY_FEEDBACK, DELAY_HIGH_CUT_HZ,
    DELAY_LOW_CUT_HZ, DELAY_MS,
};
pub use channel_reverb::{
    ChannelReverb, ReverbKind, ReverbSettings, REVERB_BLEND, REVERB_DAMPING_HZ, REVERB_DECAY_SECS,
    REVERB_LOW_CUT_HZ, REVERB_PREDELAY_MS,
};
pub use click::{
    mix_click, ClickConfig, ClickGenerator, ClickRouting, TapTempo, MAX_BPM, MIN_BPM,
    TEMPO_HISTORY_CAPACITY,
};
pub use compressor::{
    Character, Compression, Compressor, COMP_ATTACK_MS, COMP_KEY_LOW_CUT_HZ, COMP_MAKEUP_DB,
    COMP_RATIO, COMP_RELEASE_MS, COMP_THRESHOLD_DB,
};
pub use convolution_reverb::{
    ConvolutionError, ConvolutionIr, ConvolutionReverb, ConvolutionSettings, CONV_BLEND,
    CONV_LOW_CUT_HZ, CONV_PREDELAY_MS, MAX_CONV_IR_SECS,
};
pub use correlation::CorrelationMeter;
pub use cue::tilt_gains;
pub use de_esser::{DeEsser, DeEssing, DE_ESS_HZ, DE_ESS_MOST_DB, DE_ESS_THRESHOLD_DB};
pub use delay::DelayLine;
pub use dither::{Dither, Quantizer};
pub use drum_gate::{
    DrumGate, Gating, GATE_ATTACK_MS, GATE_HOLD_MS, GATE_HYSTERESIS_DB, GATE_KEY_HIGH_CUT_HZ,
    GATE_KEY_LOW_CUT_HZ, GATE_MOST_DB, GATE_RATIO, GATE_RELEASE_MS, GATE_THRESHOLD_DB,
};
pub use electric_piano::{ElectricPiano, PianoKind, PianoSettings, REED_KEYS, TINE_KEYS};
pub use eq::{
    Band, BandKind, Dynamics, Note, ParametricEq, Placement, EQ_GAIN_DB, EQ_HZ, EQ_Q, MAX_EQ_BANDS,
};
pub use export_resample::ExportResampler;
pub use flac::FlacWriter;
pub use gain::{Gain, GainSettings, GAIN_DB, GAIN_TRIM_DB};
pub use imager::{StereoImager, IMAGER_WIDTH};
pub use keys::{KeyEvent, TimedKeyEvent};
pub use limiter::{TruePeakLimiter, MAX_CEILING_DBTP, MIN_CEILING_DBTP};
pub use loudness::{LoudnessMeter, LoudnessReport};
pub use map_click::MapClick;
pub use master_chain::{MasterChain, MasterSettings};
pub use modulation::{
    ModKind, ModRate, Modulation, ModulationSettings, MOD_BLEND, MOD_DEPTH, MOD_FEEDBACK, MOD_HZ,
    MOD_SHAPE, MOD_WIDTH,
};
pub use mono_maker::{MonoMaker, MonoMaking, MONO_HZ};
pub use multiband::{
    Multiband, MultibandBand, MultibandSettings, MAX_MULTIBAND_BANDS, MULTIBAND_HZ,
};
pub use organ::{
    tonewheel_hz, Manual, Organ, OrganEvent, OrganSettings, Percussion, TimedOrganEvent, Vibrato,
    CONTACT_SPREAD_SECS, MANUAL_KEYS, PEDAL_KEYS, PERCUSSION_FAST_SECS, PERCUSSION_SLOW_SECS,
    SCANNER_HZ, TONEWHEELS,
};
pub use pcm_file::{PcmContainer, PcmWriter};
pub use phase::{PhaseMeter, PhaseReport, PhaseVerdict};
pub use rate_converter::RateConverter;
pub use reverb::ComfortReverb;
pub use rotary::{
    RotarySpeaker, RotarySpeed, DRUM_HZ, DRUM_SECS, HORN_HZ, HORN_SECS, ROTARY_CROSSOVER_HZ,
};
pub use sample_rate::{InvalidSampleRateError, SampleRate};
pub use saturation::{Saturation, Saturator, Warmth, SAT_BLEND, SAT_DRIVE_DB, SAT_OUTPUT_DB};
pub use section_cue::{CueVoice, SectionCues, SpokenCues};
pub use signal::{write_dirac_impulse, FolkChordSynthesizer, SineGenerator};
pub use smoothing::OnePoleSmoother;
pub use spectrum::{
    spectrum_hz, Averaging, Spectrum, SpectrumAnalyzer, SPECTRUM_HZ, SPECTRUM_POINTS,
};
pub use spoken::cue_word;
pub use studio_room::{StudioRoom, StudioRooms};
pub use synth::{
    Synth, SynthEnvelope, SynthFilter, SynthFilterKind, SynthLfo, SynthOscillator, SynthPreset,
    SynthSettings, MOST_UNISON, STEAL_SECS, SYNTH_CUTOFF_HZ, SYNTH_LFO_HZ, SYNTH_VOICES,
};
pub use tempo_map::{
    Beat, MeterChange, TempoChange, TempoMap, TempoMapError, MAX_BEND, MAX_MAP_TICK,
    TICKS_PER_QUARTER,
};
pub use transient::{
    Shaping, TransientShaper, SHAPER_ATTACK_DB, SHAPER_ATTACK_MS, SHAPER_OUTPUT_DB,
    SHAPER_SUSTAIN_DB, SHAPER_SUSTAIN_MS,
};
pub use tuner::{Tuner, TunerReading, TUNER_A4_HZ, TUNER_HZ};
pub use verify::{
    compute_null_report, compute_peak_dbfs, compute_rms_dbfs, NullReport, DEFAULT_NULL_GATE_DBFS,
};
pub use wav::{read_bwf_wav, write_bwf_wav, DecodedWav, WavBitDepth, WavError, WavSpec};
pub use wav_stream::{
    decode_interleaved, encode_interleaved, read_bwf_layout, BwfStreamWriter, WavLayout,
};
pub use wavetable::SynthWave;
