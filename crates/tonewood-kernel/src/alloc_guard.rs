//! Thread-local allocation-counting `GlobalAlloc` wrapper for zero-allocation
//! verification tests on the audio callback thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static GUARD_DEPTH: Cell<u32> = const { Cell::new(0) };
    static ALLOC_OPS: Cell<usize> = const { Cell::new(0) };
    static DEALLOC_OPS: Cell<usize> = const { Cell::new(0) };
    static REALLOC_OPS: Cell<usize> = const { Cell::new(0) };
}

/// Counts heap allocations, deallocations, and reallocations on the current
/// thread while inside [`count_allocations`] or [`assert_zero_allocations`].
pub struct CountingAllocator;

impl CountingAllocator {
    pub const fn new() -> Self {
        Self
    }
}

impl Default for CountingAllocator {
    fn default() -> Self {
        Self::new()
    }
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = GUARD_DEPTH.try_with(|depth| {
            if depth.get() > 0 {
                let _ = ALLOC_OPS.try_with(|c| c.set(c.get().saturating_add(1)));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let _ = GUARD_DEPTH.try_with(|depth| {
            if depth.get() > 0 {
                let _ = DEALLOC_OPS.try_with(|c| c.set(c.get().saturating_add(1)));
            }
        });
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = GUARD_DEPTH.try_with(|depth| {
            if depth.get() > 0 {
                let _ = REALLOC_OPS.try_with(|c| c.set(c.get().saturating_add(1)));
            }
        });
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

/// Allocation activity captured on the current thread during a guarded closure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AllocStats {
    pub alloc_ops: usize,
    pub dealloc_ops: usize,
    pub realloc_ops: usize,
}

impl AllocStats {
    #[inline]
    pub fn total(&self) -> usize {
        self.alloc_ops + self.dealloc_ops + self.realloc_ops
    }

    #[inline]
    pub fn is_zero(&self) -> bool {
        self.total() == 0
    }
}

struct GuardDropper {
    prev_depth: u32,
}

impl Drop for GuardDropper {
    fn drop(&mut self) {
        let _ = GUARD_DEPTH.try_with(|depth| depth.set(self.prev_depth));
    }
}

/// Executes `f` while counting all heap operations triggered on the calling
/// thread via [`CountingAllocator`].
///
/// Only meaningful when the binary or integration test installs
/// `#[global_allocator] static GLOBAL: CountingAllocator = CountingAllocator::new();`.
pub fn count_allocations<F, R>(f: F) -> (R, AllocStats)
where
    F: FnOnce() -> R,
{
    let prev_depth = GUARD_DEPTH.with(|d| {
        let prev = d.get();
        d.set(prev + 1);
        prev
    });
    let _dropper = GuardDropper { prev_depth };

    let before_alloc = ALLOC_OPS.with(|c| c.get());
    let before_dealloc = DEALLOC_OPS.with(|c| c.get());
    let before_realloc = REALLOC_OPS.with(|c| c.get());

    let result = f();

    let stats = AllocStats {
        alloc_ops: ALLOC_OPS.with(|c| c.get()).saturating_sub(before_alloc),
        dealloc_ops: DEALLOC_OPS.with(|c| c.get()).saturating_sub(before_dealloc),
        realloc_ops: REALLOC_OPS.with(|c| c.get()).saturating_sub(before_realloc),
    };
    (result, stats)
}

/// Executes `f` and panics if any allocation, deallocation, or reallocation
/// occurred on the current thread.
pub fn assert_zero_allocations<F, R>(context: &str, f: F) -> R
where
    F: FnOnce() -> R,
{
    let (result, stats) = count_allocations(f);
    assert!(
        stats.is_zero(),
        "real-time allocation violation in {context}: {stats:?}"
    );
    result
}
