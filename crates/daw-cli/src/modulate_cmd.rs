//! `daw-cli modulate`: a recording through the chorus, phaser or tremolo.

use std::path::PathBuf;

use tonewood_dsp::{
    ModKind, ModRate, Modulation, ModulationSettings, WavBitDepth, MAX_BPM, MIN_BPM, MOD_BLEND,
    MOD_DEPTH, MOD_FEEDBACK, MOD_HZ, MOD_SHAPE, MOD_WIDTH,
};

use crate::compress_cmd::{print_peak, read_sides, write_sides};
use crate::delay_cmd::{note, number};

struct Args {
    input: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: ModulationSettings,
    bpm: f64,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    // Where the other settings start depends on it.
    let kind = args.iter().position(|a| a == "--kind").map(|at| at + 1);
    let kind = match kind.and_then(|at| args.get(at)).map(String::as_str) {
        Some("chorus") => ModKind::Chorus,
        Some("phaser") => ModKind::Phaser,
        Some("tremolo") => ModKind::Tremolo,
        _ => return Err("--kind is required: chorus, phaser or tremolo".to_string()),
    };
    let mut settings = ModulationSettings::of(kind);
    let mut input = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut bpm = None;
    let mut rate = None;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        let (field, range) = match flag.as_str() {
            "--kind" => continue,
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
            "--note" | "--rate" => {
                let new = if flag == "--note" {
                    let (length, feel) = note(&value)?;
                    ModRate::Note(length, feel)
                } else {
                    ModRate::Hz(number(&flag, &value, MOD_HZ)?)
                };
                if rate.replace(new).is_some() {
                    return Err("give one --note or one --rate".to_string());
                }
                continue;
            }
            "--bpm" => {
                bpm = Some(number(&flag, &value, [MIN_BPM, MAX_BPM])?);
                continue;
            }
            "--depth" => (&mut settings.depth, MOD_DEPTH),
            "--width" => (&mut settings.width, MOD_WIDTH),
            "--feedback" if kind == ModKind::Phaser => (&mut settings.feedback, MOD_FEEDBACK),
            "--feedback" => return Err("only the phaser has --feedback".to_string()),
            "--shape" if kind == ModKind::Tremolo => (&mut settings.shape, MOD_SHAPE),
            "--shape" => return Err("only the tremolo has a --shape".to_string()),
            "--blend" => (&mut settings.blend, MOD_BLEND),
            other => return Err(format!("unknown flag '{other}'")),
        };
        *field = number(&flag, &value, range)?;
    }
    settings.rate = rate.unwrap_or(settings.rate);
    if bpm.is_some() && matches!(settings.rate, ModRate::Hz(_)) {
        return Err("--bpm only matters with --note".to_string());
    }
    Ok(Args {
        input: input.ok_or("--input is required")?,
        output: output.ok_or("--output is required")?,
        depth,
        settings,
        bpm: bpm.unwrap_or(120.0),
    })
}

pub fn run_modulate_cmd(args: Vec<String>) -> Result<(), String> {
    let Args {
        input,
        output,
        depth,
        settings,
        bpm,
    } = parse(args)?;
    let (mut wav, mut audio) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    let tail = settings.tail_secs();
    for side in &mut audio {
        side.resize(side.len() + (tail * rate.as_f64()) as usize, 0.0);
    }
    if settings.width > 0.0 {
        wav.channels.resize(2, Vec::new());
        wav.spec.channels = 2;
    }
    wav.spec.bit_depth = depth;
    let [left, right] = &mut audio;
    Modulation::new(rate, settings, bpm).process(left, right);
    let peak = write_sides(&output, &wav, &audio)?;

    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    let tempo = match settings.rate {
        ModRate::Note(length, feel) => format!(" ({length:?}, {feel:?}, at {bpm} BPM)"),
        ModRate::Hz(_) => String::new(),
    };
    println!(
        "  {:?}: {:.2} waves a second{tempo}, depth {:.0}%, width {:.0}%, blend {:.0}%",
        settings.kind,
        settings.rate.hz(bpm),
        100.0 * settings.depth,
        100.0 * settings.width,
        100.0 * settings.blend
    );
    match settings.kind {
        ModKind::Chorus => {}
        ModKind::Phaser => println!("  feedback {:.0}%", 100.0 * settings.feedback),
        ModKind::Tremolo => println!("  shape {:.0}%", 100.0 * settings.shape),
    }
    if tail > 0.0 {
        println!(
            "  {:.0} ms longer than before, for the effect to end",
            1000.0 * tail
        );
    }
    print_peak(peak);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonewood_dsp::{NoteFeel, NoteLength};

    fn read(text: &str) -> Result<Args, String> {
        let files = "--input a.wav --output b.wav ";
        let all = files.to_string() + text;
        parse(all.split(' ').map(String::from).collect())
    }

    #[test]
    fn settings_are_read() {
        let args = read("--depth 0.8 --note 1/8t --bpm 90 --shape 1 --kind tremolo").unwrap();
        let want = ModulationSettings {
            rate: ModRate::Note(NoteLength::Eighth, NoteFeel::Triplet),
            depth: 0.8,
            shape: 1.0,
            ..ModulationSettings::of(ModKind::Tremolo)
        };
        assert_eq!((args.settings, args.bpm), (want, 90.0));
        let args = read("--kind phaser --rate 0.2 --feedback 0.7").unwrap();
        assert_eq!(args.settings.rate, ModRate::Hz(0.2));
        assert_eq!(args.settings.feedback, 0.7);
        for bad in [
            "--rate 1",
            "--kind",
            "--kind flanger",
            "--kind chorus --rate 0",
            "--kind chorus --rate nan",
            "--kind chorus --rate 1 --note 1/4",
            "--kind chorus --bpm 90",
            "--kind chorus --note 1/3",
            "--kind chorus --feedback 0.5",
            "--kind phaser --shape 0.5",
            "--kind tremolo --depth 50",
            "--kind tremolo --size 3",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
