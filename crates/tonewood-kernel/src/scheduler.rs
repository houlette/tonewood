//! Real-time parallel DAG scheduler.
//!
//! The audio thread executes the compiled graph level by level. Nodes within
//! a level are independent, so they are distributed across a pre-spawned
//! worker pool via a single lock-free claim word (`generation | next | end`).
//! The audio thread always participates in claiming work, so a descheduled
//! worker can only ever delay the node it already claimed; it can never
//! deadlock a block. The audio thread only performs atomic loads/stores/CAS
//! and `spin_loop` hints — no locks, no syscalls, no allocation.
//!
//! On macOS the workers join the CoreAudio device's `os_workgroup_t`
//! (`kAudioDevicePropertyIOThreadOSWorkgroup`, wired up in P1.4) so the
//! kernel schedules them on P-cores with the IO thread's deadline. Elsewhere
//! the workgroup join is a no-op.
//!
//! Results are bit-identical regardless of worker count because every node's
//! computation (including its input summation order) is independent of which
//! thread executes it.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use rtsan_standalone::nonblocking;

use crate::cache_padded::CachePadded;
use crate::graph::{process_node, BlockIo, NodeRuntime};

const IDX_BITS: u32 = 22;
const IDX_MASK: u64 = (1 << IDX_BITS) - 1;
const GEN_SHIFT: u32 = 2 * IDX_BITS;
const GEN_MASK: u64 = (1 << (64 - GEN_SHIFT)) - 1;
const NEXT_ONE: u64 = 1 << IDX_BITS;

#[inline]
fn pack(generation: u64, next: usize, end: usize) -> u64 {
    ((generation & GEN_MASK) << GEN_SHIFT)
        | (((next as u64) & IDX_MASK) << IDX_BITS)
        | (end as u64 & IDX_MASK)
}

#[inline]
fn unpack_next_end(word: u64) -> (usize, usize) {
    (
        ((word >> IDX_BITS) & IDX_MASK) as usize,
        (word & IDX_MASK) as usize,
    )
}

/// Opaque handle to a macOS `os_workgroup_t` (e.g. the CoreAudio device IO
/// workgroup). The handle is borrowed: the caller keeps it alive for the
/// lifetime of the scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkgroupHandle(*mut c_void);

// SAFETY: os_workgroup_t is a thread-safe, reference-counted OS object.
unsafe impl Send for WorkgroupHandle {}
unsafe impl Sync for WorkgroupHandle {}

impl WorkgroupHandle {
    /// # Safety
    /// `raw` must be a valid `os_workgroup_t` that outlives the scheduler.
    pub unsafe fn from_raw(raw: *mut c_void) -> Self {
        Self(raw)
    }

    pub fn as_raw(&self) -> *mut c_void {
        self.0
    }
}

#[cfg(target_os = "macos")]
mod workgroup_sys {
    use std::ffi::c_void;

    /// Storage for `os_workgroup_join_token_s` (40 bytes on 64-bit Darwin),
    /// over-allocated and aligned for forward compatibility.
    #[repr(C, align(16))]
    pub struct JoinToken {
        _opaque: [u8; 64],
    }

    impl JoinToken {
        pub fn zeroed() -> Self {
            Self { _opaque: [0; 64] }
        }
    }

    extern "C" {
        pub fn os_workgroup_join(wg: *mut c_void, token_out: *mut JoinToken) -> i32;
        pub fn os_workgroup_leave(wg: *mut c_void, token: *mut JoinToken);
    }
}

/// Joins the calling worker thread to `wg` for its lifetime.
struct WorkgroupMembership {
    #[cfg(target_os = "macos")]
    wg: *mut c_void,
    #[cfg(target_os = "macos")]
    token: Box<workgroup_sys::JoinToken>,
    joined: bool,
}

