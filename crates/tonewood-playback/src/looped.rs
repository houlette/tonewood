//! Playing some frames of the song over and over without a gap.
//!
//! Positions go on counting past the end of the loop, so that a take recorded
//! over several passes is one stretch of time, and the rings, which are
//! addressed by position, know nothing of it. [`Loop::place`] says which frame
//! of the song a position stands for.

use rtsan_standalone::nonblocking;

/// Frames of the song that are repeated once they are reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loop {
    from: i64,
    to: i64,
}

impl Loop {
    /// From one frame up to another; `None` if there is nothing between them.
    pub fn new(from: i64, to: i64) -> Option<Self> {
        (to.checked_sub(from)? > 0).then_some(Self { from, to })
    }

    pub(crate) fn from(self) -> i64 {
        self.from
    }

    pub(crate) fn to(self) -> i64 {
        self.to
    }

    /// The frame of the song at `position`, and for how many frames the song
    /// goes on from there.
    #[inline]
    #[nonblocking]
    pub fn place(self, position: i64) -> (i64, i64) {
        if position < self.to {
            return (position, self.to - position);
        }
        let into = (position - self.from) % (self.to - self.from);
        (self.from + into, self.to - self.from - into)
    }
}

/// [`Loop::place`], or the position itself without a loop.
#[inline]
#[nonblocking]
pub(crate) fn place(looped: Option<Loop>, position: i64) -> (i64, i64) {
    looped.map_or((position, i64::MAX), |l| l.place(position))
}
