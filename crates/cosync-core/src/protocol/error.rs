//! Errors produced while parsing protocol data.

use thiserror::Error;

/// Result alias for protocol operations.
pub type Result<T, E = ProtocolError> = std::result::Result<T, E>;

/// Everything that can go wrong while decoding a frame or a CBOR body.
///
/// All variants correspond to input that a remote peer can control, so they
/// are part of the normal operating surface rather than exceptional states.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    /// The buffer does not yet contain a complete header.
    #[error("incomplete header: need {needed} bytes, have {have}")]
    IncompleteHeader {
        /// Bytes required for a full header.
        needed: usize,
        /// Bytes currently available.
        have: usize,
    },

    /// The buffer does not yet contain a complete frame body.
    #[error("incomplete body: need {needed} bytes, have {have}")]
    IncompleteBody {
        /// Total bytes required for the frame.
        needed: usize,
        /// Bytes currently available.
        have: usize,
    },

    /// The frame did not start with the `CSY1` magic bytes.
    #[error("bad magic: expected {expected:?}, found {found:?}")]
    BadMagic {
        /// Expected magic bytes.
        expected: [u8; 4],
        /// Bytes actually found.
        found: [u8; 4],
    },

    /// The peer announced a protocol version we cannot speak.
    #[error("unsupported protocol version {version}")]
    UnsupportedVersion {
        /// Version announced by the peer.
        version: u8,
    },

    /// The frame carried an unknown packet type byte.
    #[error("unknown packet type 0x{0:02x}")]
    UnknownPacketType(u8),

    /// The announced body length exceeds [`crate::protocol::frame::MAX_FRAME_LEN`].
    #[error("frame body too large: {len} bytes (max {max})")]
    FrameTooLarge {
        /// Length announced by the peer.
        len: usize,
        /// Maximum accepted length.
        max: usize,
    },

    /// The body was not valid CBOR.
    #[error("invalid CBOR body: {0}")]
    InvalidCbor(String),

    /// The CBOR body decoded, but was not a map.
    #[error("body is not a CBOR map")]
    BodyNotAMap,

    /// A required field was missing or had the wrong type.
    #[error("invalid field {field:?}: {reason}")]
    InvalidField {
        /// Field name.
        field: &'static str,
        /// Human readable reason.
        reason: String,
    },
}
