//! Port identity across hot-plugging, event list walking, host time, UMP
//! system messages and the reset of a vanished port.

use tonewood_kernel::{
    decode_ump_word, for_each_event_packet, midi_input, ClockAnchor, HostClock, MidiMessage,
    PortAction, PortId, PortRegistry, SourceInfo,
};

fn source(id: i32) -> SourceInfo {
    SourceInfo {
        id,
        endpoint: id.unsigned_abs(),
        name: format!("source {id}"),
    }
}

fn connect(port: u8, id: i32) -> PortAction {
    PortAction::Connect {
        port: PortId(port),
        source: source(id),
    }
}

fn disconnect(port: u8, id: i32) -> PortAction {
    PortAction::Disconnect {
        port: PortId(port),
        source: source(id),
    }
}

#[test]
fn a_source_keeps_its_port_across_replugging() {
    let mut ports = PortRegistry::new(3);
    let first = ports.reconcile(&[source(-5), source(8)]);
    assert_eq!(first, [connect(0, -5), connect(1, 8)]);
    assert!(ports.reconcile(&[source(8), source(-5)]).is_empty());
    assert_eq!(ports.reconcile(&[source(8)]), [disconnect(0, -5)]);
    assert_eq!(ports.name(PortId(0)), Some("source -5"));
    assert_eq!(ports.reconcile(&[source(8), source(9)]), [connect(2, 9)]);
    // Back again, in its old port.
    assert_eq!(
        ports.reconcile(&[source(9), source(-5)]),
        [disconnect(1, 8), connect(0, -5)]
    );
    assert_eq!(ports.connected().len(), 2);
}

#[test]
fn a_full_registry_reuses_the_port_gone_longest() {
    let mut ports = PortRegistry::new(2);
    ports.reconcile(&[source(1), source(2)]);
    assert!(ports
        .reconcile(&[source(1), source(2), source(3)])
        .is_empty());
    ports.reconcile(&[source(1)]); // 2 leaves first
    ports.reconcile(&[]);
    assert_eq!(ports.reconcile(&[source(3)]), [connect(1, 3)]);
    assert_eq!(ports.reconcile(&[source(3), source(4)]), [connect(0, 4)]);
}

#[test]
fn event_lists_are_walked_packet_by_packet() {
    // protocol, numPackets, then packets of timestamp, wordCount, words.
    let list: [u32; 14] = [
        1,
        3,
        0x0000_0005,
        0x0000_0001,
        2,
        0x2090_3c64,
        0x10f8_0000,
        0,
        0,
        0,
        7,
        0,
        1,
        0x10fa_0000,
    ];
    // The visitor runs in the real-time context, so it must not allocate.
    let mut seen = Vec::with_capacity(4);
    // SAFETY: a well-formed, 4-byte aligned list.
    unsafe {
        for_each_event_packet(list.as_ptr(), |t, w| {
            let mut words = [0; 2];
            words[..w.len()].copy_from_slice(w);
            seen.push((t, words, w.len()));
        });
    }
    assert_eq!(
        seen,
        [
            (0x0000_0001_0000_0005, [0x2090_3c64, 0x10f8_0000], 2),
            (0, [0, 0], 0),
            (7, [0x10fa_0000, 0], 1),
        ]
    );
    let bad: [u32; 5] = [1, 9, 0, 0, 65];
    // SAFETY: the oversized packet is rejected before its words are read.
    unsafe { for_each_event_packet(bad.as_ptr(), |_, _| panic!("read")) };
}

#[test]
fn host_time_converts_and_zero_means_now() {
    let clock = HostClock::new(125, 3); // Apple Silicon's 24 MHz timebase
    assert_eq!(clock.to_ns(24_000_000), 1_000_000_000);
    assert_eq!(clock.midi_time_ns(0, 48), 2_000);
    assert_eq!(clock.midi_time_ns(24, 48), 1_000);
    assert_eq!(clock.to_ns(u64::MAX), u64::MAX);
}

