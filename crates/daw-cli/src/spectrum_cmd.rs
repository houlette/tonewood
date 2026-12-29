//! `daw-cli spectrum`: what a recording holds at each frequency, before and
//! after an EQ, and where other recordings hide it.

use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

use tonewood_dsp::{
    read_bwf_wav, spectrum_hz, Averaging, Band, Note, ParametricEq, SampleRate, Spectrum,
    SpectrumAnalyzer, MAX_EQ_BANDS, SPECTRUM_POINTS,
};

use crate::eq_cmd::parse_band;

/// Points per line of the printed table: a third of an octave.
const STEP: usize = 8;

/// A mono or stereo file as its two sides.
fn read_sides(path: &Path) -> Result<(SampleRate, [Vec<f32>; 2]), String> {
    let bad = |what: String| format!("{}: {what}", path.display());
    let wav = read_bwf_wav(path).map_err(|e| bad(e.to_string()))?;
    let rate = wav.spec.sample_rate;
    let sides = match <[Vec<f32>; 2]>::try_from(wav.channels) {
        Ok(sides) => sides,
        Err(mut channels) if channels.len() == 1 => {
            let mono = channels.remove(0);
            [mono.clone(), mono]
        }
        Err(channels) => return Err(bad(format!("{} channels, not 1 or 2", channels.len()))),
    };
    let least = SpectrumAnalyzer::window_frames(rate);
    if sides[0].len() < least {
        let ms = 1000.0 * least as f64 / rate.as_f64();
        return Err(bad(format!("shorter than {ms:.0} ms")));
    }
    Ok((rate, sides))
}

fn average([left, right]: &[Vec<f32>; 2], rate: SampleRate) -> Spectrum {
    let mut analyzer = SpectrumAnalyzer::new(rate);
    analyzer.set_averaging(Averaging::Everything);
    analyzer.process(left, right);
    analyzer.spectrum().clone()
}

struct Column {
    name: &'static str,
    values: [f64; SPECTRUM_POINTS],
}

fn csv(columns: &[Column]) -> String {
    let mut text = "hz".to_string();
    for column in columns {
        let _ = write!(text, ",{}", column.name);
    }
    for i in 0..SPECTRUM_POINTS {
        let _ = write!(text, "\n{:.2}", spectrum_hz(i));
        for column in columns {
            let _ = write!(text, ",{:.2}", column.values[i]);
        }
    }
    text + "\n"
}

fn note(hz: f64) -> String {
    Note::nearest(hz).map_or(String::new(), |n| format!(" ({n})"))
}

pub fn run_spectrum_cmd(args: Vec<String>) -> Result<(), String> {
    let mut input: Option<PathBuf> = None;
    let mut table: Option<PathBuf> = None;
    let mut others: Vec<PathBuf> = Vec::new();
    let mut bands: Vec<Band> = Vec::new();
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let mut value = || {
            iter.next()
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match flag.as_str() {
            "--input" => input = Some(value()?.into()),
            "--against" => others.push(value()?.into()),
            "--band" => bands.push(parse_band(&value()?)?),
            "--csv" => table = Some(value()?.into()),
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    let input = input.ok_or("--input is required")?;
    if bands.len() > MAX_EQ_BANDS {
        return Err(format!("the EQ has {MAX_EQ_BANDS} bands"));
    }

    let (rate, mut sides) = read_sides(&input)?;
    let before = average(&sides, rate);
    let mut columns = vec![Column {
        name: "level_db",
        values: std::array::from_fn(|i| before.db(i)),
    }];
    let mut heard = before;
    if !bands.is_empty() {
        let mut eq = ParametricEq::new(rate);
        for (i, band) in bands.iter().enumerate() {
            eq.set_band(i, *band);
        }
        eq.reset();
        let [left, right] = &mut sides;
        eq.process(left, right);
        heard = average(&sides, rate);
        columns.push(Column {
            name: "after_eq_db",
            values: std::array::from_fn(|i| heard.db(i)),
        });
    }
    if !others.is_empty() {
        let mut sum = Spectrum::SILENT;
        for path in &others {
            let (rate, sides) = read_sides(path)?;
            sum.add(&average(&sides, rate));
        }
        columns.push(Column {
            name: "others_db",
            values: std::array::from_fn(|i| sum.db(i)),
        });
        columns.push(Column {
            name: "hidden_db",
            values: heard.hidden_by(&sum),
        });
    }

    if let Some(path) = &table {
        // Never over a recording, whatever its name.
        let same =
            |a: &Path| matches!((a.canonicalize(), path.canonicalize()), (Ok(a), Ok(b)) if a == b);
        if same(&input) || others.iter().any(|o| same(o)) {
            return Err("write the table to another file than the recordings".to_string());
        }
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        }
        fs::write(path, csv(&columns)).map_err(|e| format!("{}: {e}", path.display()))?;
    }

    println!("{} (average, {} Hz)", input.display(), rate.as_hz());
    print!("{:>8}", "Hz");
    columns.iter().for_each(|c| print!("{:>13}", c.name));
    println!();
    for i in (0..SPECTRUM_POINTS).step_by(STEP) {
        print!("{:>8.0}", spectrum_hz(i));
        columns.iter().for_each(|c| print!("{:>13.1}", c.values[i]));
        println!();
    }
    if !others.is_empty() {
        let hidden = columns.last().map_or([0.0; SPECTRUM_POINTS], |c| c.values);
        let most = (0..SPECTRUM_POINTS).max_by(|&a, &b| hidden[a].total_cmp(&hidden[b]));
        match most.filter(|&i| hidden[i] > 0.0) {
            Some(i) => {
                let hz = spectrum_hz(i);
                println!(
                    "  hidden most at {hz:.0} Hz{}, by {:.1} dB",
                    note(hz),
                    hidden[i]
                );
            }
            None => println!("  hidden nowhere"),
        }
    }
    if let Some(path) = &table {
        println!("Wrote {}", path.display());
    }
    Ok(())
}
