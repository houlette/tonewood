//! One lock-free ring per port, merged on the audio thread into time-ordered
//! per-block events.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;

use super::{MidiEvent, MidiMessage, MidiStreamParser, PortId, UmpDecoder};
use crate::queue::{spsc_channel, SpscConsumer, SpscProducer};

/// Most input ports one merger handles.
pub const MAX_MIDI_PORTS: usize = 32;
/// Default event capacity of one block.
pub const DEFAULT_BLOCK_EVENTS: usize = 2048;
/// Events in a port reset: sustain off and all notes off on every channel.
const RESET_EVENTS: usize = 32;

#[derive(Default)]
struct PortShared {
    dropped: AtomicU64,
    /// Events were lost since the merger last looked.
    overflowed: AtomicBool,
}

/// Producer for one port, owned by its MIDI input callback.
pub struct MidiPortInput {
    port: PortId,
    ring: SpscProducer<MidiEvent>,
    shared: Arc<PortShared>,
    bytes: MidiStreamParser,
    ump: UmpDecoder,
}

impl MidiPortInput {
    pub fn port(&self) -> PortId {
        self.port
    }

    /// Queues a message. If the ring is full the message is dropped and
    /// counted, the port is flagged for a reset and `false` is returned.
    #[nonblocking]
    pub fn push(&mut self, time_ns: u64, message: MidiMessage) -> bool {
        let event = MidiEvent {
            time_ns,
            port: self.port,
            message,
        };
        let queued = self.ring.try_push(event).is_ok();
        if !queued {
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            self.shared.overflowed.store(true, Ordering::Release);
        }
        queued
    }

    /// Parses MIDI 1.0 bytes received at `time_ns` and queues the messages.
    #[nonblocking]
    pub fn push_bytes(&mut self, time_ns: u64, bytes: &[u8]) {
        for &byte in bytes {
            if let Some(message) = self.bytes.push(byte) {
                self.push(time_ns, message);
            }
        }
    }

    /// Decodes the Universal MIDI Packet words of one CoreMIDI packet and
    /// queues the channel voice and system messages. A packet holds whole messages, so a
    /// truncated one is forgotten at the next call.
    #[nonblocking]
    pub fn push_ump(&mut self, time_ns: u64, words: &[u32]) {
        self.ump = UmpDecoder::new();
        for &word in words {
            if let Some(message) = self.ump.push(word) {
                self.push(time_ns, message);
            }
        }
    }

    /// Handle that makes the merger reset this port, for use from another
    /// thread when the port's source goes away.
    pub fn reset_handle(&self) -> PortResetHandle {
        PortResetHandle(Arc::clone(&self.shared))
    }

    pub fn parser(&self) -> &MidiStreamParser {
        &self.bytes
    }
}

/// Requests a reset of one port (sustain off and all notes off, queue
/// discarded), so that a disappearing device leaves no stuck notes.
#[derive(Clone)]
pub struct PortResetHandle(Arc<PortShared>);

impl PortResetHandle {
    pub fn request_reset(&self) {
        self.0.overflowed.store(true, Ordering::Release);
    }
}

/// Ties host time to the sample clock: `host_ns` is the host time of sample
/// `sample_time`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockAnchor {
    pub host_ns: u64,
    pub sample_time: u64,
}

impl ClockAnchor {
    /// Sample (possibly negative) nearest to `time_ns`.
    #[nonblocking]
    fn sample_of(self, time_ns: u64, sample_rate_hz: u32) -> i128 {
        let delta = i128::from(time_ns) - i128::from(self.host_ns);
        let samples = (delta * i128::from(sample_rate_hz) + 500_000_000).div_euclid(1_000_000_000);
        i128::from(self.sample_time) + samples
    }
}

/// An event placed within the current block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockMidiEvent {
    /// Frame offset from the start of the block.
    pub offset: u32,
    pub port: PortId,
    pub message: MidiMessage,
    /// Generated because the port lost events.
    pub reset: bool,
}

struct Port {
    ring: SpscConsumer<MidiEvent>,
    shared: Arc<PortShared>,
    /// Popped but not yet delivered.
    head: Option<MidiEvent>,
    /// Events delivered from this port in the current block.
    delivered: usize,
    resets: u64,
    flushed: u64,
}

/// Audio-thread side: merges every port into one block's events.
pub struct MidiMerger {
    ports: Box<[Port]>,
    events: Box<[BlockMidiEvent]>,
    len: usize,
    sample_rate_hz: u32,
}

