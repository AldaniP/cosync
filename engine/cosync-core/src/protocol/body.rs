//! Typed access to CBOR encoded packet bodies.
//!
//! Bodies are CBOR maps. Binary values (public keys, nonces, signatures, file
//! chunks) are stored as native CBOR byte strings (`bstr`), never Base64, so
//! a 32-byte key costs 34 bytes on the wire instead of 44.
//!
//! Keys are restricted to `String` and stored in a [`BTreeMap`], which gives
//! deterministic encoding. That matters because the handshake transcript is
//! hashed, and two peers must produce byte-identical transcripts.

use std::collections::BTreeMap;

use ciborium::value::Value;

use crate::protocol::error::{ProtocolError, Result};

/// A CBOR map used as a packet body.
///
/// Note: `Eq` is deliberately absent because [`ciborium::value::Value`] can
/// hold a float, and floats are not `Eq`. `PartialEq` is enough for the
/// transcript hashing we do.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Body {
    map: BTreeMap<String, Value>,
}

impl Body {
    /// Creates an empty body.
    #[must_use]
    pub fn new() -> Self {
        Self {
            map: BTreeMap::new(),
        }
    }

    /// Inserts a value, replacing any previous value under the same key.
    pub fn insert(&mut self, key: impl Into<String>, value: Value) -> &mut Self {
        self.map.insert(key.into(), value);
        self
    }

    /// Inserts a text value.
    pub fn insert_str(&mut self, key: impl Into<String>, value: &str) -> &mut Self {
        self.insert(key, Value::Text(value.to_owned()))
    }

    /// Inserts a binary value as a native CBOR byte string.
    pub fn insert_bytes(&mut self, key: impl Into<String>, value: &[u8]) -> &mut Self {
        self.insert(key, Value::Bytes(value.to_vec()))
    }

    /// Inserts an unsigned integer.
    pub fn insert_u64(&mut self, key: impl Into<String>, value: u64) -> &mut Self {
        self.insert(key, Value::Integer(value.into()))
    }

    /// Inserts a signed integer.
    pub fn insert_i64(&mut self, key: impl Into<String>, value: i64) -> &mut Self {
        self.insert(key, Value::Integer(value.into()))
    }

    /// Inserts a boolean.
    pub fn insert_bool(&mut self, key: impl Into<String>, value: bool) -> &mut Self {
        self.insert(key, Value::Bool(value))
    }

    /// Inserts an array of text values.
    pub fn insert_str_array<S: AsRef<str>>(
        &mut self,
        key: impl Into<String>,
        values: &[S],
    ) -> &mut Self {
        let array = values
            .iter()
            .map(|s| Value::Text(s.as_ref().to_owned()))
            .collect();
        self.insert(key, Value::Array(array))
    }

