//! Frequencies as musical notes.

use std::fmt;

const NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// The note nearest to a frequency, in equal temperament with A4 at 440 Hz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Note {
    /// The MIDI note number: 60 is middle C, called C4 here. Can be outside
    /// MIDI's range.
    pub number: i32,
    /// How far the frequency is above the note: -50 to 50.
    pub cents: i32,
}

impl Note {
    /// `None` unless `hz` is a positive number.
    pub fn nearest(hz: f64) -> Option<Self> {
        if !(hz > 0.0 && hz.is_finite()) {
            return None;
        }
        let exact = 69.0 + 12.0 * (hz / 440.0).log2();
        let number = exact.round();
        Some(Self {
            number: number as i32,
            cents: ((exact - number) * 100.0).round() as i32,
        })
    }

    pub fn name(self) -> &'static str {
        NAMES[self.number.rem_euclid(12) as usize]
    }

    pub fn octave(self) -> i32 {
        self.number.div_euclid(12) - 1
    }
}

impl fmt::Display for Note {
    /// Like `A4`, or `F#2 -13`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.name(), self.octave())?;
        if self.cents != 0 {
            write!(f, " {:+}", self.cents)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequencies_have_the_names_musicians_use() {
        for (hz, name) in [
            (440.0, "A4"),
            (261.626, "C4"),
            (82.407, "E2"),
            (185.0, "F#3"),
            (450.0, "A4 +39"),
            (27.5, "A0"),
            (10.0, "D#-1 +49"),
        ] {
            assert_eq!(Note::nearest(hz).unwrap().to_string(), name, "{hz}");
        }
        for hz in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(Note::nearest(hz), None);
        }
    }
}
