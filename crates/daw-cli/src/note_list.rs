//! What the commands that play an instrument share: lists of notes and chords,
//! the pedal, and rendering them to a file.

use std::path::PathBuf;

use tonewood_dsp::{
    compute_peak_dbfs, write_bwf_wav, KeyEvent, SampleRate, TimedKeyEvent, WavBitDepth, WavSpec,
};

use crate::compress_cmd::print_peak;

const BLOCK: usize = 256;
/// Notes without a length are let go this long before the end.
const TAIL_SECS: f64 = 0.5;

pub(crate) fn number(flag: &str, value: &str, [low, high]: [f64; 2]) -> Result<f64, String> {
    value
        .parse()
        .ok()
        .filter(|x| (low..=high).contains(x))
        .ok_or_else(|| format!("{flag} takes a number from {low} to {high}"))
}

/// The semitones of a letter with `#` or `b` above C, and what follows.
fn letter(name: &str) -> Option<(i32, &str)> {
    let mut letters = name.chars();
    let step = match letters.next()?.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest = letters.as_str();
    Some(if let Some(after) = rest.strip_prefix('#') {
        (step + 1, after)
    } else if let Some(after) = rest.strip_prefix('b') {
        (step - 1, after)
    } else {
        (step, rest)
    })
}

/// The MIDI number of a name like `C3`, `F#2` or `Bb4`; C4 is middle C.
pub(crate) fn key(name: &str) -> Option<u8> {
    let (step, rest) = letter(name)?;
    let octave: i32 = rest.parse().ok().filter(|o| (-1..=9).contains(o))?;
    u8::try_from(step + 12 * (octave + 1))
        .ok()
        .filter(|&k| k < 128)
}

/// The keys of a chord like `C`, `F#m7` or `Bbmaj7`: its root in the second
/// octave, and all of it from the third up.
fn chord(name: &str) -> Option<Vec<u8>> {
    let (root, kind) = letter(name)?;
    let steps: &[i32] = match kind {
        "" => &[0, 4, 7],
        "m" => &[0, 3, 7],
        "7" => &[0, 4, 7, 10],
        "m7" => &[0, 3, 7, 10],
        "maj7" => &[0, 4, 7, 11],
        "sus2" => &[0, 2, 7],
        "sus4" => &[0, 5, 7],
        "dim" => &[0, 3, 6],
        _ => return None,
    };
    let bass = 36 + root.rem_euclid(12);
    std::iter::once(bass)
        .chain(steps.iter().map(|s| bass + 12 + s))
        .map(|k| u8::try_from(k).ok())
        .collect()
}

