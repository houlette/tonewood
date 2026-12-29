//! `daw-cli saturate`: a recording through tape or tube saturation.

use std::path::PathBuf;

use tonewood_dsp::{
    SampleRate, Saturation, Saturator, Warmth, WavBitDepth, SAT_BLEND, SAT_DRIVE_DB, SAT_OUTPUT_DB,
};

use crate::compress_cmd::{loudness, print_peak, read_sides, write_sides};

struct Args {
    input: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: Saturation,
    match_loudness: bool,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut settings = Saturation::default();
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
            "--character" => {
                settings.character = match value.as_str() {
                    "tape" => Warmth::Tape,
                    "tube" => Warmth::Tube,
                    other => return Err(format!("no character '{other}': tape or tube")),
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
            "--drive" => (&mut settings.drive_db, SAT_DRIVE_DB),
            "--blend" => (&mut settings.blend, SAT_BLEND),
            "--output-gain" => {
                by_hand = true;
                (&mut settings.output_db, SAT_OUTPUT_DB)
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
pub(crate) fn saturated(
    rate: SampleRate,
    settings: Saturation,
    before: &[Vec<f32>; 2],
) -> [Vec<f32>; 2] {
    let mut sat = Saturator::new(rate, settings);
    in_time(before, sat.latency_frames(), |l, r| sat.process(l, r))
}

/// What an effect that is `late` frames late makes of a recording: as long as
/// it was, and in time with it.
pub(crate) fn in_time(
    before: &[Vec<f32>; 2],
    late: usize,
    process: impl FnOnce(&mut [f32], &mut [f32]),
) -> [Vec<f32>; 2] {
    let mut audio = before.clone();
    for side in &mut audio {
        side.resize(side.len() + late, 0.0);
    }
    let [left, right] = &mut audio;
    process(left, right);
    for side in &mut audio {
        side.drain(..late);
    }
    audio
}

pub fn run_saturate_cmd(args: Vec<String>) -> Result<(), String> {
    let Args {
        input,
        output,
        depth,
        mut settings,
        match_loudness,
    } = parse(args)?;
    let (mut wav, before) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    let mut audio = saturated(rate, settings, &before);
    if match_loudness {
        let quieter = loudness(&before, rate) - loudness(&audio, rate);
        if !quieter.is_finite() {
            return Err("too short or too quiet to match its loudness".to_string());
        }
        settings.output_db = quieter.clamp(SAT_OUTPUT_DB[0], SAT_OUTPUT_DB[1]);
        audio = saturated(rate, settings, &before);
    }

    wav.spec.bit_depth = depth;
    let peak = write_sides(&output, &wav, &audio)?;

    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    println!(
        "  {:?}: drive {:.1} dB, blend {:.0}%, output {:+.1} dB",
        settings.character,
        settings.drive_db,
        100.0 * settings.blend,
        settings.output_db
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
        let args = read("--drive 9 --character tube --blend 0.5 --output-gain 3").unwrap();
        let want = Saturation {
            on: true,
            character: Warmth::Tube,
            drive_db: 9.0,
            blend: 0.5,
            output_db: 3.0,
        };
        assert_eq!(args.settings, want);
        assert!(!args.match_loudness);
        assert!(read("--match --drive 3").unwrap().match_loudness);
        for bad in [
            "--drive",
            "--drive 25",
            "--drive nan",
            "--blend 50",
            "--character fet",
            "--match --output-gain 3",
            "--warmth 3",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
