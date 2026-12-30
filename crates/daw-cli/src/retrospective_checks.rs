//! P2.4 headless coverage of Retrospective Capture: two minutes of audio and
//! MIDI kept without recording, taken while more comes in, and their place in
//! the song.

use std::time::{Duration, Instant};

use tonewood_dsp::{read_bwf_wav, SampleRate, WavBitDepth};
use tonewood_kernel::{
    retrospective, BlockMidiEvent, MidiMessage, PortId, RetrospectiveConfig, RETROSPECTIVE_SECONDS,
};

use crate::graph_checks::GraphCheck;

const RATE: SampleRate = SampleRate::Hz48000;
const BLOCK: usize = 128;

fn check(name: &'static str, result: Result<(bool, String), String>) -> GraphCheck {
    let (passed, detail) = result.unwrap_or_else(|e| (false, e));
    GraphCheck {
        name,
        passed,
        detail,
        residual_dbfs: None,
    }
}

/// Exact in an `f32`, and different for each frame of three minutes.
fn sample(frame: usize) -> f32 {
    frame as f32 / (1 << 24) as f32
}

/// Three minutes, the song playing from bar 9 for the last one.
fn audio() -> Result<(bool, String), String> {
    let (mut tap, reader) = retrospective(RetrospectiveConfig::new(RATE, 2));
    let second = RATE.as_hz() as usize;
    let total = 180 * second;
    let song_from = 120 * second;
    let song_at = 16 * second as u64;
    let blocks = total / BLOCK;
    let (mut busy, mut longest) = (Duration::ZERO, Duration::ZERO);
    for start in (0..blocks).map(|b| b * BLOCK) {
        let left: [f32; BLOCK] = std::array::from_fn(|i| sample(start + i));
        let right = left.map(|s| -s);
        let moved = (start + BLOCK).saturating_sub(song_from).min(BLOCK);
        let position = song_at + start.saturating_sub(song_from) as u64;
        let begun = Instant::now();
        tap.push(&[&left, &right], &[], BLOCK, moved, position);
        let took = begun.elapsed();
        busy += took;
        longest = longest.max(took);
    }
    let begun = Instant::now();
    let taken = reader.take(u64::MAX);
    let copy = begun.elapsed();

    let path = std::env::temp_dir().join(format!("tonewood_cli_retro_{}.wav", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let written = taken
        .write_wav(&path, WavBitDepth::Float32)
        .and_then(|_| read_bwf_wav(&path));
    let _ = std::fs::remove_file(&path);
    let file = written.map_err(|e| e.to_string())?;
    let frames = RETROSPECTIVE_SECONDS as usize * second;
    let first = total - frames;
    let exact = file.channels.len() == 2
        && file.channels.iter().all(|c| c.len() == frames)
        && (0..frames).all(|i| {
            file.channels[0][i] == sample(first + i) && file.channels[1][i] == -sample(first + i)
        });
    // The window starts 60 s before the song, which starts at 16 s.
    let place = taken.position();
    let placed = place == Some(song_at as i64 - (song_from - first) as i64);
    Ok((
        exact && placed,
        format!(
            "last {RETROSPECTIVE_SECONDS} of 180 s lossless={exact}, place in song={place:?}; \
             a block of {BLOCK} took {:.2} us (longest {:.0}), the copy {:.0} ms",
            busy.as_secs_f64() * 1e6 / blocks as f64,
            longest.as_secs_f64() * 1e6,
            copy.as_secs_f64() * 1e3,
        ),
    ))
}

/// The pedal goes down and a key is held before the window; another is still
/// held as it ends.
fn midi() -> Result<(bool, String), String> {
    let (mut tap, reader) = retrospective(RetrospectiveConfig::new(RATE, 0));
    let channel = 0;
    let on = |key| MidiMessage::NoteOn {
        channel,
        key,
        velocity: 100,
    };
    let off = |key| MidiMessage::NoteOff {
        channel,
        key,
        velocity: 64,
    };
    let pedal = |value| MidiMessage::ControlChange {
        channel,
        controller: 64,
        value,
    };
    let mut push = |events: &[(u32, MidiMessage)]| {
        let events: Vec<BlockMidiEvent> = events
            .iter()
            .map(|&(offset, message)| BlockMidiEvent {
                offset,
                port: PortId(0),
                message,
                reset: false,
            })
            .collect();
        tap.push(&[], &events, BLOCK, 0, 0);
    };
    push(&[(0, pedal(127)), (5, on(48))]);
    push(&[(7, on(60)), (20, off(48)), (90, off(60)), (100, on(64))]);
    let found: Vec<(usize, MidiMessage)> = reader
        .take(BLOCK as u64)
        .midi
        .iter()
        .map(|e| (e.frame, e.message))
        .collect();
    let expected = [
        (0, pedal(127)),
        (7, on(60)),
        (90, off(60)),
        (100, on(64)),
        (BLOCK, off(64)),
        (BLOCK, pedal(0)),
    ];
    Ok((
        found == expected,
        format!(
            "{} events on their frames, pedal carried in, no key left down",
            found.len()
        ),
    ))
}

pub fn run_retrospective_checks() -> Vec<GraphCheck> {
    vec![
        check("retrospective_audio", audio()),
        check("retrospective_midi", midi()),
    ]
}
