//! Loading an instrument: from an SFZ file or a folder of WAV files to regions
//! that are ready to play, with the start of every sample in memory.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use tonewood_kernel::open_files::FileIdentity;

use crate::folder::{self, Mapping};
use crate::region::{Center, LoopMode, RegionSpec, Trigger};
use crate::sample_file::{read_sample_info, SampleInfo};
use crate::sfz;

const LONGEST_SFZ: u64 = 16 << 20;
/// A shorter loop is a mistake, and would cost the disk a read for each turn.
const SHORTEST_LOOP: u64 = 16;
/// A sample's start is never cut below this, some 20 ms if it plays an octave
/// up.
const LEAST_PRELOAD: usize = 2_048;
/// `offset_random` moves the start within what is in memory.
const MOST_RANDOM_OFFSET: u64 = 65_536;
/// A sample played so slowly that it takes longer is cut off there.
const LONGEST_RING_SECS: f64 = 120.0;
const MOST_PROBLEMS: usize = 50;
const MOST_IGNORED: usize = 200;

/// Why there is no instrument.
#[derive(Debug)]
pub enum LoadError {
    Io(PathBuf, io::Error),
    /// The file is broken, or asks for something it may not have.
    Refused(String),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(path, e) => write!(f, "{}: {e}", path.display()),
            Self::Refused(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for LoadError {}

/// How to load an instrument.
#[derive(Debug, Clone)]
pub struct LoadOptions {
    /// The folder that every file of the instrument has to be in. By default
    /// the one that holds the SFZ. Some libraries keep their samples next to
    /// that folder, and need the one above it.
    pub root: Option<PathBuf>,
    /// Frames of each sample to keep in memory.
    pub preload_frames: usize,
    /// All of them together take no more than this: with many samples, each
    /// gets less.
    pub max_preload_bytes: u64,
    /// For folders without an SFZ.
    pub mapping: Mapping,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            root: None,
            preload_frames: 8_192,
            max_preload_bytes: 512 << 20,
            mapping: Mapping::Auto,
        }
    }
}

/// What became of an instrument's files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoadReport {
    /// Opcodes and headers that do nothing here, and how often each occurs.
    pub ignored: BTreeMap<String, usize>,
    /// The first of the things that are wrong, such as missing samples.
    pub problems: Vec<String>,
    pub problem_count: usize,
    pub regions: usize,
    pub samples: usize,
    /// How long all the samples are, decoded.
    pub sample_bytes: u64,
    /// How much of them is in memory.
    pub preload_bytes: u64,
}

impl LoadReport {
    pub(crate) fn problem(&mut self, what: String) {
        self.problem_count += 1;
        if self.problems.len() < MOST_PROBLEMS {
            self.problems.push(what);
        }
    }

    pub(crate) fn ignored(&mut self, name: &str) {
        if let Some(count) = self.ignored.get_mut(name) {
            *count += 1;
        } else if self.ignored.len() < MOST_IGNORED {
            self.ignored.insert(name.to_string(), 1);
        }
    }
}

/// Reads a text that may be in UTF-8 or, as from older programs, Latin-1.
pub(crate) fn read_text(path: &Path) -> Result<String, LoadError> {
    let io = |e| LoadError::Io(path.to_path_buf(), e);
    let mut bytes = Vec::new();
    let file = File::open(path).map_err(io)?;
    file.take(LONGEST_SFZ + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > LONGEST_SFZ {
        return Err(LoadError::Refused(format!(
            "{} is longer than {} MB",
            path.display(),
            LONGEST_SFZ >> 20
        )));
    }
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => e.as_bytes().iter().map(|&b| char::from(b)).collect(),
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// The file `name` relative to `folder`, if it is inside `root`. Both are
/// canonical. Links are followed first, so they lead nowhere else either.
pub(crate) fn resolve(root: &Path, folder: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.replace('\\', "/");
    let bytes = name.as_bytes();
    if bytes.first() == Some(&b'/') || bytes.get(1) == Some(&b':') || bytes.contains(&0) {
        return Err("only paths relative to the instrument are allowed".to_string());
    }
    let outside = || format!("it is outside {}", root.display());
    let mut path = folder.to_path_buf();
    for part in Path::new(&name).components() {
        match part {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                path.pop();
            }
            _ => return Err(outside()),
        }
    }
    if !path.starts_with(root) {
        return Err(outside());
    }
    let path = path.canonicalize().map_err(|e| e.to_string())?;
    if !path.starts_with(root) {
        return Err(outside());
    }
    // Opening a pipe would wait forever.
    if !path.is_file() {
        return Err("it is not a file".to_string());
    }
    Ok(path)
}

/// A sample on the disk.
pub(crate) struct Sample {
    pub path: PathBuf,
    pub info: SampleInfo,
    pub identity: FileIdentity,
}

/// A stretch of a sample in memory, interleaved.
pub(crate) struct Head {
    pub sample: usize,
    pub start: u64,
    pub audio: Box<[f32]>,
}

/// The part of a sample that a region plays, in frames; ends are the first
/// frame that is no longer included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Audio {
    pub sample: usize,
    pub head: usize,
    pub start: u64,
    pub end: u64,
    /// The first frame that is not in memory. At most `end`.
    pub head_end: u64,
    pub loop_points: Option<(u64, u64)>,
}

