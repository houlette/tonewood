//! `daw-cli transient`: a recording through the transient shaper.

use std::path::PathBuf;

use tonewood_dsp::{
    Shaping, TransientShaper, WavBitDepth, SHAPER_ATTACK_DB, SHAPER_ATTACK_MS, SHAPER_OUTPUT_DB,
    SHAPER_SUSTAIN_DB, SHAPER_SUSTAIN_MS,
};

use crate::compress_cmd::{print_peak, read_sides, write_sides};

struct Args {
    input: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: Shaping,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut settings = Shaping::default();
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
            "--attack" => (&mut settings.attack_db, SHAPER_ATTACK_DB),
            "--sustain" => (&mut settings.sustain_db, SHAPER_SUSTAIN_DB),
            "--attack-time" => (&mut settings.attack_ms, SHAPER_ATTACK_MS),
            "--sustain-time" => (&mut settings.sustain_ms, SHAPER_SUSTAIN_MS),
            "--output-gain" => (&mut settings.output_db, SHAPER_OUTPUT_DB),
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

pub fn run_transient_cmd(args: Vec<String>) -> Result<(), String> {
    let Args {
        input,
        output,
        depth,
        settings,
    } = parse(args)?;
    let (mut wav, mut audio) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    let mut shaper = TransientShaper::new(rate, settings);
    let [left, right] = &mut audio;
    let [mut least, mut most] = [f64::INFINITY, f64::NEG_INFINITY];
    for (left, right) in left.chunks_mut(1).zip(right.chunks_mut(1)) {
        // Silence is turned up or down too, but that is nothing to report.
        let heard = left[0] != 0.0 || right[0] != 0.0;
        shaper.process(left, right);
        if heard {
            least = least.min(shaper.gain_db());
            most = most.max(shaper.gain_db());
        }
    }
    wav.spec.bit_depth = depth;
    let peak = write_sides(&output, &wav, &audio)?;

    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    println!(
        "  attack {:+.1} dB for {} ms, sustain {:+.1} dB for {} ms, output {:+.1} dB",
        settings.attack_db,
        settings.attack_ms,
        settings.sustain_db,
        settings.sustain_ms,
        settings.output_db
    );
    if least <= most {
        println!("  gain from {least:+.1} to {most:+.1} dB");
    }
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
        let args = read(
            "--attack 9 --sustain -8 --attack-time 15 --sustain-time 500 --output-gain -6 \
             --bit-depth 24",
        )
        .unwrap();
        let want = Shaping {
            on: true,
            attack_db: 9.0,
            sustain_db: -8.0,
            attack_ms: 15.0,
            sustain_ms: 500.0,
            output_db: -6.0,
        };
        assert_eq!(args.settings, want);
        assert_eq!(args.depth, WavBitDepth::Pcm24);
        for bad in ["--attack", "--attack 25", "--sustain nan", "--hz 2"] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
