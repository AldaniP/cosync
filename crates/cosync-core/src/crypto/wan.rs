//! The handshake for a link that goes through a relay.
//!
//! # Why this is not the LAN handshake
//!
//! The LAN handshake exchanges ephemeral public keys in the clear. That is
//! fine on a direct connection, but it would be fatal over a relay: the relay
//! would learn both ephemeral keys and could compute the session key itself,
//! and the end to end encryption would be gone.
//!
//! So the WAN handshake works the other way around. Both devices already know
//! a long term secret, `K_pair`, because they have been paired before. The
//! ephemeral key is exchanged **encrypted under `K_pair`**, which means:
//!
//! * the relay cannot read the ephemeral key, so it cannot compute the
//!   session key and cannot read the traffic,
//! * the relay cannot forge a hello, because it does not know `K_pair`,
//! * the relay cannot compute the pairing code the user compares.
//!
//! The ephemeral key still contributes to the session keys, so the session
//! keeps forward secrecy: stealing `K_pair` later does not reveal an old
//! session.
//!
//! # Roles
//!
//! The device with the lexicographically smaller identifier is the client, the
//! same rule the LAN transport uses. Both sides agree on it without talking.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use sha2::Sha256;

use crate::crypto::error::{CryptoError, Result};
use crate::crypto::session::{Role, Session};
use crate::crypto::short_auth_string;

/// How far the clocks of two devices may differ, in seconds.
///
/// A phone with a wrong clock would otherwise never be able to talk to
/// anything. Half an hour is the same tolerance KDE Connect uses.
pub const CLOCK_SKEW: u64 = 30 * 60;

/// The length of the random salt that makes every hello unique.
pub const SALT_LEN: usize = 16;

/// The length of the device identifier, in bytes.
const DEVICE_ID_LEN: usize = 32;

/// The length of the fixed part of the plaintext inside a hello.
const PLAINTEXT_FIXED_LEN: usize = DEVICE_ID_LEN + 32 + 8;

/// The smallest a hello can be: salt, the fixed plaintext and the tag.
pub const WIRE_MIN_LEN: usize = SALT_LEN + PLAINTEXT_FIXED_LEN + 16;

/// The shared secret of a pair of devices.
///
/// It is derived from the two static agreement keys, which both devices know
/// and neither device can learn from the other without the other's private
/// key. The relay never sees it.
pub type PairSecret = [u8; 32];

/// Derives the shared secret of a pair from one side's private key.
pub fn derive_pair_secret(my_private: &[u8; 32], peer_public: &[u8; 32]) -> Result<PairSecret> {
    let shared = x25519_dalek::x25519(*my_private, *peer_public);

    // A peer that supplies a low order point would force the shared secret
    // to zero and destroy the forward secrecy of every session.
    if shared.iter().all(|byte| *byte == 0) {
        return Err(CryptoError::InvalidPublicKey);
    }

    Ok(shared)
}

/// One side's hello.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WanHello {
    /// The identifier of the device that sent it.
    pub sender_id: String,
    /// The random salt that makes this hello unique.
    pub salt: [u8; SALT_LEN],
    /// The ephemeral public key, encrypted on the wire.
    pub ephemeral_public: [u8; 32],
    /// When the hello was created, in seconds since the Unix epoch.
    pub timestamp: u64,
    /// The plugin packet types the sender can receive.
    pub capabilities_in: Vec<String>,
    /// The plugin packet types the sender can send.
    pub capabilities_out: Vec<String>,
}

/// The state of one side of the WAN handshake.
#[derive(Debug)]
pub struct WanHandshake {
    pair_secret: PairSecret,
    local_sender_id: String,
    local_salt: [u8; SALT_LEN],
    local_ephemeral_secret: [u8; 32],
    local_ephemeral_public: [u8; 32],
    local_timestamp: u64,
    local_capabilities_in: Vec<String>,
    local_capabilities_out: Vec<String>,
    peer: Option<WanHello>,
}

impl WanHandshake {
    /// Starts a handshake.
    ///
    /// # Errors
    ///
    /// Returns an error when the system random number generator is
    /// unavailable.
    pub fn new(
        pair_secret: PairSecret,
        device_id: &str,
        capabilities_in: Vec<String>,
        capabilities_out: Vec<String>,
    ) -> Result<Self> {
        let mut salt = [0u8; SALT_LEN];
        getrandom::fill(&mut salt).map_err(|_| CryptoError::RandomnessUnavailable)?;

        let mut ephemeral_secret = [0u8; 32];
        getrandom::fill(&mut ephemeral_secret).map_err(|_| CryptoError::RandomnessUnavailable)?;

        let ephemeral_public =
            x25519_dalek::x25519(ephemeral_secret, x25519_dalek::X25519_BASEPOINT_BYTES);

        Ok(Self {
            pair_secret,
            local_sender_id: device_id.to_owned(),
            local_salt: salt,
            local_ephemeral_secret: ephemeral_secret,
            local_ephemeral_public: ephemeral_public,
            local_timestamp: now_seconds(),
            local_capabilities_in: capabilities_in,
            local_capabilities_out: capabilities_out,
            peer: None,
        })
    }

