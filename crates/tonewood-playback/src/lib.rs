//! Plays a saved song (Spec Sections 3.4, 7 and 8): the active arrangement's
//! clips, streamed from disk, through a Band Part mix.
//!
//! * [`Player`] stays off the audio thread. It reads the song, runs the disk
//!   side, and publishes what to play.
//! * [`PlayerAudio`] is the audio thread's half: transport and `process`.
//!
//! Playback works per **source**: a lane, or the clips of a part that have no
//! lane. The disk side reads a source's clips in timeline order, applies
//! offset, clip gain and fades, sums overlaps, and writes finished stereo
//! into one lock-free ring per source, so the number of open files does not
//! grow with the number of clips. The audio thread copies from the rings and
//! mixes: sources -> Band Part -> master, with each part also feeding the one
//! studio room as far as its distance says. A part that makes room for another
//! is carved before its fader.
//!
//! A source may also have notes. The disk side plays them on the source's
//! instrument into the same ring, so to the audio thread they are clips like
//! any other.
//!
//! Sample libraries are loaded once and shared, and a sampler in a song reads its
//! disk in step with its notes, so nothing it plays is ever late.
//!
//! [`LiveKeys`] plays a part's instrument from the MIDI keyboards, on the audio
//! thread and beside the song.
//!
//! A lane's effects come before its blend, and a part's between the sum of its
//! lanes and its carves. Sound is read ahead by as much as they are late, so
//! nothing else has to wait for them.
//!
//! While a voice of a vocal stack is recorded, the others of the stack step back
//! ([`Player::set_recording`]). That is for whoever is singing: the song does not
//! store it, and a render has it only if asked.
//!
//! Settings that change over the song (snapshots, curves, section adjustments,
//! the fade-out) are worked out in frames off the audio thread and swapped in
//! with the plan. The audio thread only looks up where a frame lies in them.
//!
//! Rings are addressed by timeline frame. A late disk therefore costs
//! silence, never a shift, and a locate starts a new generation so nothing
//! read for the old position can be heard.
//!
//! [`phase_check`] says whether lanes that recorded one performance add up.
//!
//! Playing and offline rendering are the same code: [`Player::render`] drives
//! the disk side and the audio half in step. Only the short fades on play,
//! stop and locate are left out of a render.

mod audio;
mod automation;
mod carve;
mod disk;
mod effects;
mod envelope;
mod library;
mod live;
mod looped;
mod mix;
mod notes;
mod phase;
mod plan;
mod player;
mod ring;
mod room;
mod schedule;
mod waveform;

pub use audio::PlayerAudio;
pub use automation::{SongFade, SECTION_RAMP_MS};
pub use effects::eq_response_db;
pub use live::{LiveKeys, LiveKeysAudio, LivePart};
pub use looped::Loop;
pub use mix::{
    blend_gain, distance_gains, fade_gain, gain_from_centi_db, level_gain, pan_gains, FADE_MS,
    STEP_BACK_CENTI_DB,
};
pub use phase::{phase_check, PhaseCheck, PhasePair};
pub use player::{Player, PlayerConfig};
pub use schedule::{PlaybackError, Problem, ProblemKind};
pub use waveform::waveform;

#[cfg(test)]
mod tests {
    /// The audio half goes to the audio thread; the player to any other.
    #[test]
    fn both_halves_can_move_to_their_threads() {
        fn send<T: Send>() {}
        send::<super::PlayerAudio>();
        send::<super::Player>();
    }
}
