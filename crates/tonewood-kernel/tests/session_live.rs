//! What plays the MIDI keyboards in a session: which frames it is given, where
//! the song stands at each, and where its sound goes.

mod common;

use tonewood_dsp::SampleRate;
use tonewood_kernel::session::{
    build_session, BlockTime, HalBuffer, LiveAudio, LivePlace, SessionConfig, SongAudio,
};
use tonewood_kernel::{
    midi_input, spsc_channel, BlockMidiEvent, MidiMessage, MonitorSettings, OutputRole,
    SpscProducer,
};

const BLOCK: usize = 100;

/// A place, its frames and the offset of the block's first event.
type Given = (LivePlace, usize, Option<u32>);

/// Tells what it was given and plays the song's frame, in thousandths.
struct Told(SpscProducer<Given>);

impl LiveAudio for Told {
    fn late(&self) -> Option<usize> {
        Some(7)
    }

    fn process(
        &mut self,
        place: LivePlace,
        events: &[BlockMidiEvent],
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let first = events.first().map(|e| e.offset);
        // Once nobody listens any more it is full.
        let _ = self.0.try_push((place, left.len(), first));
        for (i, x) in left.iter_mut().chain(right).enumerate() {
            let on = if place.moving { i % BLOCK } else { 0 };
            *x += (place.frame + on as u64) as f32 / 1000.0;
        }
    }
}

/// Starts 30 frames into a block, and starts over at 150 for 120.
#[derive(Default)]
struct Late {
    playing: bool,
    begun: bool,
    position: u64,
}

impl SongAudio for Late {
    fn play(&mut self) {
        self.playing = true;
    }
    fn stop(&mut self) {
        self.playing = false;
    }
    fn locate(&mut self, frame: u64) {
        self.position = frame;
    }
    fn position(&self) -> u64 {
        self.position
    }
    fn place(&self, position: u64) -> (u64, u64) {
        match position {
            0..150 => (position, 150 - position),
            _ => (120 + (position - 150) % 30, 30 - (position - 150) % 30),
        }
    }
    fn is_silent(&self) -> bool {
        true
    }
    fn process(&mut self, left: &mut [f32], right: &mut [f32], frames: usize) {
        left.fill(0.0);
        right.fill(0.0);
        if self.playing {
            let still = if self.begun { 0 } else { 30 };
            self.position += (frames - still) as u64;
            self.begun = true;
        }
    }
    fn underrun_frames(&self) -> u64 {
        0
    }
}

#[test]
fn live_playing_follows_the_song_frame_by_frame() {
    let config = SessionConfig {
        chunk_frames: BLOCK,
        ..SessionConfig::new(SampleRate::Hz48000, 1, 2)
    };
    let mut settings = MonitorSettings::new(1, 2);
    settings.outputs = vec![OutputRole::Mains, OutputRole::Mains];
    let (mut inputs, merger) = midi_input(1, 64, 64, 48_000);
    let (mut callback, mut controller) =
        build_session(config, settings, Vec::new(), Some(merger)).expect("session");
    let (tell, mut told) = spsc_channel::<Given>(16);
    assert!(controller.set_live(Some(Box::new(Told(tell)))).is_ok());
    assert!(controller.set_song(Some(Box::new(Late::default()))).is_ok());

    let mut frames = 0_u64;
    let mut run = || {
        let (mut input, mut output) = (vec![0.0_f32; BLOCK], vec![0.0_f32; 2 * BLOCK]);
        let buffer = |data: &mut Vec<f32>, channels| HalBuffer {
            channels,
            byte_size: (4 * data.len()) as u32,
            data: data.as_mut_ptr().cast(),
        };
        let time = BlockTime {
            host_ns: frames * 1_000_000_000 / 48_000,
            sleep_offset_ns: 0,
        };
        let ins = [buffer(&mut input, 1)];
        let mut outs = [buffer(&mut output, 2)];
        // SAFETY: the buffers are live and apart.
        unsafe { callback.render(&ins, &mut outs, time) };
        frames += BLOCK as u64;
        output
    };
    let place = |offset, frame, moving| LivePlace {
        offset,
        frame,
        moving,
    };

    let note = |key| MidiMessage::NoteOn {
        channel: 0,
        key,
        velocity: 100,
    };
    // 40 frames in.
    inputs[0].push(40 * 1_000_000_000 / 48_000, note(60));
    run();
    assert_eq!(told.try_pop(), Some((place(0, 0, false), 100, Some(40))));

    controller.play().expect("play");
    run();
    let got: Vec<_> = std::iter::from_fn(|| told.try_pop()).collect();
    let want = [
        (place(0, 0, false), 30, None),
        (place(30, 0, true), 70, None),
    ];
    assert_eq!(got, want);

    // Round the loop, twice.
    run();
    let got: Vec<_> = std::iter::from_fn(|| told.try_pop())
        .map(|t| (t.0, t.1))
        .collect();
    let want = [(place(0, 70, true), 80), (place(80, 120, true), 20)];
    assert_eq!(got, want);
    controller.stop().expect("stop");
    run();
    assert_eq!(told.try_pop(), Some((place(0, 140, false), 100, None)));

    // It reaches the speakers, once they are open and for as long as it is there.
    for _ in 0..200 {
        run();
    }
    assert!((run()[0] - 0.14).abs() < 1.0e-3);
    controller.set_live(None).expect("none");
    run();
    assert_eq!(run()[0], 0.0);
}

/// Such as the speakers of a Mac, for which there is no input list.
#[test]
fn a_device_without_inputs_plays_and_keeps_what_the_keys_did() {
    let config = SessionConfig {
        chunk_frames: BLOCK,
        retrospective_seconds: 1,
        ..SessionConfig::new(SampleRate::Hz48000, 0, 2)
    };
    let (mut keys, merger) = midi_input(1, 64, 64, 48_000);
    // Nobody has said what the outputs are.
    let settings = MonitorSettings::new(0, 2);
    let (mut callback, mut controller) =
        build_session(config, settings, Vec::new(), Some(merger)).expect("session");
    let (tell, _told) = spsc_channel::<Given>(16);
    assert!(controller.set_live(Some(Box::new(Told(tell)))).is_ok());
    assert!(controller.set_song(Some(Box::new(Late::default()))).is_ok());
    controller.locate(140).expect("locate");
    let mut block = 0;
    let mut run = || {
        let mut output = vec![0.0_f32; 2 * BLOCK];
        let mut outs = [HalBuffer {
            channels: 2,
            byte_size: (4 * output.len()) as u32,
            data: output.as_mut_ptr().cast(),
        }];
        let time = BlockTime {
            host_ns: block * 1_000_000,
            sleep_offset_ns: 0,
        };
        // SAFETY: the buffer is live.
        unsafe { callback.render(&[], &mut outs, time) };
        block += 1;
        output
    };
    let (channel, key, velocity) = (0, 60, 100);
    let on = MidiMessage::NoteOn {
        channel,
        key,
        velocity,
    };
    keys[0].push(0, on);
    for _ in 0..200 {
        run();
    }
    assert!((run()[1] - 0.14).abs() < 1.0e-3, "it is not heard");
    let kept = controller.retrospective().expect("kept").take(u64::MAX);
    assert_eq!((kept.channels, kept.keys().len()), (0, 1));
    let played = kept.played().expect("played");
    assert!(!kept.sounds_in(&played));
}
