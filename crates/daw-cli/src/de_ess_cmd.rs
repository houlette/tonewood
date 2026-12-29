//! `daw-cli de-ess`: a recording through the de-esser.

use std::path::PathBuf;

use tonewood_dsp::{
    DeEsser, DeEssing, WavBitDepth, DE_ESS_HZ, DE_ESS_MOST_DB, DE_ESS_THRESHOLD_DB,
};

use crate::compress_cmd::{print_peak, read_sides, write_sides};

struct Args {
    input: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: DeEssing,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut settings = DeEssing::default();
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        if flag == "--listen" {
            settings.listen = true;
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
            "--bit-depth" => {
                depth = match value.as_str() {
                    "32f" => WavBitDepth::Float32,
                    "24" => WavBitDepth::Pcm24,
                    other => return Err(format!("unsupported bit depth '{other}'")),
                };
                continue;
            }
            "--hz" => (&mut settings.hz, DE_ESS_HZ),
            "--threshold" => (&mut settings.threshold_db, DE_ESS_THRESHOLD_DB),
            "--most" => (&mut settings.most_db, DE_ESS_MOST_DB),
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

pub fn run_de_ess_cmd(args: Vec<String>) -> Result<(), String> {
    let Args {
        input,
        output,
        depth,
        settings,
    } = parse(args)?;
    let (mut wav, mut audio) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    let mut de = DeEsser::new(rate, settings);
    let [left, right] = &mut audio;
    // In blocks of 10 ms, to tell how much of the time it was at work.
    let block = rate.as_hz() as usize / 100;
    let (mut most, mut busy, mut blocks) = (0.0_f64, 0, 0);
    for (left, right) in left.chunks_mut(block).zip(right.chunks_mut(block)) {
        de.process(left, right);
        let down = de.take_reduction_db();
        most = most.min(down);
        busy += usize::from(down < -1.0);
        blocks += 1;
    }
    wav.spec.bit_depth = depth;
    let peak = write_sides(&output, &wav, &audio)?;

    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    println!(
        "  above {:.0} Hz, once that is louder than {:.1} dB of the whole, by {:.1} dB at most",
        settings.hz, settings.threshold_db, settings.most_db
    );
    println!(
        "  turned down by up to {:.1} dB, and by more than 1 dB for {:.0}% of the time",
        most.abs(),
        100.0 * busy as f64 / blocks.max(1) as f64
    );
    if settings.listen {
        println!("  this file holds only what was taken out");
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
        let args = read("--most 5 --listen --hz 6500 --threshold -12").unwrap();
        let want = DeEssing {
            on: true,
            hz: 6500.0,
            threshold_db: -12.0,
            most_db: 5.0,
            listen: true,
        };
        assert_eq!(args.settings, want);
        for bad in ["--hz", "--hz 100", "--most nan", "--most -3", "--ratio 2"] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
