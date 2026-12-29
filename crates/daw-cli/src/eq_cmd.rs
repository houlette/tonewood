//! `daw-cli eq`: a recording through the channel EQ.

use std::fs;
use std::path::PathBuf;

use tonewood_dsp::{
    compute_peak_dbfs, read_bwf_wav, write_bwf_wav, Band, BandKind, Dynamics, Note, ParametricEq,
    Placement, WavBitDepth, MAX_EQ_BANDS,
};

/// `KIND:HZ[:GAIN or SLOPE[:Q]]`, then `:mid` or `:side` and
/// `:THRESHOLD/RATIO/RANGE` in any order.
pub(crate) fn parse_band(text: &str) -> Result<Band, String> {
    let bad = |what: &str| format!("band '{text}': {what}");
    let number = |s: &str| {
        s.parse::<f64>()
            .ok()
            .filter(|x| x.is_finite())
            .ok_or_else(|| bad(&format!("'{s}' is not a number")))
    };
    let mut parts = text.split(':');
    let name = parts.next().unwrap_or_default();
    let hz = number(parts.next().ok_or_else(|| bad("a frequency is missing"))?)?;
    let mut band = Band::new(BandKind::Bell, hz, 0.0, Band::default().q);
    let mut numbers = Vec::new();
    for part in parts {
        match part {
            "mid" => band.placement = Placement::Mid,
            "side" => band.placement = Placement::Side,
            dynamics if dynamics.contains('/') => {
                let values: Vec<f64> = dynamics.split('/').map(number).collect::<Result<_, _>>()?;
                let [threshold_db, ratio, range_db] = values[..] else {
                    return Err(bad("dynamics are THRESHOLD/RATIO/RANGE"));
                };
                band.dynamics = Some(Dynamics {
                    threshold_db,
                    ratio,
                    range_db,
                    attack_ms: 10.0,
                    release_ms: 120.0,
                });
            }
            other => numbers.push(number(other)?),
        }
    }
    let mut numbers = numbers.into_iter();
    let cut = |slope: Option<f64>| {
        let slope = slope.unwrap_or(24.0);
        if slope % 12.0 == 0.0 && (12.0..=96.0).contains(&slope) {
            Ok(slope as u8)
        } else {
            Err(bad("a slope is 12, 24 and so on up to 96 dB per octave"))
        }
    };
    band.kind = match name {
        "bell" => BandKind::Bell,
        "lowshelf" => BandKind::LowShelf,
        "highshelf" => BandKind::HighShelf,
        "tilt" => BandKind::Tilt,
        "notch" => BandKind::Notch,
        "lowcut" => BandKind::LowCut {
            slope: cut(numbers.next())?,
        },
        "highcut" => BandKind::HighCut {
            slope: cut(numbers.next())?,
        },
        _ => return Err(bad("unknown kind")),
    };
    let gain = matches!(
        band.kind,
        BandKind::Bell | BandKind::LowShelf | BandKind::HighShelf | BandKind::Tilt
    );
    if gain {
        band.gain_db = numbers.next().unwrap_or(0.0);
    } else if band.dynamics.is_some() {
        return Err(bad("only bands with a gain can have dynamics"));
    }
    band.q = numbers.next().unwrap_or(band.q);
    if numbers.next().is_some() {
        return Err(bad("too many numbers"));
    }
    Ok(band)
}

pub fn run_eq_cmd(args: Vec<String>) -> Result<(), String> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut depth = WavBitDepth::Float32;
    let mut bands = Vec::new();
    let mut solo = None;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let mut value = || {
            iter.next()
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match flag.as_str() {
            "--input" => input = Some(value()?.into()),
            "--output" => output = Some(value()?.into()),
            "--band" => bands.push(parse_band(&value()?)?),
            "--solo" => solo = Some(value()?.parse::<usize>().map_err(|e| e.to_string())?),
            "--bit-depth" => {
                depth = match value()?.as_str() {
                    "32f" => WavBitDepth::Float32,
                    "24" => WavBitDepth::Pcm24,
                    other => return Err(format!("unsupported bit depth '{other}'")),
                }
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    let input = input.ok_or("--input is required")?;
    let output = output.ok_or("--output is required")?;
    if bands.len() > MAX_EQ_BANDS {
        return Err(format!("the EQ has {MAX_EQ_BANDS} bands"));
    }
    if solo.is_some_and(|i| !(1..=bands.len()).contains(&i)) {
        return Err("--solo takes the number of a --band, from 1".to_string());
    }
    if let (Ok(a), Ok(b)) = (input.canonicalize(), output.canonicalize()) {
        if a == b {
            return Err("write to another file than the input".to_string());
        }
    }

    let mut wav = read_bwf_wav(&input).map_err(|e| format!("{}: {e}", input.display()))?;
    let rate = wav.spec.sample_rate;
    let mut eq = ParametricEq::new(rate);
    for (i, band) in bands.iter().enumerate() {
        eq.set_band(i, *band);
    }
    eq.set_solo(solo.map(|i| i - 1));
    eq.reset();
    match &mut wav.channels[..] {
        [mono] => {
            let mut other = mono.clone();
            eq.process(mono, &mut other);
        }
        [left, right] => eq.process(left, right),
        more => return Err(format!("{} channels; the EQ takes 1 or 2", more.len())),
    }

    if let Some(folder) = output.parent() {
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    wav.spec.bit_depth = depth;
    let channels: Vec<&[f32]> = wav.channels.iter().map(Vec::as_slice).collect();
    write_bwf_wav(&output, &wav.spec, &channels)
        .map_err(|e| format!("{}: {e}", output.display()))?;

    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    for i in 0..bands.len() {
        let band = eq.band(i).unwrap_or_default();
        let note = Note::nearest(band.hz).map_or(String::new(), |n| format!(" ({n})"));
        println!(
            "  band {}: {:?} at {:.1} Hz{note}, {:+.1} dB there",
            i + 1,
            band.kind,
            band.hz,
            band.response_db(band.hz, 0.0, rate)
        );
    }
    let peak = channels
        .iter()
        .map(|c| compute_peak_dbfs(c))
        .fold(f64::NEG_INFINITY, f64::max);
    println!("  peak {peak:.2} dBFS");
    if peak > 0.0 {
        println!("  warning: above 0 dBFS; a 24-bit file is clipped");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_are_read_as_written() {
        let band = parse_band("bell:250:-3:1.2:side:-30/4/-6").unwrap();
        assert_eq!((band.hz, band.gain_db, band.q), (250.0, -3.0, 1.2));
        assert_eq!(band.placement, Placement::Side);
        let d = band.dynamics.unwrap();
        assert_eq!((d.threshold_db, d.ratio, d.range_db), (-30.0, 4.0, -6.0));
        let band = parse_band("lowcut:80").unwrap();
        assert_eq!(band.kind, BandKind::LowCut { slope: 24 });
        let band = parse_band("highcut:9000:96:1").unwrap();
        assert_eq!((band.kind, band.q), (BandKind::HighCut { slope: 96 }, 1.0));
        for bad in [
            "",
            "bell",
            "bell:x",
            "bell:nan",
            "bell:100:1:1:1",
            "bell:100:1:-30/4",
            "lowcut:80:20",
            "notch:80:-30/4/-6",
            "wah:100",
        ] {
            assert!(parse_band(bad).is_err(), "{bad}");
        }
    }
}
