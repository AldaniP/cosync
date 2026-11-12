//! Device state: what we know about the other end.

pub mod trust;
pub mod types;

pub use trust::{TrustStore, TrustedPeer};
pub use types::{DeviceType, PairState};
