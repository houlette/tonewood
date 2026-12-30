//! `daw-cli electric-piano` renders notes or chords to a file.

use tonewood_dsp::{ElectricPiano, PianoKind, PianoSettings, MOD_HZ};

use crate::note_list::{number, Score};

fn pairs(args: Vec<String>) -> Result<Vec<(String, String)>, String> {
    let mut iter = args.into_iter();
    let mut pairs = Vec::new();
    while let Some(flag) = iter.next() {
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        pairs.push((flag, value));
    }
    Ok(pairs)
}

fn piano(args: Vec<String>) -> Result<(Score, PianoSettings), String> {
    let args = pairs(args)?;
    let mut kind = PianoKind::Tine;
    for (_, value) in args.iter().filter(|a| a.0 == "--kind") {
        kind = match value.as_str() {
            "tine" => PianoKind::Tine,
            "reed" => PianoKind::Reed,
            other => return Err(format!("no electric piano '{other}': tine or reed")),
        };
    }
    let (mut score, mut s) = (Score::new(), PianoSettings::of(kind));
    for (flag, value) in &args {
        let share = || number(flag, value, [0.0, 1.0]);
        match flag.as_str() {
            "--kind" => {}
            "--bark" => s.bark = share()?,
            "--bell" => s.bell = share()?,
            "--tremolo" => s.tremolo = share()?,
            "--tremolo-hz" => s.tremolo_hz = number(flag, value, MOD_HZ)?,
            "--pan" => {
                s.pan = match value.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err("--pan is on or off".to_string()),
                }
            }
            _ => score.flag(flag, value)?,
        }
    }
    score.check(kind.keys())?;
    Ok((score, s))
}

pub fn run_electric_piano_cmd(args: Vec<String>) -> Result<(), String> {
    let (score, settings) = piano(args)?;
    let mut piano = ElectricPiano::new(score.rate, settings);
    score.render(|left, right, events| piano.process(left, right, events))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        let all = "--output a.wav --notes C3 ".to_string() + text;
        all.trim().split(' ').map(String::from).collect()
    }

    #[test]
    fn settings_are_read_and_checked() {
        // The kind comes first, wherever it stands.
        let (_, s) = piano(words("--bark 0.9 --kind reed --tremolo 0.4")).unwrap();
        let reed = PianoSettings::of(PianoKind::Reed);
        let expected = PianoSettings {
            bark: 0.9,
            tremolo: 0.4,
            ..reed
        };
        assert_eq!(s, expected);
        for bad in [
            "--kind grand",
            "--bark 2",
            "--pan 1",
            "--bark",
            "--cutoff 5",
        ] {
            assert!(piano(words(bad)).is_err(), "{bad}");
        }
        // Below the reeds' lowest key.
        assert!(piano(words("--kind reed --notes E1")).is_err());
    }
}
