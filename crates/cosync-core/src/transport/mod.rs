//! Transports and the addresses they can reach a peer on.
//!
//! CoSync talks to a peer over more than one kind of link. The point of this
//! module is that a device is never tied to a single one: a LAN link and a
//! WAN link can be alive at the same time, and the link selector in
//! [`link`] picks whichever is cheaper at the moment.

pub mod error;
pub mod frame_io;
pub mod lan;
pub mod link;
pub mod wan;

use std::net::SocketAddr;

pub use error::{Result, TransportError};
pub use link::LinkSelector;
pub use wan::WanTransport;

/// Which kind of transport an endpoint belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransportId {
    /// A direct connection inside the local network.
    Lan,
    /// A connection that leaves the local network.
    Wan,
    /// An address the user typed in by hand.
    Manual,
}

impl TransportId {
    /// The name used in logs.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            TransportId::Lan => "lan",
            TransportId::Wan => "wan",
            TransportId::Manual => "manual",
        }
    }
}

/// How far away a peer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Scope {
    /// Inside the local network: a few milliseconds away, no third party.
    Local,
    /// Somewhere else: at least one relay or NAT in between.
    Internet,
}

impl Scope {
    /// The name used in logs.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Scope::Local => "local",
            Scope::Internet => "internet",
        }
    }
}

/// A place a peer can be reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Which transport this endpoint belongs to.
    pub transport: TransportId,
    /// The address to connect to.
    pub addr: SocketAddr,
    /// How far away this endpoint is.
    pub scope: Scope,
}

impl Endpoint {
    /// Builds an endpoint.
    #[must_use]
    pub const fn new(transport: TransportId, addr: SocketAddr, scope: Scope) -> Self {
        Self {
            transport,
            addr,
            scope,
        }
    }
}

/// The plugin packet types a device can receive and send.
///
/// They are advertised in the handshake, so a peer knows which features are
/// worth offering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// The packet types this device can receive.
    pub incoming: Vec<String>,
    /// The packet types this device can send.
    pub outgoing: Vec<String>,
}

/// A way of reaching peers.
pub trait Transport: Send + Sync {
    /// Which transport this is.
    fn id(&self) -> TransportId;

    /// How far the peers of this transport are.
    fn scope(&self) -> Scope;
}
