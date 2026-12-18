#![no_main]

use cosync_core::crypto::handshake::{Hello, IdentityMessage};
use cosync_core::protocol::Body;
use libfuzzer_sys::fuzz_target;

// The handshake messages are parsed from a peer before anything is
// authenticated. A valid CBOR body with hostile fields must be refused
// cleanly, never panic (wrong lengths, non-text keys, bad device ids...).
fuzz_target!(|data: &[u8]| {
    if let Ok(body) = Body::decode(data) {
        let _ = Hello::from_body(&body);
        let _ = IdentityMessage::from_body(&body);
    }
});
