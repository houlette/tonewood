//! `daw-cli convolve`: a recording in a real space, from the impulse response
//! of one.

use std::path::PathBuf;

use tonewood_dsp::{
    ConvolutionIr, ConvolutionReverb, ConvolutionSettings, WavBitDepth, CONV_BLEND,
    CONV_LOW_CUT_HZ, CONV_PREDELAY_MS, MAX_CONV_IR_SECS,
};

use crate::compress_cmd::{print_peak, read_sides, write_sides};

struct Args {
    input: PathBuf,
    ir: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: ConvolutionSettings,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut ir = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut settings = ConvolutionSettings::default();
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
            "--predelay" => (&mut settings.predelay_ms, CONV_PREDELAY_MS),
            "--low-cut" => (&mut settings.low_cut_hz, CONV_LOW_CUT_HZ),
            "--blend" => (&mut settings.blend, CONV_BLEND),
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
        ir: ir.ok_or("--ir is required")?,
        output: output.ok_or("--output is required")?,
        depth,
        settings,
    })
}

/// As long as it was: what still sounds at the end is cut off.
pub(crate) fn through_reverb(
    ir: &ConvolutionIr,
    settings: ConvolutionSettings,
    before: &[Vec<f32>; 2],
) -> [Vec<f32>; 2] {
    let mut reverb = ConvolutionReverb::new(ir.rate(), settings);
    let taken = reverb.load(Box::new(ir.clone()));
    assert!(taken.is_ok(), "a new reverb takes any response at its rate");
    reverb.reset();
    let mut audio = before.clone();
    let [left, right] = &mut audio;
    reverb.process(left, right);
    audio
}

pub fn run_convolve_cmd(args: Vec<String>) -> Result<(), String> {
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
        settings,
    } = parse(args)?;
    if let (Ok(a), Ok(b)) = (ir_path.canonicalize(), output.canonicalize()) {
        if a == b {
            return Err("write to another file than the impulse response".to_string());
        }
    }
    let (mut wav, mut before) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    let ir = ConvolutionIr::from_wav(rate, &ir_path)
        .map_err(|e| format!("{}: {e}", ir_path.display()))?;
    if ir.is_stereo() && wav.channels.len() == 1 {
        // The two sides of the space make it stereo.
        wav.channels = before.to_vec();
        wav.spec.channels = 2;
    }
    // Room for the end to ring out in.
    let predelay = (settings.predelay_ms / 1000.0 * rate.as_f64()).ceil() as usize;
    let tail = ir.frames() + predelay;
    for side in &mut before {
        side.resize(side.len() + tail, 0.0);
    }
    let audio = through_reverb(&ir, settings, &before);
    wav.spec.bit_depth = depth;
    let peak = write_sides(&output, &wav, &audio)?;

    let secs = |frames: usize| frames as f64 / rate.as_f64();
    let mut report = format!(
        "Wrote {} ({} Hz)\n  impulse response: {}, {:.2} s, loudest after {:.1} ms, its level changed by {:+.1} dB\n",
        output.display(),
        rate.as_hz(),
        if ir.is_stereo() { "stereo" } else { "mono" },
        secs(ir.frames()),
        1000.0 * secs(ir.peak_frame()),
        -ir.level_db()
    );
    if ir.is_cut_off() {
        report +=
            &format!("  note: it is longer than {MAX_CONV_IR_SECS:.0} s and fades out there\n");
    }
    report += &format!(
        "  {:.0} ms predelay, low cut at {:.0} Hz, blend {:.0}%\n  {:.2} s longer than before, for it to ring out",
        settings.predelay_ms,
        settings.low_cut_hz,
        100.0 * settings.blend,
        secs(tail)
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
        let args = read("--ir hall.wav --blend 0.5 --predelay 20 --low-cut 150").unwrap();
        let want = ConvolutionSettings {
            on: true,
            predelay_ms: 20.0,
            low_cut_hz: 150.0,
            blend: 0.5,
        };
        assert_eq!(args.settings, want);
        assert_eq!(args.ir, PathBuf::from("hall.wav"));
        for bad in [
            "--blend 0.5",
            "--ir",
            "--ir h.wav --blend 50",
            "--ir h.wav --predelay nan",
            "--ir h.wav --low-cut 5",
            "--ir h.wav --size 4",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
