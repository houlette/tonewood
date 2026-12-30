//! The electric piano and the synth can run, be played and be changed on the
//! audio thread: nothing allocates (RTSan checks the rest when enabled). And
//! they can be played from the kernel's MIDI events.

use tonewood_dsp::{
    ElectricPiano, KeyEvent, PianoKind, PianoSettings, SampleRate, Synth, SynthPreset,
    SynthSettings, TimedKeyEvent,
};
use tonewood_kernel::{
    assert_zero_allocations, midi_input, BlockMidiEvent, ClockAnchor, CountingAllocator,
    MidiMessage,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

/// What a host would do, on any channel. Controller 64 is the sustain pedal,
/// and 123 lets go of every key.
fn key_event(event: &BlockMidiEvent) -> Option<TimedKeyEvent> {
    let what = match event.message {
        MidiMessage::NoteOn { key, velocity, .. } => KeyEvent::NoteOn { key, velocity },
        MidiMessage::NoteOff { key, .. } => KeyEvent::NoteOff { key },
        MidiMessage::ControlChange {
            controller: 64,
            value,
            ..
        } => KeyEvent::Sustain(value >= 64),
        MidiMessage::ControlChange {
            controller: 123, ..
        } => KeyEvent::AllOff,
        _ => return None,
    };
    Some(TimedKeyEvent {
        offset: event.offset,
        event: what,
    })
}

const ANCHOR: ClockAnchor = ClockAnchor {
    host_ns: 0,
    sample_time: 0,
};

#[test]
fn playing_from_midi_and_changing_settings_does_not_allocate() {
    for rate in SampleRate::ALL {
        let (mut inputs, mut merger) = midi_input(1, 64, 64, rate.as_hz());
        let kinds = [PianoKind::Tine, PianoKind::Reed].map(PianoSettings::of);
        let presets = [SynthPreset::Pad, SynthPreset::Bass, SynthPreset::Glass];
        let presets = presets.map(SynthSettings::of);
        let mut piano = ElectricPiano::new(rate, kinds[0]);
        let mut synth = Synth::new(rate, presets[0]);
        let (mut left, mut right) = (vec![0.0; 256], vec![0.0; 256]);
        let mut events = [TimedKeyEvent {
            offset: 0,
            event: KeyEvent::AllOff,
        }; 64];
        let block_ns = 256 * 1_000_000_000 / u64::from(rate.as_hz());
        assert_zero_allocations("electric piano and synth", || {
            for block in 0..400_u64 {
                let time = block * block_ns;
                let key = 40 + (block % 40) as u8;
                if let Some(input) = inputs.first_mut() {
                    input.push_bytes(time, &[0x90, key, 100, 0x90, key + 12, 30]);
                    if block % 3 == 0 {
                        input.push_bytes(time + block_ns / 2, &[0x80, key, 0]);
                    }
                    let pedal = if block % 50 < 25 { 127 } else { 0 };
                    input.push_bytes(time, &[0xb0, 64, pedal]);
                    if block % 170 == 0 {
                        input.push_bytes(time, &[0xb0, 123, 0]);
                    }
                }
                let midi = merger.collect(ANCHOR, block * 256, 256);
                let mut count = 0;
                for (slot, event) in events.iter_mut().zip(midi.iter().filter_map(key_event)) {
                    *slot = event;
                    count += 1;
                }
                if block % 5 == 0 {
                    piano.set(PianoSettings {
                        bark: (block % 7) as f64 / 6.0,
                        tremolo: (block % 4) as f64 / 3.0,
                        ..kinds[(block / 100 % 2) as usize]
                    });
                    synth.set(SynthSettings {
                        unison: 1 + (block % 5) as u8,
                        ..presets[(block % 3) as usize]
                    });
                }
                piano.process(&mut left, &mut right, &events[..count]);
                synth.process(&mut left, &mut right, &events[..count]);
                std::hint::black_box((piano.settings(), synth.settings(), synth.sounding()));
            }
            piano.reset();
            synth.reset();
        });
    }
}

#[test]
fn midi_notes_reach_the_instruments_at_their_frame() {
    let (mut inputs, mut merger) = midi_input(1, 16, 64, 48_000);
    // 100 frames into the block: the A above middle C.
    inputs[0].push_bytes(100 * 1_000_000_000 / 48_000, &[0x90, 69, 100]);
    let events: Vec<_> = merger
        .collect(ANCHOR, 0, 512)
        .iter()
        .filter_map(key_event)
        .collect();
    assert_eq!(events[0].offset, 100);

    let first = |x: &[f32]| x.iter().position(|&x| x.abs() > 1.0e-4).expect("silent");
    let (mut left, mut right) = (vec![0.0; 512], vec![0.0; 512]);
    let settings = PianoSettings::of(PianoKind::Tine);
    let mut piano = ElectricPiano::new(SampleRate::Hz48000, settings);
    piano.process(&mut left, &mut right, &events);
    // The hammer takes a moment to get the tine moving.
    let start = 100 + piano.latency_frames();
    assert!((start - 5..start + 48).contains(&first(&left)));
    let mut synth = Synth::new(SampleRate::Hz48000, SynthSettings::default());
    synth.process(&mut left, &mut right, &events);
    assert!((100..148).contains(&first(&left)));
}
