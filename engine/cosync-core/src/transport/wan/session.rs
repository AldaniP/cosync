//! A session with a peer that is reached through a relay.
//!
//! The session works in three steps:
//!
//! 1. both sides publish a hello on the blinded topic,
//! 2. the hellos are exchanged and the session keys are derived,
//! 3. from then on the frames are sealed and published like any other
//!    message.
//!
//! A hello is marked with a magic of its own, so it can never be mistaken
//! for a sealed frame.

use crate::crypto::session::{SessionReceiver, SessionSender, TAG_LEN};
use crate::crypto::wan::{PairSecret, WanHandshake};
use crate::protocol::frame::{Decode, Frame, PacketType, HEADER_LEN};
use crate::protocol::Packet;
use crate::transport::error::Result;
use crate::transport::wan::topic;
use std::collections::VecDeque;

/// The bytes that start a hello.
pub const HELLO_MAGIC: [u8; 2] = *b"CH";

/// How many repeated hellos the smaller side waits before it adopts a new one.
///
/// The larger side adopts at once. The smaller one waits, so that the two
/// cannot keep answering each other's fresh hellos, but it must not wait
/// forever in case the larger side was the one that restarted.
pub const ADOPT_AFTER: u32 = 3;

/// A session with a peer across the relay.
#[derive(Debug)]
pub struct WanSession {
    pair_secret: PairSecret,
    my_device_id: String,
    peer_device_id: String,
    peer_name: String,
    handshake: WanHandshake,
    sender: Option<SessionSender>,
    receiver: Option<SessionReceiver>,
    sas: Option<String>,
    /// The fingerprints of the messages that were handled recently.
    ///
    /// A message is published to every broker, so a peer receives it once
    /// per broker. The copies are identical, and the second copy would
    /// otherwise move the receive counter past the frame that follows it.
    recent: VecDeque<[u8; 8]>,
    /// The salt of the peer's hello the current session was built from.
    peer_salt: Option<Vec<u8>>,
    /// The capabilities we advertise when we start over.
    capabilities_in: Vec<String>,
    capabilities_out: Vec<String>,
    /// Set when an established session was replaced by a fresh handshake.
    restarted: bool,
    /// The new salt that is being waited out, and for how long.
    pending_salt: Option<Vec<u8>>,
    pending_count: u32,
}

impl WanSession {
    /// Starts a session with a peer.
    ///
    /// # Errors
    ///
    /// Returns an error when the system random number generator is
    /// unavailable.
    pub fn new(
        pair_secret: PairSecret,
        device_id: &str,
        peer_device_id: &str,
        peer_name: &str,
        capabilities_in: Vec<String>,
        capabilities_out: Vec<String>,
    ) -> Result<Self> {
        Ok(Self {
            pair_secret,
            my_device_id: device_id.to_owned(),
            peer_device_id: peer_device_id.to_owned(),
            peer_name: peer_name.to_owned(),
            handshake: WanHandshake::new(
                pair_secret,
                device_id,
                capabilities_in.clone(),
                capabilities_out.clone(),
            )?,
            sender: None,
            receiver: None,
            sas: None,
            recent: VecDeque::new(),
            peer_salt: None,
            capabilities_in,
            capabilities_out,
            restarted: false,
            pending_salt: None,
            pending_count: 0,
        })
    }

    /// The topic this device publishes on.
    ///
    /// It carries the device's own identifier, so the peer never receives
    /// our own messages back.
    #[must_use]
    pub fn publish_topic(&self) -> String {
        topic::current_topic(&self.pair_secret, &self.my_device_id)
    }

    /// The topic this device receives on.
    ///
    /// It carries the peer's identifier.
    #[must_use]
    pub fn subscribe_topic(&self) -> String {
        topic::current_topic(&self.pair_secret, &self.peer_device_id)
    }

