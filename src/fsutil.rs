//! Durable, atomic file operations.
//!
//! Exported Markdown is written to a temporary file *inside* the output
//! directory (never `/tmp`), flushed with `sync_all`, then atomically renamed
//! to its final `.md` name without overwriting any existing file. Temporary
//! names never end in `.md`, so a crash can never expose a partial batch.

use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Prefix of every temporary file this application creates.
pub const TEMP_PREFIX: &str = ".imessage-sync-tmp-";

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    s
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// Random RFC 4122 version-4 UUID from the kernel CSPRNG.
pub fn random_uuid_v4() -> io::Result<String> {
    let mut b = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut b)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex(&b);
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    ))
}

/// fsync a directory so a rename inside it is durable. Errors are ignored
/// because not every filesystem supports directory fsync.
pub fn sync_dir(dir: &Path) {
    if let Ok(f) = File::open(dir) {
        let _ = f.sync_all();
    }
}

/// Create a private (`0700`) directory if it does not exist. Existing
/// directories keep their permissions.
pub fn create_private_dir_all(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// Write `contents` to a new `0600` temporary file in `dir` and fsync it.
pub fn write_temp(dir: &Path, contents: &[u8]) -> io::Result<PathBuf> {
    let path = dir.join(format!("{TEMP_PREFIX}{}", random_uuid_v4()?));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    let res = f.write_all(contents).and_then(|_| f.sync_all());
    if let Err(e) = res {
        drop(f);
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

/// Atomically move `temp` to `final_path`, failing (and removing `temp`) if
/// `final_path` already exists. The containing directory is fsynced.
pub fn publish_no_overwrite(temp: &Path, final_path: &Path) -> io::Result<()> {
    if let Err(e) = rename_exclusive(temp, final_path) {
        let _ = fs::remove_file(temp);
        return Err(e);
    }
    if let Some(parent) = final_path.parent() {
        sync_dir(parent);
    }
    Ok(())
}

/// Write `contents` as a new final file `dir/name` (temp + fsync + exclusive
/// rename + directory fsync).
pub fn publish_file(dir: &Path, name: &str, contents: &[u8]) -> io::Result<PathBuf> {
    let temp = write_temp(dir, contents)?;
    let final_path = dir.join(name);
    publish_no_overwrite(&temp, &final_path)?;
    Ok(final_path)
}

/// Atomically replace `path` (used for `state.json`). The temporary file is
/// created in the same directory with `0600` permissions.
pub fn replace_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    let temp = write_temp(dir, contents)?;
    if let Err(e) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(e);
    }
    sync_dir(dir);
    Ok(())
}

/// Remove leftover temporary files from an interrupted run. Only files with
/// this application's temporary prefix are touched. Returns the count removed.
pub fn cleanup_stale_temps(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_temp = name.to_str().is_some_and(|n| n.starts_with(TEMP_PREFIX));
        let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
        if is_temp && is_file && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(target_vendor = "apple")]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let f = CString::new(from.as_os_str().as_bytes())?;
    let t = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both pointers are valid NUL-terminated strings.
    let rc = unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::ENOTSUP) | Some(libc::EINVAL) => link_fallback(from, to),
        _ => Err(err),
    }
}

#[cfg(not(target_vendor = "apple"))]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    link_fallback(from, to)
}

/// Fallback for filesystems without exclusive rename: `link(2)` fails if the
/// target exists; if hard links are unsupported, check-then-rename (the batch
/// name contains a random UUID, so a collision is not a practical concern).
fn link_fallback(from: &Path, to: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => {
            fs::remove_file(from)?;
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => {
            if fs::symlink_metadata(to).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "destination already exists",
                ));
            }
            fs::rename(from, to)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_shape() {
        let u = random_uuid_v4().unwrap();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert_ne!(u, random_uuid_v4().unwrap());
    }

    #[test]
    fn publish_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        publish_file(dir.path(), "a.md", b"one").unwrap();
        let err = publish_file(dir.path(), "a.md", b"two").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(dir.path().join("a.md")).unwrap(), b"one");
        // the losing temp file was cleaned up
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        let mode = fs::metadata(dir.path().join("a.md"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
