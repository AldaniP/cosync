//! Errors from the transport layer.

use thiserror::Error;

/// Result alias for transport operations.
pub type Result<T, E = TransportError> = std::result::Result<T, E>;

/// Failures while discovering or talking to a peer.
#[derive(Debug, Error)]
pub enum TransportError {
    /// The socket failed.
    #[error("network error: {0}")]
    Io(#[from] std::io::Error),

    /// A frame could not be read, written or parsed.
    #[error("protocol error: {0}")]
    Protocol(#[from] crate::protocol::ProtocolError),

    /// The session could not be established or used.
    #[error("cryptographic error: {0}")]
    Crypto(#[from] crate::crypto::CryptoError),

    /// The peer sent something that is not allowed in this state.
    #[error("the peer sent an unexpected message: {0}")]
    Unexpected(String),

    /// The peer is not trusted and the user has not confirmed the code yet.
    #[error("the peer {device_id} is not paired yet")]
    NotPaired {
        /// Identifier of the peer.
        device_id: String,
    },

    /// The data directory or a stored file could not be used.
    #[error("storage error: {0}")]
    Store(#[from] crate::store::StoreError),
}
