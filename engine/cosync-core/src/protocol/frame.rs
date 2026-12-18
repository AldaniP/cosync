//! Wire frame codec.
//!
//! Every CoSync message on every transport is a single frame:
//!
//! ```text
//!  0        4      5      6        8                8+len
//!  +--------+-----+-----+--------+-----------------+---------+
//!  | "CSY1" | ver | type| flags  | len (u32 BE)    | body    |
//!  +--------+-----+-----+--------+-----------------+---------+
//!    magic   u8    u8     u16        u32              len bytes
//! ```
//!
//! The header is fixed size and the body length is validated against
//! [`MAX_FRAME_LEN`] *before* any allocation, so a hostile peer cannot make us
//! reserve gigabytes by announcing a huge length.

use crate::protocol::error::{ProtocolError, Result};

/// Magic bytes that start every frame.
pub const MAGIC: [u8; 4] = *b"CSY1";

/// Protocol version implemented by this build.
pub const PROTOCOL_VERSION: u8 = 1;

/// Length of the fixed frame header in bytes.
pub const HEADER_LEN: usize = 12;

/// Maximum accepted body length (128 KiB).
///
/// Bodies larger than this are rejected before allocation. Plugin payloads
/// that exceed this (file transfers) are chunked into [`PacketType::Stream`]
/// frames instead.
pub const MAX_FRAME_LEN: usize = 128 * 1024;

/// Kind of message carried by a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum PacketType {
    /// Session handshake, exchanged in both directions.
    Hello = 0x01,
    /// Device identity and capability advertisement.
    Identity = 0x02,
    /// Pairing request/response.
    Pair = 0x03,
    /// Plugin payload (clipboard, notification, share control).
    Data = 0x04,
    /// Acknowledgement and flow control window.
    Ack = 0x05,
    /// Keepalive.
    Ping = 0x06,
    /// Graceful session shutdown.
    Close = 0x07,
    /// Chunk of a file transfer.
    Stream = 0x08,
}

impl PacketType {
    /// All packet types known to this build.
    pub const ALL: [PacketType; 8] = [
        PacketType::Hello,
        PacketType::Identity,
        PacketType::Pair,
        PacketType::Data,
        PacketType::Ack,
        PacketType::Ping,
        PacketType::Close,
        PacketType::Stream,
    ];

    /// Numeric discriminant as it appears on the wire.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Short uppercase name, used in logs and in the protocol spec.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            PacketType::Hello => "HELLO",
            PacketType::Identity => "IDENTITY",
            PacketType::Pair => "PAIR",
            PacketType::Data => "DATA",
            PacketType::Ack => "ACK",
            PacketType::Ping => "PING",
            PacketType::Close => "CLOSE",
            PacketType::Stream => "STREAM",
        }
    }

    /// Whether this type participates in the session handshake and must not
    /// appear inside an encrypted session.
    #[must_use]
    pub const fn is_handshake(self) -> bool {
        matches!(
            self,
            PacketType::Hello | PacketType::Identity | PacketType::Pair
        )
    }
}

impl TryFrom<u8> for PacketType {
    type Error = ProtocolError;

    fn try_from(value: u8) -> Result<Self> {
        match value {
            0x01 => Ok(PacketType::Hello),
            0x02 => Ok(PacketType::Identity),
            0x03 => Ok(PacketType::Pair),
            0x04 => Ok(PacketType::Data),
            0x05 => Ok(PacketType::Ack),
            0x06 => Ok(PacketType::Ping),
            0x07 => Ok(PacketType::Close),
            0x08 => Ok(PacketType::Stream),
            other => Err(ProtocolError::UnknownPacketType(other)),
        }
    }
}

impl std::fmt::Display for PacketType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Bit flags carried in the frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameFlags(u16);

impl FrameFlags {
    /// No flags set.
    pub const NONE: FrameFlags = FrameFlags(0);
    /// Body is compressed.
    pub const COMPRESSED: FrameFlags = FrameFlags(0b0000_0000_0001);
    /// More frames of the same logical message follow.
    pub const MORE: FrameFlags = FrameFlags(0b0000_0000_0010);
    /// Sender expects an [`PacketType::Ack`].
    pub const ACK_REQUIRED: FrameFlags = FrameFlags(0b0000_0000_0100);

