//! The session handshake.
//!
//! The exchange is symmetric and takes two rounds, because the transcript has
//! to cover *both* sides' public material before either side can sign it.
//!
//! ```text
//!   initiator                                  responder
//!     |---- HELLO (round 1) ------------------->|   device id, static x25519,
//!     |                                         |   ephemeral x25519, nonce
//!     |<--- HELLO (round 1) --------------------|
//!     |                                         |
//!     |   transcript = HELLO_a || HELLO_b       |   ordered by device id
//!     |---- IDENTITY (round 2) ---------------->|   ed25519 signature over the
//!     |                                         |   transcript, name, capabilities
//!     |<--- IDENTITY (round 2) -----------------|
//!     |                                         |
//!     |====== session keys ready ==============|
//! ```
//!
//! Why two rounds and not one: a signature has to cover the peer's ephemeral
//! key, otherwise a man in the middle could replay a recorded ephemeral key.
//! Putting the signature in the same frame as the ephemeral key would make
//! the transcript depend on itself.
//!
//! The ordering of the transcript is by device identifier, not by who spoke
//! first. Both peers therefore compute the same bytes without having to agree
//! on a role beforehand.

use crate::crypto::error::{CryptoError, Result};
use crate::crypto::identity::{derive_with, DeviceIdentity};
use crate::crypto::session::{Role, Session};
use crate::protocol::Body;

/// Length of the random nonce carried in a `HELLO`.
pub const NONCE_LEN: usize = 24;

/// Round one of the handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    /// Identifier of the sending device.
    pub device_id: String,
    /// The sender's Ed25519 public key, used to verify the handshake
    /// signature.
    pub signing_public: [u8; 32],
    /// The sender's static X25519 public key, used for the static key
    /// agreement.
    pub agreement_public: [u8; 32],
    /// The sender's ephemeral X25519 public key.
    pub ephemeral_public: [u8; 32],
    /// Random value that binds this session.
    pub nonce: [u8; NONCE_LEN],
}

impl Hello {
    /// Encodes the message as a protocol body.
    #[must_use]
    pub fn to_body(&self) -> Body {
        let mut body = Body::new();
        body.insert_str("device_id", &self.device_id);
        body.insert_bytes("ed_pub", &self.signing_public);
        body.insert_bytes("x_pub", &self.agreement_public);
        body.insert_bytes("eph_pub", &self.ephemeral_public);
        body.insert_bytes("nonce", &self.nonce);
        body
    }

    /// Decodes a message from a protocol body.
    ///
    /// # Errors
    ///
    /// Returns an error when a field is missing or has the wrong length.
    pub fn from_body(body: &Body) -> Result<Self> {
        let device_id = body.require_str("device_id")?.to_owned();
        let signing_public = read_key(body, "ed_pub")?;
        let agreement_public = read_key(body, "x_pub")?;
        let ephemeral_public = read_key(body, "eph_pub")?;
        let nonce_bytes = body.require_bytes("nonce")?;

        if nonce_bytes.len() != NONCE_LEN {
            return Err(CryptoError::MalformedHandshake(format!(
                "nonce must be {NONCE_LEN} bytes, got {}",
                nonce_bytes.len()
            )));
        }

        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(nonce_bytes);

        // The identifier is the hash of the signing key, so a peer cannot
        // claim somebody else's identifier.
        let expected_id = crate::crypto::identity::device_id_for(&signing_public);
        if device_id != expected_id {
            return Err(CryptoError::MalformedHandshake(
                "the device id does not match the signing key".to_owned(),
            ));
        }

        Ok(Self {
            device_id,
            signing_public,
            agreement_public,
            ephemeral_public,
            nonce,
        })
    }

    /// The canonical encoding used inside the transcript.
    ///
    /// # Errors
    ///
    /// Returns an error when the body cannot be encoded.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        Ok(self.to_body().encode()?)
    }
}

/// Round two of the handshake: the signature and the device description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityMessage {
    /// Identifier of the sending device.
    pub device_id: String,
    /// Ed25519 signature over the handshake transcript.
    pub signature: [u8; 64],
    /// Human readable device name.
    pub name: String,
    /// Device kind, for example `desktop` or `phone`.
    pub device_type: String,
    /// Plugin packet types this device can receive.
    pub capabilities_in: Vec<String>,
    /// Plugin packet types this device can send.
    pub capabilities_out: Vec<String>,
}

impl IdentityMessage {
    /// Encodes the message as a protocol body.
    #[must_use]
    pub fn to_body(&self) -> Body {
        let mut body = Body::new();
        body.insert_str("device_id", &self.device_id);
        body.insert_bytes("signature", &self.signature);
        body.insert_str("name", &self.name);
        body.insert_str("device_type", &self.device_type);
        body.insert_str_array("caps_in", &self.capabilities_in);
        body.insert_str_array("caps_out", &self.capabilities_out);
        body
    }

