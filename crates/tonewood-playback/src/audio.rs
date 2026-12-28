//! The audio thread's half. Nothing here allocates, frees, locks or does I/O.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_kernel::{ParallelScheduler, SwapReceiver};

use crate::plan::Plan;
use crate::ring::{next_generation, Cursor, MAX_POSITION};

#[derive(Default)]
pub(crate) struct Underruns {
    pub frames: AtomicU64,
}

/// Transport and rendering. Move it to the audio thread; **drop it off that
/// thread**, after the device has stopped calling it, since dropping it frees
/// buffers and joins the DSP workers. Plans it replaces are handed back to the
/// [`Player`](crate::Player) to be freed there.
///
/// Play, stop and locate take effect at once, without a fade.
pub struct PlayerAudio {
    pub(crate) plan: Box<Plan>,
    pub(crate) swaps: SwapReceiver<Plan>,
    pub(crate) scheduler: ParallelScheduler,
    pub(crate) cursor: Arc<Cursor>,
    pub(crate) underruns: Arc<Underruns>,
    pub(crate) generation: u32,
    pub(crate) position: i64,
    pub(crate) playing: bool,
}

impl PlayerAudio {
    #[nonblocking]
    pub fn play(&mut self) {
        self.playing = true;
    }

    /// Stops where it is.
    #[nonblocking]
    pub fn stop(&mut self) {
        self.playing = false;
    }

    /// Moves to `frame`, which may be before the song starts. Audio is silent
    /// until the disk side catches up; see [`Self::is_primed`].
    #[nonblocking]
    pub fn locate(&mut self, frame: i64) {
        self.position = frame.clamp(-MAX_POSITION, MAX_POSITION);
        self.generation = next_generation(self.generation);
        self.cursor.store(self.generation, self.position);
    }

    #[nonblocking]
    pub fn position(&self) -> i64 {
        self.position
    }

    #[nonblocking]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Whether every source has audio ready from the playhead on.
    #[nonblocking]
    pub fn is_primed(&mut self) -> bool {
        self.swaps.take_latest(&mut self.plan);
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
        if !self.playing {
            self.snap();
            return;
        }
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(self.plan.max_frames);
            self.block(outputs, done, n);
            done += n;
        }
    }

    #[nonblocking]
    fn snap(&mut self) {
        let plan = &*self.plan;
        let blends = plan.sources.iter().filter_map(|s| s.blend.as_ref());
        for control in blends.chain(plan.strips.iter().flatten()) {
            // SAFETY: this is the audio thread.
            unsafe { control.snap() };
        }
    }

    /// At most one graph block, written at `offset`.
    #[nonblocking]
    fn block(&mut self, outputs: &mut [&mut [f32]], offset: usize, n: usize) {
        let plan = &mut *self.plan;
        let max = plan.max_frames;
        let mut missing = 0;
        let (sources, faders) = plan.staging.split_at_mut(2 * max * plan.sources.len());
        for (source, buffer) in plan.sources.iter().zip(sources.chunks_exact_mut(2 * max)) {
            let (left, right) = buffer.split_at_mut(max);
            let (left, right) = (&mut left[..n], &mut right[..n]);
            // SAFETY: the one consumer, reading from the stored cursor.
            missing += unsafe {
                source
                    .ring
                    .read(self.generation, self.position, left, right)
            };
            if let Some(blend) = &source.blend {
                // A short stack block at a time: no buffer per lane.
                let mut gains = [0.0_f32; 64];
                for (l, r) in left.chunks_mut(64).zip(right.chunks_mut(64)) {
                    let gains = &mut gains[..l.len()];
                    // SAFETY: this is the audio thread.
                    unsafe { blend.ramp(gains) };
                    for ((l, r), &g) in l.iter_mut().zip(r.iter_mut()).zip(gains.iter()) {
                        *l *= g;
                        *r *= g;
                    }
                }
            }
        }
        for (strip, buffer) in plan.strips.iter().zip(faders.chunks_exact_mut(2 * max)) {
            for (control, side) in strip.iter().zip(buffer.chunks_exact_mut(max)) {
                // SAFETY: this is the audio thread.
                unsafe { control.ramp(&mut side[..n]) };
            }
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
        self.position = (self.position + n as i64).min(MAX_POSITION);
        self.cursor.store(self.generation, self.position);
    }
}
