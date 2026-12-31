//! The CoreAudio and CoreMIDI calls. Nothing here runs on an audio or MIDI
//! thread except `io::io_proc`, the property listener (overload) and the MIDI
//! receive block, which use no Objective-C.

mod hal;
mod io;
mod midi;
mod pair;
mod sys;

pub use hal::devices;
pub use io::HardwareSession;
pub use midi::{midi_sources, MidiHub};
pub use sys::host_time_ns;
