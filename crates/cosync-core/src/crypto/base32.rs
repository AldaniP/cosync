//! Base32 (RFC 4648) in the lowercase alphabet.
//!
//! Device identifiers are Base32 so they are case insensitive and free of
//! characters that would be awkward in a file name, a topic name or a URL.
//!
//! Implemented here rather than pulled in as a dependency: it is a few dozen
//! lines and the project is deliberate about its dependency footprint.

const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

/// Encodes `data` as lowercase Base32 without padding.
///
/// # Errors
///
/// Returns an error when the input is longer than the format can address.
pub fn encode(data: &[u8]) -> crate::crypto::error::Result<String> {
    const MAX_BYTES: usize = 1024 * 1024;
    if data.len() > MAX_BYTES {
        return Err(crate::crypto::error::CryptoError::KeyDerivation(
            "base32 input is too large".to_owned(),
        ));
    }

    let mut out = String::with_capacity(data.len().div_ceil(5) * 8);

    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;

    for byte in data {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;

        while bits >= 5 {
            bits -= 5;
            let index = ((buffer >> bits) & 0x1f) as usize;
            out.push(ALPHABET[index] as char);
        }
    }

    if bits > 0 {
        let index = ((buffer << (5 - bits)) & 0x1f) as usize;
        out.push(ALPHABET[index] as char);
    }

    Ok(out)
}

/// Decodes a lowercase Base32 string.
///
/// # Errors
///
/// Returns an error when the input contains a character outside the
/// alphabet or has an impossible length.
pub fn decode(text: &str) -> crate::crypto::error::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 5 / 8);

    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;

    for character in text.chars() {
        // The alphabet is lowercase letters plus the digits 2 to 7. Uppercase
        // is rejected on purpose so that identifiers stay case insensitive.
        if !character.is_ascii_lowercase() && !character.is_ascii_digit() {
            return Err(crate::crypto::error::CryptoError::MalformedStoredData(
                format!("invalid base32 character {character:?}"),
            ));
        }

        let byte = character as u8;
        let value = ALPHABET.iter().position(|c| *c == byte).ok_or_else(|| {
            crate::crypto::error::CryptoError::MalformedStoredData(format!(
                "invalid base32 character {character:?}"
            ))
        })?;

        buffer = (buffer << 5) | value as u32;
        bits += 5;

        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4648 test vectors, lowercased.
    const VECTORS: [(&str, &str); 6] = [
        ("", ""),
        ("f", "my"),
        ("fo", "mzxq"),
        ("foo", "mzxw6"),
        ("foob", "mzxw6yq"),
        ("fooba", "mzxw6ytb"),
    ];

    #[test]
    fn matches_rfc4648_vectors() {
        for (plain, encoded) in VECTORS {
            let bytes = plain.as_bytes();
            assert_eq!(encode(bytes).unwrap(), encoded, "encoding {plain:?}");
            assert_eq!(decode(encoded).unwrap(), bytes, "decoding {encoded:?}");
        }
    }

    #[test]
    fn round_trips_random_data() {
        let data: Vec<u8> = (0..=255u8).collect();
        let encoded = encode(&data).unwrap();
        assert_eq!(decode(&encoded).unwrap(), data);
    }

    #[test]
    fn rejects_uppercase() {
        assert!(decode("MZXW6YTBOI").is_err());
    }

    #[test]
    fn rejects_invalid_characters() {
        assert!(decode("mzxw6yt!").is_err());
    }

    #[test]
    fn encodes_to_the_expected_length() {
        // 32 base32 characters carry 160 bits.
        let data = [0xABu8; 20];
        assert_eq!(encode(&data).unwrap().len(), 32);
    }
}
