//! # cosync-core
//!
//! UI-agnostic core of the CoSync protocol stack. Nothing in this crate may
//! depend on a windowing system, an Android SDK or a command line: the same
//! code has to run inside the macOS menu bar app, the headless daemon and the
//! Android JNI bridge.
//!
//! ## Module map
//!
//! | Module | Responsibility |
//! |---|---|
//! | [`protocol`] | Wire frame codec (`CSY1`), CBOR bodies, packet types |
//! | `crypto` | Device identity, session handshake, AEAD session keys (M1) |
//! | `transport` | LAN/WAN transports and the link selector (M1/M4) |
//! | `device` | Device state, pairing state machine, trust store (M1) |
//! | `plugin` | Plugin trait and the three v1 plugins (M2/M3/M6) |
//! | `store` | On-disk configuration and pinned keys (M1) |
//! | `ffi` | JNI surface for the Android shell (M5) |
//!
//! ## Trust model
//!
//! Every byte that crosses a socket is untrusted. Parsing code never
//! unwraps, never trusts a length field without checking it against
//! [`protocol::frame::MAX_FRAME_LEN`], and never allocates based on an
//! attacker-controlled length before the bound check has passed.

#![deny(unsafe_code)]
#![warn(missing_debug_implementations)]

pub mod crypto;
pub mod device;
#[cfg(feature = "jni")]
pub mod ffi;
pub mod node;
pub mod pairing;
pub mod plugin;
pub mod protocol;
pub mod store;
pub mod transport;

pub use crypto::{CryptoError, DeviceIdentity, Handshake, Role, Session};
pub use device::{DeviceType, PairState, TrustStore, TrustedPeer};
pub use protocol::{Body, Frame, FrameFlags, Packet, PacketType, ProtocolError};
pub use transport::{Endpoint, LinkSelector, Scope, TransportId};