    /// Returns the raw value stored under `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.map.get(key)
    }

    /// Whether the body contains `key`.
    #[must_use]
    pub fn contains_key(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    /// Returns a text field.
    #[must_use]
    pub fn get_str(&self, key: &str) -> Option<&str> {
        match self.map.get(key) {
            Some(Value::Text(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Returns a binary field.
    #[must_use]
    pub fn get_bytes(&self, key: &str) -> Option<&[u8]> {
        match self.map.get(key) {
            Some(Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        }
    }

    /// Returns an unsigned integer field.
    #[must_use]
    pub fn get_u64(&self, key: &str) -> Option<u64> {
        match self.map.get(key) {
            Some(Value::Integer(i)) => u64::try_from(*i).ok(),
            _ => None,
        }
    }

    /// Returns a signed integer field.
    #[must_use]
    pub fn get_i64(&self, key: &str) -> Option<i64> {
        match self.map.get(key) {
            Some(Value::Integer(i)) => i64::try_from(*i).ok(),
            _ => None,
        }
    }

    /// Returns a boolean field.
    #[must_use]
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        match self.map.get(key) {
            Some(Value::Bool(b)) => Some(*b),
            _ => None,
        }
    }

    /// Returns an array of text fields, ignoring non-text elements.
    #[must_use]
    pub fn get_str_array(&self, key: &str) -> Option<Vec<&str>> {
        match self.map.get(key) {
            Some(Value::Array(items)) => Some(
                items
                    .iter()
                    .filter_map(|v| match v {
                        Value::Text(s) => Some(s.as_str()),
                        _ => None,
                    })
                    .collect(),
            ),
            _ => None,
        }
    }

    /// Number of fields in the body.
    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether the body has no fields.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Iterates over the fields in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.map.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Iterates over the fields in key order, rendering each value in a
    /// compact human readable form.
    pub fn entries(&self) -> impl Iterator<Item = (&str, String)> {
        self.map.iter().map(|(k, v)| (k.as_str(), render(v)))
    }

    /// Encodes the body as a CBOR map.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::InvalidCbor`] if the encoder fails.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let value = Value::Map(
            self.map
                .iter()
                .map(|(k, v)| (Value::Text(k.clone()), v.clone()))
                .collect(),
        );

        let mut out = Vec::new();
        ciborium::into_writer(&value, &mut out)
            .map_err(|e| ProtocolError::InvalidCbor(e.to_string()))?;
        Ok(out)
    }

    /// Decodes a body from a CBOR map.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::InvalidCbor`] for malformed CBOR and
    /// [`ProtocolError::BodyNotAMap`] when the top level value is not a map.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let value: Value =
            ciborium::from_reader(bytes).map_err(|e| ProtocolError::InvalidCbor(e.to_string()))?;

        let Value::Map(entries) = value else {
            return Err(ProtocolError::BodyNotAMap);
        };

        let mut map = BTreeMap::new();
        for (key, value) in entries {
            let Value::Text(key) = key else {
                return Err(ProtocolError::InvalidField {
                    field: "<map key>",
                    reason: "map keys must be text".to_owned(),
                });
            };
            map.insert(key, value);
        }

        Ok(Self { map })
    }

    /// Returns a required text field.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::InvalidField`] when the field is missing or is
    /// not text.
    pub fn require_str(&self, key: &'static str) -> Result<&str> {
        self.get_str(key)
            .ok_or_else(|| ProtocolError::InvalidField {
                field: key,
                reason: "missing or not a text value".to_owned(),
            })
    }

    /// Returns a required binary field.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::InvalidField`] when the field is missing or is
    /// not a byte string.
    pub fn require_bytes(&self, key: &'static str) -> Result<&[u8]> {
        self.get_bytes(key)
            .ok_or_else(|| ProtocolError::InvalidField {
                field: key,
                reason: "missing or not a byte string".to_owned(),
            })
    }

    /// Returns a required unsigned integer field.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::InvalidField`] when the field is missing or is
    /// not a non-negative integer.
    pub fn require_u64(&self, key: &'static str) -> Result<u64> {
        self.get_u64(key)
            .ok_or_else(|| ProtocolError::InvalidField {
                field: key,
                reason: "missing or not a non-negative integer".to_owned(),
            })
    }

    /// Returns a required boolean field.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::InvalidField`] when the field is missing or is
    /// not a boolean.
    pub fn require_bool(&self, key: &'static str) -> Result<bool> {
        self.get_bool(key)
            .ok_or_else(|| ProtocolError::InvalidField {
                field: key,
                reason: "missing or not a boolean".to_owned(),
            })
    }
}

/// Renders a CBOR value in a compact, human readable form.
///
/// Binary values are shown as `h'…'` with an ellipsis once they get long, so
/// a 32 byte key does not flood a terminal.
#[must_use]
pub fn render(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Integer(i) => i128::from(*i).to_string(),
        Value::Float(f) => f.to_string(),
        Value::Text(s) => format!("{s:?}"),
        Value::Bytes(b) => {
            if b.len() <= 8 {
                let hex = b
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                format!("h'{hex}'")
            } else {
                let head = b[..8]
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                format!("h'{head}…' ({} bytes)", b.len())
            }
        }
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(render).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Map(entries) => {
            let parts: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}: {}", render(k), render(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Value::Tag(tag, inner) => format!("{tag}({})", render(inner)),
        // `Value` is `#[non_exhaustive]`: future CBOR variants must not break
        // the build, they just render opaquely.
        other => format!("<{other:?}>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_scalars() {
        assert_eq!(render(&Value::Text("hi".to_owned())), "\"hi\"");
        assert_eq!(render(&Value::Bool(true)), "true");
        assert_eq!(render(&Value::Null), "null");
    }

    #[test]
    fn renders_short_bytes_inline_and_long_bytes_truncated() {
        let short = Value::Bytes(vec![0x01, 0x02]);
        assert_eq!(render(&short), "h'0102'");

        let long = Value::Bytes(vec![0xab; 64]);
        let rendered = render(&long);

        // The hex prefix covers the first 8 bytes, i.e. 16 hex characters.
        let hex_len = rendered
            .trim_start_matches("h'")
            .split('…')
            .next()
            .unwrap_or_default()
            .len();
        assert_eq!(hex_len, 16, "{rendered}");
        assert!(rendered.ends_with("(64 bytes)"), "{rendered}");
    }

    #[test]
    fn the_accessors_report_the_map() {
        let mut body = Body::new();
        assert!(body.is_empty());
        assert_eq!(body.len(), 0);
        assert!(!body.contains_key("x"));
        assert_eq!(body.iter().count(), 0);
        assert_eq!(body.entries().count(), 0);

        body.insert_str("x", "1");
        assert!(!body.is_empty());
        assert_eq!(body.len(), 1);
        assert!(body.contains_key("x"));

        // The content, not just the count: an iterator that yields
        // something else must fail too.
        assert_eq!(
            body.iter().map(|(key, _)| key).collect::<Vec<_>>(),
            vec!["x"]
        );
        assert_eq!(
            body.entries().collect::<Vec<_>>(),
            vec![("x", "\"1\"".to_owned())]
        );
    }

    #[test]
    fn a_required_bool_is_read_both_ways() {
        let mut body = Body::new();
        body.insert_bool("flag", true);
        assert!(body.require_bool("flag").expect("present"));

        body.insert_bool("flag", false);
        assert!(!body.require_bool("flag").expect("present"));

        assert!(Body::new().require_bool("flag").is_err());
    }

    #[test]
    fn round_trip_text_and_numbers() {
        let mut body = Body::new();
        body.insert_str("name", "MacBook");
        body.insert_u64("size", 4096);
        body.insert_i64("offset", -12);
        body.insert_bool("replyable", true);

        let bytes = body.encode().expect("encodes");
        let decoded = Body::decode(&bytes).expect("decodes");

        assert_eq!(decoded.get_str("name"), Some("MacBook"));
        assert_eq!(decoded.get_u64("size"), Some(4096));
        assert_eq!(decoded.get_i64("offset"), Some(-12));
        assert_eq!(decoded.get_bool("replyable"), Some(true));
    }

    #[test]
    fn binary_is_stored_as_native_byte_string() {
        let mut body = Body::new();
        let key = [0xABu8; 32];
        body.insert_bytes("signing_pub", &key);

        let bytes = body.encode().expect("encodes");

        // A 32 byte CBOR byte string (major type 2) uses the two byte header
        // 0x58 0x20 followed by the payload. If this ever becomes a text
        // string (Base64), the wire format regressed.
        let offset = bytes
            .windows(2)
            .position(|w| w == [0x58, 0x20])
            .expect("expected a native 32-byte CBOR byte string");
        assert_eq!(&bytes[offset + 2..offset + 34], key.as_slice());

        let decoded = Body::decode(&bytes).expect("decodes");
        assert_eq!(decoded.get_bytes("signing_pub"), Some(key.as_slice()));
    }

    #[test]
    fn byte_string_is_smaller_than_base64() {
        let raw = [0x11u8; 32];
        let mut body = Body::new();
        body.insert_bytes("k", &raw);
        let cbor_len = body.encode().expect("encodes").len();

        let base64_len = 44; // 32 bytes -> 44 base64 characters
        assert!(
            cbor_len < base64_len,
            "cbor {cbor_len} vs base64 {base64_len}"
        );
    }

    #[test]
    fn string_array_round_trips() {
        let mut body = Body::new();
        body.insert_str_array("caps", &["cosync.clipboard.set", "cosync.share.begin"]);

        let bytes = body.encode().expect("encodes");
        let decoded = Body::decode(&bytes).expect("decodes");

        assert_eq!(
            decoded.get_str_array("caps"),
            Some(vec!["cosync.clipboard.set", "cosync.share.begin"])
        );
    }

    #[test]
    fn encoding_is_deterministic() {
        let mut a = Body::new();
        a.insert_str("z", "last");
        a.insert_str("a", "first");

        let mut b = Body::new();
        b.insert_str("a", "first");
        b.insert_str("z", "last");

        assert_eq!(a.encode().expect("encodes"), b.encode().expect("encodes"));
    }

    #[test]
    fn wrong_type_yields_none_not_a_panic() {
        let mut body = Body::new();
        body.insert_str("name", "x");

        assert_eq!(body.get_u64("name"), None);
        assert_eq!(body.get_bytes("name"), None);
        assert_eq!(body.get_bool("name"), None);
        assert_eq!(body.get_str_array("name"), None);
    }

    #[test]
    fn missing_required_field_is_an_error() {
        let body = Body::new();
        assert!(matches!(
            body.require_str("device_id"),
            Err(ProtocolError::InvalidField {
                field: "device_id",
                ..
            })
        ));
    }

    #[test]
    fn non_map_body_is_rejected() {
        let mut buf = Vec::new();
        ciborium::into_writer(&Value::Text("not a map".to_owned()), &mut buf).expect("encodes");

        assert!(matches!(
            Body::decode(&buf),
            Err(ProtocolError::BodyNotAMap)
        ));
    }

    #[test]
    fn malformed_cbor_is_rejected() {
        assert!(matches!(
            Body::decode(&[0xff, 0xff, 0xff]),
            Err(ProtocolError::InvalidCbor(_))
        ));
    }
}
