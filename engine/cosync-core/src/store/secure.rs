//! Reading and writing files that hold secrets.
//!
//! Two properties matter here:
//!
//! * the file must never be readable by other users, not even for the short
//!   window between creating it and setting its permissions, and
//! * a crash must never leave a half written key file behind.
//!
//! Both are handled by creating a temporary file in the destination directory
//! with mode `0600`, writing into it, and renaming it over the target. The
//! rename is atomic within a file system.

use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use crate::store::error::{Result, StoreError};

/// Permissions for a file that holds secret material.
pub const SECRET_MODE: u32 = 0o600;

/// Permissions for the data directory.
pub const DIR_MODE: u32 = 0o700;

/// Creates the directory and all its parents, with restrictive permissions.
///
/// # Errors
///
/// Returns an error when the directory cannot be created.
pub fn ensure_dir(path: &Path) -> Result<()> {
    if path.is_dir() {
        return Ok(());
    }

    fs::create_dir_all(path).map_err(|source| StoreError::CreateDirectory {
        path: path.display().to_string(),
        source,
    })?;

    // `create_dir_all` honours the process umask, so the mode is set
    // explicitly afterwards. On Windows the data directory lives under the
    // user's profile and inherits its restricted ACL.
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(DIR_MODE)).map_err(|source| {
        StoreError::Io {
            path: path.display().to_string(),
            source,
        }
    })?;

    Ok(())
}

/// Writes a file that holds secret material.
///
/// # Errors
///
/// Returns an error when the directory or the file cannot be written.
pub fn write_secret(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        ensure_dir(parent)?;
    }

    let temporary = path.with_extension("tmp");

    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);

        #[cfg(unix)]
        options.mode(SECRET_MODE);

        let mut file = options.open(&temporary).map_err(|source| StoreError::Io {
            path: temporary.display().to_string(),
            source,
        })?;

        file.write_all(contents).map_err(|source| StoreError::Io {
            path: temporary.display().to_string(),
            source,
        })?;

        file.sync_all().map_err(|source| StoreError::Io {
            path: temporary.display().to_string(),
            source,
        })?;
    }

    // `rename` replaces the target atomically and keeps the permissions of
    // the file we just wrote.
    fs::rename(&temporary, path).map_err(|source| StoreError::Io {
        path: path.display().to_string(),
        source,
    })
}

/// An exclusive lock on a data file, released when it is dropped.
#[derive(Debug)]
pub struct FileLock {
    #[cfg(any(unix, windows))]
    _file: fs::File,
}

/// Takes an exclusive advisory lock for `path`.
///
/// The lock lives on a sibling `.lock` file, so it also works when the data
/// file does not exist yet. Several processes edit the same stores (the node,
/// the CLI, the menu bar app); without the lock the last writer wins and the
/// other one's change is lost.
///
/// # Errors
///
/// Returns an error when the lock file cannot be opened or locked.
#[cfg(unix)]
#[allow(unsafe_code)] // flock is the only file lock the standard library lacks
pub fn lock(path: &Path) -> Result<FileLock> {
    use std::os::unix::io::AsRawFd;

    if let Some(parent) = path.parent() {
        ensure_dir(parent)?;
    }

    let lock_path = path.with_extension("lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|source| StoreError::Io {
            path: lock_path.display().to_string(),
            source,
        })?;

    // SAFETY: the descriptor belongs to `file`, which the guard keeps open
    // until the lock is released.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if result != 0 {
        return Err(StoreError::Io {
            path: lock_path.display().to_string(),
            source: std::io::Error::last_os_error(),
        });
    }

    Ok(FileLock { _file: file })
}

/// Takes an exclusive lock on Windows.
///
/// The lock file is opened with a share mode of zero, so the next process
/// trying to open it gets a sharing violation until this guard is dropped.
///
/// # Errors
///
/// Returns an error when the lock file cannot be opened or is already locked.
#[cfg(windows)]
pub fn lock(path: &Path) -> Result<FileLock> {
    if let Some(parent) = path.parent() {
        ensure_dir(parent)?;
    }

    let lock_path = path.with_extension("lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(&lock_path)
        .map_err(|source| StoreError::Io {
            path: lock_path.display().to_string(),
            source,
        })?;

    Ok(FileLock { _file: file })
}

/// Takes an exclusive lock, or nothing where the platform has no file lock.
///
/// # Errors
///
/// Never fails on these platforms.
#[cfg(not(any(unix, windows)))]
pub fn lock(_path: &Path) -> Result<FileLock> {
    Ok(FileLock {})
}

/// Reads a file that holds secret material.
///
/// # Errors
///
/// Returns an error when the file cannot be read.
pub fn read_secret(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|source| StoreError::Io {
        path: path.display().to_string(),
        source,
    })
}

/// Whether a path exists and is readable.
///
/// # Errors
///
/// Returns an error when the path cannot be inspected.
pub fn exists(path: &Path) -> Result<bool> {
    match fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(StoreError::Io {
            path: path.display().to_string(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("cosync-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[cfg(unix)]
    #[test]
    fn secrets_are_written_with_restrictive_permissions() {
        let dir = temp_dir("perms");
        let path = dir.join("identity.key");

        write_secret(&path, b"a secret").expect("writes");

        let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, SECRET_MODE, "the file must not be readable by others");

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn the_file_lock_is_exclusive_on_windows() {
        let dir = temp_dir("lock");
        let path = dir.join("trust.store");

        let first = lock(&path).expect("first lock");
        assert!(lock(&path).is_err(), "a second lock must be refused");
        drop(first);

        // Once the guard is gone the lock can be taken again.
        let _second = lock(&path).expect("lock is released on drop");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn secrets_round_trip() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("identity.key");

        write_secret(&path, b"a secret").expect("writes");
        assert_eq!(read_secret(&path).expect("reads"), b"a secret");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writing_replaces_the_previous_contents() {
        let dir = temp_dir("replace");
        let path = dir.join("identity.key");

        write_secret(&path, b"first").expect("writes");
        write_secret(&path, b"second").expect("writes again");

        assert_eq!(read_secret(&path).expect("reads"), b"second");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_temporary_file_does_not_survive() {
        let dir = temp_dir("temporary");
        let path = dir.join("identity.key");

        write_secret(&path, b"a secret").expect("writes");

        assert!(!path.with_extension("tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_files_are_reported_as_missing() {
        let dir = temp_dir("missing");
        assert!(!exists(&dir.join("nope")).expect("checks"));
        let _ = fs::remove_dir_all(&dir);
    }
}