pub(crate) struct Region {
    pub spec: RegionSpec,
    /// `None` for a region that is silent, but still chokes others.
    pub audio: Option<Audio>,
    /// The note at which the sample plays at its own speed.
    pub center: f64,
    pub loop_mode: LoopMode,
}

/// Which regions to look at for each key.
struct KeyIndex {
    starts: Vec<u32>,
    regions: Vec<u32>,
}

impl KeyIndex {
    fn new(regions: &[Region], belongs: impl Fn(&RegionSpec) -> bool) -> Self {
        let mut index = Self {
            starts: vec![0],
            regions: Vec::new(),
        };
        for key in 0..128 {
            let here = regions.iter().zip(0..).filter(|(r, _)| {
                let [low, high] = r.spec.keys;
                (low..=high).contains(&key) && belongs(&r.spec)
            });
            index.regions.extend(here.map(|(_, i)| i));
            index.starts.push(index.regions.len() as u32);
        }
        index
    }

    fn at(&self, key: u8) -> &[u32] {
        let key = usize::from(key.min(127));
        &self.regions[self.starts[key] as usize..self.starts[key + 1] as usize]
    }
}

/// An instrument, ready to play. Read only, so any number of samplers can
/// share one.
pub struct Instrument {
    pub(crate) regions: Vec<Region>,
    pub(crate) samples: Vec<Sample>,
    pub(crate) heads: Vec<Head>,
    pub(crate) controllers: [u8; 128],
    pub(crate) sw_default: Option<u8>,
    /// The keys that switch between regions.
    pub(crate) switches: [bool; 128],
    on_press: KeyIndex,
    on_release: KeyIndex,
    pub(crate) on_controller: Vec<u32>,
    report: LoadReport,
}

/// Where each sample that was asked for is in the list, or what is wrong with
/// it.
type Files = HashMap<String, Result<usize, String>>;

impl Instrument {
    /// Loads an SFZ file, or a folder of WAV files. Not for the audio thread.
    pub fn load(path: impl AsRef<Path>, options: &LoadOptions) -> Result<Self, LoadError> {
        let path = path.as_ref();
        let canonical = |p: &Path| {
            p.canonicalize()
                .map_err(|e| LoadError::Io(p.to_path_buf(), e))
        };
        let file = canonical(path)?;
        let is_folder = file.is_dir();
        if !is_folder && !file.is_file() {
            return Err(LoadError::Refused(format!(
                "{} is neither a file nor a folder",
                path.display()
            )));
        }
        let folder = match file.parent() {
            Some(parent) if !is_folder => parent.to_path_buf(),
            _ => file.clone(),
        };
        let root = match &options.root {
            Some(root) => canonical(root)?,
            None => folder.clone(),
        };
        if !folder.starts_with(&root) {
            return Err(LoadError::Refused(format!(
                "{} is outside {}",
                path.display(),
                root.display()
            )));
        }

        let mut report = LoadReport::default();
        let (specs, controllers) = if is_folder {
            let regions = folder::map(&folder, options.mapping, &mut report)?;
            (regions, sfz::resting_controllers())
        } else {
            let parsed = sfz::parse(&file, &folder, &root, &mut report)?;
            (parsed.regions, parsed.controllers)
        };
        Self::build(specs, controllers, &folder, &root, options, report)
    }

    pub fn report(&self) -> &LoadReport {
        &self.report
    }

    /// Everything the instrument keeps in memory.
    pub fn resident_bytes(&self) -> u64 {
        let regions = self.regions.len() * std::mem::size_of::<Region>();
        let samples = self.samples.len() * std::mem::size_of::<Sample>();
        let index = 4 * (self.on_press.regions.len() + self.on_release.regions.len());
        self.report.preload_bytes + (regions + samples + index) as u64
    }

