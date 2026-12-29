//! `daw-cli delay`: a recording through the channel delay.

use std::path::PathBuf;

use tonewood_dsp::{
    ChannelDelay, DelaySettings, DelayTime, NoteFeel, NoteLength, WavBitDepth, DELAY_BLEND,
    DELAY_DUCK_DB, DELAY_DUCK_RELEASE_MS, DELAY_DUCK_THRESHOLD_DB, DELAY_FEEDBACK,
    DELAY_HIGH_CUT_HZ, DELAY_LOW_CUT_HZ, DELAY_MS, MAX_BPM, MIN_BPM,
};

use crate::compress_cmd::{print_peak, read_sides, write_sides};

struct Args {
    input: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    settings: DelaySettings,
    bpm: f64,
}

/// A length such as `1/8d`.
pub(crate) fn note(text: &str) -> Result<(NoteLength, NoteFeel), String> {
    let (length, feel) = if let Some(length) = text.strip_suffix('d') {
        (length, NoteFeel::Dotted)
    } else if let Some(length) = text.strip_suffix('t') {
        (length, NoteFeel::Triplet)
    } else {
        (text, NoteFeel::Straight)
    };
    let length = match length {
        "1/2" => NoteLength::Half,
        "1/4" => NoteLength::Quarter,
        "1/8" => NoteLength::Eighth,
        "1/16" => NoteLength::Sixteenth,
        _ => {
            return Err(format!(
                "no note '{text}': 1/2, 1/4, 1/8 or 1/16, then d for dotted or t for triplet"
            ))
        }
    };
    Ok((length, feel))
}

pub(crate) fn number(flag: &str, value: &str, [low, high]: [f64; 2]) -> Result<f64, String> {
    value
        .parse()
        .ok()
        .filter(|x| (low..=high).contains(x))
        .ok_or_else(|| format!("{flag} takes a number from {low} to {high}"))
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut settings = DelaySettings::default();
    let mut bpm = None;
    let mut time = None;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        if flag == "--ping-pong" {
            settings.ping_pong = true;
            continue;
        }
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        let (field, range) = match flag.as_str() {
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
            "--note" | "--time" => {
                let new = if flag == "--note" {
                    let (length, feel) = note(&value)?;
                    DelayTime::Note(length, feel)
                } else {
                    DelayTime::Ms(number(&flag, &value, DELAY_MS)?)
                };
                if time.replace(new).is_some() {
                    return Err("give one --note or one --time".to_string());
                }
                continue;
            }
            "--bpm" => {
                bpm = Some(number(&flag, &value, [MIN_BPM, MAX_BPM])?);
                continue;
            }
            "--feedback" => (&mut settings.feedback, DELAY_FEEDBACK),
            "--low-cut" => (&mut settings.low_cut_hz, DELAY_LOW_CUT_HZ),
            "--high-cut" => (&mut settings.high_cut_hz, DELAY_HIGH_CUT_HZ),
            "--duck" => (&mut settings.duck_db, DELAY_DUCK_DB),
            "--duck-threshold" => (&mut settings.duck_threshold_db, DELAY_DUCK_THRESHOLD_DB),
            "--duck-release" => (&mut settings.duck_release_ms, DELAY_DUCK_RELEASE_MS),
            "--blend" => (&mut settings.blend, DELAY_BLEND),
            other => return Err(format!("unknown flag '{other}'")),
        };
        *field = number(&flag, &value, range)?;
    }
    settings.time = time.unwrap_or(settings.time);
    if bpm.is_some() && matches!(settings.time, DelayTime::Ms(_)) {
        return Err("--time does not depend on the tempo; leave out --bpm".to_string());
    }
    Ok(Args {
        input: input.ok_or("--input is required")?,
        output: output.ok_or("--output is required")?,
        depth,
        settings,
        bpm: bpm.unwrap_or(120.0),
    })
}

pub fn run_delay_cmd(args: Vec<String>) -> Result<(), String> {
    let Args {
        input,
        output,
        depth,
        settings,
        bpm,
    } = parse(args)?;
    let (mut wav, mut audio) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    // Room for the echoes to end in.
    let tail = settings.tail_secs(bpm);
    for side in &mut audio {
        side.resize(side.len() + (tail * rate.as_f64()) as usize, 0.0);
    }
    if settings.ping_pong {
        wav.channels.resize(2, Vec::new());
        wav.spec.channels = 2;
    }
    wav.spec.bit_depth = depth;
    let [left, right] = &mut audio;
    ChannelDelay::new(rate, settings, bpm).process(left, right);
    let peak = write_sides(&output, &wav, &audio)?;

    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    let tempo = match settings.time {
        DelayTime::Note(length, feel) => format!(" ({length:?}, {feel:?}, at {bpm} BPM)"),
        DelayTime::Ms(_) => String::new(),
    };
    println!(
        "  an echo every {:.1} ms{tempo}, each at {:.0}% of the one before; cuts at {:.0} and {:.0} Hz, blend {:.0}%",
        1000.0 * settings.time.secs(bpm),
        100.0 * settings.feedback,
        settings.low_cut_hz,
        settings.high_cut_hz,
        100.0 * settings.blend
    );
    println!(
        "  up to {:.1} dB down while the part is above {:.0} dBFS",
        settings.duck_db, settings.duck_threshold_db
    );
    println!("  {tail:.1} s longer than before, for the echoes to end");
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
    fn settings_are_read() {
        let args = read("--ping-pong --note 1/16t --bpm 90 --duck 0 --blend 0.5").unwrap();
        let want = DelaySettings {
            time: DelayTime::Note(NoteLength::Sixteenth, NoteFeel::Triplet),
            ping_pong: true,
            duck_db: 0.0,
            blend: 0.5,
            ..DelaySettings::default()
        };
        assert_eq!((args.settings, args.bpm), (want, 90.0));
        let args = read("--time 350").unwrap();
        assert_eq!(args.settings.time, DelayTime::Ms(350.0));
        for bad in [
            "--time",
            "--time nan",
            "--time 0",
            "--time 350 --bpm 90",
            "--time 350 --note 1/4",
            "--note 1/3",
            "--note 1/8dt",
            "--bpm 10",
            "--feedback 1",
            "--blend 50",
            "--size 3",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
