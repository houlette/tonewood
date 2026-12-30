//! The audio thread's half. Nothing here allocates, frees, locks or does I/O.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_kernel::session::SongAudio;
use tonewood_kernel::{ParallelScheduler, SwapReceiver};

use crate::mix::{blend_at, transport_gain};
use crate::plan::{Control, Moving, Plan, STRIP};
use crate::ring::{next_generation, Cursor, MAX_POSITION};
use crate::room::SharedRoom;

#[derive(Default)]
pub(crate) struct Underruns {
    pub frames: AtomicU64,
}

/// Transport and rendering. Move it to the audio thread; **drop it off that
/// thread**, after the device has stopped calling it, since dropping it frees
/// buffers and joins the DSP workers. Plans it replaces are handed back to the
/// [`Player`](crate::Player) to be freed there.
///
/// Nothing starts or stops abruptly. Play fades in, once every source is
/// primed. Stop, and locate while sounding, fade out first: the fade plays on
/// past the playhead, from audio already buffered, and always runs to its end.
/// Each takes [`FADE_MS`](crate::FADE_MS), or less if the one before it was cut
/// short, and needs [`Self::process`] to go on being called.
///
/// The studio room fades with everything else and is empty again once a
/// fade-out is over, so nothing rings on from the place before.
///
/// [`Self::position`] is the next frame to be played as part of the song. It
/// moves only while the song plays, including during a fade-in. Stop freezes
/// it and locate sets it at once; it then holds through the fade-out and
/// through any wait for the disk.
pub struct PlayerAudio {
    pub(crate) plan: Box<Plan>,
    pub(crate) swaps: SwapReceiver<Plan>,
    pub(crate) scheduler: ParallelScheduler,
    pub(crate) cursor: Arc<Cursor>,
    pub(crate) room: Arc<SharedRoom>,
    /// The song fade-out's gain; 1 without one.
    pub(crate) song_fade: Control,
    pub(crate) underruns: Arc<Underruns>,
    pub(crate) generation: u32,
    pub(crate) position: i64,
    pub(crate) playing: bool,
    /// Length of a whole fade.
    pub(crate) fade: usize,
    /// How far faded in: 0 is silent and `fade` is untouched.
    pub(crate) level: usize,
    /// While fading out, the next frame to read, at or after the cursor.
    pub(crate) tail: Option<i64>,
    /// `position` was set during a fade-out that still reads from the old one.
    pub(crate) moved: bool,
}

impl PlayerAudio {
    /// Plays from [`Self::position`] once every source is primed.
    #[nonblocking]
    pub fn play(&mut self) {
        self.playing = true;
    }

    /// Stops where it is.
    #[nonblocking]
    pub fn stop(&mut self) {
        self.playing = false;
        self.fade_out();
    }

    /// Moves to `frame`, which may be before the song starts. If playing, it
    /// carries on from there once the disk side has caught up.
    #[nonblocking]
    pub fn locate(&mut self, frame: i64) {
        self.fade_out();
        self.position = frame.clamp(-MAX_POSITION, MAX_POSITION);
        self.moved = true;
        if self.tail.is_none() {
            self.jump();
        }
    }

    #[nonblocking]
    fn fade_out(&mut self) {
        if self.level > 0 && self.tail.is_none() {
            self.tail = Some(self.position);
        }
    }

    /// Sends the disk side to `position`. Nothing buffered before can be heard
    /// from here on, so any fade-out must be over.
    #[nonblocking]
    fn jump(&mut self) {
        self.moved = false;
        self.generation = next_generation(self.generation);
        self.cursor.store(self.generation, self.position);
    }

    /// Silences and stops at once, with no fade; for offline use.
    pub(crate) fn cut(&mut self) {
        self.playing = false;
        self.level = 0;
        self.tail = None;
        self.clear_memory();
        if self.moved {
            self.jump();
        }
    }

    /// Plays from `frame` at full level from its first frame, with the faders
    /// where they are set; for offline use.
    pub(crate) fn play_unfaded(&mut self, frame: i64) {
        self.cut();
        self.locate(frame);
        self.swaps.take_latest(&mut self.plan);
        self.snap();
        self.level = self.fade;
        self.playing = true;
    }

    #[nonblocking]
    pub fn position(&self) -> i64 {
        self.position
    }

    /// Whether it was last told to play. It may still be waiting to start:
    /// see [`Self::is_primed`].
    #[nonblocking]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Whether every source has audio ready from the playhead on. After a
    /// locate while sounding this is false until the fade-out has been
    /// processed.
    #[nonblocking]
    pub fn is_primed(&mut self) -> bool {
        self.swaps.take_latest(&mut self.plan);
        !self.moved && self.sources_ready()
    }

    #[nonblocking]
    fn sources_ready(&self) -> bool {
        self.plan.sources.iter().all(|s| {
            let half = s.ring.capacity() / 2;
            s.ring.holds(self.generation, self.position, half)
        })
    }

