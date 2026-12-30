//! The open file limit. macOS starts processes with a limit of 256, so
//! applications raise the soft limit at start-up. Streaming stays under 256 by
//! itself (see [`crate::streaming`]); this leaves room for everything else.
//! Also what the disk threads need to close a file and open it again later.

use std::fs::Metadata;
use std::io;
use std::time::SystemTime;

/// Tells a file from another under the same name, or from itself rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdentity {
    length: u64,
    modified: Option<SystemTime>,
    /// Device and inode.
    node: Option<(u64, u64)>,
}

impl FileIdentity {
    pub fn of(m: &Metadata) -> Self {
        #[cfg(unix)]
        let node = {
            use std::os::unix::fs::MetadataExt;
            Some((m.dev(), m.ino()))
        };
        #[cfg(not(unix))]
        let node = None;
        Self {
            length: m.len(),
            modified: m.modified().ok(),
            node,
        }
    }
}

/// `EMFILE` or `ENFILE`, which have these numbers on macOS and Linux.
pub fn out_of_descriptors(e: &io::Error) -> bool {
    cfg!(unix) && matches!(e.raw_os_error(), Some(23 | 24))
}

/// macOS refuses soft limits above this unless the kernel allows more.
#[cfg(any(unix, test))]
const MACOS_OPEN_MAX: u64 = 10_240;

/// Raises the soft `RLIMIT_NOFILE` towards the hard limit and returns the soft
/// limit now in force. Never lowers it. A failure is safe to report as a
/// warning. Does nothing on platforms without the limit.
#[cfg(unix)]
pub fn raise_open_file_limit() -> io::Result<u64> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid out pointer.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let soft = limit.rlim_cur;
    let mut failure = None;
    for target in candidates(soft, limit.rlim_max, per_process_maximum()) {
        limit.rlim_cur = target as libc::rlim_t;
        // SAFETY: `limit` is a valid limit no higher than the hard one.
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } == 0 {
            return Ok(target);
        }
        failure = Some(io::Error::last_os_error());
    }
    match failure {
        Some(e) => Err(e),
        None => Ok(soft),
    }
}

#[cfg(not(unix))]
pub fn raise_open_file_limit() -> io::Result<u64> {
    Ok(u64::MAX)
}

/// `kern.maxfilesperproc` on macOS.
#[cfg(target_os = "macos")]
fn per_process_maximum() -> Option<u64> {
    let mut value: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: a NUL-terminated name and an out buffer of the stated size.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            (&mut value as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0).then(|| u64::try_from(value).ok()).flatten()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn per_process_maximum() -> Option<u64> {
    None
}

/// Soft limits to try, best first, all above `soft` and none above `hard`.
#[cfg(any(unix, test))]
fn candidates(soft: u64, hard: u64, per_process: Option<u64>) -> Vec<u64> {
    let mut list = vec![hard.min(per_process.unwrap_or(hard))];
    list.push(hard.min(MACOS_OPEN_MAX));
    list.retain(|&t| t > soft);
    list.dedup();
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_respect_the_hard_limit_and_macos_maxima() {
        let infinity = u64::MAX;
        assert_eq!(candidates(256, infinity, Some(61_440)), [61_440, 10_240]);
        assert_eq!(candidates(256, infinity, None), [infinity, 10_240]);
        assert_eq!(candidates(256, 4_096, Some(61_440)), [4_096]);
        assert_eq!(candidates(20_000, infinity, Some(61_440)), [61_440]);
        assert!(candidates(4_096, 4_096, None).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn raising_never_lowers_and_is_repeatable() {
        let first = raise_open_file_limit().expect("raise");
        assert!(first >= 256);
        assert_eq!(raise_open_file_limit().expect("again"), first);
    }
}