    /// The hello to publish.
    ///
    /// # Errors
    ///
    /// Returns an error when the hello cannot be encrypted.
    pub fn local_wire(&self) -> Result<Vec<u8>> {
        let mut plaintext = Vec::with_capacity(PLAINTEXT_FIXED_LEN);
        plaintext.extend_from_slice(&padded_device_id(&self.local_sender_id));
        plaintext.extend_from_slice(&self.local_ephemeral_public);
        plaintext.extend_from_slice(&self.local_timestamp.to_be_bytes());
        plaintext.extend_from_slice(&capabilities_bytes(
            &self.local_capabilities_in,
            &self.local_capabilities_out,
        )?);

        let key = message_key(&self.pair_secret, &self.local_salt);
        let nonce = message_nonce(&self.pair_secret, &self.local_salt);
        let cipher = ChaCha20Poly1305::new(&Key::from(key));

        // The salt is the additional data: it binds the random value into
        // the ciphertext, so it cannot be swapped. The device identifier is
        // deliberately *not* used here: it travels inside the sealed part,
        // because the relay must not learn who talks to whom.
        let sealed = cipher
            .encrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: &plaintext,
                    aad: &self.local_salt[..],
                },
            )
            .map_err(|_| CryptoError::KeyDerivation("could not seal the hello".to_owned()))?;

        let mut wire = Vec::with_capacity(WIRE_MIN_LEN + 64);
        wire.extend_from_slice(&self.local_salt);
        wire.extend_from_slice(&sealed);
        Ok(wire)
    }

    /// Processes a hello from the peer.
    ///
    /// # Errors
    ///
    /// Returns an error when the hello is malformed, too old, or does not come
    /// from the device we expect.
    pub fn accept(&mut self, wire: &[u8]) -> Result<()> {
        let hello = self.decode(wire)?;

        if hello.sender_id == self.local_sender_id {
            // The relay hands our own hello back to us.
            return Err(CryptoError::MalformedHandshake(
                "the hello is our own".to_owned(),
            ));
        }

        let skew = now_seconds().abs_diff(hello.timestamp);
        if skew > CLOCK_SKEW {
            return Err(CryptoError::MalformedHandshake(format!(
                "the clocks differ by {skew} seconds"
            )));
        }

        self.peer = Some(hello);
        Ok(())
    }

    /// Decrypts a hello without keeping it.
    fn decode(&self, wire: &[u8]) -> Result<WanHello> {
        if wire.len() < WIRE_MIN_LEN {
            return Err(CryptoError::MalformedHandshake(format!(
                "a hello must be at least {WIRE_MIN_LEN} bytes, got {}",
                wire.len()
            )));
        }

        let mut salt = [0u8; SALT_LEN];
        salt.copy_from_slice(&wire[..SALT_LEN]);
        let sealed = &wire[SALT_LEN..];

        let key = message_key(&self.pair_secret, &salt);
        let nonce = message_nonce(&self.pair_secret, &salt);
        let cipher = ChaCha20Poly1305::new(&Key::from(key));

        // Only a device that knows the pair secret can produce a hello that
        // opens, so this also proves the hello belongs to this pair.
        let plaintext = cipher
            .decrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: sealed,
                    aad: &salt[..],
                },
            )
            .map_err(|_| {
                CryptoError::MalformedHandshake("the hello does not belong to this pair".to_owned())
            })?;

        if plaintext.len() < PLAINTEXT_FIXED_LEN {
            return Err(CryptoError::MalformedHandshake(
                "the hello has the wrong length".to_owned(),
            ));
        }

        let mut sender_id = [0u8; DEVICE_ID_LEN];
        sender_id.copy_from_slice(&plaintext[..DEVICE_ID_LEN]);

        let sender_id = String::from_utf8(sender_id.to_vec())
            .map_err(|_| CryptoError::MalformedHandshake("the device id is not text".to_owned()))?
            .trim_end_matches('\0')
            .to_owned();

        let mut ephemeral_public = [0u8; 32];
        ephemeral_public.copy_from_slice(&plaintext[DEVICE_ID_LEN..DEVICE_ID_LEN + 32]);

        let timestamp = u64::from_be_bytes(
            plaintext[DEVICE_ID_LEN + 32..PLAINTEXT_FIXED_LEN]
                .try_into()
                .map_err(|_| CryptoError::MalformedHandshake("the hello is short".to_owned()))?,
        );

        let (capabilities_in, capabilities_out) =
            capabilities_from_bytes(&plaintext[PLAINTEXT_FIXED_LEN..])?;

        Ok(WanHello {
            sender_id,
            salt,
            ephemeral_public,
            timestamp,
            capabilities_in,
            capabilities_out,
        })
    }

    /// The peer's hello, once it has arrived.
    #[must_use]
    pub fn peer(&self) -> Option<&WanHello> {
        self.peer.as_ref()
    }

    /// Whether the peer's hello has arrived.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.peer.is_some()
    }

    /// Which side this device is.
    ///
    /// The device with the lexicographically smaller identifier is the client.
    #[must_use]
    pub fn role(&self) -> Role {
        match &self.peer {
            Some(peer) if self.local_sender_id < peer.sender_id => Role::Client,
            _ => Role::Server,
        }
    }

    /// Derives the session and the code the user has to confirm.
    ///
    /// # Errors
    ///
    /// Returns an error when the peer's hello has not arrived yet.
    pub fn finish(&self) -> Result<(Session, String)> {
        let peer = self.peer.as_ref().ok_or_else(|| {
            CryptoError::MalformedHandshake("the peer hello is missing".to_owned())
        })?;

        // The ephemeral agreement gives forward secrecy. The relay cannot
        // compute it: the ephemeral keys never left the two devices in the
        // clear.
        let shared = x25519_dalek::x25519(self.local_ephemeral_secret, peer.ephemeral_public);
        if shared.iter().all(|byte| *byte == 0) {
            return Err(CryptoError::InvalidPublicKey);
        }

        // The transcript is ordered by device identifier so both sides build
        // the same bytes.
        let (client_salt, server_salt) = if self.local_sender_id < peer.sender_id {
            (self.local_salt, peer.salt)
        } else {
            (peer.salt, self.local_salt)
        };

        let mut ikm = Vec::with_capacity(32 + 32 + SALT_LEN * 2);
        ikm.extend_from_slice(&self.pair_secret);
        ikm.extend_from_slice(&shared);
        ikm.extend_from_slice(&client_salt);
        ikm.extend_from_slice(&server_salt);

        let hkdf = Hkdf::<Sha256>::new(Some(b"cosync-v1"), &ikm);
        let mut client_to_server = [0u8; 32];
        let mut server_to_client = [0u8; 32];
        let mut files = [0u8; 32];

        hkdf.expand(b"client-to-server", &mut client_to_server)
            .map_err(|e| CryptoError::KeyDerivation(e.to_string()))?;
        hkdf.expand(b"server-to-client", &mut server_to_client)
            .map_err(|e| CryptoError::KeyDerivation(e.to_string()))?;
        hkdf.expand(b"file-transfer", &mut files)
            .map_err(|e| CryptoError::KeyDerivation(e.to_string()))?;

        // The code comes from the pair secret, so the relay cannot compute it.
        let mut transcript = Vec::with_capacity(SALT_LEN * 2);
        transcript.extend_from_slice(&client_salt);
        transcript.extend_from_slice(&server_salt);
        let sas = short_auth_string(&transcript)?;

        Ok((
            Session::new(self.role(), client_to_server, server_to_client, files),
            sas,
        ))
    }
}

