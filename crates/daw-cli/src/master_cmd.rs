//! `daw-cli master`: a mix through the master chain.

use std::path::PathBuf;

use tonewood_dsp::{
    Band, CorrelationMeter, LoudnessMeter, LoudnessReport, MasterChain, MasterSettings, SampleRate,
    WavBitDepth, COMP_ATTACK_MS, COMP_MAKEUP_DB, COMP_RATIO, COMP_RELEASE_MS, COMP_THRESHOLD_DB,
    IMAGER_WIDTH, MAX_EQ_BANDS, MAX_MULTIBAND_BANDS, MIN_CEILING_DBTP, MONO_HZ, MULTIBAND_HZ,
};

use crate::compress_cmd::{print_peak, read_sides, write_sides};
use crate::eq_cmd::parse_band;

/// The highest ceiling a master may be given (Spec Section 8).
const MOST_CEILING_DBTP: f64 = -1.0;

#[derive(Debug)]
struct Args {
    input: PathBuf,
    output: PathBuf,
    depth: WavBitDepth,
    eq: Vec<Band>,
    settings: MasterSettings,
    bands: usize,
    ceiling: Option<f64>,
}

fn number(flag: &str, text: &str, [low, high]: [f64; 2]) -> Result<f64, String> {
    text.parse()
        .ok()
        .filter(|x| (low..=high).contains(x))
        .ok_or_else(|| format!("{flag} takes a number from {low} to {high}"))
}

