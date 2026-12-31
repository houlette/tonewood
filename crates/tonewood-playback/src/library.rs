//! Sample libraries in memory, each once however many players and parts use it.
//! A library is let go when nothing plays it any more.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use tonewood_dsp::SampleRate;
use tonewood_kernel::open_files::FileIdentity;
use tonewood_sampler::{Instrument, LoadOptions, SampleStreamer, Sampler, SamplerConfig};

/// What the starts of one library's samples may take in memory.
const MOST_PRELOAD_BYTES: u64 = 256 << 20;

/// Where a library is, and the folder its files have to be in.
pub(crate) type Place = (PathBuf, Option<PathBuf>);

/// A library, the same one only if it was loaded once.
#[derive(Clone)]
pub(crate) struct Library(Arc<Instrument>);

impl PartialEq for Library {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for Library {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Library({} regions)", self.0.report().regions)
    }
}

impl Library {
    /// Both halves of a sampler for it, with at most so many files open. Takes
    /// tens of milliseconds, as it makes room for all voices.
    pub fn sampler(&self, rate: SampleRate, files: usize) -> (Sampler, SampleStreamer) {
        let config = SamplerConfig {
            rate,
            max_open_files: files,
            ..SamplerConfig::default()
        };
        Sampler::new(Arc::clone(&self.0), config)
    }

    pub fn ring_secs(&self, keys: impl Fn(u8) -> bool) -> f64 {
        self.0.longest_ring_secs(keys)
    }

    /// How many things are wrong with it, and the first.
    pub fn problems(&self) -> Option<(usize, &str)> {
        let report = self.0.report();
        Some((report.problem_count, report.problems.first()?))
    }
}

type Known = HashMap<Place, (FileIdentity, Weak<Instrument>)>;

fn known() -> MutexGuard<'static, Option<Known>> {
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn identity(path: &Path) -> std::io::Result<FileIdentity> {
    path.metadata().map(|m| FileIdentity::of(&m))
}

/// The library at `place` if it is in memory. Does not wait for one that is
/// being loaded.
pub(crate) fn loaded(place: &Place) -> Option<Library> {
    let now = identity(&place.0).ok()?;
    let known = known();
    let (then, library) = known.as_ref()?.get(place)?;
    (*then == now).then(|| library.upgrade())?.map(Library)
}

/// The library at `place`, read from the disk if need be, which can take
/// seconds. Says why not, in plain words.
pub(crate) fn load(place: &Place) -> Result<Library, String> {
    // One at a time, so that two who want the same one share it.
    static LOADING: Mutex<()> = Mutex::new(());
    let _one = LOADING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(library) = loaded(place) {
        return Ok(library);
    }
    let (path, root) = place;
    let now = identity(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "it is not there".to_string(),
        _ => e.to_string(),
    })?;
    let options = LoadOptions {
        root: root.clone(),
        max_preload_bytes: MOST_PRELOAD_BYTES,
        ..LoadOptions::default()
    };
    let library = Arc::new(Instrument::load(path, &options).map_err(|e| e.to_string())?);
    let mut known = known();
    let known = known.get_or_insert_with(HashMap::new);
    known.retain(|_, (_, library)| library.strong_count() > 0);
    known.insert(place.clone(), (now, Arc::downgrade(&library)));
    Ok(Library(library))
}
