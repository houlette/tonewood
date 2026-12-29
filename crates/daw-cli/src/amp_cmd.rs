//! `daw-cli amp`: a recording through a guitar or bass amp.

use std::path::PathBuf;

use tonewood_dsp::{
    Amp, AmpKind, AmpSettings, SampleRate, WavBitDepth, AMP_GAIN, AMP_OUTPUT_DB, AMP_TONE_DB,
};

use crate::compress_cmd::{loudness, print_peak, read_sides, write_sides};
use crate::saturate_cmd::in_time;

struct Args {
    input: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: AmpSettings,
    match_loudness: bool,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut settings = AmpSettings::default();
    let mut match_loudness = false;
    let mut by_hand = false;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        if flag == "--match" {
            match_loudness = true;
            continue;
        }
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        let (field, [low, high]) = match flag.as_str() {
            "--input" => {
                input = Some(value.into());
                continue;
            }
            "--output" => {
                output = Some(value.into());
                continue;
            }
            "--kind" => {
                settings.kind = match value.as_str() {
                    "clean" => AmpKind::Clean,
                    "crunch" => AmpKind::Crunch,
                    "lead" => AmpKind::Lead,
                    "bass" => AmpKind::Bass,
                    other => return Err(format!("no amp '{other}': clean, crunch, lead or bass")),
                };
                continue;
            }
            "--bit-depth" => {
                depth = match value.as_str() {
                    "32f" => WavBitDepth::Float32,
                    "24" => WavBitDepth::Pcm24,
                    other => return Err(format!("unsupported bit depth '{other}'")),
                };
                continue;
            }
            "--gain" => (&mut settings.gain, AMP_GAIN),
            "--bass" => (&mut settings.bass_db, AMP_TONE_DB),
            "--mid" => (&mut settings.mid_db, AMP_TONE_DB),
            "--treble" => (&mut settings.treble_db, AMP_TONE_DB),
            "--output-gain" => {
                by_hand = true;
                (&mut settings.output_db, AMP_OUTPUT_DB)
            }
            other => return Err(format!("unknown flag '{other}'")),
        };
        *field = value
            .parse()
            .ok()
            .filter(|x| (low..=high).contains(x))
            .ok_or_else(|| format!("{flag} takes a number from {low} to {high}"))?;
    }
    if by_hand && match_loudness {
        return Err("--match finds the output gain itself; leave out --output-gain".to_string());
    }
    Ok(Args {
        input: input.ok_or("--input is required")?,
        output: output.ok_or("--output is required")?,
        depth,
        settings,
        match_loudness,
    })
}

/// As long as it was, and in time with it.
pub(crate) fn amped(
    rate: SampleRate,
    settings: AmpSettings,
    before: &[Vec<f32>; 2],
) -> [Vec<f32>; 2] {
    let mut amp = Amp::new(rate, settings);
    in_time(before, amp.latency_frames(), |l, r| amp.process(l, r))
}

pub fn run_amp_cmd(args: Vec<String>) -> Result<(), String> {
    let Args {
        input,
        output,
        depth,
        mut settings,
        match_loudness,
    } = parse(args)?;
    let (mut wav, before) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    let mut audio = amped(rate, settings, &before);
    if match_loudness {
        let quieter = loudness(&before, rate) - loudness(&audio, rate);
        if !quieter.is_finite() {
            return Err("too short or too quiet to match its loudness".to_string());
        }
        settings.output_db = quieter.clamp(AMP_OUTPUT_DB[0], AMP_OUTPUT_DB[1]);
        audio = amped(rate, settings, &before);
    }

    wav.spec.bit_depth = depth;
    let peak = write_sides(&output, &wav, &audio)?;

    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    println!(
        "  {:?}: gain {:.1}, bass {:+.1} dB, mid {:+.1} dB, treble {:+.1} dB, output {:+.1} dB",
        settings.kind,
        settings.gain,
        settings.bass_db,
        settings.mid_db,
        settings.treble_db,
        settings.output_db
    );
    println!("  without a speaker: put a cabinet after it");
    print_peak(peak);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Args, String> {
        let files = "--input a.wav --output b.wav ";
        let all = files.to_string() + text;
        parse(all.split(' ').map(String::from).collect())
    }

    #[test]
    fn settings_are_read_and_checked() {
        let args =
            read("--kind lead --gain 7 --bass -3 --mid 4 --treble 1.5 --output-gain -2").unwrap();
        let want = AmpSettings {
            on: true,
            kind: AmpKind::Lead,
            gain: 7.0,
            bass_db: -3.0,
            mid_db: 4.0,
            treble_db: 1.5,
            output_db: -2.0,
        };
        assert_eq!(args.settings, want);
        assert!(!args.match_loudness);
        assert!(read("--match --gain 3").unwrap().match_loudness);
        for bad in [
            "--gain",
            "--gain 11",
            "--gain nan",
            "--bass 13",
            "--kind metal",
            "--match --output-gain 3",
            "--presence 3",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
