//! Device state: what we know about the other end.

pub mod peer;
pub mod trust;
pub mod types;

pub use peer::PeerDevice;
pub use trust::{TrustStore, TrustedPeer};
pub use types::{DeviceType, PairState};
