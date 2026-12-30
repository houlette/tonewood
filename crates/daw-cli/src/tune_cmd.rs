//! `daw-cli tune`: which notes a recording of a single string or voice holds,
//! and how far off they are.

use std::path::PathBuf;

use tonewood_dsp::{
    compute_rms_dbfs, read_bwf_wav, SampleRate, Tuner, TunerReading, TUNER_A4_HZ, TUNER_HZ,
};

/// Shorter ones are slides and noises.
const SHORTEST_SECS: f64 = 0.1;

struct Args {
    input: PathBuf,
    a4_hz: f64,
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut a4_hz = 440.0;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--input" => input = Some(value.into()),
            "--a4" => {
                let [low, high] = TUNER_A4_HZ;
                a4_hz = value
                    .parse()
                    .ok()
                    .filter(|x| (low..=high).contains(x))
                    .ok_or_else(|| format!("--a4 takes a number from {low} to {high}"))?;
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    Ok(Args {
        input: input.ok_or("--input is required")?,
        a4_hz,
    })
}

/// A note as long as it lasts.
struct Held {
    /// From its first reading to its last.
    secs: [f64; 2],
    /// The reading in the middle, sorted by pitch: the start of a note, which
    /// is sharp, hardly counts.
    typical: TunerReading,
}

fn held_notes(audio: &[f32], rate: SampleRate, a4_hz: f64) -> Vec<Held> {
    let mut tuner = Tuner::new(rate);
    tuner.set_a4_hz(a4_hz);
    let mut notes: Vec<Vec<(f64, TunerReading)>> = Vec::new();
    let mut last = None;
    let mut frames = 0;
    for block in audio.chunks(64) {
        frames += block.len();
        if !tuner.process(block) {
            continue;
        }
        let reading = tuner.reading();
        if let Some(reading) = reading {
            let at = (frames as f64 / rate.as_f64(), reading);
            match notes.last_mut() {
                Some(note) if last == Some(reading.note) => note.push(at),
                _ => notes.push(vec![at]),
            }
        }
        last = reading.map(|r| r.note);
    }
    notes
        .into_iter()
        .map(|mut note| {
            let secs = [note[0].0, note[note.len() - 1].0];
            note.sort_by(|a, b| a.1.hz.total_cmp(&b.1.hz));
            let typical = note[note.len() / 2].1;
            Held { secs, typical }
        })
        .filter(|note| note.secs[1] - note.secs[0] >= SHORTEST_SECS)
        .collect()
}

pub fn run_tune_cmd(args: Vec<String>) -> Result<(), String> {
    let Args { input, a4_hz } = parse(args)?;
    let wav = read_bwf_wav(&input).map_err(|e| format!("{}: {e}", input.display()))?;
    let rate = wav.spec.sample_rate;
    // Sides that are mixed could cancel each other.
    let level = |side: &Vec<f32>| compute_rms_dbfs(side);
    let loudest = (0..wav.channels.len())
        .rev()
        .max_by(|&a, &b| level(&wav.channels[a]).total_cmp(&level(&wav.channels[b])))
        .ok_or_else(|| format!("{}: no channels", input.display()))?;
    let notes = held_notes(&wav.channels[loudest], rate, a4_hz);

    println!("{} (A4 = {a4_hz} Hz)", input.display());
    if wav.channels.len() > 1 {
        println!("  listening to channel {}, the loudest", loudest + 1);
    }
    if notes.is_empty() {
        let [low, high] = TUNER_HZ;
        println!("  no single note from {low} to {high} Hz that lasts");
        return Ok(());
    }
    println!("  heard from       to   note   cents        Hz");
    for Held { secs, typical } in notes {
        println!(
            "  {:>8.2} s {:>6.2} s {:>6} {:>7} {:>9.3}",
            secs[0],
            secs[1],
            typical.note.to_string(),
            format!("{:+.1}", typical.cents),
            typical.hz
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use super::*;

    fn read(text: &str) -> Result<Args, String> {
        parse(text.split(' ').map(String::from).collect())
    }

    #[test]
    fn settings_are_read_and_checked() {
        let args = read("--input a.wav --a4 432").unwrap();
        assert_eq!((args.input, args.a4_hz), ("a.wav".into(), 432.0));
        assert_eq!(read("--input a.wav").unwrap().a4_hz, 440.0);
        for bad in ["--a4 440", "--input a.wav --a4 300", "--input"] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn each_note_is_listed_once() {
        let rate = SampleRate::Hz48000;
        let mut audio = Vec::new();
        for (hz, secs) in [(110.0, 1.0), (0.0, 0.5), (110.0, 1.0), (147.6, 1.0)] {
            let frames = (secs * rate.as_f64()) as usize;
            audio.extend((0..frames).map(|i| {
                let t = i as f64 / rate.as_f64();
                (0.3 * (TAU * hz * t).sin()) as f32
            }));
        }
        let notes = held_notes(&audio, rate, 440.0);
        let names: Vec<String> = notes.iter().map(|n| n.typical.note.to_string()).collect();
        assert_eq!(names, ["A2", "A2", "D3"]);
        assert!((notes[1].typical.cents).abs() < 0.1);
        assert!((notes[2].typical.cents - 9.03).abs() < 0.1);
        assert!((1.5..1.7).contains(&notes[1].secs[0]));
    }
}