#[test]
fn ump_system_messages_are_decoded() {
    for (word, message) in [
        (0x10f8_0000, MidiMessage::Clock),
        (0x1ffa_0000, MidiMessage::Start),
        (0x10fb_0000, MidiMessage::Continue),
        (0x10fc_0000, MidiMessage::Stop),
        (0x10f2_0102, MidiMessage::SongPosition(0x101)),
        (0x10f1_1200, MidiMessage::TimeCode(0x12)),
        (0x10f3_0500, MidiMessage::SongSelect(5)),
        (0x10f6_0000, MidiMessage::TuneRequest),
        (0x10fe_0000, MidiMessage::ActiveSensing),
        (0x10ff_0000, MidiMessage::SystemReset),
    ] {
        assert_eq!(decode_ump_word(word), Some(message), "{word:#x}");
    }
    for word in [
        0x10f0_0000,
        0x10f4_0000,
        0x1090_3c64,
        0x10f2_8000,
        0x20f8_0000,
    ] {
        assert_eq!(decode_ump_word(word), None, "{word:#x}");
    }
}

#[test]
fn a_vanished_port_is_reset_and_its_queue_discarded() {
    let (mut inputs, mut merger) = midi_input(2, 64, 256, 48_000);
    let anchor = ClockAnchor {
        host_ns: 0,
        sample_time: 0,
    };
    inputs[1].push_bytes(0, &[0x90, 60, 100]);
    assert_eq!(merger.collect(anchor, 0, 64).len(), 1);
    inputs[1].push_bytes(0, &[0x90, 61, 100]);
    inputs[1].reset_handle().request_reset();
    let events = merger.collect(anchor, 64, 64);
    assert_eq!(events.len(), 32);
    assert!(events.iter().all(|e| e.reset && e.port == PortId(1)));
    assert!(merger.collect(anchor, 128, 64).is_empty());
}

#[test]
fn a_failed_connect_is_not_reported_and_is_retried_on_its_port() {
    let mut ports = PortRegistry::new(2);
    let present = [source(1), source(2)];
    let done = ports.sync(&present, |a| *a != connect(0, 1));
    assert_eq!(done, [connect(1, 2)]);
    assert_eq!(ports.connected(), [(PortId(1), source(2))]);
    assert_eq!(ports.sync(&present, |_| false), []);
    assert_eq!(ports.sync(&present, |_| true), [connect(0, 1)]);
    assert_eq!(ports.sync(&present, |_| panic!("nothing to do")), []);

    // One that goes before it ever connected needs no disconnect.
    let mut ports = PortRegistry::new(1);
    ports.sync(&[source(1)], |_| false);
    assert_eq!(ports.sync(&[], |_| true), []);
}

#[test]
fn a_returning_source_keeps_its_slot_from_a_newcomer() {
    let mut ports = PortRegistry::new(1);
    ports.sync(&[source(1)], |_| false);
    assert_eq!(
        ports.sync(&[source(2), source(1)], |_| true),
        [connect(0, 1)]
    );
}

#[test]
fn a_changed_endpoint_reconnects_on_the_same_port() {
    let mut ports = PortRegistry::new(3);
    ports.reconcile(&[source(1), source(2)]);
    let moved = SourceInfo {
        endpoint: 99,
        ..source(2)
    };
    let reconnect = PortAction::Connect {
        port: PortId(1),
        source: moved.clone(),
    };
    let present = [source(1), moved];
    assert_eq!(
        ports.reconcile(&present),
        [disconnect(1, 2), reconnect.clone()]
    );
    assert!(ports.reconcile(&present).is_empty());

    // If the reconnect fails the disconnect still stands.
    let mut ports = PortRegistry::new(3);
    ports.reconcile(&[source(1), source(2)]);
    assert_eq!(
        ports.sync(&present, |a| *a != reconnect),
        [disconnect(1, 2)]
    );
    assert_eq!(ports.sync(&present, |_| true), [reconnect]);
}
