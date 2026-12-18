//! Errors produced by the cryptographic layer.

use thiserror::Error;

/// Result alias for cryptographic operations.
pub type Result<T, E = CryptoError> = std::result::Result<T, E>;

/// Failures that can occur while establishing or using a session.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CryptoError {
    /// The operating system could not supply random bytes.
    #[error("the system random number generator is unavailable")]
    RandomnessUnavailable,

    /// A key derivation step failed.
    #[error("key derivation failed: {0}")]
    KeyDerivation(String),

    /// A public key was the wrong length or not a valid curve point.
    #[error("invalid public key")]
    InvalidPublicKey,

    /// A signature did not verify.
    #[error("signature verification failed")]
    InvalidSignature,

    /// The peer sent a malformed handshake message.
    #[error("malformed handshake: {0}")]
    MalformedHandshake(String),

    /// The peer presented a key that does not match the pinned one.
    #[error("the peer key does not match the pinned key for {device_id}")]
    PinMismatch {
        /// Identifier of the peer that failed the check.
        device_id: String,
    },

    /// Decryption or authentication of a frame failed.
    #[error("could not decrypt the frame")]
    DecryptionFailed,

    /// The frame counter would have overflowed.
    #[error("the session counter is exhausted")]
    CounterExhausted,

    /// The hello we just read is the one we sent, echoed back by the relay.
    #[error("the hello is our own")]
    OwnHello,

    /// A stored identity or trust record is malformed.
    #[error("malformed stored data: {0}")]
    MalformedStoredData(String),
}

impl From<crate::protocol::ProtocolError> for CryptoError {
    fn from(error: crate::protocol::ProtocolError) -> Self {
        CryptoError::MalformedHandshake(error.to_string())
    }
}
