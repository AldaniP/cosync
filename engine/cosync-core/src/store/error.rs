//! Errors from the storage layer.

use thiserror::Error;

/// Result alias for storage operations.
pub type Result<T, E = StoreError> = std::result::Result<T, E>;

/// Failures while reading or writing CoSync's data.
#[derive(Debug, Error)]
pub enum StoreError {
    /// The home directory could not be determined.
    #[error("the home directory could not be determined")]
    NoHomeDirectory,

    /// The data directory could not be created.
    #[error("could not create {path}: {source}")]
    CreateDirectory {
        /// Directory that could not be created.
        path: String,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },

    /// A file could not be read or written.
    #[error("could not access {path}: {source}")]
    Io {
        /// File that could not be accessed.
        path: String,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },

    /// A stored file could not be parsed.
    #[error("the file {path} is malformed: {reason}")]
    Malformed {
        /// File that could not be parsed.
        path: String,
        /// Human readable reason.
        reason: String,
    },

    /// A stored file is not a valid CBOR map.
    #[error("the file {path} is not a CBOR map")]
    NotAMap {
        /// File that could not be parsed.
        path: String,
    },
}

impl From<crate::protocol::ProtocolError> for StoreError {
    fn from(error: crate::protocol::ProtocolError) -> Self {
        StoreError::Malformed {
            path: "<memory>".to_owned(),
            reason: error.to_string(),
        }
    }
}

impl From<crate::crypto::CryptoError> for StoreError {
    fn from(error: crate::crypto::CryptoError) -> Self {
        StoreError::Malformed {
            path: "<memory>".to_owned(),
            reason: error.to_string(),
        }
    }
}
