//! Reading and writing the master seed.
//!
//! The file holds a magic header and the raw 32 byte seed. The magic makes a
//! truncated or unrelated file detectable instead of silently producing a
//! device with a different identity.

use std::path::Path;

use crate::crypto::identity::MASTER_SEED_LEN;
use crate::crypto::DeviceIdentity;
use crate::store::error::{Result, StoreError};
use crate::store::secure::{exists, read_secret, write_secret};

/// Magic bytes at the start of an identity file.
pub const MAGIC: &[u8; 8] = b"CSYNCID1";

/// Total length of an identity file.
pub const FILE_LEN: usize = MAGIC.len() + MASTER_SEED_LEN;

/// Loads the identity, returning `None` when there is no identity yet.
///
/// # Errors
///
/// Returns an error when the file exists but is malformed or unreadable.
pub fn load(path: &Path) -> Result<Option<DeviceIdentity>> {
    if !exists(path)? {
        return Ok(None);
    }

    let bytes = read_secret(path)?;

    if bytes.len() != FILE_LEN {
        return Err(StoreError::Malformed {
            path: path.display().to_string(),
            reason: format!("expected {FILE_LEN} bytes, found {}", bytes.len()),
        });
    }

    if &bytes[..MAGIC.len()] != MAGIC {
        return Err(StoreError::Malformed {
            path: path.display().to_string(),
            reason: "the file does not start with the CoSync identity magic".to_owned(),
        });
    }

    let mut seed = [0u8; MASTER_SEED_LEN];
    seed.copy_from_slice(&bytes[MAGIC.len()..]);

    Ok(Some(DeviceIdentity::from_seed(seed)))
}

/// Writes the identity.
///
/// # Errors
///
/// Returns an error when the file cannot be written.
pub fn save(path: &Path, identity: &DeviceIdentity) -> Result<()> {
    let mut bytes = Vec::with_capacity(FILE_LEN);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(identity.master_seed());
    write_secret(path, &bytes)
}

/// Loads the identity, creating one when the file does not exist yet.
///
/// # Errors
///
/// Returns an error when the file cannot be read or written.
pub fn load_or_create(path: &Path) -> Result<DeviceIdentity> {
    if let Some(identity) = load(path)? {
        return Ok(identity);
    }

    // Two processes (or threads) may try to create the identity at the same
    // time. Without the lock both would generate a seed and the second write
    // would win, so the device id would change after a restart.
    let _guard = crate::store::secure::lock(path)?;

    // Another writer may have created it while we waited for the lock.
    if let Some(identity) = load(path)? {
        return Ok(identity);
    }

    let identity = DeviceIdentity::generate()?;
    save(path, &identity)?;
    Ok(identity)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cosync-identity-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("identity.key")
    }

    #[test]
    fn an_identity_round_trips() {
        let path = temp_path("roundtrip");

        let identity = DeviceIdentity::from_seed([0x5A; 32]);
        save(&path, &identity).expect("saves");

        let loaded = load(&path).expect("loads").expect("exists");
        assert_eq!(loaded.device_id(), identity.device_id());

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn a_missing_identity_is_none() {
        let path = temp_path("missing");
        assert!(load(&path).expect("loads").is_none());
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn load_or_create_is_stable() {
        let path = temp_path("create");

        let first = load_or_create(&path).expect("creates");
        let second = load_or_create(&path).expect("loads");

        assert_eq!(first.device_id(), second.device_id());

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn a_truncated_file_is_rejected() {
        let path = temp_path("truncated");
        write_secret(&path, b"CSYNCID1").expect("writes");

        assert!(matches!(load(&path), Err(StoreError::Malformed { .. })));

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn a_file_with_the_wrong_magic_is_rejected() {
        let path = temp_path("magic");
        write_secret(&path, &[0u8; FILE_LEN]).expect("writes");

        assert!(matches!(load(&path), Err(StoreError::Malformed { .. })));

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }
}
