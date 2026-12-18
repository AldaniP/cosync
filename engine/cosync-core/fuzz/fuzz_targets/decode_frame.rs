#![no_main]

use libfuzzer_sys::fuzz_target;

// The frame parser is the first thing a hostile peer reaches. Any input must
// end in a decoded frame or an error, never a panic or an allocation storm.
fuzz_target!(|data: &[u8]| {
    let _ = cosync_core::protocol::Frame::decode(data);
});
