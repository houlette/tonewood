//! `daw-cli reverb`: a recording through the channel reverb.

use std::path::PathBuf;

use tonewood_dsp::{
    ChannelReverb, ReverbKind, ReverbSettings, WavBitDepth, REVERB_BLEND, REVERB_DAMPING_HZ,
    REVERB_DECAY_SECS, REVERB_LOW_CUT_HZ, REVERB_PREDELAY_MS,
};

use crate::compress_cmd::{print_peak, read_sides, write_sides};

struct Args {
    input: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: ReverbSettings,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut settings = ReverbSettings::default();
    let mut values = Vec::new();
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--input" => input = Some(value.into()),
            "--output" => output = Some(value.into()),
            "--kind" => {
                let kind = match value.as_str() {
                    "room" => ReverbKind::Room,
                    "plate" => ReverbKind::Plate,
                    "hall" => ReverbKind::Hall,
                    "spring" => ReverbKind::Spring,
                    other => return Err(format!("no kind '{other}': room, plate, hall or spring")),
                };
                settings = kind.starting_point();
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
    // After the kind, wherever that was, as it brings its own.
    for (flag, value) in values {
        let (field, [low, high]) = match flag.as_str() {
            "--decay" => (&mut settings.decay_secs, REVERB_DECAY_SECS),
            "--predelay" => (&mut settings.predelay_ms, REVERB_PREDELAY_MS),
            "--damping" => (&mut settings.damping_hz, REVERB_DAMPING_HZ),
            "--low-cut" => (&mut settings.low_cut_hz, REVERB_LOW_CUT_HZ),
            "--blend" => (&mut settings.blend, REVERB_BLEND),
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

pub fn run_reverb_cmd(args: Vec<String>) -> Result<(), String> {
    let Args {
        input,
        output,
        depth,
        settings,
    } = parse(args)?;
    let (mut wav, mut audio) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    // Room for the end to ring out in, and always both sides.
    let tail = settings.tail_secs();
    for side in &mut audio {
        side.resize(side.len() + (tail * rate.as_f64()) as usize, 0.0);
    }
    wav.channels.resize(2, Vec::new());
    wav.spec.channels = 2;
    wav.spec.bit_depth = depth;
    let [left, right] = &mut audio;
    ChannelReverb::new(rate, settings).process(left, right);
    let peak = write_sides(&output, &wav, &audio)?;

    println!("Wrote {} ({} Hz, stereo)", output.display(), rate.as_hz());
    println!(
        "  {:?}: {:.1} s, and half of that at {:.0} Hz; {:.0} ms predelay, low cut at {:.0} Hz, blend {:.0}%",
        settings.kind,
        settings.decay_secs,
        settings.damping_hz,
        settings.predelay_ms,
        settings.low_cut_hz,
        100.0 * settings.blend
    );
    println!("  {tail:.1} s longer than before, for it to ring out");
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
    fn settings_are_read_in_any_order() {
        let args = read("--decay 4 --kind hall --blend 0.5 --predelay 0").unwrap();
        let want = ReverbSettings {
            decay_secs: 4.0,
            blend: 0.5,
            predelay_ms: 0.0,
            ..ReverbKind::Hall.starting_point()
        };
        assert_eq!(args.settings, want);
        for bad in [
            "--decay",
            "--decay nan",
            "--decay 0",
            "--blend 50",
            "--kind cave",
            "--size 3",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