    /// How many seconds it sounds at most, at any rate, once all is let go, if
    /// only these `keys` were played.
    pub fn longest_ring_secs(&self, keys: impl Fn(u8) -> bool) -> f64 {
        let rings = self.regions.iter().filter_map(|region| {
            let (spec, audio) = (&region.spec, region.audio?);
            let [low, high] = spec.keys;
            // What a controller sets off plays at its own pitch.
            let own = !spec.cc_triggers.is_empty();
            let mut played = (0..=127_u8)
                .filter(|&k| keys(k) && (low..=high).contains(&i32::from(k)))
                .map(f64::from)
                .chain(own.then_some(region.center));
            let first = played.next()?;
            // The slowest is one of the two ends.
            let ends = [first, played.last().unwrap_or(first)];
            let track = f64::from(spec.keytrack);
            let cents = ends.map(|key| track * (key - region.center));
            let moved: f64 = spec.tune_cc.iter().map(|c| f64::from(c.amount.abs())).sum();
            let cents = cents[0].min(cents[1])
                + f64::from(spec.tune)
                + 100.0 * f64::from(spec.transpose)
                + f64::from(spec.pitch_veltrack).min(0.0)
                - f64::from(spec.pitch_random.abs())
                - moved;
            let rate = f64::from(self.samples[audio.sample].info.rate_hz);
            let whole = (audio.end - audio.start) as f64 / rate / (cents / 1200.0).exp2();
            let held = !own && !matches!(spec.trigger, Trigger::Release | Trigger::ReleaseKey);
            let secs = if held && region.loop_mode != LoopMode::OneShot {
                // It falls by 78 dB in that time, and ends 80 dB down.
                let release = f64::from(spec.envelope.release).max(0.01) * 1.03;
                match audio.loop_points {
                    Some(_) => release,
                    None => release.min(whole),
                }
            } else {
                whole
            };
            Some(secs + f64::from(spec.delay_secs))
        });
        // And what is cut off at the end dies away.
        rings.fold(0.0, f64::max).min(LONGEST_RING_SECS) + 0.05
    }

    pub(crate) fn on_press(&self, key: u8) -> &[u32] {
        self.on_press.at(key)
    }

    pub(crate) fn on_release(&self, key: u8) -> &[u32] {
        self.on_release.at(key)
    }

    fn build(
        specs: Vec<RegionSpec>,
        controllers: [u8; 128],
        folder: &Path,
        root: &Path,
        options: &LoadOptions,
        mut report: LoadReport,
    ) -> Result<Self, LoadError> {
        let mut files = Files::new();
        let mut samples = Vec::new();
        let mut regions = Vec::new();
        for spec in specs {
            if let Some(region) = region(spec, folder, root, &mut files, &mut samples, &mut report)
            {
                regions.push(region);
            }
        }
        if regions.iter().all(|r| r.audio.is_none()) {
            let first = report.problems.first();
            return Err(LoadError::Refused(format!(
                "nothing to play{}",
                first.map(|p| format!(": {p}")).unwrap_or_default()
            )));
        }
        let heads = read_heads(&mut regions, &samples, options)?;

        report.regions = regions.len();
        report.samples = samples.len();
        report.sample_bytes = samples
            .iter()
            .map(|s| 4 * s.info.frames * s.info.channels as u64)
            .sum();
        report.preload_bytes = heads.iter().map(|h| 4 * h.audio.len() as u64).sum();
        let released = |t| matches!(t, Trigger::Release | Trigger::ReleaseKey);
        let on_controller = regions.iter().zip(0..);
        let mut switches = [false; 128];
        for spec in regions.iter().map(|r| &r.spec) {
            let Some(last) = spec.sw_last else { continue };
            let [low, high] = spec.sw_range.unwrap_or([last, last]);
            for key in low.max(0)..=high.min(127) {
                switches[key as usize] = true;
            }
        }
        Ok(Self {
            on_press: KeyIndex::new(&regions, |r| !released(r.trigger)),
            on_release: KeyIndex::new(&regions, |r| released(r.trigger)),
            on_controller: on_controller
                .filter(|(r, _)| !r.spec.cc_triggers.is_empty())
                .map(|(_, i)| i)
                .collect(),
            sw_default: regions
                .iter()
                .find_map(|r| r.spec.sw_default)
                .and_then(|k| u8::try_from(k).ok()),
            switches,
            regions,
            samples,
            heads,
            controllers,
            report,
        })
    }
}