/// `N:THRESHOLD:RATIO[:GAIN[:ATTACK:RELEASE]]`, with N from 1, the lowest.
fn multiband_band(text: &str, settings: &mut MasterSettings) -> Result<usize, String> {
    let parts: Vec<&str> = text.split(':').collect();
    if ![3, 4, 6].contains(&parts.len()) {
        return Err("--band is N:THRESHOLD:RATIO[:GAIN[:ATTACK:RELEASE]]".to_string());
    }
    let n = parts[0]
        .parse()
        .ok()
        .filter(|n| (1..=MAX_MULTIBAND_BANDS).contains(n))
        .ok_or("--band starts with the number of a band, from 1")?;
    let band = &mut settings.multiband.bands[n - 1];
    band.threshold_db = number("a threshold", parts[1], COMP_THRESHOLD_DB)?;
    band.ratio = number("a ratio", parts[2], COMP_RATIO)?;
    if let Some(gain) = parts.get(3) {
        band.gain_db = number("a band gain", gain, COMP_MAKEUP_DB)?;
    }
    if parts.len() == 6 {
        band.attack_ms = number("an attack", parts[4], COMP_ATTACK_MS)?;
        band.release_ms = number("a release", parts[5], COMP_RELEASE_MS)?;
    }
    Ok(n)
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut input = None;
    let mut output = None;
    let mut depth = WavBitDepth::Float32;
    let mut eq = Vec::new();
    let mut settings = MasterSettings::default();
    let mut bands = None;
    let mut highest_band = 0;
    let mut crossovers = Vec::new();
    let mut ceiling = None;
    let mut no_limiter = false;
    let mut glue_more = false;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        if flag == "--no-limiter" {
            no_limiter = true;
            continue;
        }
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--input" => input = Some(value.into()),
            "--output" => output = Some(value.into()),
            "--bit-depth" => {
                depth = match value.as_str() {
                    "32f" => WavBitDepth::Float32,
                    "24" => WavBitDepth::Pcm24,
                    other => return Err(format!("unsupported bit depth '{other}'")),
                }
            }
            "--eq" => eq.push(parse_band(&value)?),
            "--mono-below" => {
                settings.mono.on = true;
                settings.mono.hz = number(&flag, &value, MONO_HZ)?;
            }
            "--multiband" => {
                bands = match value.as_str() {
                    "3" => Some(3),
                    "4" => Some(4),
                    _ => return Err("--multiband takes 3 or 4 bands".to_string()),
                };
                settings.multiband.on = true;
            }
            "--crossovers" => {
                for part in value.split(',') {
                    crossovers.push(number(&flag, part, MULTIBAND_HZ)?);
                }
            }
            "--band" => {
                highest_band = highest_band.max(multiband_band(&value, &mut settings)?);
            }
            "--glue" => {
                settings.glue.on = true;
                settings.glue.threshold_db = number(&flag, &value, COMP_THRESHOLD_DB)?;
            }
            "--glue-ratio" => {
                glue_more = true;
                settings.glue.ratio = number(&flag, &value, COMP_RATIO)?;
            }
            "--glue-makeup" => {
                glue_more = true;
                settings.glue.makeup_db = number(&flag, &value, COMP_MAKEUP_DB)?;
            }
            "--width" => settings.width = number(&flag, &value, IMAGER_WIDTH)?,
            "--ceiling" => {
                let range = [MIN_CEILING_DBTP, MOST_CEILING_DBTP];
                ceiling = Some(number(&flag, &value, range)?);
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    if eq.len() > MAX_EQ_BANDS {
        return Err(format!("the EQ has {MAX_EQ_BANDS} bands"));
    }
    if glue_more && !settings.glue.on {
        return Err("--glue-ratio and --glue-makeup need --glue".to_string());
    }
    if bands.is_none() && (highest_band > 0 || !crossovers.is_empty()) {
        return Err("--band and --crossovers need --multiband".to_string());
    }
    let count = bands.unwrap_or(MAX_MULTIBAND_BANDS);
    if highest_band > count {
        return Err(format!("there are {count} bands"));
    }
    if !crossovers.is_empty() {
        if crossovers.len() != count - 1 || crossovers.windows(2).any(|w| w[1] < 1.25 * w[0]) {
            return Err(format!(
                "--crossovers takes {} rising frequencies, each at least 1.25 times the last",
                count - 1
            ));
        }
        settings.multiband.crossovers_hz[..count - 1].copy_from_slice(&crossovers);
    }
    if no_limiter && ceiling.is_some() {
        return Err("--ceiling is of the limiter; leave out --no-limiter".to_string());
    }
    Ok(Args {
        input: input.ok_or("--input is required")?,
        output: output.ok_or("--output is required")?,
        depth,
        eq,
        settings,
        bands: count,
        ceiling: (!no_limiter).then(|| ceiling.unwrap_or(MOST_CEILING_DBTP)),
    })
}

struct Measured {
    loudness: LoudnessReport,
    correlation: f64,
    lowest: f64,
}

fn measure([left, right]: &[Vec<f32>; 2], rate: SampleRate) -> Measured {
    let mut loudness = LoudnessMeter::new(rate);
    loudness.process(left, right);
    let mut correlation = CorrelationMeter::new(rate);
    correlation.process(left, right);
    Measured {
        loudness: loudness.finish(),
        correlation: correlation.overall(),
        lowest: correlation.lowest(),
    }
}

fn print_measured(when: &str, m: &Measured) {
    println!(
        "  {when:<6} {:>6.1} LUFS integrated, true peak {:>6.2} dBTP, correlation {:+.2} (lowest {:+.2})",
        m.loudness.integrated, m.loudness.true_peak, m.correlation, m.lowest
    );
}

/// Takes a whole mix through the chain in place, its delay taken out.
///
/// The limiter aims a little under its ceiling, but on a lot of energy close to
/// half the sample rate the meter can still read a few tenths of a dB over it.
/// Here the whole result is at hand, so it is measured, and turned down by what
/// is left over. Returns that trim in dB: 0 or below.
pub(crate) fn master(
    chain: &mut MasterChain,
    audio: &mut [Vec<f32>; 2],
    rate: SampleRate,
    ceiling: Option<f64>,
) -> f64 {
    // Silence after the end brings out what the chain still holds, and the
    // same length comes off the front.
    let late = chain.latency_frames();
    for side in audio.iter_mut() {
        side.resize(side.len() + late, 0.0);
    }
    let [left, right] = audio;
    chain.process(left, right);
    for side in audio.iter_mut() {
        side.drain(..late);
    }
    let Some(ceiling) = ceiling else {
        return 0.0;
    };
    let peak = measure(audio, rate).loudness.true_peak;
    if peak <= ceiling {
        return 0.0;
    }
    // A hair more, for the rounding of the samples.
    let trim = ceiling - 0.001 - peak;
    let gain = 10.0_f64.powf(trim / 20.0);
    for x in audio.iter_mut().flatten() {
        *x = (f64::from(*x) * gain) as f32;
    }
    trim
}

pub fn run_master_cmd(args: Vec<String>) -> Result<(), String> {
    let Args {
        input,
        output,
        depth,
        eq,
        settings,
        bands,
        ceiling,
    } = parse(args)?;
    let (mut wav, mut audio) = read_sides(&input, &output)?;
    let rate = wav.spec.sample_rate;
    let before = measure(&audio, rate);

    let mut chain = MasterChain::new(rate, settings, bands, ceiling);
    for (i, band) in eq.iter().enumerate() {
        chain.eq_mut().set_band(i, *band);
    }
    chain.reset();
    let late = chain.latency_frames();
    let trim = master(&mut chain, &mut audio, rate, ceiling);

    let after = measure(&audio, rate);
    let (multiband, glue, limited) = chain.take_reductions_db();
    wav.spec.bit_depth = depth;
    let peak = write_sides(&output, &wav, &audio)?;

    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    print_measured("before", &before);
    print_measured("after", &after);
    if wav.channels.len() == 1 {
        println!("  a mono file is measured as the same sound on both sides");
    }
    if settings.multiband.on {
        let downs: Vec<String> = multiband[..bands]
            .iter()
            .map(|db| format!("{:.1}", db.abs()))
            .collect();
        println!(
            "  multiband turned down by up to {} dB, lowest band first",
            downs.join(", ")
        );
    }
    if settings.glue.on {
        println!("  glue turned down by up to {:.1} dB", glue.abs());
    }
    match ceiling {
        Some(ceiling) => println!(
            "  limiter at {ceiling:.1} dBTP turned down by up to {:.1} dB",
            limited.abs()
        ),
        None => println!("  no limiter"),
    }
    if trim < 0.0 {
        println!(
            "  turned down by {:.2} dB more, for a peak the limiter let through",
            trim.abs()
        );
    }
    println!("  the chain is {late} frames late, taken out of the file");
    print_peak(peak);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Args, String> {
        let files = "--input a.wav --output b.wav ";
        let all = files.to_string() + text;
        parse(all.split_whitespace().map(String::from).collect())
    }

    #[test]
    fn nothing_but_the_limiter_unless_asked() {
        let args = read("").unwrap();
        assert_eq!(args.settings, MasterSettings::default());
        assert_eq!(args.ceiling, Some(-1.0));
        assert_eq!(read("--no-limiter").unwrap().ceiling, None);
    }

    #[test]
    fn settings_are_read_and_checked() {
        let args = read(
            "--band 3:-20:2 --multiband 3 --crossovers 200,3000 --band 1:-30:4:2:30:300 \
             --mono-below 90 --width 1.3 --glue -18 --glue-ratio 4 --ceiling -2 \
             --eq highshelf:8000:2",
        )
        .unwrap();
        assert_eq!(
            (args.bands, args.ceiling, args.eq.len()),
            (3, Some(-2.0), 1)
        );
        let s = args.settings;
        assert!(s.mono.on && s.multiband.on && s.glue.on);
        assert_eq!((s.mono.hz, s.width, s.glue.ratio), (90.0, 1.3, 4.0));
        assert_eq!(s.multiband.crossovers_hz[..2], [200.0, 3000.0]);
        let low = s.multiband.bands[0];
        assert_eq!(
            (low.threshold_db, low.ratio, low.gain_db),
            (-30.0, 4.0, 2.0)
        );
        assert_eq!((low.attack_ms, low.release_ms), (30.0, 300.0));
        assert_eq!(s.multiband.bands[2].ratio, 2.0);
        for bad in [
            "--width",
            "--width 3",
            "--ceiling 0",
            "--ceiling -1 --no-limiter",
            "--multiband 2",
            "--band 1:-20:2",
            "--multiband 3 --band 4:-20:2",
            "--multiband 4 --crossovers 100,1000",
            "--multiband 3 --crossovers 1000,100",
            "--multiband 3 --band 1:-20",
            "--glue-ratio 2",
            "--mono-below nan",
            "--louder 3",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
