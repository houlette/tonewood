//! Note names such as `C4`, `f#2` or `Bb-1`. C4 is middle C, MIDI note 60.

/// The note a text starts with, and how many bytes long its name is. The
/// number can be outside MIDI's range.
pub(crate) fn leading_note(text: &str) -> Option<(i32, usize)> {
    let bytes = text.as_bytes();
    let mut key = match bytes.first()?.to_ascii_uppercase() {
        b'C' => 0,
        b'D' => 2,
        b'E' => 4,
        b'F' => 5,
        b'G' => 7,
        b'A' => 9,
        b'B' => 11,
        _ => return None,
    };
    let mut at = 1;
    match bytes.get(at) {
        Some(b'#') => (key, at) = (key + 1, at + 1),
        Some(b'b') => (key, at) = (key - 1, at + 1),
        _ => {}
    }
    let below = bytes.get(at) == Some(&b'-');
    at += usize::from(below);
    let octave = bytes.get(at).filter(|b| b.is_ascii_digit())?;
    let octave = i32::from(octave - b'0') * if below { -1 } else { 1 };
    Some((key + 12 * (octave + 1), at + 1))
}

/// The MIDI number of a whole text such as `C4` or `60`.
pub fn note_number(text: &str) -> Option<i32> {
    if let Ok(number) = text.parse::<i32>() {
        return (-1..=127).contains(&number).then_some(number);
    }
    leading_note(text)
        .filter(|&(key, len)| len == text.len() && (0..=127).contains(&key))
        .map(|(key, _)| key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_numbers() {
        for (text, number) in [
            ("C4", 60),
            ("c-1", 0),
            ("f#2", 42),
            ("Bb4", 70),
            ("b3", 59),
            ("A0", 21),
            ("G9", 127),
            ("60", 60),
            ("-1", -1),
        ] {
            assert_eq!(note_number(text), Some(number), "{text}");
        }
        for text in ["", "H2", "C", "C#", "C10", "128", "G#9", "é4", "Cb-1", "-2"] {
            assert_eq!(note_number(text), None, "{text}");
        }
    }
}
