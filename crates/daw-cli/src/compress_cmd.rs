//! `daw-cli compress`: a recording through the channel compressor.

use std::fs;
use std::path::{Path, PathBuf};

use tonewood_dsp::{
    compute_peak_dbfs, read_bwf_wav, write_bwf_wav, Character, Compression, Compressor, DecodedWav,
    LoudnessMeter, SampleRate, WavBitDepth, COMP_ATTACK_MS, COMP_KEY_LOW_CUT_HZ, COMP_MAKEUP_DB,
    COMP_RATIO, COMP_RELEASE_MS, COMP_THRESHOLD_DB,
};

struct Args {
    input: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: Compression,
    match_loudness: bool,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut character = Character::Vca;
    let mut match_loudness = false;
    let mut values = Vec::new();
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        if flag == "--match" {
            match_loudness = true;
            continue;
        }
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--input" => input = Some(value.into()),
            "--output" => output = Some(value.into()),
            "--character" => {
                character = match value.as_str() {
                    "vca" => Character::Vca,
                    "fet" => Character::Fet,
                    "opto" => Character::Opto,
                    "glue" => Character::BusGlue,
                    other => return Err(format!("no character '{other}': vca, fet, opto or glue")),
                }
            }
            "--bit-depth" => {
                depth = match value.as_str() {
                    "32f" => WavBitDepth::Float32,
                    "24" => WavBitDepth::Pcm24,
                    other => return Err(format!("unsupported bit depth '{other}'")),
                }
            }
            _ => values.push((flag, value)),
        }
    }
    let mut settings = character.starting_point();
    let mut makeup = false;
    for (flag, value) in values {
        let (field, [low, high]) = match flag.as_str() {
            "--threshold" => (&mut settings.threshold_db, COMP_THRESHOLD_DB),
            "--ratio" => (&mut settings.ratio, COMP_RATIO),
            "--attack" => (&mut settings.attack_ms, COMP_ATTACK_MS),
            "--release" => (&mut settings.release_ms, COMP_RELEASE_MS),
            "--makeup" => {
                makeup = true;
                (&mut settings.makeup_db, COMP_MAKEUP_DB)
            }
            "--key-low-cut" => (&mut settings.key_low_cut_hz, COMP_KEY_LOW_CUT_HZ),
            other => return Err(format!("unknown flag '{other}'")),
        };
        *field = value
            .parse()
            .ok()
            .filter(|x| (low..=high).contains(x))
            .ok_or_else(|| format!("{flag} takes a number from {low} to {high}"))?;
    }
    if makeup && match_loudness {
        return Err("--match finds the makeup gain itself; leave out --makeup".to_string());
    }
    Ok(Args {
        input: input.ok_or("--input is required")?,
        output: output.ok_or("--output is required")?,
        depth,
        settings,
        match_loudness,
    })
}

pub(crate) fn loudness([left, right]: &[Vec<f32>; 2], rate: SampleRate) -> f64 {
    let mut meter = LoudnessMeter::new(rate);
    meter.process(left, right);
    meter.finish().integrated
}

/// A recording and its two sides, which are alike if it is mono.
pub(crate) fn read_sides(
    input: &Path,
    output: &Path,
) -> Result<(DecodedWav, [Vec<f32>; 2]), String> {
    if let (Ok(a), Ok(b)) = (input.canonicalize(), output.canonicalize()) {
        if a == b {
            return Err("write to another file than the input".to_string());
        }
    }
    let wav = read_bwf_wav(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let sides = match &wav.channels[..] {
        [mono] => [mono.clone(), mono.clone()],
        [left, right] => [left.clone(), right.clone()],
        more => return Err(format!("{} channels; this takes 1 or 2", more.len())),
    };
    Ok((wav, sides))
}

/// Writes as many sides as the recording had, and returns their peak in dBFS.
pub(crate) fn write_sides(
    output: &Path,
    wav: &DecodedWav,
    audio: &[Vec<f32>; 2],
) -> Result<f64, String> {
    if let Some(folder) = output.parent() {
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    let channels: Vec<&[f32]> = audio[..wav.channels.len()]
        .iter()
        .map(Vec::as_slice)
        .collect();
    write_bwf_wav(output, &wav.spec, &channels)
        .map_err(|e| format!("{}: {e}", output.display()))?;
    Ok(channels
        .iter()
        .map(|c| compute_peak_dbfs(c))
        .fold(f64::NEG_INFINITY, f64::max))
}

pub(crate) fn print_peak(peak: f64) {
    println!("  peak {peak:.2} dBFS");
    if peak > 0.0 {
        println!("  warning: above 0 dBFS; a 24-bit file is clipped");
    }
}

pub fn run_compress_cmd(args: Vec<String>) -> Result<(), String> {
    let Args {
        input,
        output,
        depth,
        mut settings,
        match_loudness,
    } = parse(args)?;
    let (mut wav, before) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    let compress = |settings| {
        let mut comp = Compressor::new(rate, settings);
        let mut audio = before.clone();
        let [left, right] = &mut audio;
        comp.process(left, right);
        (audio, comp.take_reduction_db())
    };
    let (mut audio, reduction) = compress(settings);
    if match_loudness {
        let makeup = loudness(&before, rate) - loudness(&audio, rate);
        if !makeup.is_finite() {
            return Err("too short or too quiet to match its loudness".to_string());
        }
        settings.makeup_db = makeup.clamp(COMP_MAKEUP_DB[0], COMP_MAKEUP_DB[1]);
        audio = compress(settings).0;
    }

    wav.spec.bit_depth = depth;
    let peak = write_sides(&output, &wav, &audio)?;

    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    println!(
        "  {:?}: {:.1}:1 above {:.1} dBFS, attack {} ms, release {} ms, makeup {:+.1} dB",
        settings.character,
        settings.ratio,
        settings.threshold_db,
        settings.attack_ms,
        settings.release_ms,
        settings.makeup_db
    );
    println!("  turned down by up to {:.1} dB", reduction.abs());
    print_peak(peak);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Args, String> {
        let files = "--input a.wav --output b.wav ";
        parse(
            (files.to_string() + text)
                .split(' ')
                .map(String::from)
                .collect(),
        )
    }

    #[test]
    fn settings_are_read_in_any_order() {
        let args = read("--ratio 8 --character fet --key-low-cut 100").unwrap();
        let start = Character::Fet.starting_point();
        let want = Compression {
            ratio: 8.0,
            key_low_cut_hz: 100.0,
            ..start
        };
        assert_eq!(args.settings, want);
        assert!(!args.match_loudness);
        assert!(read("--match --threshold -30").unwrap().match_loudness);
        for bad in [
            "--ratio",
            "--ratio x",
            "--ratio nan",
            "--ratio 0.5",
            "--character tube",
            "--match --makeup 3",
            "--knee 3",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
