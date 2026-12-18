//! The local network transport.
//!
//! Two parts: [`discovery`] finds peers, [`link`] talks to them.

pub mod discovery;
pub mod link;

pub use discovery::{Announcement, Discovery, DISCOVERY_PORT};
pub use link::{Link, LinkReader, LinkWriter, PeerInfo};
