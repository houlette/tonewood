//! The streaming multi-sampler (Spec Section 5.3): plays SFZ instruments and
//! plain folders of WAV files.
//!
//! * [`Instrument::load`] reads the instrument off the audio thread. The start
//!   of every sample stays in memory; the rest is read while it plays.
//! * [`Sampler`] is the audio thread's half. It turns MIDI into voices, and
//!   never allocates, locks or touches a file.
//! * [`SampleStreamer`] is the disk's half, on a thread of its own or, for an
//!   offline render, in step with the audio ([`render`]).
//!
//! Instrument files come from anywhere, so nothing in them is trusted: every
//! size is checked before memory is set aside for it, and no file outside the
//! instrument's folder is opened. What an instrument asks for and does not get
//! is in its [`LoadReport`].

mod envelope;
mod folder;
mod instrument;
mod interpolate;
mod note_name;
mod region;
mod root_pitch;
mod sample_file;
mod sampler;
mod sfz;
mod sfz_text;
mod stream;
mod voice;

pub use folder::Mapping;
pub use instrument::{Instrument, LoadError, LoadOptions, LoadReport};
pub use note_name::note_number;
pub use root_pitch::root_pitch;
pub use sample_file::{read_sample_info, Encoding, SampleError, SampleInfo};
pub use sampler::{render, Sampler, SamplerConfig, SamplerEvent, SamplerStats, StatsHandle};
pub use stream::{SampleStreamer, SampleThread};

#[cfg(test)]
mod tests {
    /// The sampler goes to the audio thread; the streamer to the disk's.
    #[test]
    fn both_halves_can_move_to_their_threads() {
        fn send<T: Send>() {}
        send::<super::Sampler>();
        send::<super::SampleStreamer>();
    }
}
