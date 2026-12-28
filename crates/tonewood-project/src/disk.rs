//! Filesystem steps: durable writes, symlink checks and the hook tests use to
//! fail or observe each step.
//!
//! `File::sync_all` and `sync_data` issue `F_FULLFSYNC` on macOS, so a synced
//! file is on the platter or flash, not only in the drive's cache.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::{Context, ProjectError};

/// A filesystem action about to happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    JournalWrite,
    JournalSync,
    HistoryWrite,
    HistoryRename,
    ProjectWrite,
    ProjectRename,
    BundleSync,
    /// The empty journal that replaces the old one.
    JournalWriteNew,
    JournalRename,
    AudioLink,
    AudioCopy,
    AudioPublish,
    AudioSync,
    SourceRemove,
}

/// Test hook: an error it returns is reported as that step failing.
pub type Hook = Arc<dyn Fn(Step) -> io::Result<()> + Send + Sync>;

#[derive(Clone, Default)]
pub(crate) struct Disk {
    pub hook: Option<Hook>,
}

impl Disk {
    pub fn step(&self, step: Step) -> io::Result<()> {
        self.hook.as_ref().map_or(Ok(()), |hook| hook(step))
    }

    /// Writes and syncs `bytes` to a new file beside `path`, which
    /// [`Self::commit`] then renames over it.
    pub fn stage(&self, path: &Path, bytes: &[u8], write: Step) -> io::Result<Staged> {
        let temp = temp_path(path);
        remove_if_present(&temp)?;
        self.step(write)?;
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        let mut staged = Staged {
            temp,
            path: path.to_path_buf(),
            file,
        };
        staged.file.write_all(bytes)?;
        staged.file.sync_all()?;
        Ok(staged)
    }

    /// Renames a staged file into place and returns it, positioned at its end.
    pub fn commit(&self, staged: Staged, rename: Step) -> io::Result<File> {
        self.step(rename)?;
        fs::rename(&staged.temp, &staged.path)?;
        staged.file.try_clone()
    }
}

/// A new file not yet in place. Dropping it removes what was not committed.
pub(crate) struct Staged {
    temp: PathBuf,
    path: PathBuf,
    file: File,
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Gone already if it was renamed.
        let _ = fs::remove_file(&self.temp);
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}

pub(crate) fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Makes renames and new files in `dir` durable. Some filesystems cannot sync
/// a directory; that is not treated as a failure.
pub(crate) fn sync_dir(dir: &Path) -> io::Result<()> {
    let dir = File::open(dir)?;
    match dir.sync_all() {
        // EINVAL, ENOTTY, and ENOTSUP / EOPNOTSUPP on macOS and Linux.
        Err(e)
            if e.kind() == io::ErrorKind::InvalidInput
                || e.kind() == io::ErrorKind::Unsupported
                || matches!(e.raw_os_error(), Some(25 | 45 | 95 | 102)) =>
        {
            Ok(())
        }
        other => other,
    }
}

/// True if `path` is a regular file, false if absent. Anything else, such as a
/// symlink out of the bundle or a pipe that would block, is refused.
pub(crate) fn is_file(path: &Path) -> Result<bool, ProjectError> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(true),
        Ok(_) => Err(ProjectError::NotABundle(format!(
            "{} is not an ordinary file",
            path.display()
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).context(|| format!("examine {}", path.display())),
    }
}

/// As [`is_file`], for a folder.
pub(crate) fn is_dir(path: &Path) -> Result<bool, ProjectError> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => Ok(true),
        Ok(_) => Err(ProjectError::NotABundle(format!(
            "{} is not an ordinary folder",
            path.display()
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).context(|| format!("examine {}", path.display())),
    }
}

/// Keeps a copy of a file that is about to be replaced, under a name that does
/// not exist yet. Never removes or overwrites anything.
pub(crate) fn set_aside(path: &Path) -> io::Result<PathBuf> {
    for n in 1..10_000 {
        let mut name = path.as_os_str().to_os_string();
        name.push(format!(".damaged-{n}"));
        let aside = PathBuf::from(name);
        match fs::hard_link(path, &aside) {
            Ok(()) => return Ok(aside),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            // No hard links here: copy instead.
            Err(_) => {
                let mut to = match OpenOptions::new().write(true).create_new(true).open(&aside) {
                    Ok(f) => f,
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e),
                };
                io::copy(&mut File::open(path)?, &mut to)?;
                to.sync_all()?;
                return Ok(aside);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many damaged copies",
    ))
}