impl WorkgroupMembership {
    fn join(handle: Option<WorkgroupHandle>) -> Self {
        #[cfg(target_os = "macos")]
        {
            if let Some(h) = handle {
                if !h.0.is_null() {
                    let mut token = Box::new(workgroup_sys::JoinToken::zeroed());
                    // SAFETY: valid workgroup per WorkgroupHandle contract.
                    let rc = unsafe { workgroup_sys::os_workgroup_join(h.0, &mut *token) };
                    return Self {
                        wg: h.0,
                        token,
                        joined: rc == 0,
                    };
                }
            }
            Self {
                wg: std::ptr::null_mut(),
                token: Box::new(workgroup_sys::JoinToken::zeroed()),
                joined: false,
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = handle;
            Self { joined: false }
        }
    }
}

impl Drop for WorkgroupMembership {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if self.joined {
            // SAFETY: matching leave for a successful join on this thread.
            unsafe { workgroup_sys::os_workgroup_leave(self.wg, &mut *self.token) };
        }
    }
}

/// Construction parameters for [`ParallelScheduler`].
#[derive(Debug, Clone, Copy)]
pub struct SchedulerConfig {
    /// Additional worker threads (the audio thread always participates).
    /// `0` executes every level inline on the audio thread.
    pub worker_threads: usize,
    /// Optional macOS audio workgroup the workers join.
    pub workgroup: Option<WorkgroupHandle>,
    /// Busy-spin iterations before an idle worker starts yielding.
    pub spin_iterations: u32,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            worker_threads: 0,
            workgroup: None,
            spin_iterations: 20_000,
        }
    }
}

#[derive(Clone, Copy)]
struct JobContext {
    nodes: *mut NodeRuntime,
    io: BlockIo,
}

struct Shared {
    claim: CachePadded<AtomicU64>,
    completed: CachePadded<AtomicUsize>,
    ctx: UnsafeCell<JobContext>,
    shutdown: AtomicBool,
    workgroup_joined: AtomicUsize,
    nodes_by_workers: AtomicU64,
}

// SAFETY: `ctx` is only written by the audio thread while no level is
// claimable and only read by workers after a successful Acquire CAS on
// `claim`, which synchronizes with the Release publication.
unsafe impl Sync for Shared {}
unsafe impl Send for Shared {}

impl Shared {
    /// Claims the next node index of the currently published level.
    #[inline]
    #[nonblocking]
    fn try_claim(&self) -> Option<usize> {
        let mut cur = self.claim.load(Ordering::Acquire);
        loop {
            let (next, end) = unpack_next_end(cur);
            if next >= end {
                return None;
            }
            match self.claim.compare_exchange_weak(
                cur,
                cur + NEXT_ONE,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(next),
                Err(actual) => cur = actual,
            }
        }
    }
}

/// Lock-free level-parallel executor for [`crate::CompiledGraph`].
pub struct ParallelScheduler {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
    generation: u64,
    config: SchedulerConfig,
}

impl ParallelScheduler {
    /// Spawns `config.worker_threads` workers. Call off the audio thread.
    pub fn new(config: SchedulerConfig) -> Self {
        let shared = Arc::new(Shared {
            claim: CachePadded::new(AtomicU64::new(0)),
            completed: CachePadded::new(AtomicUsize::new(0)),
            ctx: UnsafeCell::new(JobContext {
                nodes: std::ptr::null_mut(),
                io: BlockIo {
                    inputs: std::ptr::null(),
                    inputs_len: 0,
                    frames: 0,
                },
            }),
            shutdown: AtomicBool::new(false),
            workgroup_joined: AtomicUsize::new(0),
            nodes_by_workers: AtomicU64::new(0),
        });
        let workers = (0..config.worker_threads)
            .map(|i| {
                let shared = Arc::clone(&shared);
                std::thread::Builder::new()
                    .name(format!("tonewood-dsp-{i}"))
                    .spawn(move || worker_loop(shared, config))
                    .expect("failed to spawn DSP worker thread")
            })
            .collect();
        Self {
            shared,
            workers,
            generation: 0,
            config,
        }
    }

    pub fn worker_threads(&self) -> usize {
        self.workers.len()
    }

    pub fn config(&self) -> SchedulerConfig {
        self.config
    }

