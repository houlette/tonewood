//! Folders of WAV files without an SFZ: their names, or their pitch, say which
//! key each belongs to.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;

use crate::instrument::{resolve, LoadError, LoadReport};
use crate::note_name::leading_note;
use crate::region::{Center, LoopMode, RegionSpec};
use crate::root_pitch::root_pitch;
use crate::sample_file::read_sample_info;

const MOST_FILES: usize = 4_096;
/// General MIDI's bass drum, the lowest pad on most controllers.
const FIRST_PAD: i32 = 36;
/// How much of a sample is searched for its pitch.
const LISTEN_SECS: u64 = 2;
/// How many files are listened to, to find out what the names call middle C.
const COMPARED: usize = 8;
/// So that a melodic sample does not stop dead.
const KEYS_RELEASE_SECS: f32 = 0.2;

/// How a folder is laid out over the keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mapping {
    /// Keys if most names hold a note, or every file has a pitch and they
    /// differ. Otherwise pads.
    #[default]
    Auto,
    /// Each sample at its root, and up and down to halfway to the next one.
    Keys,
    /// One file per key from 36 on, in the order of their names, at their own
    /// pitch and to their end.
    Pads,
}

/// What a file's name says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Name {
    note: Option<i32>,
    /// Higher is louder.
    layer: Option<u32>,
    round_robin: Option<u32>,
}

/// The digits right after `prefix`, and nothing else.
fn after(word: &str, prefix: &str) -> Option<u32> {
    let digits = word.strip_prefix(prefix)?;
    let all = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    all.then(|| digits.parse().ok()).flatten()
}

fn dynamic(word: &str) -> Option<u32> {
    let marks = ["ppp", "pp", "p", "mp", "mf", "f", "ff", "fff"];
    marks.iter().position(|m| *m == word).map(|i| i as u32)
}

/// Reads names such as `Piano_C#4_v3_rr2` and `A0v12`.
fn parse_name(stem: &str) -> Name {
    let mut name = Name::default();
    // A '-' separates words unless it is part of a note below C0.
    for part in stem.split([' ', '_', '.', '(', ')', '[', ']', ',']) {
        let mut rest = part;
        while !rest.is_empty() {
            let mut end = rest.find('-').unwrap_or(rest.len());
            if let Some((note, length)) = leading_note(rest) {
                let after = &rest.as_bytes()[length..];
                let ends = match after.first() {
                    None | Some(b'-') => true,
                    Some(b'v' | b'V') => after.get(1).is_some_and(u8::is_ascii_digit),
                    _ => false,
                };
                if ends {
                    // The last one: `Bass_E1` may be from a kit called `B2`.
                    name.note = Some(note);
                    end = length;
                }
            }
            let word = rest[..end].to_ascii_lowercase();
            let layer = ["vel", "v", "l", "layer"]
                .iter()
                .find_map(|prefix| after(&word, prefix));
            name.layer = name.layer.or(layer).or_else(|| dynamic(&word));
            name.round_robin = name.round_robin.or_else(|| after(&word, "rr"));
            rest = rest[end..].strip_prefix('-').unwrap_or(&rest[end..]);
        }
    }
    name
}

/// For an order in which 10 comes after 2.
fn natural(name: &str) -> Vec<(u64, String)> {
    let mut out = vec![(0_u64, String::new())];
    for c in name.to_lowercase().chars() {
        let last = out.len() - 1;
        match c.to_digit(10) {
            Some(digit) if out[last].1.is_empty() && last > 0 => {
                out[last].0 = out[last].0.saturating_mul(10).saturating_add(digit.into());
            }
            Some(digit) => out.push((digit.into(), String::new())),
            None => out[last].1.push(c),
        }
    }
    out
}