    /// Checks whether an incoming topic matches the peer's subscription topic
    /// for either the current or previous hour bucket.
    #[must_use]
    pub fn matches_subscribe_topic(&self, topic: &str) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let curr_bucket = topic::bucket(now);
        topic::topic_for(&self.pair_secret, &self.peer_device_id, curr_bucket) == topic
            || (curr_bucket > 0
                && topic::topic_for(&self.pair_secret, &self.peer_device_id, curr_bucket - 1)
                    == topic)
    }

    /// The peer's device identifier.
    #[must_use]
    pub fn peer_device_id(&self) -> &str {
        &self.peer_device_id
    }

    /// The peer's name.
    #[must_use]
    pub fn peer_name(&self) -> &str {
        &self.peer_name
    }

    /// The hello to publish, so the peer finds us.
    ///
    /// # Errors
    ///
    /// Returns an error when the hello cannot be encrypted.
    pub fn hello(&self) -> Result<Vec<u8>> {
        let mut wire = Vec::with_capacity(HELLO_MAGIC.len() + 256);
        wire.extend_from_slice(&HELLO_MAGIC);
        wire.extend_from_slice(&self.handshake.local_wire()?);
        Ok(wire)
    }

    /// Whether the session was just rebuilt, which means our hello has to be
    /// published again.
    pub fn take_restarted(&mut self) -> bool {
        std::mem::take(&mut self.restarted)
    }

    /// Whether the peer has been found and the session is usable.
    #[must_use]
    pub fn is_established(&self) -> bool {
        self.sender.is_some() && self.receiver.is_some()
    }

    /// The plugin packet types the peer can receive.
    #[must_use]
    pub fn peer_capabilities_in(&self) -> Vec<String> {
        self.handshake
            .peer()
            .map(|peer| peer.capabilities_in.clone())
            .unwrap_or_default()
    }

    /// The plugin packet types the peer can send.
    #[must_use]
    pub fn peer_capabilities_out(&self) -> Vec<String> {
        self.handshake
            .peer()
            .map(|peer| peer.capabilities_out.clone())
            .unwrap_or_default()
    }

    /// The code the user has to confirm.
    ///
    /// It is `None` once the session is established, because the code only
    /// matters for the first contact.
    #[must_use]
    pub fn sas(&self) -> Option<&str> {
        self.sas.as_deref()
    }

    /// Which side of the session this device is.
    #[must_use]
    pub fn role(&self) -> crate::crypto::Role {
        self.handshake.role()
    }

    /// A short fingerprint of the session keys.
    ///
    /// It is only used to compare two sides in the logs; it never leaves the
    /// device.
    #[must_use]
    pub fn key_fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};

        let mut out = String::new();
        if let Some(sender) = &self.sender {
            let digest = Sha256::digest(sender.key());
            out.push_str(&hex(&digest[..4]));
        }
        out.push('/');
        if let Some(receiver) = &self.receiver {
            let digest = Sha256::digest(receiver.key());
            out.push_str(&hex(&digest[..4]));
        }
        out
    }

    /// Handles a message from the peer.
    ///
    /// Returns the packet when the message was a sealed frame.
    ///
    /// # Errors
    ///
    /// Returns an error when the message cannot be understood.
    pub fn handle(&mut self, payload: &[u8]) -> Result<Option<Packet>> {
        // A message that was already handled is a copy from another broker.
        //
        // A hello is exempt: it costs no counter, and a repeated hello is
        // meaningful, because the side that did not restart counts the
        // repeats before it adopts one.
        let fingerprint = fingerprint_of(payload);

        if payload.starts_with(&HELLO_MAGIC) {
            let wire = &payload[HELLO_MAGIC.len()..];

            if wire.len() < crate::crypto::wan::SALT_LEN {
                return Err(crate::transport::TransportError::Unexpected(
                    "the hello is too short".to_owned(),
                ));
            }
            let salt = wire[..crate::crypto::wan::SALT_LEN].to_vec();

            // The same hello again: the peer repeats it until it is answered.
            if self.peer_salt.as_ref() == Some(&salt) {
                return Ok(None);
            }

            // A different hello while the session is up means the peer started
            // over, for instance because it was restarted. The old session can
            // never work again, so a fresh handshake is started from the new
            // hello. The peer is not established yet, so it will accept the
            // hello we send next and both sides end up with the same keys.
            //
            // Only one side may adopt at a time, or the two would keep
            // answering each other's fresh hellos. The side with the larger
            // identifier adopts at once; the other one waits a few hellos, so
            // a restarted peer that merely repeats its hello does not make it
            // adopt too early.
            if self.sender.is_some() {
                let i_adopt = self.my_device_id.as_str() > self.peer_device_id.as_str();

                if !i_adopt {
                    if self.pending_salt.as_ref() == Some(&salt) {
                        self.pending_count += 1;
                    } else {
                        self.pending_salt = Some(salt.clone());
                        self.pending_count = 1;
                    }

                    if self.pending_count < ADOPT_AFTER {
                        tracing::debug!(
                            "a new hello from the peer, waiting ({}/{ADOPT_AFTER})",
                            self.pending_count
                        );
                        return Ok(None);
                    }
                }

                self.pending_salt = None;
                self.pending_count = 0;

                self.handshake = WanHandshake::new(
                    self.pair_secret,
                    &self.my_device_id,
                    self.capabilities_in.clone(),
                    self.capabilities_out.clone(),
                )?;
                self.sender = None;
                self.receiver = None;
                self.restarted = true;
                tracing::debug!("the peer started over, adopting its new hello");
            }

            self.peer_salt = Some(salt);
            self.handshake.accept(wire)?;

            if self.handshake.is_complete() {
                let (session, sas) = self.handshake.finish()?;
                let (sender, receiver) = session.split();
                self.sender = Some(sender);
                self.receiver = Some(receiver);
                self.sas = Some(sas);

                // The fingerprints of both sides have to match, mirrored,
                // for a session to work. Printing them is what makes a
                // half-broken session diagnosable from the logs alone.
                tracing::debug!(
                    "session ready: role={:?} keys={}",
                    self.role(),
                    self.key_fingerprint()
                );
            }

            return Ok(None);
        }

        // The same frame arrives once per broker.
        if self.recent.contains(&fingerprint) {
            return Ok(None);
        }
        self.recent.push_back(fingerprint);
        while self.recent.len() > 32 {
            self.recent.pop_front();
        }

        let Some(receiver) = self.receiver.as_mut() else {
            // A frame before the handshake finished. The peer has not seen our
            // hello yet; it will ask again.
            return Ok(None);
        };

        let frame = Frame::decode_exact(payload)?;
        let header = header_of(&frame);

        let Some((ptype, plaintext)) = receiver.open(&header, frame.body(), frame.ptype())? else {
            // Arrived early and was buffered.
            return Ok(None);
        };

        // The body travels encrypted, the type stays in the clear header.
        Ok(Some(Packet::with_body(
            ptype,
            crate::protocol::Body::decode(&plaintext)?,
        )))
    }

    /// Seals a packet, returning the bytes to publish.
    ///
    /// # Errors
    ///
    /// Returns an error when the session is not established yet or the packet
    /// cannot be sealed.
    pub fn seal(&mut self, packet: &Packet) -> Result<Vec<u8>> {
        let sender = self.sender.as_mut().ok_or_else(|| {
            crate::transport::error::TransportError::Unexpected(
                "the relay session is not established yet".to_owned(),
            )
        })?;

        let body = packet.body().encode()?;

        // The additional data is the header of the frame that goes on the
        // wire, so it has to be built from the *ciphertext* length.
        let header = Frame::header_for(packet.ptype(), body.len() + TAG_LEN);
        let sealed = sender.seal(&header, &body)?;

        let outer = Frame::new(packet.ptype(), sealed)?;
        Ok(outer.encode())
    }

    /// The packet type of a message without opening it.
    ///
    /// Used to route messages that are not for this session.
    #[must_use]
    pub fn peek_type(payload: &[u8]) -> Option<PacketType> {
        if payload.starts_with(&HELLO_MAGIC) {
            return None;
        }
        match Frame::decode(payload) {
            Ok(Decode::Complete { frame, .. }) => Some(frame.ptype()),
            _ => None,
        }
    }
}

