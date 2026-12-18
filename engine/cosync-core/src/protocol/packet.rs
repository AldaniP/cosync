//! Logical packets: a packet type plus a CBOR body.

use crate::protocol::body::Body;
use crate::protocol::error::Result;
use crate::protocol::frame::{Frame, PacketType};

/// Field name used inside [`PacketType::Data`] bodies to carry the plugin
/// packet type, for example `cosync.clipboard.set`.
pub const DATA_TYPE_FIELD: &str = "t";

/// A protocol message.
#[derive(Debug, Clone, PartialEq)]
pub struct Packet {
    ptype: PacketType,
    body: Body,
}

impl Packet {
    /// Creates a packet with an empty body.
    #[must_use]
    pub fn new(ptype: PacketType) -> Self {
        Self {
            ptype,
            body: Body::new(),
        }
    }

    /// Creates a packet with the given body.
    #[must_use]
    pub fn with_body(ptype: PacketType, body: Body) -> Self {
        Self { ptype, body }
    }

    /// Creates a plugin packet, i.e. a [`PacketType::Data`] frame whose body
    /// carries the plugin packet type.
    #[must_use]
    pub fn data(plugin_type: &str) -> Self {
        let mut body = Body::new();
        body.insert_str(DATA_TYPE_FIELD, plugin_type);
        Self::with_body(PacketType::Data, body)
    }

    /// Packet type.
    #[must_use]
    pub const fn ptype(&self) -> PacketType {
        self.ptype
    }

    /// Body.
    #[must_use]
    pub const fn body(&self) -> &Body {
        &self.body
    }

    /// Mutable body.
    pub fn body_mut(&mut self) -> &mut Body {
        &mut self.body
    }

    /// For [`PacketType::Data`] packets, the plugin packet type.
    #[must_use]
    pub fn plugin_type(&self) -> Option<&str> {
        self.body.get_str(DATA_TYPE_FIELD)
    }

    /// Serializes the packet into a frame.
    ///
    /// # Errors
    ///
    /// Returns an error when the body cannot be encoded or exceeds the maximum
    /// frame length.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let body = self.body.encode()?;
        let frame = Frame::new(self.ptype, body)?;
        Ok(frame.encode())
    }

    /// Decodes a packet from a complete frame.
    ///
    /// # Errors
    ///
    /// Returns an error when the body is not a valid CBOR map.
    pub fn from_frame(frame: Frame) -> Result<Self> {
        let body = Body::decode(frame.body())?;
        Ok(Self {
            ptype: frame.ptype(),
            body,
        })
    }

    /// Decodes a packet from a buffer holding exactly one frame.
    ///
    /// # Errors
    ///
    /// Returns an error when the buffer does not hold exactly one frame or the
    /// body is malformed.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let frame = Frame::decode_exact(bytes)?;
        Self::from_frame(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::frame::PacketType;

    #[test]
    fn round_trip() {
        let mut packet = Packet::data("cosync.clipboard.set");
        packet.body_mut().insert_str("text", "hello world");

        let bytes = packet.encode().expect("encodes");
        let decoded = Packet::decode(&bytes).expect("decodes");

        assert_eq!(decoded.ptype(), PacketType::Data);
        assert_eq!(decoded.plugin_type(), Some("cosync.clipboard.set"));
        assert_eq!(decoded.body().get_str("text"), Some("hello world"));
    }

    #[test]
    fn non_data_packets_have_no_plugin_type() {
        let packet = Packet::new(PacketType::Ping);
        assert_eq!(packet.plugin_type(), None);
    }

    #[test]
    fn handshake_packets_are_classified() {
        assert!(PacketType::Hello.is_handshake());
        assert!(PacketType::Identity.is_handshake());
        assert!(PacketType::Pair.is_handshake());
        assert!(!PacketType::Data.is_handshake());
        assert!(!PacketType::Stream.is_handshake());
    }
}
