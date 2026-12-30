//! `daw-cli electric-piano` and `daw-cli synth` render notes or chords to a
//! file.

use tonewood_dsp::{
    ElectricPiano, PianoKind, PianoSettings, Synth, SynthFilterKind, SynthPreset, SynthSettings,
    SynthWave, MOD_HZ, SYNTH_CUTOFF_HZ, SYNTH_LFO_HZ,
};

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

fn synth(args: Vec<String>) -> Result<(Score, SynthSettings), String> {
    let args = pairs(args)?;
    let mut s = SynthSettings::default();
    for (_, value) in args.iter().filter(|a| a.0 == "--preset") {
        s = SynthSettings::of(match value.as_str() {
            "saw" => SynthPreset::Saw,
            "bass" => SynthPreset::Bass,
            "pad" => SynthPreset::Pad,
            "pluck" => SynthPreset::Pluck,
            "glass" => SynthPreset::Glass,
            other => {
                return Err(format!(
                    "no preset '{other}': saw, bass, pad, pluck or glass"
                ))
            }
        });
    }
    let mut score = Score::new();
    for (flag, value) in &args {
        let within = |limits| number(flag, value, limits);
        let share = || within([0.0, 1.0]);
        match flag.as_str() {
            "--preset" => {}
            "--wave" => {
                s.oscillators[0].wave = match value.as_str() {
                    "analog" => SynthWave::Analog,
                    "pulse" => SynthWave::Pulse,
                    "vocal" => SynthWave::Vocal,
                    "glass" => SynthWave::Glass,
                    other => {
                        return Err(format!("no wave '{other}': analog, pulse, vocal or glass"))
                    }
                }
            }
            "--position" => s.oscillators[0].position = share()?,
            "--second" => s.oscillators[1].level = share()?,
            "--unison" => {
                s.unison = value
                    .parse()
                    .ok()
                    .filter(|n| (1..=tonewood_dsp::MOST_UNISON).contains(n))
                    .ok_or("--unison takes a whole number from 1 to 5")?
            }
            "--detune" => s.detune = within([0.0, 100.0])?,
            "--filter" => {
                s.filter.kind = match value.as_str() {
                    "low24" => SynthFilterKind::LowPass,
                    "low12" => SynthFilterKind::SoftLowPass,
                    "band" => SynthFilterKind::BandPass,
                    "high" => SynthFilterKind::HighPass,
                    other => {
                        return Err(format!("no filter '{other}': low24, low12, band or high"))
                    }
                }
            }
            "--cutoff" => s.filter.cutoff_hz = within(SYNTH_CUTOFF_HZ)?,
            "--resonance" => s.filter.resonance = share()?,
            "--filter-envelope" => s.filter.envelope = within([-10.0, 10.0])?,
            "--attack" => s.envelope.attack = within([0.001, 20.0])?,
            "--release" => s.envelope.release = within([0.005, 60.0])?,
            "--lfo-hz" => s.lfo.hz = within(SYNTH_LFO_HZ)?,
            "--vibrato" => s.lfo.cents = within([0.0, 100.0])?,
            "--wobble" => s.lfo.octaves = within([0.0, 4.0])?,
            _ => score.flag(flag, value)?,
        }
    }
    score.check([0, 127])?;
    Ok((score, s))
}

pub fn run_synth_cmd(args: Vec<String>) -> Result<(), String> {
    let (score, settings) = synth(args)?;
    let mut synth = Synth::new(score.rate, settings);
    score.render(|left, right, events| synth.process(left, right, events))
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
        // The kind and the preset come first, wherever they stand.
        let (_, s) = piano(words("--bark 0.9 --kind reed --tremolo 0.4")).unwrap();
        let reed = PianoSettings::of(PianoKind::Reed);
        let expected = PianoSettings {
            bark: 0.9,
            tremolo: 0.4,
            ..reed
        };
        assert_eq!(s, expected);
        let (_, s) = synth(words("--cutoff 500 --preset pad --wave pulse")).unwrap();
        assert_eq!(s.filter.cutoff_hz, 500.0);
        assert_eq!(s.oscillators[0].wave, SynthWave::Pulse);
        assert_eq!(s.unison, SynthSettings::of(SynthPreset::Pad).unison);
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
        for bad in ["--preset x", "--unison 6", "--cutoff 5", "--filter x"] {
            assert!(synth(words(bad)).is_err(), "{bad}");
        }
    }
}
