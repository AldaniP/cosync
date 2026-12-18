//! The trust store: the list of peers whose keys we have pinned.
//!
//! Pairing writes an entry here. Every later connection, on the LAN or over
//! the WAN, is authenticated against it. A peer that presents a different key
//! than the pinned one is refused: that is the signal for a man in the
//! middle, and it is the reason the store exists.

use std::collections::BTreeMap;
use std::path::Path;

use ciborium::value::Value;

use crate::crypto::PinnedPeer;
use crate::device::types::DeviceType;
use crate::protocol::Body;
use crate::store::error::{Result, StoreError};
use crate::store::secure::{exists, read_secret, write_secret};

/// Format version of the trust store file.
pub const FORMAT_VERSION: u64 = 1;

/// A peer we have paired with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedPeer {
    /// The peer's device identifier.
    pub device_id: String,
    /// The peer's Ed25519 public key.
    pub signing_public: [u8; 32],
    /// The peer's X25519 public key.
    pub agreement_public: [u8; 32],
    /// The peer's display name at the time of pairing.
    pub name: String,
    /// The peer's device type.
    pub device_type: DeviceType,
    /// When the pairing happened, in seconds since the Unix epoch.
    pub paired_at: u64,
}

impl TrustedPeer {
    /// The pin used during the handshake.
    #[must_use]
    pub fn as_pin(&self) -> PinnedPeer {
        PinnedPeer {
            device_id: self.device_id.clone(),
            signing_public: self.signing_public,
            agreement_public: self.agreement_public,
        }
    }
}

/// The set of peers we trust.
#[derive(Debug, Clone, Default)]
pub struct TrustStore {
    peers: BTreeMap<String, TrustedPeer>,
}

impl TrustStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads the store from disk, returning an empty store when the file does
    /// not exist yet.
    ///
    /// # Errors
    ///
    /// Returns an error when the file exists but cannot be read or parsed.
    pub fn load(path: &Path) -> Result<Self> {
        if !exists(path)? {
            return Ok(Self::new());
        }

        let bytes = read_secret(path)?;
        Self::decode(&bytes, &path.display().to_string())
    }

    /// Writes the store to disk.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be written.
    pub fn save(&self, path: &Path) -> Result<()> {
        let bytes = self.encode()?;
        write_secret(path, &bytes)
    }

    /// Applies a change to the store on disk under an exclusive lock.
    ///
    /// The node, the CLI and the menu bar app all edit the same file. Without
    /// the lock the last writer wins and the other one's change is lost.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be locked, read or written.
    pub fn update<T, F>(path: &Path, change: F) -> Result<(Self, T)>
    where
        F: FnOnce(&mut Self) -> T,
    {
        let _guard = crate::store::secure::lock(path)?;
        let mut store = Self::load(path)?;
        let outcome = change(&mut store);
        store.save(path)?;
        Ok((store, outcome))
    }

    /// Pins a peer, replacing any previous entry for the same identifier.
    pub fn pin(&mut self, peer: TrustedPeer) {
        self.peers.insert(peer.device_id.clone(), peer);
    }

    /// Removes a pin.
    ///
    /// Returns whether a pin was actually removed.
    pub fn unpin(&mut self, device_id: &str) -> bool {
        self.peers.remove(device_id).is_some()
    }

    /// Looks up a pinned peer.
    #[must_use]
    pub fn get(&self, device_id: &str) -> Option<&TrustedPeer> {
        self.peers.get(device_id)
    }

    /// The pin for a peer, if it is trusted.
    #[must_use]
    pub fn pin_for(&self, device_id: &str) -> Option<PinnedPeer> {
        self.peers.get(device_id).map(TrustedPeer::as_pin)
    }

    /// Whether a peer is trusted.
    #[must_use]
    pub fn is_trusted(&self, device_id: &str) -> bool {
        self.peers.contains_key(device_id)
    }

    /// How many peers are pinned.
    #[must_use]
    pub fn len(&self) -> usize {
        self.peers.len()
    }

    /// Whether no peer is pinned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.peers.is_empty()
    }

    /// Iterates over the pinned peers, ordered by identifier.
    pub fn iter(&self) -> impl Iterator<Item = &TrustedPeer> {
        self.peers.values()
    }

    /// Serialises the store.
    ///
    /// # Errors
    ///
    /// Returns an error when the body cannot be encoded.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let peers: Vec<Value> = self.peers.values().map(peer_to_value).collect();

        let mut body = Body::new();
        body.insert_u64("version", FORMAT_VERSION);
        body.insert("peers", Value::Array(peers));

        Ok(body.encode()?)
    }

    /// Parses a store.
    ///
    /// # Errors
    ///
    /// Returns an error when the file is not a valid trust store.
    pub fn decode(bytes: &[u8], path: &str) -> Result<Self> {
        let body = Body::decode(bytes).map_err(|error| StoreError::Malformed {
            path: path.to_owned(),
            reason: error.to_string(),
        })?;

        let version = body.get_u64("version").unwrap_or(0);
        if version != FORMAT_VERSION {
            return Err(StoreError::Malformed {
                path: path.to_owned(),
                reason: format!("unsupported format version {version}"),
            });
        }

        let mut peers = BTreeMap::new();
        match body.get("peers") {
            Some(Value::Array(items)) => {
                for item in items {
                    let peer = value_to_peer(item, path)?;
                    peers.insert(peer.device_id.clone(), peer);
                }
            }
            Some(_) => {
                return Err(StoreError::Malformed {
                    path: path.to_owned(),
                    reason: "the peers field is not an array".to_owned(),
                });
            }
            None => {}
        }

        Ok(Self { peers })
    }
}