/// A short fingerprint of a message, used to spot a copy.
fn fingerprint_of(payload: &[u8]) -> [u8; 8] {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(payload);
    let mut fingerprint = [0u8; 8];
    fingerprint.copy_from_slice(&digest[..8]);
    fingerprint
}

/// Lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The header of a frame, which is the additional data of the seal.
fn header_of(frame: &Frame) -> [u8; HEADER_LEN] {
    let encoded = frame.encode();
    let mut header = [0u8; HEADER_LEN];
    header.copy_from_slice(&encoded[..HEADER_LEN]);
    header
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::wan::derive_pair_secret;

    fn secret() -> PairSecret {
        let a = x25519_dalek::StaticSecret::from([9u8; 32]);
        let b = x25519_dalek::StaticSecret::from([8u8; 32]);
        let b_public = x25519_dalek::PublicKey::from(&b).to_bytes();
        derive_pair_secret(&a.to_bytes(), &b_public).expect("derives")
    }

    fn sessions() -> (WanSession, WanSession) {
        let pair = secret();

        let client =
            WanSession::new(pair, "aaaa", "zzzz", "Beta", Vec::new(), Vec::new()).expect("session");
        let server = WanSession::new(pair, "zzzz", "aaaa", "Alpha", Vec::new(), Vec::new())
            .expect("session");
        (client, server)
    }

    #[test]
    fn the_two_sides_establish_a_session() {
        let (mut client, mut server) = sessions();

        let client_hello = client.hello().expect("hello");
        let server_hello = server.hello().expect("hello");

        assert!(client.handle(&server_hello).expect("handles").is_none());
        assert!(server.handle(&client_hello).expect("handles").is_none());

        assert!(client.is_established());
        assert!(server.is_established());
        assert_eq!(client.sas(), server.sas());
    }

    #[test]
    fn a_packet_survives_the_round_trip() {
        let (mut client, mut server) = sessions();

        let client_hello = client.hello().expect("hello");
        let server_hello = server.hello().expect("hello");
        client.handle(&server_hello).expect("handles");
        server.handle(&client_hello).expect("handles");

        let mut packet = Packet::data("cosync.clipboard.set");
        packet.body_mut().insert_str("text", "through the relay");

        let sealed = client.seal(&packet).expect("seals");
        let received = server.handle(&sealed).expect("handles").expect("a packet");

        assert_eq!(received.plugin_type(), Some("cosync.clipboard.set"));
        assert_eq!(received.body().get_str("text"), Some("through the relay"));
    }

    #[test]
    fn a_frame_from_another_pair_is_refused() {
        let (mut client, _) = sessions();

        let other = WanSession::new([0x11; 32], "aaaa", "yyyy", "X", Vec::new(), Vec::new())
            .expect("session");
        let hello = other.hello().expect("hello");

        assert!(client.handle(&hello).is_err());
    }

    /// Brings a pair of sessions up and returns them.
    fn established_pair() -> (WanSession, WanSession) {
        let (mut client, mut server) = sessions();
        let client_hello = client.hello().expect("hello");
        let server_hello = server.hello().expect("hello");
        client.handle(&server_hello).expect("handles");
        server.handle(&client_hello).expect("handles");
        assert!(client.is_established());
        assert!(server.is_established());
        (client, server)
    }

    #[test]
    fn a_restarted_larger_peer_is_adopted_by_the_smaller_one() {
        // "aaaa" is the smaller side, "zzzz" the larger one, and the larger
        // one restarted. The smaller one waits a few hellos before it adopts.
        let (mut client, _server) = established_pair();

        let mut restarted =
            WanSession::new(secret(), "zzzz", "aaaa", "Alpha", Vec::new(), Vec::new())
                .expect("session");
        let hello = restarted.hello().expect("hello");

        for round in 1..ADOPT_AFTER {
            client.handle(&hello).expect("handles");
            assert!(!client.take_restarted(), "adopted at round {round}");
        }

        client.handle(&hello).expect("handles");
        assert!(client.take_restarted(), "should adopt at the last round");

        // The fresh hello is what the restarted peer needs to finish.
        let reply = client.hello().expect("hello");
        restarted.handle(&reply).expect("handles");
        assert!(restarted.is_established());

        // The two agree on the keys: a packet crosses.
        let packet = Packet::data("cosync.ping");
        let sealed = restarted.seal(&packet).expect("seals");
        let received = client.handle(&sealed).expect("handles").expect("a packet");
        assert_eq!(received.ptype(), PacketType::Data);
    }

    #[test]
    fn a_restarted_smaller_peer_is_adopted_at_once() {
        // The larger side ("zzzz") is the one that stays, so it adopts the
        // smaller side's new hello on the first one.
        let (_client, mut server) = established_pair();

        let mut restarted =
            WanSession::new(secret(), "aaaa", "zzzz", "Beta", Vec::new(), Vec::new())
                .expect("session");
        let hello = restarted.hello().expect("hello");

        server.handle(&hello).expect("handles");
        assert!(server.take_restarted(), "the larger side adopts at once");

        let reply = server.hello().expect("hello");
        restarted.handle(&reply).expect("handles");
        assert!(restarted.is_established());

        let packet = Packet::data("cosync.ping");
        let sealed = restarted.seal(&packet).expect("seals");
        let received = server.handle(&sealed).expect("handles").expect("a packet");
        assert_eq!(received.ptype(), PacketType::Data);
    }

    #[test]
    fn a_repeated_hello_does_not_restart_the_session_twice() {
        let (_client, mut server) = established_pair();

        let restarted = WanSession::new(secret(), "aaaa", "zzzz", "Beta", Vec::new(), Vec::new())
            .expect("session");
        let hello = restarted.hello().expect("hello");

        server.handle(&hello).expect("handles");
        assert!(server.take_restarted());

        // The same hello again, as the peer repeats it: nothing happens.
        server.handle(&hello).expect("handles");
        assert!(!server.take_restarted());
    }

    #[test]
    fn a_frame_before_the_handshake_is_ignored() {
        let (mut client, _) = sessions();

        let packet = Packet::data("cosync.ping");
        let body = packet.body().encode().expect("encodes");
        let frame = Frame::new(PacketType::Data, body).expect("frame");

        assert!(client.handle(&frame.encode()).expect("handles").is_none());
    }

    #[test]
    fn a_hello_is_not_mistaken_for_a_frame() {
        let (client, _) = sessions();
        let hello = client.hello().expect("hello");

        assert!(hello.starts_with(&HELLO_MAGIC));
        assert_eq!(WanSession::peek_type(&hello), None);
    }
}
