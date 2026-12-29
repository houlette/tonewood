//! Allocation-free MIDI 1.0 byte-stream and Universal MIDI Packet parsing.

use rtsan_standalone::nonblocking;

use super::MidiMessage;

/// Data bytes following a status byte.
#[inline]
#[nonblocking]
fn data_len(status: u8) -> u8 {
    match status {
        0xc0..=0xdf | 0xf1 | 0xf3 => 1,
        0xf6 => 0,
        _ => 2,
    }
}

/// Parser for one port's MIDI 1.0 byte stream. Keeps state between packets:
/// running status, partial messages and SysEx may all span them.
#[derive(Debug, Clone, Default)]
pub struct MidiStreamParser {
    /// Status awaiting data: running status, or a system common message.
    status: Option<u8>,
    data: [u8; 2],
    len: u8,
    in_sysex: bool,
    sysex_skipped: u64,
    discarded: u64,
}

impl MidiStreamParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// SysEx messages skipped (counted when they start).
    pub fn sysex_skipped(&self) -> u64 {
        self.sysex_skipped
    }

    /// Stray data bytes, undefined status bytes and truncated messages.
    pub fn discarded(&self) -> u64 {
        self.discarded
    }

    /// Consumes one byte; returns the message it completes, if any.
    #[nonblocking]
    pub fn push(&mut self, byte: u8) -> Option<MidiMessage> {
        match byte {
            // Realtime may interleave anything and leaves all state alone.
            0xf8..=0xff => {
                let message = match byte {
                    0xf8 => MidiMessage::Clock,
                    0xfa => MidiMessage::Start,
                    0xfb => MidiMessage::Continue,
                    0xfc => MidiMessage::Stop,
                    0xfe => MidiMessage::ActiveSensing,
                    0xff => MidiMessage::SystemReset,
                    _ => {
                        self.discarded += 1;
                        return None;
                    }
                };
                Some(message)
            }
            0x80..=0xf7 => self.status_byte(byte),
            _ => self.data_byte(byte),
        }
    }

    #[nonblocking]
    fn status_byte(&mut self, byte: u8) -> Option<MidiMessage> {
        if self.len > 0 {
            self.discarded += 1; // truncated message
            self.len = 0;
        }
        let ended_sysex = std::mem::replace(&mut self.in_sysex, false);
        self.status = None;
        match byte {
            0xf0 => {
                self.in_sysex = true;
                self.sysex_skipped += 1;
            }
            0xf7 if ended_sysex => {}
            0xf4 | 0xf5 | 0xf7 => self.discarded += 1,
            0xf6 => return Some(MidiMessage::TuneRequest),
            _ => self.status = Some(byte),
        }
        None
    }

    #[nonblocking]
    fn data_byte(&mut self, byte: u8) -> Option<MidiMessage> {
        if self.in_sysex {
            return None;
        }
        let Some(status) = self.status else {
            self.discarded += 1;
            return None;
        };
        if let Some(slot) = self.data.get_mut(usize::from(self.len)) {
            *slot = byte;
        }
        self.len += 1;
        if self.len < data_len(status) {
            return None;
        }
        let [d1, d2] = self.data;
        let d2 = if self.len > 1 { d2 } else { 0 };
        self.len = 0;
        if status < 0xf0 {
            // Channel status stays in force (running status).
            return MidiMessage::channel_voice(status, d1, d2);
        }
        self.status = None;
        match status {
            0xf1 => Some(MidiMessage::TimeCode(d1)),
            0xf2 => Some(MidiMessage::SongPosition(
                u16::from(d1) | (u16::from(d2) << 7),
            )),
            0xf3 => Some(MidiMessage::SongSelect(d1)),
            _ => None,
        }
    }
}

/// Decodes a one-word Universal MIDI Packet: a system common or real-time
/// message (message type 1: clock, start, stop and so on) or a MIDI 1.0
/// channel voice message (type 2). Returns `None` for other types and
/// malformed words. The group is ignored.
#[nonblocking]
pub fn decode_ump_word(word: u32) -> Option<MidiMessage> {
    let [kind_group, status, d1, d2] = word.to_be_bytes();
    if (d1 | d2) & 0x80 != 0 {
        return None;
    }
    match kind_group >> 4 {
        1 => system_message(status, d1, d2),
        2 if (0x80..0xf0).contains(&status) => MidiMessage::channel_voice(status, d1, d2),
        _ => None,
    }
}

#[nonblocking]
fn system_message(status: u8, d1: u8, d2: u8) -> Option<MidiMessage> {
    Some(match status {
        0xf1 => MidiMessage::TimeCode(d1),
        0xf2 => MidiMessage::SongPosition(u16::from(d1) | (u16::from(d2) << 7)),
        0xf3 => MidiMessage::SongSelect(d1),
        0xf6 => MidiMessage::TuneRequest,
        0xf8 => MidiMessage::Clock,
        0xfa => MidiMessage::Start,
        0xfb => MidiMessage::Continue,
        0xfc => MidiMessage::Stop,
        0xfe => MidiMessage::ActiveSensing,
        0xff => MidiMessage::SystemReset,
        _ => return None,
    })
}

/// Words in a packet of each message type.
const UMP_WORDS: [u8; 16] = [1, 1, 1, 2, 2, 4, 1, 1, 2, 2, 2, 3, 3, 4, 4, 4];

/// Walks a UMP word stream, so that payload words of longer packets (SysEx,
/// MIDI 2.0 and so on) are never mistaken for channel voice messages.
#[derive(Debug, Clone, Default)]
pub struct UmpDecoder {
    /// Words left of the current multi-word packet.
    skip: u8,
}

impl UmpDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    #[nonblocking]
    pub fn push(&mut self, word: u32) -> Option<MidiMessage> {
        if self.skip > 0 {
            self.skip -= 1;
            return None;
        }
        let words = UMP_WORDS.get((word >> 28) as usize).copied().unwrap_or(1);
        self.skip = words.saturating_sub(1);
        decode_ump_word(word)
    }
}
