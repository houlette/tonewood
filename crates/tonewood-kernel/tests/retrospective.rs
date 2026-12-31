//! Retrospective Capture: what is taken is what was played, on its frame, with
//! its place in the song, from the ring alone and through a whole session.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use common::{config, settings, temp_path, Rig, Rng};
use tonewood_dsp::{
    read_bwf_wav, PerformedControl, PerformedNote, SampleRate, WavBitDepth, WavError,
};
use tonewood_kernel::session::Fault;
use tonewood_kernel::{
    assert_zero_allocations, midi_input, retrospective, BlockMidiEvent, CapturedMidi,
    CountingAllocator, MidiMessage, PlayedNotes, PortId, RetrospectiveConfig, RetrospectiveReader,
    RetrospectiveTap, Span,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

const RATE: u64 = 44_100;

fn keep(channels: usize, seconds: u32) -> (RetrospectiveTap, RetrospectiveReader) {
    retrospective(RetrospectiveConfig {
        seconds,
        ..RetrospectiveConfig::new(SampleRate::Hz44100, channels)
    })
}

/// A sample that tells its channel and frame, exact in an `f32`.
fn sample(channel: usize, frame: u64) -> f32 {
    let value = (frame % (1 << 22)) as f32 / (1 << 22) as f32;
    if channel == 0 {
        value
    } else {
        -value
    }
}

fn block(channels: usize, from: u64, frames: usize) -> Vec<Vec<f32>> {
    (0..channels)
        .map(|c| (0..frames).map(|f| sample(c, from + f as u64)).collect())
        .collect()
}

fn push(tap: &mut RetrospectiveTap, from: u64, frames: usize, moved: usize, position: u64) {
    let audio = block(2, from, frames);
    tap.push(&[&audio[0], &audio[1]], &[], frames, moved, position);
}

fn event(offset: u32, message: MidiMessage) -> BlockMidiEvent {
    BlockMidiEvent {
        offset,
        port: PortId(1),
        message,
        reset: false,
    }
}

fn on(key: u8) -> MidiMessage {
    MidiMessage::NoteOn {
        channel: 2,
        key,
        velocity: 90,
    }
}

fn off(key: u8) -> MidiMessage {
    MidiMessage::NoteOff {
        channel: 2,
        key,
        velocity: 64,
    }
}

fn cc(controller: u8, value: u8) -> MidiMessage {
    MidiMessage::ControlChange {
        channel: 2,
        controller,
        value,
    }
}

fn found(midi: &[CapturedMidi]) -> Vec<(usize, MidiMessage)> {
    assert!(midi.iter().all(|e| e.port == PortId(1)));
    midi.iter().map(|e| (e.frame, e.message)).collect()
}

#[test]
fn the_last_seconds_come_back_bit_for_bit_at_any_block_size() {
    let (mut tap, reader) = keep(2, 2);
    assert_eq!(reader.available(), 0);
    assert_eq!(reader.take(1_000).frames, 0);
    let mut rng = Rng(5);
    let mut frame = 0_u64;
    // Several times around the ring (7 s).
    while frame < 40 * RATE {
        let n = 1 + rng.below(6_000);
        push(&mut tap, frame, n, 0, 0);
        frame += n as u64;
        if rng.below(40) == 0 {
            let asked = rng.below(3 * RATE as usize) as u64;
            let taken = reader.take(asked);
            let expected = asked.min(frame).min(2 * RATE);
            assert_eq!(taken.frames as u64, expected);
            assert_eq!(taken.audio.len() as u64, expected * 2);
            for (i, pair) in taken.audio.chunks_exact(2).enumerate() {
                let at = frame - expected + i as u64;
                assert_eq!(pair, [sample(0, at), sample(1, at)]);
            }
        }
    }
    assert_eq!(reader.available(), 2 * RATE);
}

#[test]
fn a_block_longer_than_the_ring_leaves_its_end() {
    let (mut tap, reader) = keep(2, 1);
    let long = 20 * RATE as usize;
    push(&mut tap, 0, long, 0, 0);
    let taken = reader.take(10);
    assert_eq!(taken.audio[18..], [sample(0, 881_999), sample(1, 881_999)]);
}

#[test]
fn spans_say_what_was_played_along_with_what() {
    let (mut tap, reader) = keep(2, 10);
    let mut frame = 0;
    let mut go = |frames: usize, moved: usize, position: u64| {
        push(&mut tap, frame, frames, moved, position);
        frame += frames as u64;
    };
    go(500, 0, 9_000); // stopped
    go(100, 30, 9_000); // starts within the block
    go(100, 100, 9_030);
    go(100, 100, 9_130);
    go(100, 100, 2_000); // jumps
    go(100, 100, 2_100);
    go(300, 0, 2_200); // stops
    let span = |start, frames, position| Span {
        start,
        frames,
        position,
    };
    let all = reader.take(u64::MAX);
    assert_eq!(
        all.spans,
        [
            span(0, 570, None),
            span(570, 230, Some(9_000)),
            span(800, 200, Some(2_000)),
            span(1_000, 300, None),
        ]
    );
    assert_eq!(all.position(), Some(1_200));
    // Cut within a stretch, whose start is before the window.
    let part = reader.take(510);
    assert_eq!(
        part.spans,
        [
            span(0, 10, Some(9_220)),
            span(10, 200, Some(2_000)),
            span(210, 300, None),
        ]
    );
    assert_eq!(part.position(), Some(1_990));
    assert_eq!(reader.take(300).position(), None);
}

#[test]
fn what_began_before_the_song_did_has_a_negative_position() {
    let (mut tap, reader) = keep(2, 10);
    push(&mut tap, 0, 1_000, 0, 0);
    push(&mut tap, 1_000, 1_000, 1_000, 0);
    let taken = reader.take(u64::MAX);
    assert_eq!(taken.position(), Some(-1_000));
    let path = temp_path("retro_negative");
    taken.write_wav(&path, WavBitDepth::Float32).expect("write");
    let file = read_bwf_wav(&path).expect("read");
    assert_eq!(file.spec.time_reference, 0);
    let _ = std::fs::remove_file(path);
}

#[test]
fn too_many_jumps_forget_places_but_never_give_wrong_ones() {
    let (mut tap, reader) = keep(1, 10);
    let place = |i: u64| i * 1_000 % 7_777_000;
    for i in 0..10_000_u64 {
        tap.push(&[&[0.0; 16]], &[], 16, 16, place(i));
    }
    let taken = reader.take(u64::MAX);
    assert_eq!(taken.spans[0].position, None);
    assert_eq!(taken.spans.len(), 4_097);
    for span in &taken.spans[1..] {
        assert_eq!(span.position, Some(place(span.start as u64 / 16)));
    }
    let frames: usize = taken.spans.iter().map(|s| s.frames).sum();
    assert_eq!(frames, taken.frames);
}

#[test]
fn midi_can_be_played_by_itself() {
    let (mut tap, reader) = keep(0, 10);
    let before = [
        event(0, cc(7, 80)),
        event(
            1,
            MidiMessage::ProgramChange {
                channel: 2,
                program: 5,
            },
        ),
        event(2, cc(64, 127)),
        event(3, on(40)),
        event(
            4,
            MidiMessage::PitchBend {
                channel: 2,
                value: 9_000,
            },
        ),
        event(5, MidiMessage::Clock),
    ];
    tap.push(&[], &before, 100, 0, 0);
    let within = [
        event(10, on(50)),
        event(20, off(40)), // pressed before the window
        event(30, off(50)),
        event(40, on(60)),
        event(50, on(60)),
        event(60, off(60)),
        event(70, MidiMessage::ActiveSensing),
    ];
    tap.push(&[], &within, 100, 0, 0);
    let taken = reader.take(100);
    assert_eq!((taken.frames, taken.audio.len()), (100, 0));
    assert!(!taken.midi_cut_short);
    assert_eq!(
        found(&taken.midi),
        [
            (0, cc(7, 80)),
            (0, cc(64, 127)),
            (
                0,
                MidiMessage::ProgramChange {
                    channel: 2,
                    program: 5
                }
            ),
            (
                0,
                MidiMessage::PitchBend {
                    channel: 2,
                    value: 9_000
                }
            ),
            (10, on(50)),
            (30, off(50)),
            (40, on(60)),
            (50, on(60)),
            (60, off(60)),
            (100, off(60)),
            (100, cc(64, 0)),
        ]
    );
    let path = temp_path("retro_no_audio");
    assert!(taken.write_wav(&path, WavBitDepth::Pcm24).is_err());
    assert!(!path.exists());
}

#[test]
fn a_port_reset_lets_go_of_its_keys() {
    let (mut tap, reader) = keep(0, 10);
    let events = [
        event(0, on(50)),
        event(1, cc(64, 100)),
        event(5, cc(64, 0)),
        event(5, cc(123, 0)),
    ];
    tap.push(&[], &events, 10, 0, 0);
    let midi = found(&reader.take(10).midi);
    assert_eq!(midi, events.map(|e| (e.offset as usize, e.message)));
}

#[test]
fn a_flood_of_midi_is_cut_short_and_says_so() {
    let (mut tap, reader) = retrospective(RetrospectiveConfig {
        midi_events: 100,
        ..RetrospectiveConfig::new(SampleRate::Hz44100, 0)
    });
    for i in 0..300_u32 {
        tap.push(&[], &[event(0, cc(4, (i % 128) as u8))], 10, 0, 0);
    }
    let taken = reader.take(u64::MAX);
    assert!(taken.midi_cut_short);
    assert_eq!(taken.midi.len(), 100);
    assert_eq!(taken.midi[0].frame, 2_000);
    let recent = reader.take(500);
    assert!(!recent.midi_cut_short, "all of the last 50 are there");
    assert_eq!(recent.midi.len(), 51, "and what the pedal was before");
}

#[test]
fn taking_while_playing_never_mixes_old_and_new() {
    let (mut tap, reader) = keep(2, 1);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                let mut takes = 0;
                while !done.load(Ordering::Relaxed) || takes == 0 {
                    let taken = reader.take(RATE);
                    let first =
                        (taken.audio.first().copied().unwrap_or(0.0) * (1 << 22) as f32) as u64;
                    for (i, pair) in taken.audio.chunks_exact(2).enumerate() {
                        let at = first + i as u64;
                        assert_eq!(pair, [sample(0, at), sample(1, at)]);
                    }
                    // Song and capture run together here.
                    for span in &taken.spans {
                        let at = (first + span.start as u64) % (1 << 22);
                        assert_eq!(span.position.map(|p| p % (1 << 22)), Some(at));
                    }
                    takes += 1;
                }
            });
        }
        // Far faster than real time, so that copies are overtaken.
        for i in 0..150_000_u64 {
            push(&mut tap, i * 64, 64, 64, i * 64);
        }
        done.store(true, Ordering::Relaxed);
    });
}

