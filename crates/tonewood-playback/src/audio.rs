//! The audio thread's half. Nothing here allocates, frees, locks or does I/O.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_kernel::session::SongAudio;
use tonewood_kernel::{ParallelScheduler, SwapReceiver};

use crate::effects::Chain;
use crate::looped::{place, Loop};
use crate::mix::{blend_at, transport_gain};
use crate::plan::{Control, Moving, Plan, PlanSource, STRIP};
use crate::ring::{next_generation, Cursor, Ring, MAX_POSITION};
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
/// The studio room and the effects fade with everything else and are empty
/// again once a fade-out is over, so nothing rings on from the place before.
///
/// [`Self::position`] is the next frame to be played as part of the song. It
/// moves only while the song plays, including during a fade-in. Stop freezes
/// it and locate sets it at once; it then holds through the fade-out and
/// through any wait for the disk. With a [`Loop`] it goes on counting past the
/// loop's end.
pub struct PlayerAudio {
    pub(crate) plan: Box<Plan>,
    pub(crate) swaps: SwapReceiver<Plan>,
    /// The plan before, while instruments fade over from it. No other plan is
    /// taken until then, so a fade always begins with what was heard.
    pub(crate) leaving: Option<Box<Plan>>,
    /// How far that is, from 0 up to `fade`.
    pub(crate) crossed: usize,
    pub(crate) scheduler: ParallelScheduler,
    pub(crate) cursor: Arc<Cursor>,
    pub(crate) room: Arc<SharedRoom>,
    /// The song fade-out's gain; 1 without one.
    pub(crate) song_fade: Control,
    pub(crate) underruns: Arc<Underruns>,
    pub(crate) generation: u32,
    pub(crate) looped: Option<Loop>,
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
    /// Whether anything may be sounding, for the player to see.
    pub(crate) sounding: Arc<AtomicBool>,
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
        self.end_crossing();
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
        self.end_crossing();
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
        self.take_plan();
        !self.moved && self.sources_ready()
    }

    /// Takes in the latest edit, unless the one before is still coming in.
    #[nonblocking]
    fn take_plan(&mut self) {
        if self.level == 0 {
            self.end_crossing();
        }
        if self.leaving.is_some() {
            return;
        }
        let Some(old) = self.swaps.take_latest_keeping(&mut self.plan) else {
            return;
        };
        let crosses = self.level > 0 && self.plan.sources.iter().any(|s| s.before(&old).is_some());
        if crosses {
            self.crossed = 0;
            self.leaving = Some(old);
        } else {
            self.swaps.retire(old);
        }
    }

    #[nonblocking]
    fn end_crossing(&mut self) {
        if let Some(old) = self.leaving.take() {
            self.swaps.retire(old);
        }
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
        self.take_plan();
        let frames = outputs.iter().fold(frames, |n, o| n.min(o.len()));
        for output in outputs.iter_mut() {
            output[..frames].fill(0.0);
        }
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(self.plan.max_frames);
            if let Some(from) = self.tail {
                let (frame, run) = place(self.looped, from);
                let n = n.min(self.level).min(run as usize);
                self.block(outputs, done, n, from);
                self.apply_song_fade(outputs, done, n, frame);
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
                let (frame, run) = place(self.looped, self.position);
                let n = n.min(run as usize);
                self.block(outputs, done, n, self.position);
                self.apply_song_fade(outputs, done, n, frame);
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
        self.sounding.store(self.level > 0, Ordering::Relaxed);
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

    /// Empties whatever remembers sound: the studio room, the effects and the
    /// carves.
    #[nonblocking]
    fn clear_memory(&mut self) {
        // SAFETY: this is the audio thread, and no block is being processed.
        unsafe {
            self.room.clear();
            for carve in &self.plan.carves {
                carve.clear();
            }
            for chain in self.plan.chains() {
                chain.clear();
            }
            for late in &self.plan.lates {
                late.clear();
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
            for side in source.sides.iter().flatten() {
                unsafe { side.snap(0) };
            }
        }
        for strip in &plan.strips {
            let curves = Moving::revision(strip.curves.as_ref());
            for control in &strip.controls {
                unsafe { control.snap(curves) };
            }
        }
    }

    /// Gives effects that have not sounded yet the frames that they work late,
    /// from `from` on, so that everything after them goes on without a gap.
    #[nonblocking]
    fn prime(&mut self, from: i64) {
        /// At a time.
        const STEP: usize = 64;
        let plan = &*self.plan;
        let generation = self.generation;
        // SAFETY, throughout: this is the audio thread, between blocks, and
        // nothing is read from before the cursor.
        for (index, strip) in plan.strips.iter().enumerate() {
            let own = strip.chain.as_deref();
            let sources = || plan.sources.iter().filter(|s| s.part == index);
            let ahead = own.map_or(0, |c| unsafe { c.ahead() }) as i64;
            for source in sources() {
                let Some(chain) = source.chain.as_deref() else {
                    continue;
                };
                while let Some((at, frames)) = unsafe { chain.unprimed() } {
                    let start = from + ahead + unsafe { chain.ahead() } as i64;
                    let (mut left, mut right) = ([0.0; STEP], [0.0; STEP]);
                    unsafe { chain.start_at(start) };
                    for done in (0..frames).step_by(STEP) {
                        let n = STEP.min(frames - done);
                        let (left, right) = (&mut left[..n], &mut right[..n]);
                        unsafe {
                            let ring = &source.ring;
                            ring.read(generation, start + done as i64, left, right);
                            chain.run(at + 1, left, right);
                        }
                    }
                    unsafe { chain.set_primed(at) };
                }
            }
            let Some(own) = own else { continue };
            while let Some((at, frames)) = unsafe { own.unprimed() } {
                let start = from + unsafe { own.ahead() } as i64;
                unsafe { own.start_at(start) };
                for done in (0..frames).step_by(STEP) {
                    let n = STEP.min(frames - done);
                    let mut sum = [[0.0_f64; STEP]; 2];
                    let (mut left, mut right) = ([0.0; STEP], [0.0; STEP]);
                    let (left, right) = (&mut left[..n], &mut right[..n]);
                    for source in sources() {
                        let out = start + done as i64;
                        unsafe {
                            source.read(generation, out, left, right);
                            if let Some(chain) = &source.chain {
                                chain.run(usize::MAX, left, right);
                            }
                            source.apply_blend(out, left, right);
                        }
                        for (sum, x) in sum.iter_mut().zip([&*left, &*right]) {
                            for (sum, &x) in sum.iter_mut().zip(x) {
                                *sum += f64::from(x);
                            }
                        }
                    }
                    for (x, sum) in [&mut *left, &mut *right].into_iter().zip(sum) {
                        for (x, sum) in x.iter_mut().zip(sum) {
                            *x = sum as f32;
                        }
                    }
                    unsafe { own.run(at + 1, left, right) };
                }
                unsafe { own.set_primed(at) };
            }
        }
    }

    /// At most one graph block of the song from position `from`, written at
    /// `offset`, and not past the end of a loop.
    #[nonblocking]
    fn block(&mut self, outputs: &mut [&mut [f32]], offset: usize, n: usize, from: i64) {
        self.prime(from);
        let (frame, _) = place(self.looped, from);
        let plan = &mut *self.plan;
        let max = plan.max_frames;
        let mut missing = 0;
        let [faders, blends, heard] = plan.sections().map(|channel| channel * max);
        let (rest, heard) = plan.staging.split_at_mut(heard);
        let (rest, blends) = rest.split_at_mut(blends);
        let (sources, faders) = rest.split_at_mut(faders);
        let mut blends = blends.chunks_exact_mut(2 * max);
        for (source, buffer) in plan.sources.iter().zip(sources.chunks_exact_mut(2 * max)) {
            let (left, right) = buffer.split_at_mut(max);
            let (left, right) = (&mut left[..n], &mut right[..n]);
            // What the lane gives out goes into its part's effects.
            let part = &plan.strips[source.part];
            let out = from + latency(part.chain.as_deref());
            // SAFETY: the one consumer, reading at the stored cursor or after.
            missing += unsafe { source.read(self.generation, out, left, right) };
            if let Some(old) = self.leaving.as_deref().and_then(|old| source.before(old)) {
                let start = out + latency(source.chain.as_deref());
                let gain = |i| transport_gain(self.crossed + i, self.fade);
                // SAFETY: as above; the disk side fills it while it is held.
                unsafe { fade_from(&old.ring, self.generation, start, gain, left, right) };
            }
            // With effects the graph applies the blend, after them.
            let ramp = source.chain.as_ref().and_then(|_| blends.next());
            if let Some(ramp) = ramp {
                let (left, right) = ramp.split_at_mut(max);
                // SAFETY: this is the audio thread.
                unsafe { source.fill_blend(out, &mut left[..n], &mut right[..n]) };
            } else if source.blend.is_some() {
                // SAFETY: this is the audio thread.
                unsafe { source.apply_blend(out, left, right) };
            }
        }
        for strip in &plan.strips {
            if let Some(chain) = &strip.chain {
                // SAFETY: this is the audio thread, between blocks.
                unsafe { chain.start_at(from + chain.latency as i64) };
            }
        }
        for (strip, buffer) in plan.strips.iter().zip(faders.chunks_exact_mut(STRIP * max)) {
            let mut sides = buffer.chunks_exact_mut(max);
            let mut sides: [&mut [f32]; STRIP] =
                std::array::from_fn(|_| sides.next().map_or(&mut [][..], |side| &mut side[..n]));
            if let Some(moving) = &strip.curves {
                moving.curve.fill(frame, &mut sides);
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
            moving.curve.fill_heard(frame, &mut left[..n]);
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
        if self.leaving.is_some() {
            self.crossed += n;
            if self.crossed >= self.fade {
                self.end_crossing();
            }
        }

        if missing > 0 {
            self.underruns
                .frames
                .fetch_add(missing as u64, Ordering::Relaxed);
        }
    }
}

/// How far ahead of what it gives out a chain is read.
#[inline]
#[nonblocking]
fn latency(chain: Option<&Chain>) -> i64 {
    chain.map_or(0, |c| c.latency as i64)
}

/// Fades what is in `left` and `right` in over what `ring` has for the frames
/// from `start` on. Where the two are the same, nothing changes at all.
///
/// # Safety
/// As for [`Ring::read`].
#[nonblocking]
unsafe fn fade_from(
    ring: &Ring,
    generation: u32,
    start: i64,
    gain: impl Fn(usize) -> f32,
    left: &mut [f32],
    right: &mut [f32],
) {
    let (mut old_left, mut old_right) = ([0.0_f32; 64], [0.0_f32; 64]);
    let chunks = left.chunks_mut(64).zip(right.chunks_mut(64));
    for ((left, right), at) in chunks.zip((0..).step_by(64)) {
        let (old_left, old_right) = (&mut old_left[..left.len()], &mut old_right[..right.len()]);
        // SAFETY: as the caller promises.
        unsafe { ring.read(generation, start + at as i64, old_left, old_right) };
        for (new, old) in [(left, &*old_left), (right, &*old_right)] {
            for (i, (x, &old)) in new.iter_mut().zip(old).enumerate() {
                *x += (old - *x) * (1.0 - gain(at + i));
            }
        }
    }
}

/// The audio thread's use of a source. None of it is safe from another thread,
/// or for a frame before the cursor.
impl PlanSource {
    /// The same source in the plan before, if it has to be faded over from.
    #[nonblocking]
    fn before<'a>(&self, old: &'a Plan) -> Option<&'a Self> {
        let old = old.sources.iter().find(|s| s.key == self.key)?;
        let changed = !Arc::ptr_eq(&old.ring, &self.ring);
        (changed && (old.notes || self.notes)).then_some(old)
    }

    /// Reads what the source's effects need to give out the frames from `out`
    /// on, and tells them which those are. Returns how many were not ready.
    #[nonblocking]
    unsafe fn read(&self, generation: u32, out: i64, left: &mut [f32], right: &mut [f32]) -> usize {
        let chain = self.chain.as_deref();
        let start = out + latency(chain);
        if let Some(chain) = chain {
            // SAFETY: as the caller promises.
            unsafe { chain.start_at(start) };
        }
        // SAFETY: as the caller promises.
        unsafe { self.ring.read(generation, start, left, right) }
    }

    /// The gains of left and right, from blend, pan and stepping back, for
    /// each of the frames from position `from` on.
    #[inline]
    #[nonblocking]
    unsafe fn fill_blend(&self, from: i64, gains: &mut [f32], right: &mut [f32]) {
        let Some(blend) = &self.blend else {
            gains.fill(1.0);
            right.fill(1.0);
            return;
        };
        // SAFETY, both: as the caller promises.
        match &self.blend_curve {
            Some(moving) => {
                let mut done = 0;
                while done < gains.len() {
                    // Effects may read it past the end of a loop.
                    let (frame, run) = place(self.looped, from + done as i64);
                    let n = (gains.len() - done).min(run as usize);
                    moving
                        .curve
                        .fill(frame, &mut gains[done..done + n], blend_at);
                    done += n;
                }
                unsafe { blend.follow(moving.revision, gains) };
            }
            None => unsafe { blend.ramp(gains) },
        }
        right.copy_from_slice(gains);
        let Some(sides) = &self.sides else { return };
        for (side, gains) in sides.iter().zip([gains, right]) {
            // SAFETY, both: as the caller promises.
            if unsafe { side.is_unity() } {
                continue;
            }
            let mut ramp = [0.0_f32; 64];
            for gains in gains.chunks_mut(64) {
                let ramp = &mut ramp[..gains.len()];
                unsafe { side.ramp(ramp) };
                for (gain, x) in gains.iter_mut().zip(ramp) {
                    *gain *= *x;
                }
            }
        }
    }

    #[nonblocking]
    unsafe fn apply_blend(&self, from: i64, left: &mut [f32], right: &mut [f32]) {
        if self.blend.is_none() {
            return;
        }
        // A short stack block at a time: no buffer per lane.
        let (mut gains, mut others) = ([0.0_f32; 64], [0.0_f32; 64]);
        let chunks = left.chunks_mut(64).zip(right.chunks_mut(64));
        for ((l, r), at) in chunks.zip((from..).step_by(64)) {
            let (gains, others) = (&mut gains[..l.len()], &mut others[..r.len()]);
            // SAFETY: as the caller promises.
            unsafe { self.fill_blend(at, gains, others) };
            for (side, gains) in [(l, gains), (r, others)] {
                for (x, gain) in side.iter_mut().zip(gains) {
                    *x *= *gain;
                }
            }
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
    fn place(&self, position: u64) -> (u64, u64) {
        let (frame, run) = place(self.looped, i64::try_from(position).unwrap_or(i64::MAX));
        (frame.max(0) as u64, run as u64)
    }

    #[nonblocking]
    fn underrun_frames(&self) -> u64 {
        PlayerAudio::underrun_frames(self)
    }
}