    /// Decodes a message from a protocol body.
    ///
    /// # Errors
    ///
    /// Returns an error when a field is missing or has the wrong length.
    pub fn from_body(body: &Body) -> Result<Self> {
        let signature_bytes = body.require_bytes("signature")?;
        if signature_bytes.len() != 64 {
            return Err(CryptoError::MalformedHandshake(format!(
                "signature must be 64 bytes, got {}",
                signature_bytes.len()
            )));
        }
        let mut signature = [0u8; 64];
        signature.copy_from_slice(signature_bytes);

        Ok(Self {
            device_id: body.require_str("device_id")?.to_owned(),
            signature,
            name: body.get_str("name").unwrap_or_default().to_owned(),
            device_type: body.get_str("device_type").unwrap_or_default().to_owned(),
            capabilities_in: body
                .get_str_array("caps_in")
                .map(|items| items.into_iter().map(str::to_owned).collect())
                .unwrap_or_default(),
            capabilities_out: body
                .get_str_array("caps_out")
                .map(|items| items.into_iter().map(str::to_owned).collect())
                .unwrap_or_default(),
        })
    }
}

/// The state of one side of the handshake.
#[derive(Debug)]
pub struct Handshake {
    identity: DeviceIdentity,
    local_hello: Hello,
    /// The ephemeral private scalar. Kept as raw bytes because
    /// `EphemeralSecret` deliberately cannot be cloned.
    ephemeral_secret: [u8; 32],
    peer_hello: Option<Hello>,
    local_identity: IdentityMessage,
    peer_identity: Option<IdentityMessage>,
}

impl Handshake {
    /// Starts a handshake, generating the ephemeral key and the nonce.
    ///
    /// # Errors
    ///
    /// Returns an error when the system random number generator is
    /// unavailable.
    pub fn new(identity: &DeviceIdentity, name: &str, device_type: &str) -> Result<Self> {
        let mut ephemeral_seed = [0u8; 32];
        getrandom::fill(&mut ephemeral_seed).map_err(|_| CryptoError::RandomnessUnavailable)?;

        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| CryptoError::RandomnessUnavailable)?;

        let ephemeral = x25519_dalek::x25519(ephemeral_seed, x25519_dalek::X25519_BASEPOINT_BYTES);

        let local_hello = Hello {
            device_id: identity.device_id(),
            signing_public: identity.signing_public(),
            agreement_public: identity.agreement_public(),
            ephemeral_public: ephemeral,
            nonce,
        };

