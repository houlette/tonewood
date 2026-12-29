//! Adapts a hardware callback's buffers, in any stream layout, to the planar
//! slices the session processes.

use std::ffi::c_void;

use rtsan_standalone::nonblocking;

use super::{BlockTime, Fault, SessionAudio};
use crate::monitor::MAX_MONITOR_CHANNELS;

/// One buffer of a stream: `channels` interleaved 32-bit float channels in
/// `byte_size` bytes. Laid out as CoreAudio's `AudioBuffer`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct HalBuffer {
    pub channels: u32,
    pub byte_size: u32,
    pub data: *mut c_void,
}

impl HalBuffer {
    #[inline]
    #[nonblocking]
    fn usable(&self) -> bool {
        self.channels > 0 && !self.data.is_null() && self.data as usize % 4 == 0
    }

    #[inline]
    #[nonblocking]
    fn frames(&self) -> usize {
        self.byte_size as usize / 4 / self.channels.max(1) as usize
    }
}

/// The session plus the preallocated planar scratch the adaptation needs: the
/// one object an audio callback runs.
pub struct SessionCallback {
    session: SessionAudio,
    /// `MAX_MONITOR_CHANNELS`-capped planar scratch, `chunk` frames each.
    input: Box<[f32]>,
    output: Box<[f32]>,
    chunk: usize,
    num_inputs: usize,
    num_outputs: usize,
}

#[nonblocking]
fn channel_total(buffers: &[HalBuffer]) -> usize {
    buffers.iter().map(|b| b.channels as usize).sum()
}

impl SessionCallback {
    pub(super) fn new(
        session: SessionAudio,
        num_inputs: usize,
        num_outputs: usize,
        chunk: usize,
    ) -> Self {
        let buffer =
            |channels: usize| vec![0.0_f32; channels.min(MAX_MONITOR_CHANNELS) * chunk].into();
        Self {
            session,
            input: buffer(num_inputs),
            output: buffer(num_outputs),
            chunk,
            num_inputs,
            num_outputs,
        }
    }

    pub fn session(&mut self) -> &mut SessionAudio {
        &mut self.session
    }

    /// Runs one hardware callback. All output buffers are zeroed first, so
    /// every early return is silent. Blocks larger than the chunk size are
    /// processed in pieces.
    ///
    /// # Safety
    /// Every non-null `data` must be valid for `byte_size` bytes (writable for
    /// outputs) for the duration of the call, and outputs must not overlap one
    /// another or the inputs.
    #[nonblocking]
    pub unsafe fn render(
        &mut self,
        inputs: &[HalBuffer],
        outputs: &mut [HalBuffer],
        time: BlockTime,
    ) {
        for out in outputs.iter() {
            if !out.data.is_null() {
                // SAFETY: valid for `byte_size` bytes per the caller.
                unsafe { std::ptr::write_bytes(out.data.cast::<u8>(), 0, out.byte_size as usize) };
            }
        }
        if channel_total(inputs) != self.num_inputs || channel_total(outputs) != self.num_outputs {
            self.session.raise(Fault::StreamConfigChanged);
        }
        // Still called when faulted, so that a take gets punched out.
        let mut frames = usize::MAX;
        for buffer in inputs.iter().chain(outputs.iter()) {
            if buffer.channels > 0 {
                frames = frames.min(buffer.frames());
            }
        }
        if frames == usize::MAX {
            return;
        }
        let chunk = self.chunk;
        let num_in = self.num_inputs.min(MAX_MONITOR_CHANNELS);
        let num_out = self.num_outputs.min(MAX_MONITOR_CHANNELS);
        let mut start = 0;
        while start < frames {
            let n = (frames - start).min(chunk);
            let mut first = 0;
            for buffer in inputs {
                let width = buffer.channels as usize;
                for c in 0..width {
                    let Some(dst) = self
                        .input
                        .get_mut((first + c) * chunk..(first + c) * chunk + n)
                    else {
                        break;
                    };
                    if buffer.usable() {
                        let src = buffer.data.cast::<f32>();
                        for (i, d) in dst.iter_mut().enumerate() {
                            // SAFETY: `start + i < frames` of this buffer.
                            *d = unsafe { src.add((start + i) * width + c).read() };
                        }
                    } else {
                        dst.fill(0.0);
                    }
                }
                first += width;
            }
            {
                let mut channels = self.input.chunks_exact(chunk);
                let in_slices: [&[f32]; MAX_MONITOR_CHANNELS] = std::array::from_fn(|_| {
                    channels.next().and_then(|c| c.get(..n)).unwrap_or(&[])
                });
                let mut channels = self.output.chunks_exact_mut(chunk);
                let mut out_slices: [&mut [f32]; MAX_MONITOR_CHANNELS] =
                    std::array::from_fn(|_| {
                        channels
                            .next()
                            .and_then(|c| c.get_mut(..n))
                            .unwrap_or_default()
                    });
                let offset_ns = start as u64 * 1_000_000_000 / u64::from(self.session.rate_hz());
                self.session.process(
                    in_slices.get(..num_in).unwrap_or(&[]),
                    out_slices.get_mut(..num_out).unwrap_or_default(),
                    n,
                    BlockTime {
                        host_ns: time.host_ns.saturating_add(offset_ns),
                        ..time
                    },
                );
            }
            let mut first = 0;
            for buffer in outputs.iter() {
                let width = buffer.channels as usize;
                if buffer.usable() {
                    let dst = buffer.data.cast::<f32>();
                    for c in 0..width {
                        let Some(src) = self
                            .output
                            .get((first + c) * chunk..(first + c) * chunk + n)
                        else {
                            break;
                        };
                        for (i, &s) in src.iter().enumerate() {
                            // SAFETY: `start + i < frames` of this buffer.
                            unsafe { dst.add((start + i) * width + c).write(s) };
                        }
                    }
                }
                first += width;
            }
            start += n;
        }
    }
}
