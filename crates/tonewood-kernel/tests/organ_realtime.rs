//! The organ and the rotary speaker can run, be played and be changed on the
//! audio thread: nothing allocates (RTSan checks the rest when enabled). And
//! the organ can be played from the kernel's MIDI events.

use tonewood_dsp::{
    Manual, Organ, OrganEvent, OrganSettings, Percussion, RotarySpeaker, RotarySpeed, SampleRate,
    TimedOrganEvent, Vibrato,
};
use tonewood_kernel::{
    assert_zero_allocations, midi_input, BlockMidiEvent, ClockAnchor, CountingAllocator,
    MidiMessage,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

/// What a host would do: channels 1 to 3 play the upper manual, the lower and
/// the pedals. Controller 123 lets go of every key.
fn organ_event(event: &BlockMidiEvent) -> Option<TimedOrganEvent> {
    let manual = |channel| match channel {
        0 => Some(Manual::Upper),
        1 => Some(Manual::Lower),
        2 => Some(Manual::Pedals),
        _ => None,
    };
    let what = match event.message {
        MidiMessage::NoteOn { channel, key, .. } => OrganEvent::NoteOn {
            manual: manual(channel)?,
            key,
        },
        MidiMessage::NoteOff { channel, key, .. } => OrganEvent::NoteOff {
            manual: manual(channel)?,
            key,
        },
        MidiMessage::ControlChange {
            controller: 123, ..
        } => OrganEvent::AllOff,
        _ => return None,
    };
    Some(TimedOrganEvent {
        offset: event.offset,
        event: what,
    })
}

#[test]
fn playing_from_midi_and_changing_settings_does_not_allocate() {
    for rate in SampleRate::ALL {
        let (mut inputs, mut merger) = midi_input(1, 64, 64, rate.as_hz());
        let mut organ = Organ::new(rate, OrganSettings::default());
        let mut rotary = RotarySpeaker::new(rate);
        let anchor = ClockAnchor {
            host_ns: 0,
            sample_time: 0,
        };
        let (mut left, mut right) = (vec![0.0; 256], vec![0.0; 256]);
        let mut events = [TimedOrganEvent {
            offset: 0,
            event: OrganEvent::AllOff,
        }; 64];
        let block_ns = 256 * 1_000_000_000 / u64::from(rate.as_hz());
        assert_zero_allocations("organ and rotary speaker", || {
            for block in 0..300_u64 {
                let time = block * block_ns;
                let key = 40 + (block % 40) as u8;
                if let Some(input) = inputs.first_mut() {
                    input.push_bytes(time, &[0x90, key, 100, 0x91, key, 100, 0x92, 30, 100]);
                    input.push_bytes(time + block_ns / 2, &[0x80, key, 0, 0x81, key, 0]);
                    if block % 17 == 0 {
                        input.push_bytes(time, &[0xb0, 123, 0]);
                    }
                }
                let midi = merger.collect(anchor, block * 256, 256);
                let mut count = 0;
                for (slot, event) in events.iter_mut().zip(midi.iter().filter_map(organ_event)) {
                    *slot = event;
                    count += 1;
                }
                if block % 5 == 0 {
                    organ.set(OrganSettings {
                        upper: [(block % 9) as u8; 9],
                        percussion: Percussion {
                            on: block % 2 == 0,
                            third: block % 3 == 0,
                            ..Percussion::default()
                        },
                        vibrato: [Vibrato::Off, Vibrato::V3, Vibrato::C1][block as usize % 3],
                        drive: (block % 4) as f64 / 3.0,
                        click: (block % 7) as f64 / 6.0,
                        ..OrganSettings::default()
                    });
                    rotary.set_on(block % 35 != 0);
                    rotary.set_speed(
                        [RotarySpeed::Slow, RotarySpeed::Fast, RotarySpeed::Brake]
                            [block as usize % 3],
                    );
                }
                organ.process(&mut left, &mut right, &events[..count]);
                rotary.process(&mut left, &mut right);
                std::hint::black_box((organ.settings(), rotary.speed(), rotary.is_on()));
            }
            organ.event(OrganEvent::AllOff);
            organ.reset();
            rotary.reset();
        });
    }
}

#[test]
fn midi_notes_reach_the_organ_at_their_frame() {
    let (mut inputs, mut merger) = midi_input(1, 16, 64, 48_000);
    let anchor = ClockAnchor {
        host_ns: 0,
        sample_time: 0,
    };
    // 100 frames into the block: the A above middle C, on channel 1.
    inputs[0].push_bytes(100 * 1_000_000_000 / 48_000, &[0x90, 69, 100]);
    let events: Vec<_> = merger
        .collect(anchor, 0, 512)
        .iter()
        .filter_map(organ_event)
        .collect();
    assert_eq!(events[0].offset, 100);

    let mut organ = Organ::new(SampleRate::Hz48000, OrganSettings::default());
    let (mut left, mut right) = (vec![0.0; 512], vec![0.0; 512]);
    organ.process(&mut left, &mut right, &events);
    let first = left.iter().position(|&x| x != 0.0).expect("silent");
    // Its contacts close within 4 ms, after the preamp's delay.
    let earliest = 100 + organ.latency_frames();
    assert!((earliest..=earliest + 192).contains(&first), "{first}");
}