pub(crate) fn depth(value: &str) -> Result<WavBitDepth, String> {
    match value {
        "32f" => Ok(WavBitDepth::Float32),
        "24" => Ok(WavBitDepth::Pcm24),
        other => Err(format!("unsupported bit depth '{other}'")),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Note {
    pub(crate) key: u8,
    pub(crate) velocity: Option<u8>,
    pub(crate) start: f64,
    pub(crate) length: Option<f64>,
}

/// What to play and where to write it: the flags that every instrument has.
pub(crate) struct Score {
    output: Option<PathBuf>,
    depth: WavBitDepth,
    pub(crate) rate: SampleRate,
    seconds: Option<f64>,
    velocity: u8,
    notes: Vec<Note>,
    chords: Vec<Vec<u8>>,
    chord_secs: f64,
    pedal: Vec<[f64; 2]>,
}

impl Score {
    pub(crate) fn new() -> Self {
        Self {
            output: None,
            depth: WavBitDepth::Float32,
            rate: SampleRate::Hz48000,
            seconds: None,
            velocity: 90,
            notes: Vec::new(),
            chords: Vec::new(),
            chord_secs: 2.0,
            pedal: Vec::new(),
        }
    }

    /// Reads one flag. Those that it does not know are an error.
    pub(crate) fn flag(&mut self, flag: &str, value: &str) -> Result<(), String> {
        match flag {
            "--output" => self.output = Some(value.into()),
            "--bit-depth" => self.depth = depth(value)?,
            "--sample-rate" => {
                let hz = value.parse().map_err(|_| "invalid sample rate")?;
                self.rate = SampleRate::try_from_hz(hz).map_err(|e| e.to_string())?;
            }
            "--duration-secs" => self.seconds = Some(number(flag, value, [0.1, 600.0])?),
            "--velocity" => self.velocity = velocity(value)?,
            "--notes" => self.notes.extend(notes(value)?),
            "--chords" => self.chords.extend(chords(value)?),
            "--chord-secs" => self.chord_secs = number(flag, value, [0.05, 60.0])?,
            "--pedal" => self.pedal.extend(pedal(value)?),
            other => return Err(format!("unknown flag '{other}'")),
        }
        Ok(())
    }

    /// Checks what was read, and that every note is one the instrument has.
    pub(crate) fn check(&self, [low, high]: [u8; 2]) -> Result<(), String> {
        if self.output.is_none() {
            return Err("--output is required".to_string());
        }
        if self.notes.is_empty() && self.chords.is_empty() {
            return Err("give --notes or --chords".to_string());
        }
        let keys = self.notes.iter().map(|n| n.key);
        match keys
            .chain(self.chords.iter().flatten().copied())
            .find(|k| !(low..=high).contains(k))
        {
            Some(key) => Err(format!(
                "MIDI note {key} is not a key of this instrument ({low} to {high})"
            )),
            None => Ok(()),
        }
    }

    /// The length in seconds: as asked for, or 4, or a second past the chords.
    fn length(&self) -> f64 {
        self.seconds.unwrap_or(if self.chords.is_empty() {
            4.0
        } else {
            self.chords.len() as f64 * self.chord_secs + 1.0
        })
    }

    fn events(&self) -> Vec<(usize, KeyEvent)> {
        let frame = |secs: f64| (secs * self.rate.as_f64()).round() as usize;
        let mut events = Vec::new();
        let mut hold = |note: Note| {
            let Note { key, start, .. } = note;
            let velocity = note.velocity.unwrap_or(self.velocity);
            let end = note
                .length
                .map_or(self.length() - TAIL_SECS, |length| start + length);
            events.push((frame(start), KeyEvent::NoteOn { key, velocity }));
            events.push((frame(end.max(start)), KeyEvent::NoteOff { key }));
        };
        for &note in &self.notes {
            hold(note);
        }
        for (i, chord) in self.chords.iter().enumerate() {
            for &key in chord {
                hold(Note {
                    key,
                    velocity: None,
                    start: i as f64 * self.chord_secs,
                    length: Some(0.95 * self.chord_secs),
                });
            }
        }
        for &[down, up] in &self.pedal {
            events.push((frame(down), KeyEvent::Sustain(true)));
            events.push((frame(up), KeyEvent::Sustain(false)));
        }
        // Stable, so that a note of no length is still let go after it goes
        // down.
        events.sort_by_key(|e| e.0);
        events
    }

    /// Plays it all through `play` and writes the file.
    pub(crate) fn render(
        &self,
        mut play: impl FnMut(&mut [f32], &mut [f32], &[TimedKeyEvent]),
    ) -> Result<(), String> {
        let frames = (self.length() * self.rate.as_f64()).round() as usize;
        let events = self.events();
        let mut rest = events.as_slice();
        let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
        let sides = left.chunks_mut(BLOCK).zip(right.chunks_mut(BLOCK));
        for (block, (left, right)) in sides.enumerate() {
            let at = block * BLOCK;
            let (now, later) = rest.split_at(rest.partition_point(|e| e.0 < at + left.len()));
            rest = later;
            let now: Vec<_> = now
                .iter()
                .map(|&(when, event)| TimedKeyEvent {
                    offset: (when - at) as u32,
                    event,
                })
                .collect();
            play(left, right, &now);
        }

        let output = self.output.as_ref().ok_or("--output is required")?;
        if let Some(folder) = output.parent() {
            std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        }
        let spec = WavSpec::new(self.rate, 2, self.depth);
        write_bwf_wav(output, &spec, &[&left, &right])
            .map_err(|e| format!("{}: {e}", output.display()))?;
        println!("Wrote {} ({} Hz)", output.display(), self.rate.as_hz());
        print_peak(compute_peak_dbfs(&left).max(compute_peak_dbfs(&right)));
        Ok(())
    }
}

pub(crate) fn velocity(value: &str) -> Result<u8, String> {
    value
        .parse()
        .ok()
        .filter(|v| (1..=127).contains(v))
        .ok_or_else(|| "a velocity is a whole number from 1 to 127".to_string())
}

/// A list like `C3,E3:40@0.5,G3@1+0.25`: each note, how hard, when it starts
/// and how long it is held, in seconds (in a song, in quarter notes).
pub(crate) fn notes(list: &str) -> Result<Vec<Note>, String> {
    list.split(',')
        .map(|item| {
            let (what, when) = item.split_once('@').unwrap_or((item, "0"));
            let (start, length) = match when.split_once('+') {
                Some((start, length)) => (start, Some(length)),
                None => (when, None),
            };
            let (name, hard) = match what.split_once(':') {
                Some((name, hard)) => (name, Some(hard)),
                None => (what, None),
            };
            Ok(Note {
                key: key(name).ok_or_else(|| format!("'{name}' is not a note like C3 or F#4"))?,
                velocity: hard.map(velocity).transpose()?,
                start: number("a note's start", start, [0.0, 600.0])?,
                length: length
                    .map(|l| number("a note's length", l, [0.0, 600.0]))
                    .transpose()?,
            })
        })
        .collect()
}

/// A list like `C,Am7`, as in [`chord`].
pub(crate) fn chords(list: &str) -> Result<Vec<Vec<u8>>, String> {
    list.split(',')
        .map(|name| {
            chord(name)
                .ok_or_else(|| format!("'{name}' is not a chord like C, Am7, Fmaj7, Gsus4 or Bdim"))
        })
        .collect()
}

/// A list like `0.5-2,2.1-4`: when the pedal goes down and up.
pub(crate) fn pedal(list: &str) -> Result<Vec<[f64; 2]>, String> {
    list.split(',')
        .map(|span| {
            let (down, up) = span
                .split_once('-')
                .ok_or("the pedal is written like 0.5-2")?;
            let time = |s| number("the pedal's time", s, [0.0, 600.0]);
            Ok([time(down)?, time(up)?])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(flags: &[(&str, &str)]) -> Result<Score, String> {
        let mut score = Score::new();
        for (flag, value) in flags {
            score.flag(flag, value)?;
        }
        score.flag("--output", "a.wav")?;
        score.check([28, 100])?;
        Ok(score)
    }

    #[test]
    fn notes_chords_and_the_pedal_are_read_in_order() {
        let score = read(&[
            ("--notes", "C4,F#3:40@0.5+0.25"),
            ("--pedal", "0.25-1"),
            ("--duration-secs", "2"),
        ])
        .unwrap();
        let on = |key, velocity| KeyEvent::NoteOn { key, velocity };
        let expected = [
            (0, on(60, 90)),
            (12_000, KeyEvent::Sustain(true)),
            (24_000, on(54, 40)),
            (36_000, KeyEvent::NoteOff { key: 54 }),
            (48_000, KeyEvent::Sustain(false)),
            (72_000, KeyEvent::NoteOff { key: 60 }),
        ];
        assert_eq!(score.events(), expected);

        let score = read(&[("--chords", "C,Bbm7"), ("--chord-secs", "1")]).unwrap();
        assert_eq!(score.chords[0], [36, 48, 52, 55]);
        assert_eq!(score.chords[1], [46, 58, 61, 65, 68]);
        assert_eq!(score.length(), 3.0);
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        for (flag, value) in [
            ("--notes", "H3"),
            ("--notes", "C1"),
            ("--notes", "C4:0"),
            ("--notes", "C4:200"),
            ("--notes", "C4@-1"),
            ("--notes", "é4"),
            ("--chords", "Cwhat"),
            ("--pedal", "2"),
            ("--volume", "3"),
        ] {
            assert!(read(&[(flag, value)]).is_err(), "{flag} {value}");
        }
        assert!(read(&[]).is_err());
    }
}
