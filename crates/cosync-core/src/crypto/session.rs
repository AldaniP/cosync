//! The encrypted session.
//!
//! After the handshake every frame is sealed with ChaCha20-Poly1305. The
//! frame header is authenticated but not encrypted, so a router can still
//! tell how long a message is, but it cannot change the type, the flags or
//! the length.
//!
//! # Nonces
//!
//! The nonce is 12 bytes: a 4 byte direction label followed by a 64 bit
//! big endian counter. The counter starts at zero for every session and is
//! never reused, which is the whole requirement for ChaCha20-Poly1305.
//!
//! The two directions use different keys *and* different labels, so a frame
//! can never be replayed into the other direction.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};

use crate::crypto::error::{CryptoError, Result};

/// Length of the frame header, which is the authenticated data.
pub const HEADER_LEN: usize = 12;

/// Length of the Poly1305 authentication tag.
pub const TAG_LEN: usize = 16;

/// Direction label for traffic from the client to the server.
pub const LABEL_C2S: [u8; 4] = *b"c2s\0";

/// Direction label for traffic from the server to the client.
pub const LABEL_S2C: [u8; 4] = *b"s2c\0";

/// Which side of the session this device is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The device with the lexicographically smaller identifier.
    Client,
    /// The other device.
    Server,
}

/// A single direction's key and label.
#[derive(Clone)]
struct Direction {
    key: [u8; 32],
    label: [u8; 4],
}

impl std::fmt::Debug for Direction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Direction")
            .field("label", &String::from_utf8_lossy(&self.label))
            .finish_non_exhaustive()
    }
}

/// An established, encrypted session.
///
/// The session is split into a sending and a receiving half so that one task
/// can read while another writes. The two halves use different keys and
/// different labels, so a frame can never be replayed into the other
/// direction.
#[derive(Debug)]
pub struct Session {
    sender: SessionSender,
    receiver: SessionReceiver,
    file_key: [u8; 32],
}

/// The sending half of a session.
#[derive(Debug, Clone)]
pub struct SessionSender {
    key: [u8; 32],
    label: [u8; 4],
    counter: u64,
}

/// The receiving half of a session.
#[derive(Debug, Clone)]
pub struct SessionReceiver {
    key: [u8; 32],
    label: [u8; 4],
    counter: u64,
}

impl Session {
    /// Builds a session from the derived keys.
    ///
    /// `client_to_server` and `server_to_client` are the raw HKDF outputs; the
    /// role decides which one is used for sending.
    #[must_use]
    pub fn new(
        role: Role,
        client_to_server: [u8; 32],
        server_to_client: [u8; 32],
        file_key: [u8; 32],
    ) -> Self {
        let (send, recv) = match role {
            Role::Client => (
                Direction {
                    key: client_to_server,
                    label: LABEL_C2S,
                },
                Direction {
                    key: server_to_client,
                    label: LABEL_S2C,
                },
            ),
            Role::Server => (
                Direction {
                    key: server_to_client,
                    label: LABEL_S2C,
                },
                Direction {
                    key: client_to_server,
                    label: LABEL_C2S,
                },
            ),
        };

        Self {
            sender: SessionSender {
                key: send.key,
                label: send.label,
                counter: 0,
            },
            receiver: SessionReceiver {
                key: recv.key,
                label: recv.label,
                counter: 0,
            },
            file_key,
        }
    }

    /// Splits the session into its two halves.
    #[must_use]
    pub fn split(self) -> (SessionSender, SessionReceiver) {
        (self.sender, self.receiver)
    }

    /// The key used for file transfer chunks.
    #[must_use]
    pub fn file_key(&self) -> [u8; 32] {
        self.file_key
    }

    /// The role this device plays in the session.
    #[must_use]
    pub fn role(&self) -> Role {
        if self.sender.label == LABEL_C2S {
            Role::Client
        } else {
            Role::Server
        }
    }
}

impl SessionSender {
    /// The key, for diagnostics.
    #[must_use]
    pub fn key(&self) -> [u8; 32] {
        self.key
    }

    /// Seals a frame.
    ///
    /// `header` is the 12 byte frame header, which is authenticated as
    /// additional data so it cannot be tampered with.
    ///
    /// # Errors
    ///
    /// Returns an error when the counter is exhausted or encryption fails.
    pub fn seal(&mut self, header: &[u8; HEADER_LEN], plaintext: &[u8]) -> Result<Vec<u8>> {
        let counter = self.counter;
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or(CryptoError::CounterExhausted)?;

        let nonce = build_nonce(&self.label, counter);
        let cipher = ChaCha20Poly1305::new(&Key::from(self.key));

        cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext,
                    aad: header,
                },
            )
            .map_err(|_| CryptoError::KeyDerivation("encryption failed".to_owned()))
    }
}

impl SessionReceiver {
    /// The key, for diagnostics.
    #[must_use]
    pub fn key(&self) -> [u8; 32] {
        self.key
    }

