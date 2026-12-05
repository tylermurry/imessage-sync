//! Single-instance process lock (`flock` on an empty lock file).

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Held for the lifetime of the process (or of a single command); released
/// automatically by the kernel when the file is closed or the process exits.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

#[derive(Debug)]
pub enum LockError {
    AlreadyRunning,
    Io(io::Error),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::AlreadyRunning => write!(
                f,
                "another imessage-sync process is already running (for example the LaunchAgent). Stop it with uninstall.sh, or wait for it to finish, then retry."
            ),
            LockError::Io(e) => write!(f, "cannot create the instance lock: {e}"),
        }
    }
}

pub fn acquire(path: &Path) -> Result<InstanceLock, LockError> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(LockError::Io)?;
    // SAFETY: the descriptor is valid for the lifetime of `file`.
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            return Err(LockError::AlreadyRunning);
        }
        return Err(LockError::Io(e));
    }
    Ok(InstanceLock { _file: file })
}
