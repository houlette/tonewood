//! `daw-cli drum-gate`: a recording through the drum gate and expander.

use std::path::PathBuf;

use tonewood_dsp::{
    DrumGate, Gating, WavBitDepth, GATE_ATTACK_MS, GATE_HOLD_MS, GATE_HYSTERESIS_DB,
    GATE_KEY_HIGH_CUT_HZ, GATE_KEY_LOW_CUT_HZ, GATE_MOST_DB, GATE_RATIO, GATE_RELEASE_MS,
    GATE_THRESHOLD_DB,
};

use crate::compress_cmd::{print_peak, read_sides, write_sides};

struct Args {
    input: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: Gating,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut settings = Gating::default();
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
            "--threshold" => (&mut settings.threshold_db, GATE_THRESHOLD_DB),
            "--hysteresis" => (&mut settings.hysteresis_db, GATE_HYSTERESIS_DB),
            "--ratio" => (&mut settings.ratio, GATE_RATIO),
            "--most" => (&mut settings.most_db, GATE_MOST_DB),
            "--attack" => (&mut settings.attack_ms, GATE_ATTACK_MS),
            "--hold" => (&mut settings.hold_ms, GATE_HOLD_MS),
            "--release" => (&mut settings.release_ms, GATE_RELEASE_MS),
            "--key-low-cut" => (&mut settings.key_low_cut_hz, GATE_KEY_LOW_CUT_HZ),
            "--key-high-cut" => (&mut settings.key_high_cut_hz, GATE_KEY_HIGH_CUT_HZ),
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

pub fn run_drum_gate_cmd(args: Vec<String>) -> Result<(), String> {
    let Args {
        input,
        output,
        depth,
        settings,
    } = parse(args)?;
    let (mut wav, mut audio) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    let mut gate = DrumGate::new(rate, settings);
    let [left, right] = &mut audio;
    // In blocks of 1 ms, to tell how often and how long it was open.
    let block = rate.as_hz() as usize / 1000;
    let (mut times, mut open, mut blocks) = (0, 0, 0);
    let mut was = false;
    for (left, right) in left.chunks_mut(block).zip(right.chunks_mut(block)) {
        gate.process(left, right);
        let is = gate.is_open();
        times += usize::from(is && !was);
        open += usize::from(is);
        blocks += 1;
        was = is;
    }
    wav.spec.bit_depth = depth;
    let peak = write_sides(&output, &wav, &audio)?;

    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    println!(
        "  {:.1}:1 below {:.1} dBFS, by {:.1} dB at most; closes {:.1} dB lower",
        settings.ratio, settings.threshold_db, settings.most_db, settings.hysteresis_db
    );
    println!(
        "  attack {} ms, hold {} ms, release {} ms, hears {:.0} to {:.0} Hz",
        settings.attack_ms,
        settings.hold_ms,
        settings.release_ms,
        settings.key_low_cut_hz,
        settings.key_high_cut_hz
    );
    println!(
        "  opened {times} times, and was open for {:.0}% of the time",
        100.0 * open as f64 / blocks.max(1) as f64
    );
    if settings.listen {
        println!("  this file holds only what it listens to");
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
            "--ratio 3 --most 20 --listen --threshold -24 --hysteresis 4 --attack 1 \
             --hold 80 --release 200 --key-low-cut 120 --key-high-cut 2000",
        )
        .unwrap();
        let want = Gating {
            on: true,
            threshold_db: -24.0,
            hysteresis_db: 4.0,
            ratio: 3.0,
            most_db: 20.0,
            attack_ms: 1.0,
            hold_ms: 80.0,
            release_ms: 200.0,
            key_low_cut_hz: 120.0,
            key_high_cut_hz: 2000.0,
            listen: true,
        };
        assert_eq!(args.settings, want);
        for bad in ["--hold", "--ratio 0.5", "--most nan", "--most -3", "--hz 2"] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