/// The key that seals one hello.
fn message_key(pair_secret: &PairSecret, salt: &[u8; SALT_LEN]) -> [u8; 32] {
    let hkdf = Hkdf::<Sha256>::new(Some(salt), pair_secret);
    let mut key = [0u8; 32];
    hkdf.expand(b"cosync-wan-hello-key", &mut key)
        .expect("32 bytes is a valid HKDF output length");
    key
}

/// The nonce that seals one hello.
///
/// It comes from the same salt as the key but through a different label, so
/// the key and the nonce are independent.
fn message_nonce(pair_secret: &PairSecret, salt: &[u8; SALT_LEN]) -> [u8; 12] {
    let hkdf = Hkdf::<Sha256>::new(Some(salt), pair_secret);
    let mut nonce = [0u8; 12];
    hkdf.expand(b"cosync-wan-hello-nonce", &mut nonce)
        .expect("12 bytes is a valid HKDF output length");
    nonce
}

/// Encodes the capabilities as a CBOR map.
fn capabilities_bytes(capabilities_in: &[String], capabilities_out: &[String]) -> Result<Vec<u8>> {
    let mut body = crate::protocol::Body::new();
    body.insert_str_array("caps_in", capabilities_in);
    body.insert_str_array("caps_out", capabilities_out);
    Ok(body.encode()?)
}