    /// Opens a frame.
    ///
    /// The receive counter advances even when the frame fails to decrypt, so
    /// that the two sides stay in step and a forged frame cannot be replayed.
    ///
    /// # Errors
    ///
    /// Returns [`CryptoError::DecryptionFailed`] when authentication fails.
    pub fn open(&mut self, header: &[u8; HEADER_LEN], ciphertext: &[u8]) -> Result<Vec<u8>> {
        let counter = self.counter;
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or(CryptoError::CounterExhausted)?;

        let nonce = build_nonce(&self.label, counter);
        let cipher = ChaCha20Poly1305::new(&Key::from(self.key));

        cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: ciphertext,
                    aad: header,
                },
            )
            .map_err(|_| CryptoError::DecryptionFailed)
    }
}

fn build_nonce(label: &[u8; 4], counter: u64) -> Nonce {
    let mut nonce = [0u8; 12];
    nonce[0..4].copy_from_slice(label);
    nonce[4..12].copy_from_slice(&counter.to_be_bytes());
    Nonce::from(nonce)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Session, Session) {
        let c2s = [0x11u8; 32];
        let s2c = [0x22u8; 32];
        let files = [0x33u8; 32];
        (
            Session::new(Role::Client, c2s, s2c, files),
            Session::new(Role::Server, c2s, s2c, files),
        )
    }

    #[test]
    fn round_trip() {
        let (client, server) = pair();
        let (mut client_send, mut client_recv) = client.split();
        let (mut server_send, mut server_recv) = server.split();
        let header = [0xAAu8; HEADER_LEN];
        let plaintext = b"hello clipboard";

        let sealed = client_send.seal(&header, plaintext).expect("seals");
        let opened = server_recv.open(&header, &sealed).expect("opens");

        assert_eq!(opened, plaintext);

        // And the other direction.
        let sealed = server_send.seal(&header, plaintext).expect("seals");
        let opened = client_recv.open(&header, &sealed).expect("opens");
        assert_eq!(opened, plaintext);
    }

    #[test]
    fn ciphertext_differs_from_plaintext() {
        let (client, _server) = pair();
        let (mut client_send, _recv) = client.split();
        let sealed = client_send
            .seal(&[0u8; HEADER_LEN], b"secret")
            .expect("seals");
        assert_ne!(sealed, b"secret");
        assert!(!sealed.windows(6).any(|w| w == b"secret"));
    }

    #[test]
    fn tampering_with_the_ciphertext_is_detected() {
        let (client, server) = pair();
        let (mut client_send, _recv) = client.split();
        let (_send, mut server_recv) = server.split();
        let header = [0x01u8; HEADER_LEN];
        let mut sealed = client_send.seal(&header, b"payload").expect("seals");

        let last = sealed.len() - 1;
        sealed[last] ^= 0x01;

        assert_eq!(
            server_recv.open(&header, &sealed),
            Err(CryptoError::DecryptionFailed)
        );
    }

    #[test]
    fn tampering_with_the_header_is_detected() {
        let (client, server) = pair();
        let (mut client_send, _recv) = client.split();
        let (_send, mut server_recv) = server.split();
        let header = [0x01u8; HEADER_LEN];
        let sealed = client_send.seal(&header, b"payload").expect("seals");

        let mut tampered = header;
        tampered[5] = 0xFF;
        assert_eq!(
            server_recv.open(&tampered, &sealed),
            Err(CryptoError::DecryptionFailed)
        );
    }

    #[test]
    fn a_frame_cannot_be_replayed() {
        let (client, server) = pair();
        let (mut client_send, _recv) = client.split();
        let (_send, mut server_recv) = server.split();
        let header = [0x01u8; HEADER_LEN];
        let sealed = client_send.seal(&header, b"once").expect("seals");

        assert!(server_recv.open(&header, &sealed).is_ok());
        // The second attempt uses the next counter and must fail.
        assert_eq!(
            server_recv.open(&header, &sealed),
            Err(CryptoError::DecryptionFailed)
        );
    }

    #[test]
    fn the_counter_advances_per_frame() {
        let (client, server) = pair();
        let (mut client_send, _recv) = client.split();
        let (_send, mut server_recv) = server.split();
        let header = [0u8; HEADER_LEN];

        for index in 0..5u8 {
            let message = vec![index; 4];
            let sealed = client_send.seal(&header, &message).expect("seals");
            assert_eq!(server_recv.open(&header, &sealed).expect("opens"), message);
        }
    }

    #[test]
    fn a_client_cannot_decrypt_its_own_frame_as_the_server_would() {
        let (client, _server) = pair();
        let (mut client_send, _recv) = client.split();
        let header = [0u8; HEADER_LEN];
        let sealed = client_send.seal(&header, b"payload").expect("seals");

        // A second client session would use the wrong key and label.
        let other = Session::new(Role::Client, [0x11u8; 32], [0x22u8; 32], [0x33u8; 32]);
        let (_send, mut other_recv) = other.split();
        assert_eq!(
            other_recv.open(&header, &sealed),
            Err(CryptoError::DecryptionFailed)
        );
    }

    #[test]
    fn the_role_is_reported_correctly() {
        let (client, server) = pair();
        assert_eq!(client.role(), Role::Client);
        assert_eq!(server.role(), Role::Server);
    }
}
