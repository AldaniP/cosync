//! The CoSync wire protocol.
//!
//! # Layers
//!
//! ```text
//! +--------------------------------------------------+
//! |  session   ChaCha20-Poly1305 AEAD (M1)           |
//! +--------------------------------------------------+
//! |  frame     "CSY1" header + CBOR body             |
//! +--------------------------------------------------+
//! |  transport LAN TCP / WAN MQTT relay (M1, M4)     |
//! +--------------------------------------------------+
//! ```
//!
//! The frame layer is transport independent: the same bytes travel over a
//! direct TCP socket on the LAN and over an MQTT topic on the WAN.

pub mod body;
pub mod error;
pub mod frame;
pub mod packet;

pub use body::Body;
pub use error::{ProtocolError, Result};
pub use frame::{
    Decode, Frame, FrameFlags, PacketType, HEADER_LEN, MAGIC, MAX_FRAME_LEN, PROTOCOL_VERSION,
};
pub use packet::{Packet, DATA_TYPE_FIELD};