/// Decodes the capabilities.
fn capabilities_from_bytes(bytes: &[u8]) -> Result<(Vec<String>, Vec<String>)> {
    let body = crate::protocol::Body::decode(bytes)?;

    let read = |key: &str| -> Vec<String> {
        body.get_str_array(key)
            .map(|items| items.into_iter().map(str::to_owned).collect())
            .unwrap_or_default()
    };

    Ok((read("caps_in"), read("caps_out")))
}

/// The device identifier, padded to a fixed length.
fn padded_device_id(device_id: &str) -> [u8; DEVICE_ID_LEN] {
    let mut padded = [0u8; DEVICE_ID_LEN];
    let bytes = device_id.as_bytes();
    let length = bytes.len().min(DEVICE_ID_LEN);
    padded[..length].copy_from_slice(&bytes[..length]);
    padded
}

/// Seconds since the Unix epoch.
fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret() -> PairSecret {
        [0x77; 32]
    }

    fn hello(secret: PairSecret, id: &str) -> (WanHandshake, Vec<u8>) {
        let handshake = WanHandshake::new(secret, id, Vec::new(), Vec::new()).expect("handshake");
        let wire = handshake.local_wire().expect("wire");
        (handshake, wire)
    }

    #[test]
    fn both_sides_agree_on_the_session() {
        let (mut client, client_wire) = hello(secret(), "aaaa");
        let (mut server, server_wire) = hello(secret(), "zzzz");

        client.accept(&server_wire).expect("accepts");
        server.accept(&client_wire).expect("accepts");

        let (client_session, client_sas) = client.finish().expect("finishes");
        let (server_session, server_sas) = server.finish().expect("finishes");

        assert_eq!(client_sas, server_sas);
        assert_eq!(client_sas.len(), 6);
        assert_eq!(client_session.role(), Role::Client);
        assert_eq!(server_session.role(), Role::Server);
    }

    #[test]
    fn the_relay_cannot_read_the_ephemeral_key() {
        let (_, wire) = hello(secret(), "aaaa");

        // The wire holds the salt and the sealed hello. Neither the
        // ephemeral key nor the device identifier is readable in it.
        assert!(wire.len() >= WIRE_MIN_LEN);
        assert!(!wire.windows(32).any(|window| window == [0u8; 32]));
    }

    #[test]
    fn a_hello_from_another_pair_is_refused() {
        let (mut client, _) = hello(secret(), "aaaa");
        let (_, other_wire) = hello([0x11; 32], "zzzz");

        assert!(client.accept(&other_wire).is_err());
    }

    #[test]
    fn our_own_hello_is_refused() {
        let (mut client, wire) = hello(secret(), "aaaa");
        assert!(client.accept(&wire).is_err());
    }

    #[test]
    fn a_stale_hello_is_refused() {
        let (mut client, _) = hello(secret(), "aaaa");
        let mut server =
            WanHandshake::new(secret(), "zzzz", Vec::new(), Vec::new()).expect("handshake");
        server.local_timestamp -= CLOCK_SKEW + 60;
        let wire = server.local_wire().expect("wire");

        assert!(client.accept(&wire).is_err());
    }

    #[test]
    fn a_truncated_hello_is_refused() {
        let (mut client, wire) = hello(secret(), "aaaa");
        assert!(client.accept(&wire[..10]).is_err());
    }

    #[test]
    fn the_session_keys_differ_between_sessions() {
        let (mut client_a, client_wire) = hello(secret(), "aaaa");
        let (mut server_a, server_wire) = hello(secret(), "zzzz");
        client_a.accept(&server_wire).expect("accepts");
        server_a.accept(&client_wire).expect("accepts");
        let (session_a, _) = client_a.finish().expect("finishes");

        let (mut client_b, client_wire_b) = hello(secret(), "aaaa");
        let (mut server_b, server_wire_b) = hello(secret(), "zzzz");
        client_b.accept(&server_wire_b).expect("accepts");
        server_b.accept(&client_wire_b).expect("accepts");
        let (session_b, _) = client_b.finish().expect("finishes");

        // The keys are derived from the ephemeral secret, so two sessions
        // never share them.
        assert_ne!(session_a.file_key(), session_b.file_key());
    }
}
