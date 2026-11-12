//! The blinded topic a pair of devices talks on.
//!
//! The topic name is the only thing the broker sees, and any anonymous
//! client may subscribe to any topic it can name. So the topic has to be
//! unguessable: it is derived from the secret the two devices share, and it
//! is not derivable by anyone else.
//!
//! ```text
//! topic = "cosync/v1/box/" + hex(HMAC-SHA256(K_pair, "cosync-v1/wan-box" || device_id || hour))
//! ```
//!
//! Two properties matter:
//!
//! * the topic changes every hour, so a stranger cannot watch a device's
//!   traffic for a whole day and build a picture of it,
//! * the topic says nothing about who is on it, so the broker cannot tell
//!   two devices apart, and cannot tell that the same two devices were
//!   talking yesterday either.
//!
//! # One topic per direction
//!
//! Each device has its own topic: it publishes on the topic that carries its
//! own identifier and subscribes to the topic that carries the identifier of
//! the peer. The broker then never hands a device its own messages back.
//!
//! That matters more than it looks. A broker delivers a published message to
//! every subscriber of the topic, including the publisher. If both devices
//! shared one topic, each would receive its own frames, and the frame counter
//! would run ahead on the wrong side, so every real frame would fail to
//! decrypt.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::crypto::wan::PairSecret;

/// The prefix every CoSync topic starts with.
pub const TOPIC_PREFIX: &str = "cosync/v1/box/";

/// The label that keeps this topic separate from any other use of the same
/// secret.
const LABEL: &[u8] = b"cosync-v1/wan-box";

/// The length of the topic suffix, in bytes.
const SUFFIX_LEN: usize = 16;

/// How long a topic stays the same, in seconds.
pub const ROTATION: u64 = 60 * 60;

/// The bucket a moment belongs to.
#[must_use]
pub fn bucket(now_seconds: u64) -> u64 {
    now_seconds / ROTATION
}

/// The topic a device uses in the given bucket.
///
/// Both devices derive both topics from the same secret, without talking to
/// each other.
#[must_use]
pub fn topic_for(pair_secret: &PairSecret, device_id: &str, bucket: u64) -> String {
    let mut mac =
        <Hmac<Sha256>>::new_from_slice(pair_secret).expect("HMAC accepts a key of any length");
    mac.update(LABEL);
    mac.update(device_id.as_bytes());
    mac.update(&bucket.to_be_bytes());

    let digest = mac.finalize().into_bytes();

    let mut topic = String::with_capacity(TOPIC_PREFIX.len() + SUFFIX_LEN * 2);
    topic.push_str(TOPIC_PREFIX);
    for byte in &digest[..SUFFIX_LEN] {
        use std::fmt::Write as _;
        let _ = write!(topic, "{byte:02x}");
    }
    topic
}

/// The topic a device uses right now.
#[must_use]
pub fn current_topic(pair_secret: &PairSecret, device_id: &str) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    topic_for(pair_secret, device_id, bucket(now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_topic_depends_only_on_the_secret_the_device_and_the_bucket() {
        let a = topic_for(&[1; 32], "aaaa", 100);
        let b = topic_for(&[1; 32], "aaaa", 100);
        assert_eq!(a, b);
    }

    #[test]
    fn the_topic_changes_every_hour() {
        let first = topic_for(&[1; 32], "aaaa", 100);
        let second = topic_for(&[1; 32], "aaaa", 101);
        assert_ne!(first, second);
    }

    #[test]
    fn different_pairs_get_different_topics() {
        let a = topic_for(&[1; 32], "aaaa", 100);
        let b = topic_for(&[2; 32], "aaaa", 100);
        assert_ne!(a, b);
    }

    #[test]
    fn the_two_devices_of_a_pair_get_different_topics() {
        // This is what keeps a device from receiving its own messages.
        let a = topic_for(&[1; 32], "aaaa", 100);
        let b = topic_for(&[1; 32], "zzzz", 100);
        assert_ne!(a, b);
    }

    #[test]
    fn the_topic_carries_no_information_about_the_devices() {
        let topic = topic_for(&[7; 32], "aaaa", 100);
        assert!(topic.starts_with(TOPIC_PREFIX));
        assert_eq!(topic.len(), TOPIC_PREFIX.len() + SUFFIX_LEN * 2);
        assert!(topic[TOPIC_PREFIX.len()..]
            .chars()
            .all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn the_suffix_looks_random() {
        // A short run of buckets should not produce neighbouring topics.
        let mut seen = std::collections::HashSet::new();
        for bucket in 0..1000 {
            assert!(seen.insert(topic_for(&[3; 32], "aaaa", bucket)));
        }
    }

    #[test]
    fn the_bucket_changes_every_hour() {
        assert_eq!(bucket(0), 0);
        assert_eq!(bucket(3599), 0);
        assert_eq!(bucket(3600), 1);
        assert_eq!(bucket(7199), 1);
        assert_eq!(bucket(7200), 2);
    }
}
