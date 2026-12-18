//! Golden wire vectors for the CoSync protocol.
//!
//! These bytes are the contract between the macOS app, the Android shell and
//! any future implementation. If a change to the codec changes a vector, the
//! protocol changed, and that has to be a deliberate, documented decision.
//!
//! Vectors are written out by hand from the specification in `proto/SPEC.md`
//! so that an implementation bug cannot silently redefine the format.

use cosync_core::protocol::{Body, Frame, PacketType};

/// `HELLO` with an empty body.
///
/// ```text
/// 43 53 59 31   magic "CSY1"
/// 01            version
/// 01            type HELLO
/// 00 00         flags
/// 00 00 00 00   body length 0
/// ```
const HELLO_EMPTY: &str = "435359310101000000000000";

/// `DATA` carrying the plugin packet type `cosync.ping`.
///
/// ```text
/// 43 53 59 31   magic "CSY1"
/// 01            version
/// 04            type DATA
/// 00 00         flags
/// 00 00 00 0f   body length 15
/// a1            CBOR map, 1 pair
/// 61 74         text "t"
/// 6b            text, 11 bytes
/// 63 6f 73 79 6e 63 2e 70 69 6e 67   "cosync.ping"
/// ```
const DATA_PING: &str = "43535931010400000000000fa161746b636f73796e632e70696e67";

/// `PING` with an empty body.
const PING_EMPTY: &str = "435359310106000000000000";

fn hex(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    assert!(bytes.len() % 2 == 0, "hex string must have even length");

    bytes
        .chunks_exact(2)
        .map(|pair| {
            let text = std::str::from_utf8(pair).expect("ascii hex");
            u8::from_str_radix(text, 16).expect("valid hex")
        })
        .collect()
}

#[test]
fn hello_empty_matches_the_specification() {
    let frame = Frame::decode_exact(&hex(HELLO_EMPTY)).expect("decodes");

    assert_eq!(frame.ptype(), PacketType::Hello);
    assert_eq!(frame.version(), 1);
    assert!(frame.body().is_empty());
}

#[test]
fn data_ping_matches_the_specification() {
    let frame = Frame::decode_exact(&hex(DATA_PING)).expect("decodes");

    assert_eq!(frame.ptype(), PacketType::Data);

    let body = Body::decode(frame.body()).expect("decodes");
    assert_eq!(body.get_str("t"), Some("cosync.ping"));
}

#[test]
fn ping_empty_matches_the_specification() {
    let frame = Frame::decode_exact(&hex(PING_EMPTY)).expect("decodes");

    assert_eq!(frame.ptype(), PacketType::Ping);
    assert!(frame.body().is_empty());
}

#[test]
fn encoder_reproduces_the_golden_vectors() {
    let mut body = Body::new();
    body.insert_str("t", "cosync.ping");
    let frame = Frame::new(PacketType::Data, body.encode().expect("encodes")).expect("valid");

    assert_eq!(hex_to_string(&frame.encode()), DATA_PING);
}

#[test]
fn header_layout_is_stable() {
    let frame = Frame::new(PacketType::Hello, Vec::new()).expect("valid");
    let bytes = frame.encode();

    assert_eq!(&bytes[0..4], b"CSY1");
    assert_eq!(bytes[4], 1, "protocol version");
    assert_eq!(bytes[5], 0x01, "HELLO");
    assert_eq!(&bytes[6..8], &[0x00, 0x00], "flags");
    assert_eq!(&bytes[8..12], &[0x00, 0x00, 0x00, 0x00], "body length");
    assert_eq!(bytes.len(), 12, "header only");
}

#[test]
fn body_length_is_big_endian() {
    let payload = vec![0u8; 258];
    let frame = Frame::new(PacketType::Stream, payload).expect("valid");
    let bytes = frame.encode();

    assert_eq!(&bytes[8..12], &[0x00, 0x00, 0x01, 0x02]);
}

#[test]
fn packet_types_have_stable_wire_values() {
    let expected = [
        (PacketType::Hello, 0x01),
        (PacketType::Identity, 0x02),
        (PacketType::Pair, 0x03),
        (PacketType::Data, 0x04),
        (PacketType::Ack, 0x05),
        (PacketType::Ping, 0x06),
        (PacketType::Close, 0x07),
        (PacketType::Stream, 0x08),
    ];

    for (ptype, value) in expected {
        assert_eq!(ptype.as_u8(), value, "{ptype}");
    }
}

fn hex_to_string(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
