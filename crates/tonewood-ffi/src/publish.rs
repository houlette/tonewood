//! What the control thread hands to the app's threads.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tonewood_kernel::SeqCell;

use crate::types::{
    fixed, TonewoodAlias, TonewoodDevice, TonewoodEvent, TonewoodMidiPort, TonewoodStatus,
    TONEWOOD_EVENT_RESULT,
};

const STATUS_WORDS: usize = std::mem::size_of::<TonewoodStatus>() / 8;
const EVENTS: usize = 256;

/// The latest status in two slots: the writer fills the one readers are not
/// directed to, so a reader is disturbed only by two publications during its
/// copy.
#[derive(Default)]
pub(crate) struct StatusCell {
    slots: [SeqCell<STATUS_WORDS>; 2],
    current: AtomicUsize,
}

impl StatusCell {
    /// From one thread only.
    pub(crate) fn publish(&self, status: TonewoodStatus) {
        // SAFETY: same size, and no padding (asserted in `types`), so every
        // byte is initialized.
        let words: [u64; STATUS_WORDS] = unsafe { std::mem::transmute(status) };
        let next = self.current.load(Ordering::Relaxed) ^ 1;
        self.slots[next].write(words);
        self.current.store(next, Ordering::Release);
    }

    pub(crate) fn read(&self) -> Option<TonewoodStatus> {
        for _ in 0..16 {
            let slot = self.current.load(Ordering::Acquire);
            let words = self.slots[slot & 1].read();
            // Unchanged, so a newer value was not read ahead of its
            // publication (which could make a later read go backwards).
            if let (Some(words), true) = (words, slot == self.current.load(Ordering::Acquire)) {
                // SAFETY: the words are a whole `TonewoodStatus`, or zeros,
                // which are one too (integers and floats only).
                return Some(unsafe {
                    std::mem::transmute::<[u64; STATUS_WORDS], TonewoodStatus>(words)
                });
            }
        }
        None
    }
}

/// A bounded queue of events. When full, the oldest event that is not the
/// outcome of a request makes room; losses are counted.
#[derive(Default)]
pub(crate) struct Events {
    queue: Mutex<VecDeque<TonewoodEvent>>,
    pub(crate) dropped: AtomicU64,
}

impl Events {
    pub(crate) fn push(&self, event: TonewoodEvent) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        if queue.len() >= EVENTS {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            let other = queue.iter().position(|e| e.kind != TONEWOOD_EVENT_RESULT);
            match other {
                Some(i) => drop(queue.remove(i)),
                None if event.kind == TONEWOOD_EVENT_RESULT => drop(queue.pop_front()),
                None => return,
            }
        }
        queue.push_back(event);
    }

    pub(crate) fn pop(&self) -> Option<TonewoodEvent> {
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
    }
}

pub(crate) fn event(
    kind: u32,
    request_id: u64,
    code: i32,
    values: [u64; 2],
    text: &str,
) -> TonewoodEvent {
    TonewoodEvent {
        request_id,
        value0: values[0],
        value1: values[1],
        value2: 0,
        kind,
        code,
        text: fixed(text),
    }
}

/// The lists as of one generation. Immutable once published.
#[derive(Default, Clone)]
pub(crate) struct Lists {
    pub(crate) generation: u64,
    pub(crate) devices: Vec<TonewoodDevice>,
    pub(crate) midi_ports: Vec<TonewoodMidiPort>,
    pub(crate) aliases: Vec<TonewoodAlias>,
}

/// Holds the lock only to copy or replace the pointer.
#[derive(Default)]
pub(crate) struct ListCell(Mutex<Arc<Lists>>);

impl ListCell {
    pub(crate) fn get(&self) -> Arc<Lists> {
        Arc::clone(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(crate) fn set(&self, lists: Lists) {
        let old = std::mem::replace(
            &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner),
            Arc::new(lists),
        );
        // Freed outside the lock.
        drop(old);
    }
}
