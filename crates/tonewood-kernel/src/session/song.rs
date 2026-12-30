//! What a session plays besides its streamed voices: a song.

/// A song on the audio thread. The song, not the session, knows when it can
/// move on, as it may have to wait for the disk; the session's transport and
/// click follow [`Self::position`].
///
/// Everything but dropping it happens on the audio thread, so nothing here may
/// allocate, free, lock or do I/O. It is dropped off that thread.
pub trait SongAudio: Send {
    /// Plays on from [`Self::position`] as soon as it can.
    fn play(&mut self);

    /// Stops where it is. A fade-out may sound on past the position.
    fn stop(&mut self);

    fn locate(&mut self, frame: u64);

    /// The next frame to be played as part of the song.
    fn position(&self) -> u64;

    /// Which frame of the song is played at `position`, and for how many frames
    /// it goes on from there: a loop starts over while the position goes on.
    fn place(&self, position: u64) -> (u64, u64) {
        (position, u64::MAX)
    }

    /// Whether nothing is sounding, so that it can be taken away without a
    /// click.
    fn is_silent(&self) -> bool;

    /// Overwrites `frames` of `left` and `right`. The position moves by the
    /// frames that were played as part of the song. These are the **last** ones
    /// of the block: it can start within one, after a fade-out, but once started
    /// it does not pause.
    fn process(&mut self, left: &mut [f32], right: &mut [f32], frames: usize);

    /// Frames that were silent because the disk was late.
    fn underrun_frames(&self) -> u64;
}
