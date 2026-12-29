//! State owned by an operating system callback, with a teardown that
//! guarantees the callback is not running and cannot start.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

const BUSY: u32 = 1;
const CLOSED: u32 = 2;

/// A `T` that one callback at a time may use until it is closed.
///
/// The cell itself is leaked (a few bytes per session) and is what the
/// operating system is handed, so even a callback arriving after teardown reads
/// valid memory, finds it closed and returns.
pub struct CallbackCell<T> {
    state: AtomicU32,
    value: UnsafeCell<Option<Box<T>>>,
}

// SAFETY: `value` is only touched by whoever set BUSY while CLOSED was clear,
// or by the one closer after CLOSED is set and BUSY is clear.
unsafe impl<T: Send> Sync for CallbackCell<T> {}

/// Clears BUSY even if the callback body unwinds.
struct Release<'a>(&'a AtomicU32);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        self.0.fetch_and(!BUSY, Ordering::Release);
    }
}

impl<T: Send> CallbackCell<T> {
    pub fn leak(value: T) -> &'static Self
    where
        T: 'static,
    {
        Box::leak(Box::new(Self {
            state: AtomicU32::new(0),
            value: UnsafeCell::new(Some(Box::new(value))),
        }))
    }

    /// Runs `f` on the state, unless the cell is closed or another call is
    /// inside. Lock-free.
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        self.state
            .compare_exchange(0, BUSY, Ordering::Acquire, Ordering::Relaxed)
            .ok()?;
        let _release = Release(&self.state);
        // SAFETY: BUSY grants exclusive access.
        unsafe { (*self.value.get()).as_deref_mut() }.map(f)
    }

    /// Stops any further [`Self::with`], waits for the one in progress and
    /// hands the state back. Only the first call gets it. Must not be called
    /// from inside `with`.
    pub fn close(&self) -> Option<Box<T>> {
        if self.state.fetch_or(CLOSED, Ordering::AcqRel) & CLOSED != 0 {
            return None;
        }
        while self.state.load(Ordering::Acquire) & BUSY != 0 {
            std::thread::sleep(Duration::from_micros(100));
        }
        // SAFETY: closed and idle, and only the first closer gets here.
        unsafe { (*self.value.get()).take() }
    }
}