    /// All flags defined by this protocol version.
    pub const ALL: FrameFlags = FrameFlags(0b0000_0000_0111);

    /// Raw bit pattern.
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Whether every bit of `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: FrameFlags) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether no flag is set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for FrameFlags {
    type Output = FrameFlags;

    fn bitor(self, rhs: FrameFlags) -> FrameFlags {
        FrameFlags(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for FrameFlags {
    fn bitor_assign(&mut self, rhs: FrameFlags) {
        self.0 |= rhs.0;
    }
}

impl std::fmt::Display for FrameFlags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "0x{:04x}", self.0)
    }
}

/// A decoded protocol frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    version: u8,
    ptype: PacketType,
    flags: FrameFlags,
    body: Vec<u8>,
}

impl Frame {
    /// Builds a frame, rejecting bodies that exceed [`MAX_FRAME_LEN`].
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::FrameTooLarge`] when `body` is too long.
    pub fn new(ptype: PacketType, body: Vec<u8>) -> Result<Self> {
        if body.len() > MAX_FRAME_LEN {
            return Err(ProtocolError::FrameTooLarge {
                len: body.len(),
                max: MAX_FRAME_LEN,
            });
        }
        Ok(Self {
            version: PROTOCOL_VERSION,
            ptype,
            flags: FrameFlags::NONE,
            body,
        })
    }

    /// Protocol version of this frame.
    #[must_use]
    pub const fn version(&self) -> u8 {
        self.version
    }

    /// Packet type.
    #[must_use]
    pub const fn ptype(&self) -> PacketType {
        self.ptype
    }

    /// Frame flags.
    #[must_use]
    pub const fn flags(&self) -> FrameFlags {
        self.flags
    }

    /// Replaces the frame flags.
    pub fn set_flags(&mut self, flags: FrameFlags) {
        self.flags = flags;
    }

    /// Raw body bytes (CBOR encoded).
    #[must_use]
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// Consumes the frame and returns its body.
    #[must_use]
    pub fn into_body(self) -> Vec<u8> {
        self.body
    }

    /// The 12 byte header of a frame with the given body length.
    ///
    /// This is what a sealed frame uses as additional data: the receiver
    /// authenticates the header of the frame it actually received, so the
    /// sender has to build the header from the *ciphertext* length.
    #[must_use]
    pub fn header_for(ptype: PacketType, body_len: usize) -> [u8; HEADER_LEN] {
        let mut header = [0u8; HEADER_LEN];
        header[0..4].copy_from_slice(&MAGIC);
        header[4] = PROTOCOL_VERSION;
        header[5] = ptype.as_u8();
        header[6..8].copy_from_slice(&FrameFlags::NONE.bits().to_be_bytes());
        header[8..12].copy_from_slice(&(body_len as u32).to_be_bytes());
        header
    }

    /// Serializes the frame into a new buffer.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.body.len());
        self.encode_into(&mut out);
        out
    }

    /// Appends the serialized frame to `out`.
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&MAGIC);
        out.push(self.version);
        out.push(self.ptype.as_u8());
        out.extend_from_slice(&self.flags.bits().to_be_bytes());
        out.extend_from_slice(&(self.body.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.body);
    }

    /// Attempts to decode a frame from the front of `buf`.
    ///
    /// Returns [`Decode::Incomplete`] when more bytes are required, which is
    /// the normal case on a stream socket: the caller buffers and retries.
    ///
    /// # Errors
    ///
    /// Returns an error for a bad magic, an unsupported version, an unknown
    /// packet type or an oversized body.
    pub fn decode(buf: &[u8]) -> Result<Decode> {
        if buf.len() < HEADER_LEN {
            return Ok(Decode::Incomplete {
                needed: HEADER_LEN,
                have: buf.len(),
            });
        }

        let mut magic = [0u8; 4];
        magic.copy_from_slice(&buf[0..4]);
        if magic != MAGIC {
            return Err(ProtocolError::BadMagic {
                expected: MAGIC,
                found: magic,
            });
        }

        let version = buf[4];
        if version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion { version });
        }

        let ptype = PacketType::try_from(buf[5])?;

        let flags = FrameFlags(u16::from_be_bytes([buf[6], buf[7]]));
        if flags.bits() & !FrameFlags::ALL.bits() != 0 {
            // Unknown flag bits are reserved. Rejecting them keeps the
            // protocol forward compatible only when we explicitly extend
            // `FrameFlags::ALL`.
            return Err(ProtocolError::InvalidField {
                field: "flags",
                reason: format!("unknown flag bits set: {flags}"),
            });
        }

        let len = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
        if len > MAX_FRAME_LEN {
            return Err(ProtocolError::FrameTooLarge {
                len,
                max: MAX_FRAME_LEN,
            });
        }

        let total = HEADER_LEN + len;
        if buf.len() < total {
            return Ok(Decode::Incomplete {
                needed: total,
                have: buf.len(),
            });
        }

        let frame = Self {
            version,
            ptype,
            flags,
            body: buf[HEADER_LEN..total].to_vec(),
        };

        Ok(Decode::Complete {
            frame,
            consumed: total,
        })
    }

    /// Decodes exactly one frame that must be fully contained in `buf`.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::IncompleteBody`] when `buf` holds only part of
    /// a frame.
    pub fn decode_exact(buf: &[u8]) -> Result<Frame> {
        match Self::decode(buf)? {
            Decode::Complete { frame, .. } => Ok(frame),
            Decode::Incomplete { needed, have } => {
                Err(ProtocolError::IncompleteBody { needed, have })
            }
        }
    }
}