    /// Frames, summed over sources, that were silent because the disk side was
    /// late.
    #[nonblocking]
    pub fn underrun_frames(&self) -> u64 {
        self.underruns.frames.load(Ordering::Relaxed)
    }

    /// Writes `frames` of stereo into `outputs[0]` and `outputs[1]`; further
    /// channels are silenced.
    #[nonblocking]
    pub fn process(&mut self, outputs: &mut [&mut [f32]], frames: usize) {
        self.swaps.take_latest(&mut self.plan);
        let frames = outputs.iter().fold(frames, |n, o| n.min(o.len()));
        for output in outputs.iter_mut() {
            output[..frames].fill(0.0);
        }
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(self.plan.max_frames);
            if let Some(from) = self.tail {
                let n = n.min(self.level);
                self.block(outputs, done, n, from);
                self.apply_song_fade(outputs, done, n, from);
                self.apply_fade(outputs, done, n);
                self.level -= n;
                self.tail = (self.level > 0).then_some(from + n as i64);
                if self.tail.is_none() {
                    self.clear_memory();
                }
                if self.tail.is_none() && self.moved {
                    self.jump();
                }
                done += n;
            } else if self.playing && (self.level > 0 || self.sources_ready()) {
                self.block(outputs, done, n, self.position);
                self.apply_song_fade(outputs, done, n, self.position);
                self.apply_fade(outputs, done, n);
                self.level = (self.level + n).min(self.fade);
                self.position = (self.position + n as i64).min(MAX_POSITION);
                self.cursor.store(self.generation, self.position);
                done += n;
            } else {
                // Silent to the end of the block: the disk side is not waited
                // for within one.
                self.snap();
                break;
            }
        }
    }

    /// Fades the `n` frames at `offset`: down from `level` during a fade-out,
    /// else up from it. Leaves them untouched once faded in.
    #[nonblocking]
    fn apply_fade(&self, outputs: &mut [&mut [f32]], offset: usize, n: usize) {
        let down = self.tail.is_some();
        if !down && self.level >= self.fade {
            return;
        }
        for output in outputs.iter_mut().take(2) {
            for (i, x) in output[offset..offset + n].iter_mut().enumerate() {
                let level = if down {
                    self.level - 1 - i
                } else {
                    self.level + i
                };
                *x *= transport_gain(level, self.fade);
            }
        }
    }

    /// The song fade-out over the `n` frames at `offset`, which are the song's
    /// from `from` on. It ends in exact silence, whatever comes in.
    #[nonblocking]
    fn apply_song_fade(&mut self, outputs: &mut [&mut [f32]], offset: usize, n: usize, from: i64) {
        // SAFETY: this is the audio thread.
        if self.plan.fade.is_none() && unsafe { self.song_fade.is_idle_at(1.0) } {
            return;
        }
        let mut gains = [0.0_f32; 64];
        let mut done = 0;
        while done < n {
            let gains = &mut gains[..(n - done).min(64)];
            match &self.plan.fade {
                Some(fade) => {
                    for (gain, frame) in gains.iter_mut().zip(from + done as i64..) {
                        *gain = fade.curve.gain_at(frame);
                    }
                    // SAFETY: this is the audio thread.
                    unsafe { self.song_fade.follow(fade.revision, gains) };
                }
                // SAFETY: this is the audio thread.
                None => unsafe { self.song_fade.ramp(gains) },
            }
            let at = offset + done;
            for output in outputs.iter_mut().take(2) {
                for (x, &g) in output[at..].iter_mut().zip(gains.iter()) {
                    *x = if g == 0.0 { 0.0 } else { *x * g };
                }
            }
            done += gains.len();
        }
    }

    /// Empties whatever remembers sound: the studio room and the carves.
    #[nonblocking]
    fn clear_memory(&mut self) {
        // SAFETY: this is the audio thread, and no block is being processed.
        unsafe {
            self.room.clear();
            for carve in &self.plan.carves {
                carve.clear();
            }
        }
    }

    /// Settles every control where it is set; for when nothing is sounding.
    #[nonblocking]
    fn snap(&mut self) {
        self.clear_memory();
        let plan = &*self.plan;
        // SAFETY, here and below: this is the audio thread.
        unsafe {
            self.song_fade
                .snap(plan.fade.as_ref().map_or(0, |f| f.revision))
        };
        for source in &plan.sources {
            let curve = Moving::revision(source.blend_curve.as_ref());
            if let Some(blend) = &source.blend {
                unsafe { blend.snap(curve) };
            }
        }
        for strip in &plan.strips {
            let curves = Moving::revision(strip.curves.as_ref());
            for control in &strip.controls {
                unsafe { control.snap(curves) };
            }
        }
    }

    /// At most one graph block of the song from frame `from`, written at
    /// `offset`.
    #[nonblocking]
    fn block(&mut self, outputs: &mut [&mut [f32]], offset: usize, n: usize, from: i64) {
        let plan = &mut *self.plan;
        let max = plan.max_frames;
        let mut missing = 0;
        let (sources, faders) = plan.staging.split_at_mut(2 * max * plan.sources.len());
        let (faders, heard) = faders.split_at_mut(STRIP * max * plan.strips.len());
        for (source, buffer) in plan.sources.iter().zip(sources.chunks_exact_mut(2 * max)) {
            let (left, right) = buffer.split_at_mut(max);
            let (left, right) = (&mut left[..n], &mut right[..n]);
            // SAFETY: the one consumer, reading at the stored cursor or, in a
            // fade-out, after it.
            missing += unsafe { source.ring.read(self.generation, from, left, right) };
            if let Some(blend) = &source.blend {
                // A short stack block at a time: no buffer per lane.
                let mut gains = [0.0_f32; 64];
                let chunks = left.chunks_mut(64).zip(right.chunks_mut(64));
                for ((l, r), at) in chunks.zip((from..).step_by(64)) {
                    let gains = &mut gains[..l.len()];
                    // SAFETY, both: this is the audio thread.
                    match &source.blend_curve {
                        Some(moving) => {
                            moving.curve.fill(at, gains, blend_at);
                            unsafe { blend.follow(moving.revision, gains) };
                        }
                        None => unsafe { blend.ramp(gains) },
                    }
                    for ((l, r), &g) in l.iter_mut().zip(r.iter_mut()).zip(gains.iter()) {
                        *l *= g;
                        *r *= g;
                    }
                }
            }
        }
        for (strip, buffer) in plan.strips.iter().zip(faders.chunks_exact_mut(STRIP * max)) {
            let mut sides = buffer.chunks_exact_mut(max);
            let mut sides: [&mut [f32]; STRIP] =
                std::array::from_fn(|_| sides.next().map_or(&mut [][..], |side| &mut side[..n]));
            if let Some(moving) = &strip.curves {
                moving.curve.fill(from, &mut sides);
            }
            for (control, side) in strip.controls.iter().zip(sides) {
                // SAFETY, both: this is the audio thread.
                match &strip.curves {
                    Some(moving) => unsafe { control.follow(moving.revision, side) },
                    None => unsafe { control.ramp(side) },
                }
            }
        }
        for (moving, buffer) in plan.heard.iter().zip(heard.chunks_exact_mut(2 * max)) {
            let (left, right) = buffer.split_at_mut(max);
            moving.curve.fill_heard(from, &mut left[..n]);
            right[..n].copy_from_slice(&left[..n]);
        }

        plan.inputs.clear();
        for channel in plan.staging.chunks_exact(max) {
            // SAFETY: cleared below, before `staging` is touched again, so the
            // borrow does not outlive this call. Capacity was reserved.
            plan.inputs
                .push(unsafe { std::slice::from_raw_parts::<'static, f32>(channel.as_ptr(), n) });
        }
        let mut mains = outputs.iter_mut();
        match (mains.next(), mains.next()) {
            (Some(l), Some(r)) => {
                let mut stereo = [&mut l[offset..offset + n], &mut r[offset..offset + n]];
                plan.graph
                    .process_with(&mut self.scheduler, &plan.inputs, &mut stereo, n);
            }
            (Some(l), None) => {
                let mut left = [&mut l[offset..offset + n]];
                plan.graph
                    .process_with(&mut self.scheduler, &plan.inputs, &mut left, n);
            }
            _ => {}
        }
        plan.inputs.clear();

        if missing > 0 {
            self.underruns
                .frames
                .fetch_add(missing as u64, Ordering::Relaxed);
        }
    }
}

/// Live playback. The session has no place before frame 0, so what a song has
/// there is not heard.
impl SongAudio for PlayerAudio {
    #[nonblocking]
    fn play(&mut self) {
        PlayerAudio::play(self);
    }

    #[nonblocking]
    fn stop(&mut self) {
        PlayerAudio::stop(self);
    }

    #[nonblocking]
    fn locate(&mut self, frame: u64) {
        PlayerAudio::locate(self, i64::try_from(frame).unwrap_or(i64::MAX));
    }

    #[nonblocking]
    fn position(&self) -> u64 {
        self.position.max(0) as u64
    }

    #[nonblocking]
    fn is_silent(&self) -> bool {
        self.level == 0
    }

    #[nonblocking]
    fn process(&mut self, left: &mut [f32], right: &mut [f32], frames: usize) {
        PlayerAudio::process(self, &mut [left, right], frames);
    }

    #[nonblocking]
    fn underrun_frames(&self) -> u64 {
        PlayerAudio::underrun_frames(self)
    }
}