/// Allocates rings of `ring_capacity` events for `ports` inputs (capped at
/// [`MAX_MIDI_PORTS`]) and a merger producing at most `block_events` events a
/// block (raised, if need be, to hold a reset of every port and as much again).
pub fn midi_input(
    ports: usize,
    ring_capacity: usize,
    block_events: usize,
    sample_rate_hz: u32,
) -> (Vec<MidiPortInput>, MidiMerger) {
    let ports = ports.min(MAX_MIDI_PORTS);
    let mut inputs = Vec::with_capacity(ports);
    let mut consumers = Vec::with_capacity(ports);
    for index in 0..ports {
        let (tx, rx) = spsc_channel(ring_capacity);
        let shared = Arc::new(PortShared::default());
        inputs.push(MidiPortInput {
            port: PortId(index as u8),
            ring: tx,
            shared: Arc::clone(&shared),
            bytes: MidiStreamParser::new(),
            ump: UmpDecoder::new(),
        });
        consumers.push(Port {
            ring: rx,
            shared,
            head: None,
            delivered: 0,
            resets: 0,
            flushed: 0,
        });
    }
    let capacity = block_events.max(ports * RESET_EVENTS * 2);
    let empty = BlockMidiEvent {
        offset: 0,
        port: PortId(0),
        message: MidiMessage::ActiveSensing,
        reset: false,
    };
    let merger = MidiMerger {
        ports: consumers.into_boxed_slice(),
        events: vec![empty; capacity].into_boxed_slice(),
        len: 0,
        sample_rate_hz,
    };
    (inputs, merger)
}

impl MidiMerger {
    #[inline]
    #[nonblocking]
    fn emit(&mut self, event: BlockMidiEvent) {
        if let Some(slot) = self.events.get_mut(self.len) {
            *slot = event;
            self.len += 1;
        }
    }

    /// Returns the events of the `frames`-long block starting at
    /// `block_start` (a sample time), ordered by offset.
    ///
    /// Late events land on offset 0 and future ones stay queued. A port that
    /// overflowed first gets a reset and has its queue discarded, because a
    /// lost note-off would leave a note stuck. Each port has an equal share of
    /// the block's capacity; what exceeds it waits for the next block.
    #[nonblocking]
    pub fn collect(
        &mut self,
        anchor: ClockAnchor,
        block_start: u64,
        frames: usize,
    ) -> &[BlockMidiEvent] {
        self.len = 0;
        if frames == 0 || self.ports.is_empty() {
            return &[];
        }
        for index in 0..self.ports.len() {
            let Some(port) = self.ports.get_mut(index) else {
                continue;
            };
            port.delivered = 0;
            if !port.shared.overflowed.swap(false, Ordering::AcqRel) {
                continue;
            }
            port.resets += 1;
            port.flushed += u64::from(port.head.take().is_some());
            // Bounded, in case the producer keeps writing.
            for _ in 0..port.ring.capacity() {
                if port.ring.try_pop().is_none() {
                    break;
                }
                port.flushed += 1;
            }
            for channel in 0..16 {
                // Sustain first: held notes ignore "all notes off".
                for controller in [64, 123] {
                    self.emit(BlockMidiEvent {
                        offset: 0,
                        port: PortId(index as u8),
                        message: MidiMessage::ControlChange {
                            channel,
                            controller,
                            value: 0,
                        },
                        reset: true,
                    });
                }
            }
        }
        let share = ((self.events.len() - self.len) / self.ports.len()).max(1);
        let end = i128::from(block_start) + frames as i128;
        let mut last_offset = 0_u32;
        while self.len < self.events.len() {
            // Earliest deliverable head; ties go to the lowest port.
            let mut next: Option<(u64, usize, i128)> = None;
            for (index, port) in self.ports.iter_mut().enumerate() {
                if port.delivered >= share {
                    continue;
                }
                if port.head.is_none() {
                    port.head = port.ring.try_pop();
                }
                let Some(head) = port.head else {
                    continue;
                };
                let sample = anchor.sample_of(head.time_ns, self.sample_rate_hz);
                if sample < end && !next.is_some_and(|(time, ..)| time <= head.time_ns) {
                    next = Some((head.time_ns, index, sample));
                }
            }
            let Some((_, index, sample)) = next else {
                break;
            };
            let Some(port) = self.ports.get_mut(index) else {
                break;
            };
            let Some(event) = port.head.take() else {
                break;
            };
            port.delivered += 1;
            let offset = (sample - i128::from(block_start)).max(0) as u32;
            // A port with out-of-order timestamps must not go backwards.
            last_offset = last_offset.max(offset);
            self.emit(BlockMidiEvent {
                offset: last_offset,
                port: event.port,
                message: event.message,
                reset: false,
            });
        }
        self.events.get(..self.len).unwrap_or(&[])
    }

    /// Events the port's producer could not queue.
    pub fn dropped(&self, port: PortId) -> u64 {
        self.ports
            .get(usize::from(port.0))
            .map_or(0, |p| p.shared.dropped.load(Ordering::Relaxed))
    }

    /// Queued events discarded by resets.
    pub fn flushed(&self, port: PortId) -> u64 {
        self.ports.get(usize::from(port.0)).map_or(0, |p| p.flushed)
    }

    /// Resets emitted for the port.
    pub fn resets(&self, port: PortId) -> u64 {
        self.ports.get(usize::from(port.0)).map_or(0, |p| p.resets)
    }
}
