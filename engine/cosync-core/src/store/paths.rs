//! Where CoSync keeps its data.
//!
//! The layout follows the platform convention:
//!
//! | Platform | Directory |
//! |---|---|
//! | macOS | `~/Library/Application Support/cosync` |
//! | Windows | `%LOCALAPPDATA%\cosync` |
//! | other | `~/.local/share/cosync` |
//!
//! The Android shell points this at the app's private storage directory
//! instead, by setting `COSYNC_DATA_DIR` before the core is initialised.

use std::path::PathBuf;

use crate::store::error::{Result, StoreError};

/// Environment variable that overrides the data directory.
pub const DATA_DIR_ENV: &str = "COSYNC_DATA_DIR";

/// The directory CoSync stores its data in.
///
/// # Errors
///
/// Returns an error when the home directory cannot be determined.
pub fn data_dir() -> Result<PathBuf> {
    if let Some(custom) = std::env::var_os(DATA_DIR_ENV) {
        let path = PathBuf::from(custom);
        if !path.as_os_str().is_empty() {
            return Ok(path);
        }
    }

    if cfg!(target_os = "windows") {
        if let Some(base) = env_path("LOCALAPPDATA") {
            return Ok(base.join("cosync"));
        }
    }

    let home = home_dir().ok_or(StoreError::NoHomeDirectory)?;

    Ok(if cfg!(target_os = "macos") {
        home.join("Library")
            .join("Application Support")
            .join("cosync")
    } else if cfg!(target_os = "windows") {
        home.join("AppData").join("Local").join("cosync")
    } else {
        home.join(".local").join("share").join("cosync")
    })
}

/// The file that holds the master seed.
///
/// # Errors
///
/// Returns an error when the home directory cannot be determined.
pub fn identity_path() -> Result<PathBuf> {
    Ok(data_dir()?.join("identity.key"))
}

/// The file that holds the pinned peers.
///
/// # Errors
///
/// Returns an error when the home directory cannot be determined.
pub fn trust_store_path() -> Result<PathBuf> {
    Ok(data_dir()?.join("trust.store"))
}

fn home_dir() -> Option<PathBuf> {
    let primary = if cfg!(target_os = "windows") {
        "USERPROFILE"
    } else {
        "HOME"
    };
    let secondary = if cfg!(target_os = "windows") {
        "HOME"
    } else {
        "USERPROFILE"
    };

    env_path(primary).or_else(|| env_path(secondary))
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_directory_is_absolute() {
        let dir = data_dir().expect("has a home directory");
        assert!(dir.is_absolute(), "{dir:?}");
        assert!(dir.ends_with("cosync"), "{dir:?}");
    }

    #[test]
    fn the_file_names_are_stable() {
        assert!(identity_path().expect("path").ends_with("identity.key"));
        assert!(trust_store_path().expect("path").ends_with("trust.store"));
    }
}
