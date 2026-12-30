//! The append-only audio pool. Files are only ever added: nothing here
//! overwrites or deletes a recording.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};

use tonewood_dsp::{read_bwf_layout, WavLayout};

use crate::disk::{is_file, remove_if_present, sync_dir, Disk, Step};
use crate::error::{Context, ProjectError};
use crate::model::Song;
use crate::store::AUDIO_DIR;
use crate::validate::audio_name;

pub(crate) fn layout(path: &Path) -> Result<WavLayout, ProjectError> {
    if !is_file(path)? {
        return Err(ProjectError::Invalid(format!(
            "there is no recording at {}",
            path.display()
        )));
    }
    read_bwf_layout(path).map_err(|e| {
        ProjectError::Invalid(format!("{} is not a finished take: {e}", path.display()))
    })
}

/// Takes without a usable file, and files without a take.
pub(crate) fn survey(root: &Path, song: &Song) -> (Vec<String>, Vec<String>) {
    let mut missing: Vec<String> = song
        .takes
        .iter()
        .filter(|t| layout(&root.join(&t.file)).map_or(true, |l| l.frames < t.frames))
        .map(|t| t.file.clone())
        .collect();
    let mut unreferenced: Vec<String> = fs::read_dir(root.join(AUDIO_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .map(|n| format!("{AUDIO_DIR}/{n}"))
        .filter(|f| song.takes.iter().all(|t| t.file != *f))
        .collect();
    unreferenced.sort();
    // Takes may share a file.
    missing.sort();
    missing.dedup();
    (missing, unreferenced)
}

/// A name in `Audio/` that neither a file nor a take uses.
pub(crate) fn free_name(root: &Path, song: &Song, wanted: &str) -> Result<String, ProjectError> {
    let (stem, extension) = wanted.rsplit_once('.').unwrap_or((wanted, "wav"));
    let mut stem: String = stem
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':'))
        .collect();
    stem = stem.trim_start_matches('.').to_string();
    while stem.len() > 200 {
        stem.pop();
    }
    if stem.is_empty() {
        stem = "take".into();
    }
    let extension = if extension.eq_ignore_ascii_case("bwf") {
        "bwf"
    } else {
        "wav"
    };
    // macOS volumes usually ignore case, so compare that way.
    let taken: Vec<String> = fs::read_dir(root.join(AUDIO_DIR))
        .context(|| "list Audio/".to_string())?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_lowercase())
        .chain(
            song.takes
                .iter()
                .filter_map(|t| audio_name(&t.file))
                .map(str::to_lowercase),
        )
        .collect();
    (1..100_000)
        .map(|n| match n {
            1 => format!("{stem}.{extension}"),
            n => format!("{stem}-{n}.{extension}"),
        })
        .find(|name| !taken.contains(&name.to_lowercase()))
        .ok_or_else(|| ProjectError::Invalid("no free file name in Audio/".into()))
}

fn same_contents(a: &Path, b: &Path) -> io::Result<bool> {
    let (a, b) = (File::open(a)?, File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (BufReader::new(a), BufReader::new(b));
    let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

/// Gives `from` the second name `to`, never replacing anything. Filesystems
/// without hard links get a rename, guarded by the caller holding the bundle.
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => fs::remove_file(from),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(_) if fs::symlink_metadata(to).is_err() => fs::rename(from, to),
        Err(e) => Err(e),
    }
}

pub(crate) struct Imported {
    pub file: String,
    /// Set when the source is now a second name for the pooled file and can
    /// be removed once the take is saved.
    pub source: Option<PathBuf>,
}

/// Puts a finished take in the pool: by linking within a volume, otherwise by
/// copying, syncing and comparing.
pub(crate) fn import(
    disk: &Disk,
    root: &Path,
    song: &Song,
    source: &Path,
) -> Result<Imported, ProjectError> {
    let pool = root.join(AUDIO_DIR);
    let file_name = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| ProjectError::Invalid("the take's file name is not text".into()))?;
    let parent = match source.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let in_pool = parent
        .canonicalize()
        .and_then(|p| Ok(p == pool.canonicalize()?))
        .context(|| format!("open {}", parent.display()))?;
    if in_pool {
        let file = format!("{AUDIO_DIR}/{file_name}");
        if song.takes.iter().any(|t| t.file == file) {
            return Err(ProjectError::Invalid(format!("{file} is already a take")));
        }
        // It may never have been synced, if a crash cut its recording short.
        disk.step(Step::AudioSync)
            .and_then(|()| File::open(source)?.sync_all())
            .and_then(|()| sync_dir(&pool))
            .context(|| format!("add {file_name} to the song"))?;
        return Ok(Imported { file, source: None });
    }

    let name = free_name(root, song, file_name)?;
    let target = pool.join(&name);
    let what = || format!("add {file_name} to the song");
    let linked = disk
        .step(Step::AudioLink)
        .and_then(|()| fs::hard_link(source, &target));
    match linked {
        Ok(()) => {
            disk.step(Step::AudioSync)
                .and_then(|()| File::open(&target)?.sync_all())
                .and_then(|()| sync_dir(&pool))
                .context(what)?;
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e).context(what),
        // Another volume, or no hard links.
        Err(_) => {
            let temp = pool.join(format!(".import-{name}.tmp"));
            let copied = (|| {
                remove_if_present(&temp)?;
                disk.step(Step::AudioCopy)?;
                let mut to = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&temp)?;
                io::copy(&mut File::open(source)?, &mut to)?;
                disk.step(Step::AudioSync)?;
                to.sync_all()?;
                if !same_contents(source, &temp)? {
                    return Err(io::Error::other("the copy does not match"));
                }
                disk.step(Step::AudioPublish)?;
                publish(&temp, &target)?;
                sync_dir(&pool)
            })();
            if copied.is_err() {
                let _ = fs::remove_file(&temp);
            }
            copied.context(what)?;
        }
    }
    // A recording inside another song stays there too.
    let foreign = parent.canonicalize().is_ok_and(|p| {
        p.ends_with(AUDIO_DIR)
            && p.parent()
                .and_then(Path::extension)
                .is_some_and(|e| e == "songproj")
    });
    let same_file = !foreign && same_inode(source, &target);
    Ok(Imported {
        file: format!("{AUDIO_DIR}/{name}"),
        source: same_file.then(|| source.to_path_buf()),
    })
}

#[cfg(unix)]
fn same_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_inode(_a: &Path, _b: &Path) -> bool {
    false
}
