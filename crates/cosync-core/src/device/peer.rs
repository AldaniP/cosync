//! A peer we are connected to.

use crate::device::DeviceType;
use crate::transport::Scope;

/// What we know about a peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerDevice {
    /// The peer's device identifier.
    pub device_id: String,
    /// The peer's display name.
    pub name: String,
    /// The peer's device type.
    pub device_type: DeviceType,
    /// The peer's Ed25519 public key.
    pub signing_public: [u8; 32],
    /// The peer's X25519 public key.
    pub agreement_public: [u8; 32],
    /// The plugin packet types the peer can receive.
    pub capabilities_in: Vec<String>,
    /// The plugin packet types the peer can send.
    pub capabilities_out: Vec<String>,
    /// How the peer is reached: inside the local network or through the relay.
    pub scope: Scope,
}

impl PeerDevice {
    /// Builds a peer description.
    #[must_use]
    pub fn new(
        device_id: &str,
        name: &str,
        device_type: DeviceType,
        signing_public: [u8; 32],
        agreement_public: [u8; 32],
        capabilities_in: Vec<String>,
        capabilities_out: Vec<String>,
    ) -> Self {
        Self {
            device_id: device_id.to_owned(),
            name: name.to_owned(),
            device_type,
            signing_public,
            agreement_public,
            capabilities_in,
            capabilities_out,
            scope: Scope::Local,
        }
    }

    /// Records how the peer is reached.
    #[must_use]
    pub fn with_scope(mut self, scope: Scope) -> Self {
        self.scope = scope;
        self
    }

    /// Whether the peer can receive the given packet type.
    #[must_use]
    pub fn can_receive(&self, packet_type: &str) -> bool {
        self.capabilities_in.iter().any(|item| item == packet_type)
    }

    /// Whether the peer can send the given packet type.
    #[must_use]
    pub fn can_send(&self, packet_type: &str) -> bool {
        self.capabilities_out.iter().any(|item| item == packet_type)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peer_reports_what_it_can_do() {
        let peer = PeerDevice::new(
            "abcd",
            "Phone",
            DeviceType::Phone,
            [1; 32],
            [2; 32],
            vec!["cosync.clipboard.set".to_owned()],
            vec!["cosync.share.begin".to_owned()],
        );

        assert!(peer.can_receive("cosync.clipboard.set"));
        assert!(!peer.can_receive("cosync.share.begin"));
        assert!(peer.can_send("cosync.share.begin"));
        assert!(!peer.can_send("cosync.clipboard.set"));
    }
}
