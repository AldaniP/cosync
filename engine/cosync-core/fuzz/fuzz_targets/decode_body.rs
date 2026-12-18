#![no_main]

use libfuzzer_sys::fuzz_target;

// The CBOR body of every frame: arbitrary bytes go in, a map or an error
// comes out.
fuzz_target!(|data: &[u8]| {
    let _ = cosync_core::protocol::Body::decode(data);
});
