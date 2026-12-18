//! Cryptography for the CoSync session layer.
//!
//! The design is deliberately small:
//!
//! * one master seed per device, from which the signing and agreement keys
//!   are derived,
//! * a symmetric two round handshake that yields a transcript,
//! * three session keys derived from that transcript, one of which is
//!   reserved for file transfers,
//! * a six digit code derived from the same transcript, used to confirm the
//!   first pairing.
//!
//! See `proto/SPEC.md` for the normative description.

pub mod base32;
pub mod error;
pub mod handshake;
pub mod identity;
pub mod sas;
pub mod session;
pub mod wan;

pub use error::{CryptoError, Result};
pub use handshake::{Handshake, Hello, IdentityMessage, PinnedPeer};
pub use identity::DeviceIdentity;
pub use sas::short_auth_string;
pub use session::{Role, Session, SessionReceiver, SessionSender};
pub use wan::{derive_pair_secret, PairSecret, WanHandshake};
