//! A value that glides to where it is set, for the master chain.

use rtsan_standalone::nonblocking;

/// Two one-pole halves, one following the other, so that the value neither
/// starts nor ends with a kink.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Glide {
    pub(crate) target: f64,
    lead: f64,
    pub(crate) value: f64,
    keep: f64,
}

impl Glide {
    #[nonblocking]
    pub(crate) fn new(value: f64, secs: f64, rate: f64) -> Self {
        Self {
            target: value,
            lead: value,
            value,
            keep: (-1.0 / (secs * rate)).exp(),
        }
    }

    /// Takes a frame's step. Returns whether the value changed.
    #[inline]
    #[nonblocking]
    pub(crate) fn step(&mut self) -> bool {
        if self.value == self.target {
            return false;
        }
        let near = |from: f64, to: f64, keep: f64| {
            let left = to - from;
            if left.abs() < 1.0e-6 {
                to
            } else {
                to - left * keep
            }
        };
        self.lead = near(self.lead, self.target, self.keep);
        self.value = near(self.value, self.lead, self.keep);
        true
    }

    /// Goes there at once.
    #[nonblocking]
    pub(crate) fn settle(&mut self) {
        self.lead = self.target;
        self.value = self.target;
    }
}