fn peer_to_value(peer: &TrustedPeer) -> Value {
    Value::Map(vec![
        (
            Value::Text("device_id".into()),
            Value::Text(peer.device_id.clone()),
        ),
        (
            Value::Text("ed_pub".into()),
            Value::Bytes(peer.signing_public.to_vec()),
        ),
        (
            Value::Text("x_pub".into()),
            Value::Bytes(peer.agreement_public.to_vec()),
        ),
        (Value::Text("name".into()), Value::Text(peer.name.clone())),
        (
            Value::Text("device_type".into()),
            Value::Text(peer.device_type.as_str().to_owned()),
        ),
        (
            Value::Text("paired_at".into()),
            Value::Integer(peer.paired_at.into()),
        ),
    ])
}

fn value_to_peer(value: &Value, path: &str) -> Result<TrustedPeer> {
    let Value::Map(entries) = value else {
        return Err(StoreError::Malformed {
            path: path.to_owned(),
            reason: "a peer entry is not a map".to_owned(),
        });
    };

    let mut device_id = String::new();
    let mut signing_public = [0u8; 32];
    let mut agreement_public = [0u8; 32];
    let mut name = String::new();
    let mut device_type = DeviceType::Unknown;
    let mut paired_at = 0u64;

    for (key, value) in entries {
        let Value::Text(key) = key else {
            continue;
        };
        match (key.as_str(), value) {
            ("device_id", Value::Text(text)) => device_id = text.clone(),
            ("ed_pub", Value::Bytes(bytes)) => copy_key(bytes, &mut signing_public, path)?,
            ("x_pub", Value::Bytes(bytes)) => copy_key(bytes, &mut agreement_public, path)?,
            ("name", Value::Text(text)) => name = text.clone(),
            ("device_type", Value::Text(text)) => device_type = DeviceType::parse(text),
            ("paired_at", Value::Integer(value)) => {
                paired_at = u64::try_from(*value).unwrap_or(0);
            }
            _ => {}
        }
    }

    if device_id.is_empty() {
        return Err(StoreError::Malformed {
            path: path.to_owned(),
            reason: "a peer entry has no device id".to_owned(),
        });
    }

    Ok(TrustedPeer {
        device_id,
        signing_public,
        agreement_public,
        name,
        device_type,
        paired_at,
    })
}