/// The names of the WAV files in a folder, in order.
fn wav_files(folder: &Path, report: &mut LoadReport) -> Result<Vec<String>, LoadError> {
    let io = |e| LoadError::Io(folder.to_path_buf(), e);
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(io)? {
        let path = entry.map_err(io)?.path();
        let kind = path.extension().and_then(OsStr::to_str);
        if !kind.is_some_and(|x| x.eq_ignore_ascii_case("wav")) {
            continue;
        }
        match path.file_name().and_then(OsStr::to_str) {
            // Files that macOS puts next to others on foreign disks.
            Some(name) if name.starts_with("._") => {}
            Some(name) => files.push(name.to_string()),
            None => report.problem(format!("{}: unreadable name", path.display())),
        }
        if files.len() > MOST_FILES {
            return Err(LoadError::Refused(format!(
                "{} holds more than {MOST_FILES} WAV files",
                folder.display()
            )));
        }
    }
    files.sort_by_cached_key(|name| (natural(name), name.clone()));
    Ok(files)
}

/// Listens to the louder side of a file.
fn heard(folder: &Path, file: &str) -> Option<f64> {
    let path = resolve(folder, folder, file).ok()?;
    let info = read_sample_info(&path).ok()?;
    let frames = info.frames.min(LISTEN_SECS * u64::from(info.rate_hz));
    let audio = info.read_from(&path, 0, frames as usize).ok()?;
    let side = |c: usize| -> Vec<f32> {
        audio
            .iter()
            .skip(c)
            .step_by(info.channels)
            .copied()
            .collect()
    };
    let power = |x: &[f32]| x.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>();
    let loudest = (0..info.channels)
        .map(side)
        .max_by(|a, b| power(a).total_cmp(&power(b)))?;
    root_pitch(&loudest, info.rate_hz)
}

/// Lays a folder out over the keys.
pub(crate) fn map(
    folder: &Path,
    mapping: Mapping,
    report: &mut LoadReport,
) -> Result<Vec<RegionSpec>, LoadError> {
    let files = wav_files(folder, report)?;
    if files.is_empty() {
        return Err(LoadError::Refused(format!(
            "{} holds no WAV files",
            folder.display()
        )));
    }
    let names: Vec<Name> = files
        .iter()
        .map(|f| parse_name(f.rsplit_once('.').map_or(f, |(stem, _)| stem)))
        .collect();
    let mut notes: Vec<i32> = names.iter().filter_map(|n| n.note).collect();
    let named = notes.len();
    notes.sort_unstable();
    notes.dedup();
    let mostly_named = 2 * named > files.len() && (notes.len() > 1 || files.len() == 1);

    if mapping == Mapping::Pads || (mapping == Mapping::Auto && !mostly_named && named > 0) {
        return Ok(pads(&files, report));
    }
    if !mostly_named {
        let root = |(file, name): (&String, &Name)| match name.note {
            Some(note) => Some(f64::from(note)),
            None => heard(folder, file),
        };
        let listed = files.iter().zip(&names);
        if mapping == Mapping::Keys {
            let roots: Vec<Option<f64>> = listed.map(root).collect();
            return Ok(keys(&files, &names, &roots, report));
        }
        // Stops at the first file without a pitch.
        let Some(roots) = listed.map(root).collect::<Option<Vec<f64>>>() else {
            return Ok(pads(&files, report));
        };
        if roots.iter().all(|r| (r - roots[0]).abs() < 0.5) {
            return Ok(pads(&files, report));
        }
        let roots: Vec<Option<f64>> = roots.into_iter().map(Some).collect();
        return Ok(keys(&files, &names, &roots, report));
    }

    // Some call middle C "C3" and some "C5"; the samples know better.
    let compared: Vec<i32> = files
        .iter()
        .zip(&names)
        .filter_map(|(file, name)| Some((file, name.note?)))
        .step_by(named.div_ceil(COMPARED))
        .filter_map(|(file, note)| {
            let away = heard(folder, file)? - f64::from(note);
            Some((away / 12.0).round() as i32).filter(|o| (away - f64::from(12 * o)).abs() < 1.0)
        })
        .collect();
    let octave = [-1, 1].into_iter().find(|octave| {
        let agree = compared.iter().filter(|o| *o == octave).count();
        agree >= 2 && 3 * agree >= 2 * compared.len()
    });
    if let Some(octave) = octave {
        report.problem(format!(
            "middle C is called C{} in these names, going by how the samples sound",
            4 - octave
        ));
    }
    let shift = 12 * octave.unwrap_or(0);
    let roots: Vec<Option<f64>> = names
        .iter()
        .map(|n| n.note.map(|note| f64::from(note + shift)))
        .collect();
    Ok(keys(&files, &names, &roots, report))
}

