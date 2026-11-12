//! The short authentication string.
//!
//! After the handshake both devices show the same six digit code. The user
//! compares them (or confirms a prompt on both screens) and the peer's keys
//! are pinned. Later connections are authenticated silently against the pin.
//!
//! The code is derived from the handshake transcript, so both sides compute
//! the same value without any extra communication, and it changes with every
//! session. That makes it useless for an attacker to replay later.

use crate::crypto::error::Result;

/// Number of digits in the short authentication string.
pub const SAS_DIGITS: usize = 6;

/// Salt used when deriving the code.
const SAS_SALT: &[u8] = b"cosync-verify";

/// Info string used when deriving the code.
const SAS_INFO: &[u8] = b"sas";

/// Derives the six digit short authentication string from a transcript.
///
/// # Errors
///
/// Returns an error when the key derivation fails.
pub fn short_auth_string(transcript: &[u8]) -> Result<String> {
    let mut output = [0u8; 8];
    crate::crypto::identity::derive_with(transcript, SAS_SALT, SAS_INFO, &mut output)?;

    // The modulo bias is about 2^-32 and irrelevant for a code a human
    // compares, but taking eight bytes keeps it negligible regardless.
    let value = u64::from_be_bytes(output) % 1_000_000;

    Ok(format!("{value:0SAS_DIGITS$}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_has_six_digits() {
        for index in 0..64u8 {
            let transcript = [index; 64];
            let sas = short_auth_string(&transcript).expect("derives");
            assert_eq!(sas.len(), SAS_DIGITS, "{sas}");
            assert!(sas.chars().all(|c| c.is_ascii_digit()), "{sas}");
        }
    }

    #[test]
    fn is_deterministic() {
        let transcript = b"a fixed transcript";
        let a = short_auth_string(transcript).expect("derives");
        let b = short_auth_string(transcript).expect("derives");
        assert_eq!(a, b);
    }

    #[test]
    fn differs_between_transcripts() {
        let a = short_auth_string(b"transcript one").expect("derives");
        let b = short_auth_string(b"transcript two").expect("derives");
        assert_ne!(a, b);
    }

    #[test]
    fn is_padded_with_leading_zeros() {
        // There is a 1 in 1000 chance of a code below 100000, so this test
        // checks the formatting rather than a specific value.
        let sas = short_auth_string(b"padding").expect("derives");
        assert!(sas.starts_with('0') || sas.parse::<u32>().expect("numeric") >= 100_000);
    }
}