fn copy_key(bytes: &[u8], out: &mut [u8; 32], path: &str) -> Result<()> {
    if bytes.len() != 32 {
        return Err(StoreError::Malformed {
            path: path.to_owned(),
            reason: "a stored key is not 32 bytes".to_owned(),
        });
    }
    out.copy_from_slice(bytes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(id: &str) -> TrustedPeer {
        TrustedPeer {
            device_id: id.to_owned(),
            signing_public: [0xAA; 32],
            agreement_public: [0xBB; 32],
            name: "Test Device".to_owned(),
            device_type: DeviceType::Desktop,
            paired_at: 1_700_000_000,
        }
    }

    #[test]
    fn peers_round_trip_through_the_file_format() {
        let mut store = TrustStore::new();
        store.pin(peer("aaaa"));
        store.pin(peer("bbbb"));

        let bytes = store.encode().expect("encodes");
        let loaded = TrustStore::decode(&bytes, "test").expect("decodes");

        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded.get("aaaa"), Some(&peer("aaaa")));
        assert_eq!(loaded.get("bbbb"), Some(&peer("bbbb")));
    }

    #[test]
    fn an_empty_store_round_trips() {
        let store = TrustStore::new();
        let bytes = store.encode().expect("encodes");
        let loaded = TrustStore::decode(&bytes, "test").expect("decodes");
        assert!(loaded.is_empty());
    }

    #[test]
    fn pinning_the_same_peer_twice_replaces_the_entry() {
        let mut store = TrustStore::new();
        store.pin(peer("aaaa"));

        let mut updated = peer("aaaa");
        updated.name = "Renamed".to_owned();
        store.pin(updated);

        assert_eq!(store.len(), 1);
        assert_eq!(store.get("aaaa").map(|p| p.name.as_str()), Some("Renamed"));
    }

    #[test]
    fn unpinning_removes_the_entry() {
        let mut store = TrustStore::new();
        store.pin(peer("aaaa"));

        assert!(store.unpin("aaaa"));
        assert!(!store.unpin("aaaa"));
        assert!(store.is_empty());
    }

    #[test]
    fn a_malformed_file_is_rejected() {
        assert!(TrustStore::decode(b"not cbor", "test").is_err());
    }

    #[test]
    fn an_unsupported_version_is_rejected() {
        let mut body = Body::new();
        body.insert_u64("version", 99);
        body.insert("peers", Value::Array(vec![]));

        let bytes = body.encode().expect("encodes");
        assert!(matches!(
            TrustStore::decode(&bytes, "test"),
            Err(StoreError::Malformed { .. })
        ));
    }

    #[test]
    fn a_truncated_key_is_rejected() {
        let entry = Value::Map(vec![
            (Value::Text("device_id".into()), Value::Text("aaaa".into())),
            (Value::Text("ed_pub".into()), Value::Bytes(vec![1, 2, 3])),
        ]);

        let mut body = Body::new();
        body.insert_u64("version", FORMAT_VERSION);
        body.insert("peers", Value::Array(vec![entry]));

        let bytes = body.encode().expect("encodes");
        assert!(TrustStore::decode(&bytes, "test").is_err());
    }

    #[test]
    fn a_missing_file_yields_an_empty_store() {
        let dir = std::env::temp_dir().join(format!("cosync-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let store = TrustStore::load(&dir.join("trust.store")).expect("loads");
        assert!(store.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_applies_and_persists_a_change() {
        let dir = std::env::temp_dir().join(format!("cosync-trust-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("trust.store");

        let (store, pinned) = TrustStore::update(&path, |store| {
            store.pin(peer("aaaa"));
            store.is_trusted("aaaa")
        })
        .expect("updates");

        assert!(pinned);
        assert!(store.is_trusted("aaaa"));

        // The next process sees it, so the change really reached the file.
        let reloaded = TrustStore::load(&path).expect("loads");
        assert!(reloaded.is_trusted("aaaa"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