#[test]
fn the_tap_does_not_allocate() {
    let (mut tap, _reader) = keep(2, 1);
    let audio = vec![vec![0.5_f32; 512]; 2];
    let events = [event(3, on(60)), event(9, MidiMessage::Clock)];
    assert_zero_allocations("RetrospectiveTap::push", || {
        for i in 0..2_000 {
            let moved = if i % 7 == 0 { 100 } else { 512 };
            tap.push(&[&audio[0], &audio[1]], &events, 512, moved, i * 300);
        }
    });
}

#[test]
fn a_file_that_exists_is_left_alone() {
    let (mut tap, reader) = keep(2, 1);
    push(&mut tap, 0, 100, 0, 0);
    let path = temp_path("retro_exists");
    std::fs::write(&path, b"a take").expect("write");
    let written = reader.take(100).write_wav(&path, WavBitDepth::Float32);
    assert!(matches!(written, Err(WavError::Io(_))), "{written:?}");
    assert_eq!(std::fs::read(&path).expect("read"), b"a take");
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_session_keeps_its_inputs_and_midi_without_being_armed() {
    let (mut ports, merger) = midi_input(2, 64, 64, 48_000);
    let mut config = config(3, 4, &[2, 0]);
    config.retrospective_seconds = 5;
    let mut rig = Rig::with(config, settings(3, 4), Vec::new(), Some(merger));
    let mut rng = Rng(8);
    let audio: Vec<Vec<f32>> = (0..3)
        .map(|_| {
            (0..96_000)
                .map(|_| (rng.next() % 2_000) as f32 / 4_000.0)
                .collect()
        })
        .collect();
    let mut out = vec![Vec::new(); 4];
    let mut from = 0;
    let (mut started, mut stopped) = (0, 0);
    let mut note = None;
    while from < 90_000 {
        if started == 0 && from > 20_000 {
            rig.ctl.locate(700_000).expect("locate");
            rig.ctl.play().expect("play");
            started = from;
        }
        if stopped == 0 && from > 70_000 {
            rig.ctl.stop().expect("stop");
            stopped = from;
        }
        let n = 1 + rng.below(700);
        if note.is_none() && from > 40_000 {
            let frame = from as u64 + n as u64 / 2;
            ports[1].push(frame * 1_000_000_000 / 48_000, on(64));
            note = Some(frame as usize);
        }
        rig.block(&audio, from, n, &mut out);
        from += n;
    }
    assert!(!rig.ctl.armed());
    rig.ctl.faults().raise(Fault::IoStopped);
    rig.silence(640);

    let reader = rig.ctl.retrospective().expect("kept").clone();
    drop(rig);
    let taken = reader.take(u64::MAX);
    assert_eq!((taken.frames, taken.channels), (from, 2));
    for (i, pair) in taken.audio.chunks_exact(2).enumerate() {
        assert_eq!(pair, [audio[2][i], audio[0][i]], "frame {i}");
    }
    assert_eq!(taken.position(), Some(700_000 - started as i64));
    assert_eq!(
        taken.spans[1],
        Span {
            start: started,
            frames: stopped - started,
            position: Some(700_000),
        }
    );
    let note = note.expect("played");
    let midi = found(&taken.midi);
    assert_eq!(midi[1..], [(from, off(64))]);
    assert_eq!(midi[0].1, on(64));
    assert!(midi[0].0.abs_diff(note) <= 1, "{} for {note}", midi[0].0);

    let path = temp_path("retro_session");
    taken.write_wav(&path, WavBitDepth::Float32).expect("write");
    let file = read_bwf_wav(&path).expect("read");
    assert_eq!(file.spec.time_reference, 700_000 - started as u64);
    assert_eq!(file.channels[0], audio[2][..from]);
    assert_eq!(file.channels[1], audio[0][..from]);
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_session_keeps_nothing_unless_told_to() {
    let mut rig = Rig::new(config(2, 4, &[0]));
    rig.silence(64);
    assert!(rig.ctl.retrospective().is_none());
}

/// Tenths of a second of a level, each stretch with the transport `Some`where
/// or standing still.
fn stretches(all: &[(usize, f32, Option<u64>)]) -> RetrospectiveReader {
    let (mut tap, reader) = keep(2, 60);
    let tenth = RATE as usize / 10;
    let silent = vec![0.0; tenth];
    for &(tenths, level, from) in all {
        let audio = vec![level; tenth];
        for n in 0..tenths {
            let (moved, at) = from.map_or((0, 0), |p| (tenth, p + (n * tenth) as u64));
            // Only the second channel hears it.
            tap.push(&[&silent, &audio], &[], tenth, moved, at);
        }
    }
    reader
}

fn just_played(all: &[(usize, f32, Option<u64>)]) -> Option<(usize, usize, Option<u64>)> {
    let played = stretches(all).take(u64::MAX).played()?;
    let tenth = RATE as usize / 10;
    assert_eq!((played.start % tenth, played.frames % tenth), (0, 0));
    let position = played.position.map(|p| p / tenth as u64);
    Some((played.start / tenth, played.frames / tenth, position))
}

#[test]
fn what_was_just_played_is_found_without_the_silence_around_it() {
    const LOUD: f32 = 0.1;
    const ROOM: f32 = 0.001;
    let song = |tenths: u64| Some(tenths * RATE / 10);

    assert_eq!(just_played(&[]), None);
    assert_eq!(just_played(&[(100, ROOM, None), (50, ROOM, song(0))]), None);

    // While stopped: half a second is left on each side.
    let riff = [(100, ROOM, None), (40, LOUD, None), (100, ROOM, None)];
    assert_eq!(just_played(&riff), Some((95, 50, None)));

    // Along with the song, and then the guitar is put down.
    let pass = [
        (100, LOUD, None),
        (20, ROOM, song(80)),
        (60, -LOUD, song(100)),
        (30, ROOM, None),
        (5, LOUD, None),
    ];
    assert_eq!(just_played(&pass), Some((115, 65, Some(95))));

    // Something played after the song counts, however long the song was.
    let after = [(200, LOUD, song(0)), (30, ROOM, None), (31, LOUD, None)];
    assert_eq!(just_played(&after), Some((225, 36, None)));

    // Still being played, after going back to the start.
    let again = [(100, LOUD, song(50)), (40, LOUD, song(0))];
    assert_eq!(just_played(&again), Some((100, 40, Some(0))));

    // Nothing lasts three seconds: the longest, and of equals the last.
    let short = [(10, LOUD, None), (20, LOUD, song(7)), (20, LOUD, None)];
    assert_eq!(just_played(&short), Some((30, 20, None)));
}

/// Blocks of 1000 frames, each with where the song is, if it plays, and events.
fn notes_of(blocks: &[(Option<u64>, &[BlockMidiEvent])]) -> Option<PlayedNotes> {
    let (mut tap, reader) = keep(0, 10);
    for &(at, events) in blocks {
        let (moved, at) = at.map_or((0, 0), |at| (1_000, at));
        tap.push(&[], events, 1_000, moved, at);
    }
    reader.take(u64::MAX).played_notes()
}

fn note(frame: u64, frames: u64, key: u8) -> PerformedNote {
    PerformedNote {
        frame,
        frames,
        key,
        velocity: 90,
    }
}

fn control(frame: u64, controller: u8, value: u8) -> PerformedControl {
    PerformedControl {
        frame,
        controller,
        value,
    }
}

/// As many short notes as count as something played.
fn riff(from: u8) -> Vec<BlockMidiEvent> {
    let pairs = (0..8_u8).flat_map(|i| {
        let at = 100 + 50 * u32::from(i);
        [event(at, on(from + i)), event(at + 40, off(from + i))]
    });
    pairs.collect()
}

#[test]
fn the_notes_just_played_are_the_last_that_are_more_than_a_brushed_key() {
    let brushed = [event(700, on(30)), event(710, off(30))];
    assert_eq!(notes_of(&[]), None);
    assert_eq!(notes_of(&[(None, &[event(0, cc(64, 127))])]), None);
    // Stopped, along with the song, elsewhere in it, and stopped again.
    let (first, second) = (riff(40), riff(60));
    let played = notes_of(&[
        (None, &first),
        (Some(5_000), &second),
        (Some(9_000), &brushed),
        (None, &brushed),
    ]);
    let played = played.expect("played");
    assert_eq!((played.start, played.position), (1_100, Some(5_100)));
    let expected: Vec<_> = (0..8_u8)
        .map(|i| note(50 * u64::from(i), 40, 60 + i))
        .collect();
    assert_eq!(played.performance.notes, expected);
    assert_eq!(played.performance.frames, 390);

    // While stopped there is no place, and few notes are better than none.
    let still = notes_of(&[(Some(5_000), &[]), (None, &first)]).expect("played");
    assert_eq!((still.start, still.position), (1_100, None));
    let few = notes_of(&[(None, &brushed), (Some(0), &[])]).expect("played");
    assert_eq!((few.start, few.performance.notes.len()), (700, 1));
    // As many in two places: the later.
    let twice = notes_of(&[(None, &brushed), (Some(0), &brushed)]).expect("played");
    assert_eq!((twice.start, twice.position), (1_700, Some(700)));
}

#[test]
fn notes_end_with_their_key_and_the_pedal_or_when_the_song_stops() {
    let of = |events: &[BlockMidiEvent]| {
        let played = notes_of(&[(Some(0), events), (None, &[])]).expect("played");
        played.performance
    };
    // The pedal went down before, and holds on after the last key.
    let held = of(&[
        event(10, cc(64, 127)),
        event(100, on(60)),
        event(150, on(60)),
        event(160, off(60)),
        event(200, off(60)),
        event(300, cc(64, 80)),
        event(400, cc(64, 0)),
        event(500, cc(64, 127)),
    ]);
    // Of two on one key the older goes first.
    assert_eq!(held.notes, [note(0, 60, 60), note(50, 50, 60)]);
    assert_eq!(held.controls, [control(0, 64, 127), control(200, 64, 80)]);
    assert_eq!(held.frames, 300);

    // Struck and let go in one frame; still down as the song stops.
    let cut = of(&[event(100, on(60)), event(100, off(60)), event(200, on(61))]);
    assert_eq!(cut.notes, [note(0, 1, 60), note(100, 800, 61)]);
    assert_eq!(cut.frames, 900);

    // A keyboard pulled out, and controllers reset.
    let gone = of(&[
        event(0, on(60)),
        event(1, cc(64, 127)),
        event(50, cc(121, 0)),
        event(80, cc(123, 0)),
    ]);
    assert_eq!(gone.notes, [note(0, 80, 60)]);
    assert_eq!(gone.frames, 80);
    let released = control(50, 64, 0);
    assert!(gone.controls.contains(&released), "{:?}", gone.controls);
}

#[test]
fn only_what_belongs_to_the_playing_goes_with_the_notes() {
    let elsewhere = |offset, message| BlockMidiEvent {
        port: PortId(3),
        ..event(offset, message)
    };
    let played = notes_of(&[(
        None,
        &[
            event(0, cc(0, 1)), // chooses a sound
            event(0, cc(1, 20)),
            elsewhere(0, cc(64, 127)), // a pedal that nobody plays to
            event(100, on(60)),
            event(110, cc(118, 127)), // a transport button
            elsewhere(120, cc(4, 90)),
            event(130, cc(4, 91)),
            event(200, off(60)),
        ],
    )]);
    let played = played.expect("played").performance;
    assert_eq!(played.controls, [control(0, 1, 20), control(30, 4, 91)]);
    // Two that are played are kept apart until their keys are let go.
    let both = notes_of(&[(
        None,
        &[
            event(100, on(60)),
            elsewhere(110, on(60)),
            elsewhere(120, off(60)),
            event(200, off(60)),
        ],
    )]);
    let both = both.expect("played").performance;
    assert_eq!(both.notes, [note(0, 100, 60), note(10, 10, 60)]);
}
