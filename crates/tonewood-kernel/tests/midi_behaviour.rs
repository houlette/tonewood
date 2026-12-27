//! MIDI parsing, per-port queueing and sample-accurate merging.

use tonewood_kernel::{
    decode_ump_word, midi_input, BlockMidiEvent, ClockAnchor, MidiMessage, MidiStreamParser,
    PortId, UmpDecoder,
};

const RATE: u32 = 48_000;
const ANCHOR: ClockAnchor = ClockAnchor {
    host_ns: 1_000_000_000,
    sample_time: 48_000,
};

fn on(channel: u8, key: u8, velocity: u8) -> MidiMessage {
    MidiMessage::NoteOn {
        channel,
        key,
        velocity,
    }
}

fn off(channel: u8, key: u8, velocity: u8) -> MidiMessage {
    MidiMessage::NoteOff {
        channel,
        key,
        velocity,
    }
}

fn cc(channel: u8, controller: u8, value: u8) -> MidiMessage {
    MidiMessage::ControlChange {
        channel,
        controller,
        value,
    }
}

fn parse(parser: &mut MidiStreamParser, bytes: &[u8]) -> Vec<MidiMessage> {
    bytes.iter().filter_map(|&b| parser.push(b)).collect()
}

/// Host time of `frame` samples after the anchor.
fn at(frame: i64) -> u64 {
    (ANCHOR.host_ns as i64 + (frame as f64 * 1e9 / f64::from(RATE)).round() as i64) as u64
}

#[test]
fn running_status_and_velocity_zero() {
    let mut p = MidiStreamParser::new();
    let got = parse(&mut p, &[0x91, 60, 100, 62, 101, 60, 0, 0x81, 62, 33]);
    assert_eq!(
        got,
        [
            on(1, 60, 100),
            on(1, 62, 101),
            off(1, 60, 64),
            off(1, 62, 33)
        ]
    );
    assert_eq!(p.discarded(), 0);
}

#[test]
fn realtime_inside_messages_and_sysex() {
    let mut p = MidiStreamParser::new();
    let got = parse(
        &mut p,
        &[0x90, 0xf8, 60, 0xfa, 100, 0xf0, 1, 2, 0xfe, 3, 0xf7, 0xfc],
    );
    assert_eq!(
        got,
        [
            MidiMessage::Clock,
            MidiMessage::Start,
            on(0, 60, 100),
            MidiMessage::ActiveSensing,
            MidiMessage::Stop,
        ]
    );
    assert_eq!(p.sysex_skipped(), 1);
    assert_eq!(p.discarded(), 0);
    // SysEx cancels running status.
    assert!(parse(&mut p, &[60, 100]).is_empty());
    assert_eq!(p.discarded(), 2);
}

#[test]
fn truncated_stray_and_system_common_data() {
    let mut p = MidiStreamParser::new();
    // Stray data, a truncated note-on, an unterminated SysEx ended by a
    // status, a lone F7 and undefined statuses.
    let got = parse(
        &mut p,
        &[
            5, 6, 0x90, 60, 0xb0, 64, 127, 0xf0, 9, 0xc2, 7, 0xf7, 0xf4, 1, 0xfd,
        ],
    );
    assert_eq!(
        got,
        [
            cc(0, 64, 127),
            MidiMessage::ProgramChange {
                channel: 2,
                program: 7
            }
        ]
    );
    assert_eq!(p.sysex_skipped(), 1);
    // 5, 6, truncated note-on, F7, F4, 1, FD.
    assert_eq!(p.discarded(), 7);

    let got = parse(
        &mut p,
        &[
            0xf1, 0x25, 0xf2, 1, 2, 0xf3, 4, 0xf6, 0xe0, 0, 0x40, 0xd3, 9,
        ],
    );
    assert_eq!(
        got,
        [
            MidiMessage::TimeCode(0x25),
            MidiMessage::SongPosition(0x101),
            MidiMessage::SongSelect(4),
            MidiMessage::TuneRequest,
            MidiMessage::PitchBend {
                channel: 0,
                value: 0x2000
            },
            MidiMessage::ChannelPressure {
                channel: 3,
                pressure: 9
            },
        ]
    );
}

#[test]
fn random_bytes_never_produce_out_of_range_data() {
    let mut p = MidiStreamParser::new();
    let mut state = 0x5eed_u32;
    for _ in 0..500_000 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        match p.push((state >> 16) as u8) {
            Some(MidiMessage::NoteOn {
                channel,
                key,
                velocity,
            }) => assert!(channel < 16 && key < 128 && (1..128).contains(&velocity)),
            Some(MidiMessage::PitchBend { value, .. }) => assert!(value < 0x4000),
            _ => {}
        }
    }
}

#[test]
fn ump_channel_voice_words() {
    assert_eq!(decode_ump_word(0x2090_3c64), Some(on(0, 60, 100)));
    assert_eq!(decode_ump_word(0x2790_3c00), Some(off(0, 60, 64)));
    assert_eq!(decode_ump_word(0x20b3_4000), Some(cc(3, 64, 0)));
    for bad in [
        0x1090_3c64,
        0x4090_3c64,
        0x2070_3c64,
        0x20f8_0000,
        0x2090_8064,
    ] {
        assert_eq!(decode_ump_word(bad), None, "{bad:#010x}");
    }
    // A SysEx7 packet's second word looks like a note-on but is payload.
    let mut d = UmpDecoder::new();
    let words = [0x3006_0102, 0x2090_3c64, 0x2090_3e64];
    let got: Vec<_> = words.iter().filter_map(|&w| d.push(w)).collect();
    assert_eq!(got, [on(0, 62, 100)]);
}

