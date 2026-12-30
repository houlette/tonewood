//! One writer per bundle: an advisory `flock` on `.lock`. The kernel drops it
//! when the process ends however it ends, so a crash never leaves a stale lock.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

use crate::disk::is_file;
use crate::error::{Context, ProjectError};

#[derive(Debug)]
pub(crate) struct Lock {
    file: File,
}

impl Drop for Lock {
    /// Unlocks explicitly: a child process being started at this moment holds
    /// a copy of the descriptor until it execs, which would keep the lock.
    fn drop(&mut self) {
        unlock(&self.file);
    }
}

#[cfg(unix)]
mod sys {
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;

    // Same values on macOS and Linux.
    pub const SHARED: i32 = 1;
    pub const EXCLUSIVE: i32 = 2;
    const NON_BLOCKING: i32 = 4;
    pub const UNLOCK: i32 = 8;

    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }

    pub fn lock(file: &File, operation: i32) -> io::Result<()> {
        // SAFETY: `flock` takes an open descriptor, which `file` owns for the
        // duration of the call, and touches no memory.
        if unsafe { flock(file.as_raw_fd(), operation | NON_BLOCKING) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(not(unix))]
mod sys {
    use std::fs::File;
    use std::io;

    pub const SHARED: i32 = 1;
    pub const EXCLUSIVE: i32 = 2;
    pub const UNLOCK: i32 = 8;

    pub fn lock(_file: &File, _operation: i32) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

fn unlock(file: &File) {
    // Closing the file releases it anyway.
    let _ = sys::lock(file, sys::UNLOCK);
}

impl Lock {
    pub fn acquire(bundle: &Path) -> Result<Self, ProjectError> {
        let path = bundle.join(".lock");
        is_file(&path)?;
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .context(|| format!("lock {} for writing", bundle.display()))?;
        match sys::lock(&file, sys::EXCLUSIVE) {
            Ok(()) => Ok(Self { file }),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Err(ProjectError::Locked),
            Err(e) => Err(e).context(|| format!("lock {}", bundle.display())),
        }
    }

    /// Whether some writer holds the bundle, without creating anything.
    pub fn held(bundle: &Path) -> bool {
        let path = bundle.join(".lock");
        matches!(is_file(&path), Ok(true))
            && OpenOptions::new().read(true).open(&path).is_ok_and(|f| {
                // Shared, so two readers do not see each other as writers.
                match sys::lock(&f, sys::SHARED) {
                    // Explicitly, as when a `Lock` is dropped.
                    Ok(()) => {
                        unlock(&f);
                        false
                    }
                    Err(e) => e.kind() == io::ErrorKind::WouldBlock,
                }
            })
    }
}