fn pads(files: &[String], report: &mut LoadReport) -> Vec<RegionSpec> {
    if FIRST_PAD as usize + files.len() > 128 {
        report.problem(format!(
            "{} files, and keys for only {}",
            files.len(),
            128 - FIRST_PAD
        ));
    }
    files
        .iter()
        .zip(FIRST_PAD..128)
        .map(|(file, key)| RegionSpec {
            sample: Some(file.as_str().into()),
            keys: [key, key],
            center: Center::Key(key),
            loop_mode: Some(LoopMode::OneShot),
            ..RegionSpec::default()
        })
        .collect()
}

/// Files with the same root are layers from soft to loud if their names tell,
/// and otherwise take turns.
fn keys(
    files: &[String],
    names: &[Name],
    roots: &[Option<f64>],
    report: &mut LoadReport,
) -> Vec<RegionSpec> {
    /// By how loud they were played, the files and how far each is out of
    /// tune, in cents.
    type Layers<'a> = BTreeMap<Option<u32>, Vec<(Option<u32>, &'a str, f64)>>;
    let mut by_root: BTreeMap<i32, Layers> = BTreeMap::new();
    for ((file, name), root) in files.iter().zip(names).zip(roots) {
        let Some(root) = root.filter(|r| (-0.5..127.5).contains(r)) else {
            report.problem(format!("{file}: no note in its name, and none to hear"));
            continue;
        };
        let near = root.round();
        let layers = by_root.entry(near as i32).or_default();
        let layer = layers.entry(name.layer).or_default();
        layer.push((name.round_robin, file, 100.0 * (root - near)));
    }

    let all: Vec<i32> = by_root.keys().copied().collect();
    let mut regions = Vec::new();
    for (i, (&root, layers)) in by_root.iter().enumerate() {
        let low = i
            .checked_sub(1)
            .map_or(0, |b| (all[b] + root).div_euclid(2) + 1);
        let high = all
            .get(i + 1)
            .map_or(127, |next| (root + next).div_euclid(2));
        let count = layers.len();
        for (at, files) in layers.values().enumerate() {
            let mut files = files.clone();
            // Stable, so without numbers they stay in the order of their names.
            files.sort_by_key(|f| f.0);
            for (turn, (_, file, sharp)) in files.iter().enumerate() {
                let mut region = RegionSpec {
                    sample: Some((*file).into()),
                    keys: [low, high],
                    velocities: [
                        (128 * at / count) as u8,
                        (128 * (at + 1) / count).saturating_sub(1).min(127) as u8,
                    ],
                    seq_length: files.len() as u32,
                    seq_position: turn as u32 + 1,
                    center: Center::Key(root),
                    tune: -*sharp as f32,
                    ..RegionSpec::default()
                };
                region.envelope.release = KEYS_RELEASE_SECS;
                regions.push(region);
            }
        }
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_tell_notes_layers_and_turns() {
        let of = |note, layer, round_robin| Name {
            note,
            layer,
            round_robin,
        };
        for (stem, expected) in [
            ("Piano_C#4_v3_rr2", of(Some(61), Some(3), Some(2))),
            ("A0v12", of(Some(21), Some(12), None)),
            ("060-C4-mf", of(Some(60), Some(4), None)),
            ("bass Eb1 pp", of(Some(27), Some(1), None)),
            ("low C-1", of(Some(0), None, None)),
            ("Cello-Bb-1-ff", of(Some(-2 + 12), Some(6), None)),
            ("Kick 01", of(None, None, None)),
            ("Take1 D44", of(None, None, None)),
            ("ébène", of(None, None, None)),
        ] {
            assert_eq!(parse_name(stem), expected, "{stem}");
        }
    }

    #[test]
    fn ten_comes_after_two() {
        let mut names = ["Kick 10", "Kick 2", "kick 1", "Hat"];
        names.sort_by_key(|n| natural(n));
        assert_eq!(names, ["Hat", "kick 1", "Kick 2", "Kick 10"]);
    }
}