        Ok(Self {
            identity: identity.clone(),
            local_hello,
            ephemeral_secret: ephemeral_seed,
            peer_hello: None,
            local_identity: IdentityMessage {
                device_id: identity.device_id(),
                signature: [0u8; 64],
                name: name.to_owned(),
                device_type: device_type.to_owned(),
                capabilities_in: Vec::new(),
                capabilities_out: Vec::new(),
            },
            peer_identity: None,
        })
    }

    /// Sets the capabilities this device advertises.
    pub fn set_capabilities(&mut self, incoming: Vec<String>, outgoing: Vec<String>) {
        self.local_identity.capabilities_in = incoming;
        self.local_identity.capabilities_out = outgoing;
    }

    /// The `HELLO` message to send.
    #[must_use]
    pub fn local_hello(&self) -> &Hello {
        &self.local_hello
    }

    /// Records the peer's `HELLO`.
    ///
    /// # Errors
    ///
    /// Returns an error when the peer announces our own device identifier.
    pub fn set_peer_hello(&mut self, hello: Hello) -> Result<()> {
        if hello.device_id == self.local_hello.device_id {
            return Err(CryptoError::MalformedHandshake(
                "the peer is using our own device id".to_owned(),
            ));
        }
        self.peer_hello = Some(hello);
        Ok(())
    }

    /// The peer's device identifier, known as soon as its hello arrived.
    ///
    /// # Errors
    ///
    /// Returns an error when the peer's `HELLO` has not arrived yet.
    pub fn peer_device_id(&self) -> Result<String> {
        self.peer_hello
            .as_ref()
            .map(|hello| hello.device_id.clone())
            .ok_or_else(|| CryptoError::MalformedHandshake("the peer hello is missing".to_owned()))
    }

    /// The peer's `HELLO`, once it has arrived.
    ///
    /// # Errors
    ///
    /// Returns an error when the peer's `HELLO` has not arrived yet.
    pub fn peer_hello(&self) -> Result<&Hello> {
        self.peer_hello
            .as_ref()
            .ok_or_else(|| CryptoError::MalformedHandshake("the peer hello is missing".to_owned()))
    }

    /// The handshake transcript.
    ///
    /// # Errors
    ///
    /// Returns an error when the peer's `HELLO` has not arrived yet.
    pub fn transcript(&self) -> Result<Vec<u8>> {
        let peer = self.peer_hello.as_ref().ok_or_else(|| {
            CryptoError::MalformedHandshake("the peer hello is missing".to_owned())
        })?;

        let (first, second) = if self.local_hello.device_id <= peer.device_id {
            (&self.local_hello, peer)
        } else {
            (peer, &self.local_hello)
        };

        let mut transcript = first.canonical_bytes()?;
        transcript.extend_from_slice(&second.canonical_bytes()?);
        Ok(transcript)
    }

    /// The `IDENTITY` message to send, signed over the transcript.
    ///
    /// # Errors
    ///
    /// Returns an error when the peer's `HELLO` has not arrived yet.
    pub fn local_identity_message(&self) -> Result<IdentityMessage> {
        let transcript = self.transcript()?;
        let mut message = self.local_identity.clone();
        message.signature = self.identity.sign(&transcript);
        Ok(message)
    }

    /// Verifies the peer's `IDENTITY` message and checks it against the pin.
    ///
    /// # Errors
    ///
    /// Returns an error when the signature does not verify or when the peer
    /// presents a key that does not match the pinned one.
    pub fn set_peer_identity(
        &mut self,
        message: IdentityMessage,
        pin: Option<&PinnedPeer>,
    ) -> Result<()> {
        let peer_hello = self.peer_hello.as_ref().ok_or_else(|| {
            CryptoError::MalformedHandshake("the peer hello is missing".to_owned())
        })?;

        if message.device_id != peer_hello.device_id {
            return Err(CryptoError::MalformedHandshake(
                "the identity message does not match the hello".to_owned(),
            ));
        }

        let transcript = self.transcript()?;
        DeviceIdentity::verify(&peer_hello.signing_public, &transcript, &message.signature)?;

        if let Some(pin) = pin {
            if pin.device_id != peer_hello.device_id
                || pin.signing_public != peer_hello.signing_public
                || pin.agreement_public != peer_hello.agreement_public
            {
                return Err(CryptoError::PinMismatch {
                    device_id: peer_hello.device_id.clone(),
                });
            }
        }

        self.peer_identity = Some(message);
        Ok(())
    }

    /// The peer's `IDENTITY` message, once it has been verified.
    ///
    /// # Errors
    ///
    /// Returns an error when the peer's `IDENTITY` has not arrived yet.
    pub fn peer_identity(&self) -> Result<&IdentityMessage> {
        self.peer_identity.as_ref().ok_or_else(|| {
            CryptoError::MalformedHandshake("the peer identity is missing".to_owned())
        })
    }

    /// Which side of the session this device is.
    ///
    /// The device with the lexicographically smaller identifier is the client.
    /// Both sides derive the same answer without negotiating it.
    #[must_use]
    pub fn role(&self) -> Role {
        match self.peer_hello.as_ref() {
            Some(peer) if peer.device_id < self.local_hello.device_id => Role::Client,
            _ => Role::Server,
        }
    }

    /// Derives the session keys.
    ///
    /// # Errors
    ///
    /// Returns an error when the handshake is not complete or when the key
    /// agreement fails.
    pub fn finish(&self) -> Result<Session> {
        let peer = self.peer_hello.as_ref().ok_or_else(|| {
            CryptoError::MalformedHandshake("the peer hello is missing".to_owned())
        })?;
        let peer_identity = self.peer_identity.as_ref().ok_or_else(|| {
            CryptoError::MalformedHandshake("the peer identity is missing".to_owned())
        })?;

        // The ephemeral agreement gives forward secrecy.
        let shared = x25519_dalek::x25519(self.ephemeral_secret, peer.ephemeral_public);
        if shared.iter().all(|byte| *byte == 0) {
            return Err(CryptoError::InvalidPublicKey);
        }

        // The static agreement proves the peer owns the key it claims.
        let auth = self.identity.agree(&peer.agreement_public)?;

        let transcript = self.transcript()?;

        let mut ikm = Vec::with_capacity(shared.len() + auth.len() + transcript.len());
        ikm.extend_from_slice(&shared);
        ikm.extend_from_slice(&auth);
        ikm.extend_from_slice(&transcript);

        let salt = b"cosync-v1";
        let mut client_to_server = [0u8; 32];
        let mut server_to_client = [0u8; 32];
        let mut files = [0u8; 32];

        derive_with(&ikm, salt, b"client-to-server", &mut client_to_server)?;
        derive_with(&ikm, salt, b"server-to-client", &mut server_to_client)?;
        derive_with(&ikm, salt, b"file-transfer", &mut files)?;

        let role = self.role();
        let _ = peer_identity;

        Ok(Session::new(
            role,
            client_to_server,
            server_to_client,
            files,
        ))
    }
}

/// The pinned public keys of a peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedPeer {
    /// Identifier of the peer.
    pub device_id: String,
    /// The peer's Ed25519 public key, used to verify handshake signatures.
    pub signing_public: [u8; 32],
    /// The peer's X25519 public key, used for the static key agreement.
    pub agreement_public: [u8; 32],
}

fn read_key(body: &Body, field: &'static str) -> Result<[u8; 32]> {
    let bytes = body.require_bytes(field)?;
    if bytes.len() != 32 {
        return Err(CryptoError::MalformedHandshake(format!(
            "{field} must be 32 bytes, got {}",
            bytes.len()
        )));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(bytes);
    Ok(key)
}