    /// Number of workers that successfully joined the OS audio workgroup.
    pub fn workgroup_joined_workers(&self) -> usize {
        self.shared.workgroup_joined.load(Ordering::Acquire)
    }

    /// Total nodes executed by worker threads (diagnostics).
    pub fn nodes_executed_by_workers(&self) -> u64 {
        self.shared.nodes_by_workers.load(Ordering::Relaxed)
    }

    /// Executes runtime nodes `start..end` (one topological level).
    ///
    /// # Safety
    /// `nodes` must point to the live node array of the graph being processed,
    /// every node in `start..end` must have all predecessors at indices
    /// `< start` already processed this block, and `io` must stay valid until
    /// this call returns.
    #[nonblocking]
    pub(crate) unsafe fn run_level(
        &mut self,
        nodes: *mut NodeRuntime,
        start: usize,
        end: usize,
        io: &BlockIo,
    ) {
        let len = end - start;
        if len == 0 {
            return;
        }
        if len == 1 || self.workers.is_empty() {
            for idx in start..end {
                // SAFETY: exclusive inline execution, preconditions upheld by caller.
                unsafe { process_node(nodes, idx, io) };
            }
            return;
        }

        // SAFETY: no level is claimable right now (previous level fully
        // completed), so no worker reads `ctx` concurrently.
        unsafe {
            *self.shared.ctx.get() = JobContext { nodes, io: *io };
        }
        self.shared.completed.store(0, Ordering::Relaxed);
        self.generation = self.generation.wrapping_add(1) & GEN_MASK;
        self.shared
            .claim
            .store(pack(self.generation, start, end), Ordering::Release);

        // The audio thread works alongside the pool.
        let mut done_here = 0;
        while let Some(idx) = self.shared.try_claim() {
            // SAFETY: the claim grants exclusive access to `idx`.
            unsafe { process_node(nodes, idx, io) };
            done_here += 1;
        }
        if done_here > 0 {
            self.shared.completed.fetch_add(done_here, Ordering::AcqRel);
        }
        while self.shared.completed.load(Ordering::Acquire) < len {
            std::hint::spin_loop();
        }
    }
}

impl Drop for ParallelScheduler {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        for w in self.workers.drain(..) {
            w.thread().unpark();
            let _ = w.join();
        }
    }
}

fn worker_loop(shared: Arc<Shared>, config: SchedulerConfig) {
    let membership = WorkgroupMembership::join(config.workgroup);
    if membership.joined {
        shared.workgroup_joined.fetch_add(1, Ordering::AcqRel);
    }
    let spin = config.spin_iterations.max(1);
    let mut idle: u32 = 0;
    while !shared.shutdown.load(Ordering::Acquire) {
        if let Some(idx) = shared.try_claim() {
            // SAFETY: successful Acquire CAS on the current claim word happens
            // after the audio thread's Release publication of `ctx`.
            let ctx = unsafe { *shared.ctx.get() };
            // SAFETY: the claim grants exclusive access to `idx`; the audio
            // thread keeps `nodes`/`io` alive until `completed` reaches len.
            unsafe { process_node(ctx.nodes, idx, &ctx.io) };
            shared.nodes_by_workers.fetch_add(1, Ordering::Relaxed);
            shared.completed.fetch_add(1, Ordering::AcqRel);
            idle = 0;
            continue;
        }
        idle = idle.saturating_add(1);
        if idle < spin {
            std::hint::spin_loop();
        } else if idle < spin.saturating_mul(2) {
            std::thread::yield_now();
        } else {
            // Long idle (transport stopped / no audio): back off. The audio
            // thread never wakes workers with a syscall; it simply executes
            // unclaimed nodes itself.
            std::thread::park_timeout(Duration::from_micros(200));
            idle = spin;
        }
    }
    drop(membership);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_word_roundtrip() {
        let w = pack(GEN_MASK, 12345, 4_000_000);
        assert_eq!(unpack_next_end(w), (12345, 4_000_000));
        assert_eq!(unpack_next_end(w + NEXT_ONE), (12346, 4_000_000));
        assert_eq!(w >> GEN_SHIFT, GEN_MASK);
    }
}