/// Finds a region's sample and works out which part of it plays. `None`, and a
/// line in the report, if it cannot.
fn region(
    spec: RegionSpec,
    folder: &Path,
    root: &Path,
    files: &mut Files,
    samples: &mut Vec<Sample>,
    report: &mut LoadReport,
) -> Option<Region> {
    let name = spec.sample.clone()?;
    if name.starts_with('*') {
        if &*name != "*silence" {
            report.problem(format!("{name}: built-in sounds are not supported"));
            return None;
        }
        return Some(Region {
            center: 60.0,
            audio: None,
            loop_mode: LoopMode::None,
            spec,
        });
    }

    let found = files.entry(name.to_string()).or_insert_with(|| {
        let sample = open(root, folder, &name);
        if let Err(e) = &sample {
            report.problem(format!("{name}: {e}"));
        }
        sample.map(|sample| {
            samples.push(sample);
            samples.len() - 1
        })
    });
    let sample = *found.as_ref().ok()?;
    let info = &samples[sample].info;

    let end = match spec.end {
        Some(last) if last < 0 => 0,
        Some(last) => (last as u64 + 1).min(info.frames),
        None => info.frames,
    };
    let start = spec.offset;
    let silent = end == 0;
    if !silent && start >= end {
        report.problem(format!("{name}: a region starts after its end"));
        return None;
    }
    let loop_mode = spec.loop_mode.unwrap_or(match info.loop_points {
        Some(_) => LoopMode::Continuous,
        None => LoopMode::None,
    });
    // What plays when a note ends, or a pedal moves, is never told to end.
    let held = !matches!(spec.trigger, Trigger::Release | Trigger::ReleaseKey)
        && spec.cc_triggers.is_empty();
    let mut loop_points = None;
    if held && matches!(loop_mode, LoopMode::Continuous | LoopMode::Sustain) {
        let (first, last) = info.loop_points.unwrap_or((0, end.saturating_sub(1)));
        let first = spec.loop_start.unwrap_or(first).max(start);
        let last = spec.loop_end.unwrap_or(last).min(end.saturating_sub(1));
        if last >= first && last - first + 1 >= SHORTEST_LOOP {
            loop_points = Some((first, last + 1));
        } else {
            report.problem(format!("{name}: a loop from {first} to {last} is ignored"));
        }
    }
    let center = match spec.center {
        Center::Key(key) => f64::from(key),
        Center::Sample => info.root.unwrap_or(60.0),
    };
    Some(Region {
        audio: (!silent).then_some(Audio {
            sample,
            head: 0,
            start,
            end,
            head_end: 0,
            loop_points,
        }),
        center,
        loop_mode,
        spec,
    })
}

fn open(root: &Path, folder: &Path, name: &str) -> Result<Sample, String> {
    let path = resolve(root, folder, name)?;
    let info = read_sample_info(&path).map_err(|e| e.to_string())?;
    let metadata = path.metadata().map_err(|e| e.to_string())?;
    Ok(Sample {
        identity: FileIdentity::of(&metadata),
        path,
        info,
    })
}

/// Reads the start of what each region plays, as much of it as there is room
/// for. Regions that start at the same frame of a sample share it.
fn read_heads(
    regions: &mut [Region],
    samples: &[Sample],
    options: &LoadOptions,
) -> Result<Vec<Head>, LoadError> {
    /// A stretch to read: how much more than the usual, and at most.
    struct Wanted {
        sample: usize,
        start: u64,
        more: u64,
        most: u64,
    }
    let mut wanted: Vec<Wanted> = Vec::new();
    let mut known = HashMap::new();
    for region in regions.iter_mut() {
        let Some(audio) = &mut region.audio else {
            continue;
        };
        let random = &mut region.spec.offset_random;
        *random = (*random)
            .min(MOST_RANDOM_OFFSET)
            .min(audio.end - audio.start - 1);
        audio.head = *known.entry((audio.sample, audio.start)).or_insert_with(|| {
            wanted.push(Wanted {
                sample: audio.sample,
                start: audio.start,
                more: 0,
                most: 0,
            });
            wanted.len() - 1
        });
        let head = &mut wanted[audio.head];
        head.more = head.more.max(*random);
        head.most = head.most.max(audio.end - audio.start);
    }

    let frames = |w: &Wanted, preload: usize| (preload as u64 + w.more).min(w.most);
    let bytes = |preload| -> u64 {
        wanted
            .iter()
            .map(|w| 4 * samples[w.sample].info.channels as u64 * frames(w, preload))
            .sum()
    };
    let mut preload = options.preload_frames.max(LEAST_PRELOAD);
    while bytes(preload) > options.max_preload_bytes {
        if preload == LEAST_PRELOAD {
            return Err(LoadError::Refused(format!(
                "{} samples need {} MB of memory even with the least of each, {} MB are allowed",
                samples.len(),
                bytes(preload) >> 20,
                options.max_preload_bytes >> 20
            )));
        }
        preload = (preload * 3 / 4).max(LEAST_PRELOAD);
    }

    let heads = wanted
        .iter()
        .map(|w| {
            let Sample { path, info, .. } = &samples[w.sample];
            let audio = info
                .read_from(path, w.start, frames(w, preload) as usize)
                .map_err(|e| LoadError::Io(path.clone(), e))?;
            Ok(Head {
                sample: w.sample,
                start: w.start,
                audio: audio.into(),
            })
        })
        .collect::<Result<Vec<_>, LoadError>>()?;
    for audio in regions.iter_mut().filter_map(|r| r.audio.as_mut()) {
        let frames = frames(&wanted[audio.head], preload);
        audio.head_end = (audio.start + frames).min(audio.end);
    }
    Ok(heads)
}