/// Outcome of a decoding attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decode {
    /// A complete frame was decoded.
    Complete {
        /// The decoded frame.
        frame: Frame,
        /// Number of bytes consumed from the input buffer.
        consumed: usize,
    },
    /// More bytes are needed before a frame can be decoded.
    Incomplete {
        /// Total number of bytes required.
        needed: usize,
        /// Bytes currently available.
        have: usize,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_empty_body() {
        let frame = Frame::new(PacketType::Ping, Vec::new()).expect("valid frame");
        let bytes = frame.encode();

        assert_eq!(bytes.len(), HEADER_LEN);
        assert_eq!(&bytes[0..4], b"CSY1");
        assert_eq!(bytes[4], PROTOCOL_VERSION);
        assert_eq!(bytes[5], PacketType::Ping.as_u8());

        let decoded = Frame::decode_exact(&bytes).expect("decodes");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn round_trip_with_body_and_flags() {
        let mut frame = Frame::new(PacketType::Data, vec![1, 2, 3, 4]).expect("valid frame");
        frame.set_flags(FrameFlags::MORE | FrameFlags::ACK_REQUIRED);

        let bytes = frame.encode();
        let decoded = Frame::decode_exact(&bytes).expect("decodes");

        assert_eq!(decoded.body(), &[1, 2, 3, 4]);
        assert!(decoded.flags().contains(FrameFlags::MORE));
        assert!(decoded.flags().contains(FrameFlags::ACK_REQUIRED));
        assert!(!decoded.flags().contains(FrameFlags::COMPRESSED));
    }

    #[test]
    fn incomplete_header_is_not_an_error() {
        let decoded = Frame::decode(b"CS").expect("no error");
        assert_eq!(
            decoded,
            Decode::Incomplete {
                needed: HEADER_LEN,
                have: 2
            }
        );
    }

    #[test]
    fn incomplete_body_is_not_an_error() {
        let frame = Frame::new(PacketType::Data, vec![9; 64]).expect("valid frame");
        let bytes = frame.encode();

        let decoded = Frame::decode(&bytes[..HEADER_LEN + 10]).expect("no error");
        assert_eq!(
            decoded,
            Decode::Incomplete {
                needed: HEADER_LEN + 64,
                have: HEADER_LEN + 10
            }
        );
    }

    #[test]
    fn bad_magic_is_rejected() {
        let mut bytes = Frame::new(PacketType::Ping, Vec::new())
            .expect("valid frame")
            .encode();
        bytes[0] = b'X';

        assert!(matches!(
            Frame::decode_exact(&bytes),
            Err(ProtocolError::BadMagic { .. })
        ));
    }

    #[test]
    fn unknown_packet_type_is_rejected() {
        let mut bytes = Frame::new(PacketType::Ping, Vec::new())
            .expect("valid frame")
            .encode();
        bytes[5] = 0x7f;

        assert!(matches!(
            Frame::decode_exact(&bytes),
            Err(ProtocolError::UnknownPacketType(0x7f))
        ));
    }

    #[test]
    fn oversized_body_is_rejected_before_allocation() {
        let mut bytes = Frame::new(PacketType::Ping, Vec::new())
            .expect("valid frame")
            .encode();
        // Announce a 1 GiB body without actually sending it.
        bytes[8..12].copy_from_slice(&(1024u32 * 1024 * 1024).to_be_bytes());

        assert!(matches!(
            Frame::decode(&bytes),
            Err(ProtocolError::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn frame_construction_rejects_oversized_body() {
        let err = Frame::new(PacketType::Stream, vec![0u8; MAX_FRAME_LEN + 1]);
        assert!(matches!(err, Err(ProtocolError::FrameTooLarge { .. })));
    }

    #[test]
    fn unknown_flag_bits_are_rejected() {
        let mut bytes = Frame::new(PacketType::Ping, Vec::new())
            .expect("valid frame")
            .encode();
        bytes[6..8].copy_from_slice(&0x8000u16.to_be_bytes());

        assert!(matches!(
            Frame::decode_exact(&bytes),
            Err(ProtocolError::InvalidField { field: "flags", .. })
        ));
    }

    #[test]
    fn the_packet_type_names_are_stable() {
        assert_eq!(PacketType::Hello.as_str(), "HELLO");
        assert_eq!(PacketType::Stream.as_str(), "STREAM");
        assert_eq!(format!("{}", PacketType::Ping), "PING");
    }

    #[test]
    fn the_flags_combine_and_report() {
        let none = FrameFlags::NONE;
        assert!(none.is_empty());

        let more = FrameFlags::MORE;
        assert!(!more.is_empty());

        // Overlapping bits: or and xor differ here, so a mutated `|` is caught.
        assert_eq!((more | more).bits(), more.bits());

        let both = more | FrameFlags::ACK_REQUIRED;
        assert!(both.contains(more));
        assert!(both.contains(FrameFlags::ACK_REQUIRED));
        assert_eq!(format!("{both}"), "0x0006");

        let mut assigned = FrameFlags::MORE;
        assigned |= FrameFlags::ACK_REQUIRED;
        assert_eq!(assigned.bits(), both.bits());
    }

    #[test]
    fn the_body_can_be_taken_out() {
        let frame = Frame::new(PacketType::Data, vec![7, 8]).expect("valid frame");
        assert_eq!(frame.into_body(), vec![7, 8]);
    }

    #[test]
    fn a_body_of_exactly_the_maximum_is_accepted() {
        // The limit is inclusive: rejecting `MAX_FRAME_LEN` itself would
        // break the largest legal frame.
        let frame = Frame::new(PacketType::Data, vec![0u8; MAX_FRAME_LEN]).expect("valid frame");
        let bytes = frame.encode();

        assert!(matches!(Frame::decode(&bytes), Ok(Decode::Complete { .. })));
    }

    #[test]
    fn consumed_length_allows_streaming() {
        let first = Frame::new(PacketType::Ping, Vec::new()).expect("valid frame");
        let second = Frame::new(PacketType::Data, vec![7]).expect("valid frame");

        let mut stream = first.encode();
        stream.extend_from_slice(&second.encode());

        let (frame, consumed) = match Frame::decode(&stream).expect("decodes") {
            Decode::Complete { frame, consumed } => (frame, consumed),
            Decode::Incomplete { .. } => panic!("expected a complete frame"),
        };

        assert_eq!(frame, first);
        assert_eq!(consumed, HEADER_LEN);

        let rest = &stream[consumed..];
        let frame = Frame::decode_exact(rest).expect("decodes");
        assert_eq!(frame, second);
    }
}
