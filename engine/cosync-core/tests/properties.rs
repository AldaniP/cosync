//! Property based tests for the parsers and the session.
//!
//! These are the automated bug hunt: instead of a few hand written cases,
//! random inputs are checked against invariants, and the parsers are fed
//! arbitrary bytes to prove they never panic. Every property here is a
//! `proptest` case, so a failure prints the exact input that broke it.

use ciborium::value::Value;
use cosync_core::crypto::base32;
use cosync_core::crypto::session::{Role, Session};
use cosync_core::protocol::{Body, Frame, PacketType};
use proptest::prelude::*;

fn packet_type() -> impl Strategy<Value = PacketType> {
    prop::sample::select(PacketType::ALL.to_vec())
}

fn arbitrary_value() -> impl Strategy<Value = Value> {
    prop_oneof![
        any::<bool>().prop_map(Value::Bool),
        any::<u64>().prop_map(|value| Value::Integer(value.into())),
        any::<i64>().prop_map(|value| Value::Integer(value.into())),
        ".{0,16}".prop_map(Value::Text),
        proptest::collection::vec(any::<u8>(), 0..=32).prop_map(Value::Bytes),
    ]
}

proptest! {
    #[test]
    fn a_frame_round_trips(
        ptype in packet_type(),
        body in proptest::collection::vec(any::<u8>(), 0..=8192),
    ) {
        let frame = Frame::new(ptype, body.clone()).expect("within the limit");
        let encoded = frame.encode();
        let decoded = Frame::decode_exact(&encoded).expect("decodes");

        prop_assert_eq!(decoded.ptype(), ptype);
        prop_assert_eq!(decoded.body(), body.as_slice());
    }

    #[test]
    fn decoding_arbitrary_bytes_never_panics(
        bytes in proptest::collection::vec(any::<u8>(), 0..=512),
    ) {
        // The parsers are the first thing a hostile peer reaches: any input
        // must end in a value or an error, never a panic.
        let _ = Frame::decode(&bytes);
        let _ = Body::decode(&bytes);
    }

    #[test]
    fn a_body_round_trips(
        entries in proptest::collection::btree_map("[a-z]{1,8}", arbitrary_value(), 0..=16),
    ) {
        let mut body = Body::new();
        for (key, value) in entries {
            body.insert(key, value);
        }

        let encoded = body.encode().expect("encodes");
        let decoded = Body::decode(&encoded).expect("decodes");

        prop_assert_eq!(decoded, body);
    }

    #[test]
    fn base32_round_trips(data in proptest::collection::vec(any::<u8>(), 0..=256)) {
        let encoded = base32::encode(&data).expect("encodes");
        let decoded = base32::decode(&encoded).expect("decodes");

        prop_assert_eq!(decoded, data);
    }

    #[test]
    fn the_session_delivers_every_frame_in_order(
        keys in proptest::collection::vec(any::<u64>(), 1..=16),
    ) {
        let client_to_server = [0x11u8; 32];
        let server_to_client = [0x22u8; 32];
        let files = [0x33u8; 32];

        let (mut sender, _) =
            Session::new(Role::Client, client_to_server, server_to_client, files).split();
        let (_, mut receiver) =
            Session::new(Role::Server, client_to_server, server_to_client, files).split();

        let header = [0u8; 12];
        let sealed: Vec<(Vec<u8>, Vec<u8>)> = (0..keys.len())
            .map(|index| {
                let message = (index as u32).to_be_bytes().to_vec();
                let wire = sender.seal(&header, &message).expect("seals");
                (wire, message)
            })
            .collect();

        // A proper permutation of the frames, from the random sort keys.
        let mut order: Vec<usize> = (0..keys.len()).collect();
        order.sort_by_key(|&index| keys[index]);

        // Feed the frames in that shuffled order; the session buffers the
        // early ones and hands everything out in the original order.
        let mut received: Vec<Vec<u8>> = Vec::new();
        for index in order {
            match receiver.open(&header, &sealed[index].0, PacketType::Data) {
                Ok(Some((_, body))) => received.push(body),
                Ok(None) => {}
                Err(error) => prop_assert!(false, "frame {index} was refused: {error}"),
            }
            while let Some((_, body)) = receiver.next_ready() {
                received.push(body);
            }
        }

        let expected: Vec<Vec<u8>> = (0..keys.len())
            .map(|index| (index as u32).to_be_bytes().to_vec())
            .collect();
        prop_assert_eq!(received, expected);
    }
}
