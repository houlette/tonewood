//! Platform-independent parts of the CoreMIDI binding: which port slot each
//! hardware source uses, the event list layout and the host clock.

use rtsan_standalone::nonblocking;

use super::PortId;

/// Host clock ticks (`mach_absolute_time`) to nanoseconds, as given by
/// `mach_timebase_info`. The audio clock anchor and MIDI timestamps both use
/// it, so they share one time base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostClock {
    numer: u32,
    denom: u32,
}

impl HostClock {
    /// A zero numerator or denominator is treated as 1.
    pub fn new(numer: u32, denom: u32) -> Self {
        Self {
            numer: numer.max(1),
            denom: denom.max(1),
        }
    }

    #[inline]
    #[nonblocking]
    pub fn to_ns(self, ticks: u64) -> u64 {
        let ns = u128::from(ticks) * u128::from(self.numer) / u128::from(self.denom);
        u64::try_from(ns).unwrap_or(u64::MAX)
    }

    /// Nanoseconds of a MIDI timestamp, where zero means `now_ticks`.
    #[inline]
    #[nonblocking]
    pub fn midi_time_ns(self, timestamp: u64, now_ticks: u64) -> u64 {
        self.to_ns(if timestamp == 0 { now_ticks } else { timestamp })
    }
}

/// Most words CoreMIDI puts in one event packet.
const MAX_PACKET_WORDS: usize = 64;

/// Calls `packet(timestamp, words)` for every packet of a CoreMIDI
/// `MIDIEventList`: `protocol: u32, numPackets: u32`, then packets of
/// `timeStamp: u64, wordCount: u32, words: [u32; wordCount]`, 4-byte aligned.
/// Stops at a packet claiming more than 64 words.
///
/// # Safety
/// `list` must point to a well-formed event list, 4-byte aligned.
#[nonblocking]
pub unsafe fn for_each_event_packet(list: *const u32, mut packet: impl FnMut(u64, &[u32])) {
    // SAFETY: the caller guarantees the layout; every read is 4-byte aligned.
    unsafe {
        let count = list.add(1).read();
        let mut at = list.add(2);
        for _ in 0..count {
            let timestamp = at.cast::<u64>().read_unaligned();
            let words = at.add(2).read() as usize;
            if words > MAX_PACKET_WORDS {
                return;
            }
            let data = at.add(3);
            packet(timestamp, std::slice::from_raw_parts(data, words));
            at = data.add(words);
        }
    }
}

/// The operating system's permanent identifier of a source
/// (`kMIDIPropertyUniqueID`).
pub type SourceId = i32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceInfo {
    pub id: SourceId,
    pub name: String,
}

/// What the binding must do after a change in the sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortAction {
    Connect { port: PortId, source: SourceInfo },
    Disconnect { port: PortId, source: SourceInfo },
}

#[derive(Debug, Clone)]
struct Slot {
    source: SourceInfo,
    connected: bool,
    /// When it was last disconnected, to pick a slot to reuse.
    left: u64,
}

/// Assigns each source a port slot that it keeps across unplugging and
/// replugging. When every slot has been used, the one disconnected longest ago
/// is given to the newcomer. Non-real-time.
#[derive(Debug)]
pub struct PortRegistry {
    slots: Vec<Option<Slot>>,
    departures: u64,
}

impl PortRegistry {
    pub fn new(ports: usize) -> Self {
        Self {
            slots: vec![None; ports],
            departures: 0,
        }
    }

    /// Name of the source using `port`, connected or not.
    pub fn name(&self, port: PortId) -> Option<&str> {
        let slot = self.slots.get(usize::from(port.0))?.as_ref()?;
        Some(&slot.source.name)
    }

    /// Connected ports in port order.
    pub fn connected(&self) -> Vec<(PortId, SourceInfo)> {
        (0_u8..)
            .zip(&self.slots)
            .filter_map(|(i, s)| {
                let s = s.as_ref().filter(|s| s.connected)?;
                Some((PortId(i), s.source.clone()))
            })
            .collect()
    }

    /// Compares `present` with what is connected. Disconnections come first.
    /// Sources that find no free slot are left out.
    pub fn reconcile(&mut self, present: &[SourceInfo]) -> Vec<PortAction> {
        let mut actions = Vec::new();
        for (i, slot) in (0_u8..).zip(self.slots.iter_mut()) {
            let Some(slot) = slot.as_mut().filter(|s| s.connected) else {
                continue;
            };
            if !present.iter().any(|p| p.id == slot.source.id) {
                slot.connected = false;
                self.departures += 1;
                slot.left = self.departures;
                actions.push(PortAction::Disconnect {
                    port: PortId(i),
                    source: slot.source.clone(),
                });
            }
        }
        for source in present {
            let known = self
                .slots
                .iter()
                .position(|s| s.as_ref().is_some_and(|s| s.source.id == source.id));
            let index = match known {
                Some(i) => {
                    let connected = self.slots[i].as_ref().is_some_and(|s| s.connected);
                    if connected {
                        continue;
                    }
                    i
                }
                None => match self.free_slot() {
                    Some(i) => i,
                    None => continue,
                },
            };
            self.slots[index] = Some(Slot {
                source: source.clone(),
                connected: true,
                left: 0,
            });
            actions.push(PortAction::Connect {
                port: PortId(index as u8),
                source: source.clone(),
            });
        }
        actions
    }

    fn free_slot(&self) -> Option<usize> {
        if let Some(i) = self.slots.iter().position(Option::is_none) {
            return Some(i);
        }
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().filter(|s| !s.connected).map(|s| (s.left, i)))
            .min()
            .map(|(_, i)| i)
    }
}
