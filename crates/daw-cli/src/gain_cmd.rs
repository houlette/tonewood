//! `daw-cli gain`: a recording turned up or down, trimmed and flipped.

use std::path::PathBuf;

use tonewood_dsp::{Gain, GainSettings, WavBitDepth, GAIN_DB, GAIN_TRIM_DB};

use crate::compress_cmd::{print_peak, read_sides, write_sides};

struct Args {
    input: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: GainSettings,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut settings = GainSettings::default();
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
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
            "--bit-depth" => {
                depth = match value.as_str() {
                    "32f" => WavBitDepth::Float32,
                    "24" => WavBitDepth::Pcm24,
                    other => return Err(format!("unsupported bit depth '{other}'")),
                };
                continue;
            }
            "--invert" => {
                settings.invert = match value.as_str() {
                    "left" => [true, false],
                    "right" => [false, true],
                    "both" => [true, true],
                    other => {
                        return Err(format!("--invert takes left, right or both, not '{other}'"))
                    }
                };
                continue;
            }
            "--gain" => (&mut settings.gain_db, GAIN_DB),
            "--trim-left" => (&mut settings.trim_db[0], GAIN_TRIM_DB),
            "--trim-right" => (&mut settings.trim_db[1], GAIN_TRIM_DB),
            other => return Err(format!("unknown flag '{other}'")),
        };
        *field = value
            .parse()
            .ok()
            .filter(|x| (low..=high).contains(x))
            .ok_or_else(|| format!("{flag} takes a number from {low} to {high}"))?;
    }
    Ok(Args {
        input: input.ok_or("--input is required")?,
        output: output.ok_or("--output is required")?,
        depth,
        settings,
    })
}

/// A mono recording has no sides to treat differently.
fn check_sides(settings: &GainSettings, channels: usize) -> Result<(), String> {
    let [left, right] = settings.invert;
    if channels == 1 && (settings.trim_db != [0.0; 2] || left != right) {
        return Err("a mono recording has no left and right; use --gain and --invert both".into());
    }
    Ok(())
}

pub fn run_gain_cmd(args: Vec<String>) -> Result<(), String> {
    let Args {
        input,
        output,
        depth,
        settings,
    } = parse(args)?;
    let (mut wav, mut audio) = read_sides(&input, &output)?;
    check_sides(&settings, wav.channels.len())?;
    let rate = wav.spec.sample_rate;
    let [left, right] = &mut audio;
    Gain::new(rate, settings).process(left, right);
    wav.spec.bit_depth = depth;
    let peak = write_sides(&output, &wav, &audio)?;

    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    let inverted = match settings.invert {
        [false, false] => "nothing",
        [true, false] => "left",
        [false, true] => "right",
        [true, true] => "everything",
    };
    println!(
        "  gain {:+.1} dB, trim {:+.1} dB left and {:+.1} dB right, {inverted} inverted",
        settings.gain_db, settings.trim_db[0], settings.trim_db[1]
    );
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
        let args = read("--gain -6 --trim-left 1.5 --trim-right -2 --invert right --bit-depth 24")
            .unwrap();
        let want = GainSettings {
            on: true,
            gain_db: -6.0,
            trim_db: [1.5, -2.0],
            invert: [false, true],
        };
        assert_eq!(args.settings, want);
        assert_eq!(args.depth, WavBitDepth::Pcm24);
        for bad in ["--gain", "--gain 25", "--trim-left nan", "--invert up"] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_mono_recording_has_no_sides() {
        for (text, fine) in [
            ("--gain -6 --invert both", true),
            ("--invert left", false),
            ("--trim-right 1", false),
        ] {
            let settings = read(text).unwrap().settings;
            assert_eq!(check_sides(&settings, 1).is_ok(), fine, "{text}");
            assert!(check_sides(&settings, 2).is_ok(), "{text}");
        }
    }
}