#[test]
fn ports_merge_in_time_order_with_offsets_late_and_future() {
    let (mut inputs, mut merger) = midi_input(2, 64, 256, RATE);
    let [a, b] = &mut inputs[..] else {
        panic!("two ports")
    };
    a.push(at(-500), on(0, 1, 1)); // late
    a.push(at(10), on(0, 2, 1));
    a.push(at(63), on(0, 3, 1));
    a.push(at(64), on(0, 4, 1)); // next block
    b.push_bytes(at(5), &[0x91, 5, 1]);
    b.push_ump(at(40), &[0x2092_0601]);
    b.push(at(200), on(1, 7, 1));

    let first = merger.collect(ANCHOR, 48_000, 64).to_vec();
    let view = |e: &BlockMidiEvent| (e.offset, e.port.0, e.message);
    assert_eq!(
        first.iter().map(view).collect::<Vec<_>>(),
        [
            (0, 0, on(0, 1, 1)),
            (5, 1, on(1, 5, 1)),
            (10, 0, on(0, 2, 1)),
            (40, 1, on(2, 6, 1)),
            (63, 0, on(0, 3, 1)),
        ]
    );
    assert_eq!(
        merger
            .collect(ANCHOR, 48_064, 64)
            .iter()
            .map(view)
            .collect::<Vec<_>>(),
        [(0, 0, on(0, 4, 1))]
    );
    assert!(merger.collect(ANCHOR, 48_128, 64).is_empty());
    assert_eq!(
        merger
            .collect(ANCHOR, 48_192, 64)
            .iter()
            .map(view)
            .collect::<Vec<_>>(),
        [(8, 1, on(1, 7, 1))]
    );
}

#[test]
fn a_flooding_port_cannot_starve_another() {
    let (mut inputs, mut merger) = midi_input(2, 4096, 128, RATE);
    for _ in 0..1000 {
        inputs[0].push(at(0), MidiMessage::Clock);
    }
    inputs[1].push(at(1), on(0, 60, 1));
    let events = merger.collect(ANCHOR, 48_000, 64);
    assert!(events.iter().any(|e| e.port == PortId(1)));
    assert!(events.len() <= 128);
    // Everything queued is eventually delivered.
    let mut delivered = events.len();
    for block in 1..100 {
        delivered += merger.collect(ANCHOR, 48_000 + block * 64, 64).len();
    }
    assert_eq!(delivered, 1001);
}

#[test]
fn overflow_is_counted_and_resets_the_port() {
    let (mut inputs, mut merger) = midi_input(2, 4, 256, RATE);
    for key in 0..4 {
        assert!(inputs[0].push(at(0), on(0, key, 1)));
    }
    assert!(!inputs[0].push(at(1), off(0, 0, 0)), "ring full");
    inputs[1].push(at(2), on(5, 60, 1));
    let events = merger.collect(ANCHOR, 48_000, 64).to_vec();
    assert_eq!(merger.dropped(PortId(0)), 1);
    assert_eq!(merger.resets(PortId(0)), 1);
    assert_eq!(merger.flushed(PortId(0)), 4);
    assert_eq!(merger.dropped(PortId(1)), 0);

    let reset: Vec<_> = events.iter().filter(|e| e.reset).collect();
    assert_eq!(reset.len(), 32);
    for channel in 0..16_u8 {
        let pair = &reset[usize::from(channel) * 2..][..2];
        assert_eq!(pair[0].message, cc(channel, 64, 0), "sustain released");
        assert_eq!(pair[1].message, cc(channel, 123, 0), "all notes off");
        assert!(pair.iter().all(|e| e.port == PortId(0) && e.offset == 0));
    }
    // The other port is untouched and nothing stale follows the reset.
    let rest: Vec<_> = events.iter().filter(|e| !e.reset).collect();
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].port, PortId(1));

    // The port works again afterwards.
    assert!(inputs[0].push(at(70), on(0, 9, 1)));
    let events = merger.collect(ANCHOR, 48_064, 64);
    assert_eq!(events.len(), 1);
    assert!(!events[0].reset);
}

#[test]
fn concurrent_producers_lose_nothing_and_stay_ordered_per_port() {
    const PER_PORT: u64 = 2_000;
    let (inputs, mut merger) = midi_input(4, 4096, 512, RATE);
    let threads: Vec<_> = inputs
        .into_iter()
        .map(|mut input| {
            std::thread::spawn(move || {
                for i in 0..PER_PORT {
                    let pitch = MidiMessage::SongPosition(i as u16);
                    assert!(input.push(at(i as i64), pitch));
                }
            })
        })
        .collect();
    let mut next = [0_u16; 4];
    let mut block = 0;
    while next.iter().any(|&n| u64::from(n) < PER_PORT) {
        for e in merger.collect(ANCHOR, 48_000 + block * 64, 64) {
            assert!(!e.reset);
            let port = usize::from(e.port.0);
            assert_eq!(e.message, MidiMessage::SongPosition(next[port]));
            next[port] += 1;
        }
        block += 1;
    }
    for t in threads {
        t.join().expect("producer");
    }
}
