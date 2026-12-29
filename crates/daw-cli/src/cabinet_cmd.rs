//! `daw-cli cabinet`: a recording through a speaker cabinet, from the impulse
//! response of one.

use std::path::PathBuf;

use tonewood_dsp::{
    Cabinet, CabinetIr, CabinetSettings, WavBitDepth, CAB_BLEND, CAB_OUTPUT_DB, MAX_CAB_IR_SECS,
};

use crate::compress_cmd::{loudness, print_peak, read_sides, write_sides};

struct Args {
    input: PathBuf,
    ir: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: CabinetSettings,
    match_loudness: bool,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut ir = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut settings = CabinetSettings::default();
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
            "--ir" => {
                ir = Some(value.into());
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
            "--blend" => (&mut settings.blend, CAB_BLEND),
            "--output-gain" => {
                by_hand = true;
                (&mut settings.output_db, CAB_OUTPUT_DB)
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
        ir: ir.ok_or("--ir is required")?,
        output: output.ok_or("--output is required")?,
        depth,
        settings,
        match_loudness,
    })
}

/// As long as it was: what still sounds at the end is cut off.
pub(crate) fn through_cabinet(
    ir: &CabinetIr,
    settings: CabinetSettings,
    before: &[Vec<f32>; 2],
) -> [Vec<f32>; 2] {
    let mut cab = Cabinet::new(ir.rate(), settings);
    let taken = cab.load(Box::new(ir.clone()));
    assert!(
        taken.is_ok(),
        "a new cabinet takes any response at its rate"
    );
    cab.reset();
    let mut audio = before.clone();
    let [left, right] = &mut audio;
    cab.process(left, right);
    audio
}

pub fn run_cabinet_cmd(args: Vec<String>) -> Result<(), String> {
    let (report, peak) = render(args)?;
    println!("{report}");
    print_peak(peak);
    Ok(())
}

/// Writes the file. Returns what to say about it, and its peak in dBFS.
pub(crate) fn render(args: Vec<String>) -> Result<(String, f64), String> {
    let Args {
        input,
        ir: ir_path,
        output,
        depth,
        mut settings,
        match_loudness,
    } = parse(args)?;
    if let (Ok(a), Ok(b)) = (ir_path.canonicalize(), output.canonicalize()) {
        if a == b {
            return Err("write to another file than the impulse response".to_string());
        }
    }
    let (mut wav, before) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    let ir =
        CabinetIr::from_wav(rate, &ir_path).map_err(|e| format!("{}: {e}", ir_path.display()))?;
    if ir.is_stereo() && wav.channels.len() == 1 {
        // The two sides of the cabinet make it stereo.
        wav.channels = before.to_vec();
        wav.spec.channels = 2;
    }

    let mut audio = through_cabinet(&ir, settings, &before);
    if match_loudness {
        let quieter = loudness(&before, rate) - loudness(&audio, rate);
        if !quieter.is_finite() {
            return Err("too short or too quiet to match its loudness".to_string());
        }
        settings.output_db = quieter.clamp(CAB_OUTPUT_DB[0], CAB_OUTPUT_DB[1]);
        audio = through_cabinet(&ir, settings, &before);
    }

    wav.spec.bit_depth = depth;
    let peak = write_sides(&output, &wav, &audio)?;

    let ms = |frames: usize| 1000.0 * frames as f64 / rate.as_f64();
    let mut report = format!(
        "Wrote {} ({} Hz)\n  cabinet: {}, {:.0} ms, loudest after {:.2} ms, its level changed by {:+.1} dB\n",
        output.display(),
        rate.as_hz(),
        if ir.is_stereo() { "stereo" } else { "mono" },
        ms(ir.frames()),
        ms(ir.peak_frame()),
        -ir.level_db()
    );
    if ir.is_cut_off() {
        report += &format!(
            "  note: the impulse response is longer than {:.0} ms and fades out there\n",
            1000.0 * MAX_CAB_IR_SECS
        );
    }
    report += &format!(
        "  blend {:.0}%, output {:+.1} dB",
        100.0 * settings.blend,
        settings.output_db
    );
    Ok((report, peak))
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
        let args = read("--ir cab.wav --blend 0.5 --output-gain 3").unwrap();
        let want = CabinetSettings {
            on: true,
            blend: 0.5,
            output_db: 3.0,
        };
        assert_eq!(args.settings, want);
        assert_eq!(args.ir, PathBuf::from("cab.wav"));
        assert!(!args.match_loudness);
        assert!(read("--match --ir cab.wav").unwrap().match_loudness);
        for bad in [
            "--blend 0.5",
            "--ir",
            "--ir c.wav --blend 50",
            "--ir c.wav --output-gain nan",
            "--ir c.wav --match --output-gain 3",
            "--ir c.wav --size 4",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
