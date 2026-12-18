//! Pairing over a relay, using a code the two devices share.
//!
//! The devices cannot talk to each other yet, so they need something in
//! common before the relay can carry anything between them. That something is
//! a short code, shown on one device and typed into the other. From it both
//! sides derive the same rendezvous topic and the same key material, without
//! ever sending the code over the network.
//!
//! # Why the code has to be long
//!
//! The topic is derived from the code, and any anonymous client may subscribe
//! to a topic it can name. A six digit code would be guessed in a million
//! tries, so an attacker could sit on the topic and impersonate a device.
//! Sixteen characters of Base32 are 80 bits, which is far out of reach.
//!
//! # The exchange
//!
//! ```text
//!   code shown on A, typed into B
//!        |
//!        v
//!   topic = HMAC(code_secret, "topic")
//!   key   = HKDF(code_secret, ...)
//!        |
//!   A --- HELLO (sealed with key) ---> B
//!   A <-- HELLO (sealed with key) ---- B
//!        |
//!   both derive the session keys and a six digit code
//!        |
//!   A --- IDENTITY (sealed) --------> B
//!   A <-- IDENTITY (sealed) --------- B
//!        |
//!   the user compares the six digits on both screens
//!   and confirms, which pins the peer's public keys
//! ```
//!
//! The six digit code is derived from the transcript, so a man in the middle
//! cannot make both screens show the same digits. That is what makes the
//! confirmation meaningful: the long code is what gets you onto the topic,
//! the six digits are what proves nobody is sitting in the middle.

use std::collections::VecDeque;
use std::time::Duration;

use hkdf::Hkdf;
use sha2::{Digest, Sha256};

use crate::crypto::base32;
use crate::crypto::error::{CryptoError, Result};
use crate::crypto::session::{SessionReceiver, SessionSender};
use crate::crypto::wan::WanHandshake;
use crate::crypto::DeviceIdentity;
use crate::device::DeviceType;
use crate::protocol::frame::{Frame, HEADER_LEN};
use crate::protocol::{Body, PacketType, MAX_FRAME_LEN};
use crate::transport::wan::broker::Broker;
use crate::transport::wan::WanTransport;
use crate::transport::TransportError;

/// The number of characters in a pairing code.
pub const CODE_LEN: usize = 16;

/// The number of random bytes behind a pairing code.
///
/// Ten bytes are exactly sixteen Base32 characters, i.e. 80 bits.
pub const CODE_BYTES: usize = 10;

/// The prefix of every rendezvous topic.
pub const TOPIC_PREFIX: &str = "cosync/v1/pair/";

/// The magic bytes that start a hello.
///
/// It is the same marker the WAN session uses, so a hello can never be
/// mistaken for a sealed frame.
pub const HELLO_MAGIC: [u8; 2] = *b"CH";

/// Creates a fresh pairing code, grouped for reading aloud or typing.
///
/// # Errors
///
/// Returns an error when the system random number generator is unavailable.
pub fn generate_code() -> Result<String> {
    let mut bytes = [0u8; CODE_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| CryptoError::RandomnessUnavailable)?;

    Ok(base32::encode(&bytes)?[..CODE_LEN].to_owned())
}

/// Groups a code for display: `abcd-efgh-ijkl-mnop`.
#[must_use]
pub fn group(code: &str) -> String {
    code.as_bytes()
        .chunks(4)
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

/// Cleans up a typed code.
///
/// Spaces, dashes and upper case are accepted, because the user copies the
/// code from a screen.
///
/// # Errors
///
/// Returns an error when the code is not exactly sixteen valid characters.
pub fn normalize_code(input: &str) -> Result<String> {
    let cleaned: String = input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();

    if cleaned.len() != CODE_LEN {
        return Err(CryptoError::MalformedHandshake(format!(
            "a pairing code has {CODE_LEN} characters, this one has {}",
            cleaned.len()
        )));
    }

    if !cleaned
        .chars()
        .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase())
    {
        return Err(CryptoError::MalformedHandshake(
            "a pairing code only uses letters and digits".to_owned(),
        ));
    }

    // Decoding catches the characters that are not in the alphabet.
    base32::decode(&cleaned)?;

    Ok(cleaned)
}

/// Strips the formatting a user may type: dashes, spaces, upper case.
#[must_use]
fn clean(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The 32 byte secret behind a pairing code.
#[must_use]
fn code_secret(code: &str) -> [u8; 32] {
    let hkdf = Hkdf::<Sha256>::new(Some(b"cosync-v1"), clean(code).as_bytes());
    let mut secret = [0u8; 32];
    hkdf.expand(b"pair-code-secret", &mut secret)
        .expect("32 bytes is a valid HKDF output length");
    secret
}

/// A client identifier for a pairing connection.
///
/// It must differ from the one the running node uses, otherwise two MQTT
/// connections with the same identifier would keep disconnecting each other.
#[must_use]
pub fn pairing_client_id(device_id: &str) -> String {
    let mut suffix = [0u8; 4];
    let _ = getrandom::fill(&mut suffix);
    let suffix: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
    format!("{device_id}-pair-{suffix}")
}

/// The rendezvous topic for a pairing code.
#[must_use]
pub fn rendezvous_topic(code: &str) -> String {
    let secret = code_secret(code);
    let hkdf = Hkdf::<Sha256>::new(Some(b"cosync-v1"), &secret);
    let mut topic = [0u8; 16];
    hkdf.expand(b"pair-topic", &mut topic)
        .expect("16 bytes is a valid HKDF output length");

    let mut out = String::with_capacity(TOPIC_PREFIX.len() + 32);
    out.push_str(TOPIC_PREFIX);
    for byte in topic {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// A peer that took part in a pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingPeer {
    /// The peer's device identifier.
    pub device_id: String,
    /// The peer's display name.
    pub name: String,
    /// The peer's device type.
    pub device_type: DeviceType,
    /// The peer's Ed25519 public key.
    pub signing_public: [u8; 32],
    /// The peer's X25519 public key.
    pub agreement_public: [u8; 32],
    /// The plugin packet types the peer can receive.
    pub capabilities_in: Vec<String>,
    /// The plugin packet types the peer can send.
    pub capabilities_out: Vec<String>,
}

impl PairingPeer {
    /// Encodes the identity message.
    fn to_body(&self) -> Body {
        let mut body = Body::new();
        body.insert_str("device_id", &self.device_id);
        body.insert_str("name", &self.name);
        body.insert_str("device_type", self.device_type.as_str());
        body.insert_bytes("ed_pub", &self.signing_public);
        body.insert_bytes("x_pub", &self.agreement_public);
        body
    }

    /// Decodes the identity message.
    fn from_body(body: &Body) -> Result<Self> {
        let device_id = body.require_str("device_id")?.to_owned();
        let signing_public = read_key(body, "ed_pub")?;
        let agreement_public = read_key(body, "x_pub")?;

        // The identifier is the hash of the signing key, so a peer cannot
        // claim somebody else's identity.
        if crate::crypto::identity::device_id_for(&signing_public) != device_id {
            return Err(CryptoError::MalformedHandshake(
                "the device id does not match the signing key".to_owned(),
            ));
        }

        Ok(Self {
            device_id,
            name: body.get_str("name").unwrap_or_default().to_owned(),
            device_type: DeviceType::parse(body.get_str("device_type").unwrap_or_default()),
            signing_public,
            agreement_public,
            capabilities_in: Vec::new(),
            capabilities_out: Vec::new(),
        })
    }
}

/// What the caller has to do after handling a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingStep {
    /// Nothing to do.
    Nothing,
    /// Publish these bytes on the rendezvous topic.
    Send(Vec<u8>),
    /// The session is up and the peer is known: show [`PairingSession::sas`]
    /// and [`PairingSession::peer`] and ask the user.
    Ready,
}

/// One side of a pairing.
pub struct PairingSession {
    handshake: WanHandshake,
    local: PairingPeer,
    sender: Option<SessionSender>,
    receiver: Option<SessionReceiver>,
    sas: Option<String>,
    peer: Option<PairingPeer>,
    recent: VecDeque<[u8; 8]>,
    sent: VecDeque<[u8; 8]>,
    identity_wire: Option<Vec<u8>>,
}

impl std::fmt::Debug for PairingSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingSession")
            .field("local", &self.local.device_id)
            .field("peer", &self.peer.as_ref().map(|p| p.device_id.as_str()))
            .field("established", &self.sender.is_some())
            .finish()
    }
}

impl PairingSession {
    /// Starts a pairing.
    ///
    /// # Errors
    ///
    /// Returns an error when the code is malformed or the system random
    /// number generator is unavailable.
    pub fn new(
        code: &str,
        identity: &DeviceIdentity,
        name: &str,
        device_type: DeviceType,
        capabilities_in: Vec<String>,
        capabilities_out: Vec<String>,
    ) -> Result<Self> {
        let code = normalize_code(code)?;
        let secret = code_secret(&code);

        let handshake = WanHandshake::new(
            secret,
            &identity.device_id(),
            capabilities_in.clone(),
            capabilities_out.clone(),
        )?;

        Ok(Self {
            handshake,
            local: PairingPeer {
                device_id: identity.device_id(),
                name: name.to_owned(),
                device_type,
                signing_public: identity.signing_public(),
                agreement_public: identity.agreement_public(),
                capabilities_in,
                capabilities_out,
            },
            sender: None,
            receiver: None,
            sas: None,
            peer: None,
            recent: VecDeque::new(),
            sent: VecDeque::new(),
            identity_wire: None,
        })
    }

    /// The topic to subscribe to and publish on.
    #[must_use]
    pub fn topic(code: &str) -> String {
        rendezvous_topic(code)
    }

    /// The hello to publish.
    ///
    /// It is published again every few seconds until the peer answers,
    /// because the first one may have been sent before the other side was
    /// subscribed.
    ///
    /// # Errors
    ///
    /// Returns an error when the hello cannot be encrypted.
    pub fn hello(&mut self) -> Result<Vec<u8>> {
        let mut wire = Vec::with_capacity(HELLO_MAGIC.len() + 256);
        wire.extend_from_slice(&HELLO_MAGIC);
        wire.extend_from_slice(&self.handshake.local_wire()?);

        // The broker hands our own messages back to us. They are remembered
        // here so they can be dropped on arrival: our own frame can never be
        // opened with the peer's key, and the failed attempt would use up a
        // receive counter that the peer's next frame needs.
        self.remember_sent(&wire);
        Ok(wire)
    }

    /// Records a message we published, so its echo can be recognised.
    fn remember_sent(&mut self, payload: &[u8]) {
        self.sent.push_back(fingerprint_of(payload));
        while self.sent.len() > 32 {
            self.sent.pop_front();
        }
    }

    /// Whether the session keys exist.
    #[must_use]
    pub fn is_established(&self) -> bool {
        self.sender.is_some()
    }

    /// The six digit code to compare on both screens.
    #[must_use]
    pub fn sas(&self) -> Option<&str> {
        self.sas.as_deref()
    }

    /// The peer, once its identity has arrived.
    #[must_use]
    pub fn peer(&self) -> Option<&PairingPeer> {
        self.peer.as_ref()
    }

    /// The identity message to send again, while the peer has not answered.
    ///
    /// The very same bytes are repeated, never a fresh seal: the frame
    /// counter has to stay in step with the receiver, and re-sending an
    /// identical ciphertext (same key, same nonce, same plaintext) reveals
    /// nothing new.
    #[must_use]
    pub fn repeat_identity(&self) -> Option<Vec<u8>> {
        if self.peer.is_some() {
            return None;
        }
        self.identity_wire.clone()
    }

    /// Handles a message from the rendezvous topic.
    ///
    /// # Errors
    ///
    /// Returns an error when the message is malformed or does not belong to
    /// this pairing.
    pub fn handle(&mut self, payload: &[u8]) -> Result<PairingStep> {
        // Our own messages come back from the broker. They can never be
        // opened with the peer's key, and a failed attempt would use up a
        // receive counter, so they are dropped before anything else.
        let fingerprint = fingerprint_of(payload);
        if self.sent.contains(&fingerprint) {
            return Ok(PairingStep::Nothing);
        }

        if !payload.starts_with(&HELLO_MAGIC) && self.receiver.is_none() {
            // A frame before the handshake finished. It must not be
            // remembered as seen: the peer will send it again once we are
            // ready, and that copy has to be accepted.
            return Ok(PairingStep::Nothing);
        }

        // The same message arrives once per broker.
        if self.recent.contains(&fingerprint) {
            return Ok(PairingStep::Nothing);
        }
        self.recent.push_back(fingerprint);
        while self.recent.len() > 16 {
            self.recent.pop_front();
        }

        if payload.starts_with(&HELLO_MAGIC) {
            match self.handshake.accept(&payload[HELLO_MAGIC.len()..]) {
                Ok(()) => {}
                Err(CryptoError::OwnHello) => return Ok(PairingStep::Nothing),
                Err(error) => return Err(error),
            }

            if self.handshake.is_complete() && !self.is_established() {
                let (session, sas) = self.handshake.finish()?;
                let (sender, receiver) = session.split();
                self.sender = Some(sender);
                self.receiver = Some(receiver);
                self.sas = Some(sas);

                return self.send_identity();
            }

            return Ok(PairingStep::Nothing);
        }

        let Some(receiver) = self.receiver.as_mut() else {
            // A frame before the handshake finished. The peer will repeat its
            // hello.
            return Ok(PairingStep::Nothing);
        };

        let frame = Frame::decode_exact(payload)?;
        let mut header = [0u8; HEADER_LEN];
        let encoded = frame.encode();
        header.copy_from_slice(&encoded[..HEADER_LEN]);

        let Some((_ptype, plaintext)) = receiver.open(&header, frame.body(), frame.ptype())? else {
            // Arrived early and was buffered.
            return Ok(PairingStep::Nothing);
        };

        let mut peer = PairingPeer::from_body(&Body::decode(&plaintext)?)?;

        let peer_id = self
            .handshake
            .peer()
            .ok_or_else(|| CryptoError::MalformedHandshake("the peer hello is missing".to_owned()))?
            .sender_id
            .clone();

        if peer.device_id != peer_id {
            return Err(CryptoError::MalformedHandshake(
                "the identity does not match the hello".to_owned(),
            ));
        }

        if let Some(hello) = self.handshake.peer() {
            peer.capabilities_in = hello.capabilities_in.clone();
            peer.capabilities_out = hello.capabilities_out.clone();
        }

        self.peer = Some(peer);
        Ok(PairingStep::Ready)
    }

    /// Sends our identity over the established session.
    fn send_identity(&mut self) -> Result<PairingStep> {
        let Some(sender) = self.sender.as_mut() else {
            return Ok(PairingStep::Nothing);
        };

        let body = self.local.to_body().encode()?;
        let header = Frame::header_for(PacketType::Identity, body.len() + 16);
        let sealed = sender.seal(&header, &body)?;

        let wire = Frame::new(PacketType::Identity, sealed)?.encode();
        self.remember_sent(&wire);
        self.identity_wire = Some(wire.clone());
        Ok(PairingStep::Send(wire))
    }
}

/// How often the hello is repeated while the peer has not answered.
pub const HELLO_INTERVAL: Duration = Duration::from_secs(3);

/// Everything a pairing needs.
#[derive(Debug, Clone)]
pub struct PairingRequest<'a> {
    /// The code the user carried over.
    pub code: &'a str,
    /// The name this device shows to the other one.
    pub name: &'a str,
    /// The kind of device this is.
    pub device_type: DeviceType,
    /// The plugin packet types this device can receive.
    pub capabilities_in: Vec<String>,
    /// The plugin packet types this device can send.
    pub capabilities_out: Vec<String>,
    /// The brokers to rendezvous on.
    pub brokers: &'a [Broker],
    /// How long to wait for the other device.
    pub timeout: Duration,
}

/// Runs a pairing until the user confirms or the time runs out.
///
/// `confirm` is called with the peer and the six digit code once both
/// identities are known. Returning `false` rejects the pairing.
///
/// The three front ends - the command line, the macOS menu and the Android
/// service - all call this function and only differ in how they ask the user,
/// so the protocol logic exists once.
///
/// # Errors
///
/// Returns an error when the code is malformed, the relay cannot be reached,
/// the pairing does not complete in time or the user rejects it.
pub async fn run_pairing<F, Fut>(
    identity: &DeviceIdentity,
    request: PairingRequest<'_>,
    confirm: F,
) -> std::result::Result<PairingPeer, TransportError>
where
    F: FnOnce(PairingPeer, String) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let PairingRequest {
        code,
        name,
        device_type,
        capabilities_in,
        capabilities_out,
        brokers,
        timeout,
    } = request;

    let code = normalize_code(code)?;

    let topic = rendezvous_topic(&code);
    let client_id = pairing_client_id(&identity.device_id());

    let mut transport = WanTransport::connect(brokers, &client_id)?;
    let publisher = transport.publisher();
    publisher.subscribe(&topic)?;

    // Read the incoming messages in the background so the hello can be
    // repeated while we wait.
    let (incoming_tx, mut incoming) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((_topic, payload)) = transport.recv().await {
            if incoming_tx.send(payload).is_err() {
                break;
            }
        }
    });

    let mut session = PairingSession::new(
        &code,
        identity,
        name,
        device_type,
        capabilities_in,
        capabilities_out,
    )?;

    let deadline = std::time::Instant::now() + timeout;
    let mut next_hello = std::time::Instant::now();

    loop {
        let now = std::time::Instant::now();
        if now >= deadline {
            return Err(TransportError::Unexpected(
                "no device joined in time".to_owned(),
            ));
        }

        // Establishment is one-sided: it only means that *we* have the peer's
        // hello. The peer may still be waiting for ours, so the hello keeps
        // going out until the peer's identity arrives. The identity is
        // repeated with the very same bytes, so the frame counter stays in
        // step.
        if now >= next_hello && session.peer().is_none() {
            next_hello = now + HELLO_INTERVAL;
            publisher.publish(&topic, session.hello()?)?;
            if let Some(identity) = session.repeat_identity() {
                publisher.publish(&topic, identity)?;
            }
        }

        let wait = next_hello
            .saturating_duration_since(std::time::Instant::now())
            .min(deadline.saturating_duration_since(std::time::Instant::now()));

        let Ok(Some(payload)) = tokio::time::timeout(wait, incoming.recv()).await else {
            continue;
        };

        match session.handle(&payload)? {
            PairingStep::Nothing => {}
            PairingStep::Send(bytes) => {
                publisher.publish(&topic, bytes)?;
            }
            PairingStep::Ready => {
                let peer = session
                    .peer()
                    .cloned()
                    .ok_or_else(|| TransportError::Unexpected("the peer is missing".to_owned()))?;
                let sas = session.sas().unwrap_or_default().to_owned();

                if !confirm(peer.clone(), sas).await {
                    return Err(TransportError::Unexpected(
                        "the pairing was rejected".to_owned(),
                    ));
                }

                return Ok(peer);
            }
        }
    }
}

/// Reads a 32 byte key from a body.
fn read_key(body: &Body, field: &'static str) -> Result<[u8; 32]> {
    let bytes = body.require_bytes(field)?;
    if bytes.len() != 32 {
        return Err(CryptoError::MalformedHandshake(format!(
            "{field} must be 32 bytes, got {}",
            bytes.len()
        )));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(bytes);
    Ok(key)
}

/// A short fingerprint of a message, used to spot a copy.
fn fingerprint_of(payload: &[u8]) -> [u8; 8] {
    let digest = Sha256::digest(payload);
    let mut fingerprint = [0u8; 8];
    fingerprint.copy_from_slice(&digest[..8]);
    fingerprint
}

/// The largest message accepted on the rendezvous topic.
pub const MAX_MESSAGE_LEN: usize = MAX_FRAME_LEN;

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(seed: u8) -> DeviceIdentity {
        DeviceIdentity::from_seed([seed; 32])
    }

    fn pair(code: &str) -> (PairingSession, PairingSession) {
        (
            PairingSession::new(
                code,
                &identity(1),
                "Alpha",
                DeviceType::Desktop,
                vec!["cosync.clipboard.set".to_owned()],
                Vec::new(),
            )
            .expect("session"),
            PairingSession::new(
                code,
                &identity(2),
                "Beta",
                DeviceType::Phone,
                Vec::new(),
                vec!["cosync.clipboard.set".to_owned()],
            )
            .expect("session"),
        )
    }

    #[test]
    fn a_generated_code_has_the_right_shape() {
        let code = generate_code().expect("generates");
        assert_eq!(code.len(), CODE_LEN);
        assert!(code
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
        normalize_code(&code).expect("normalizes");
    }

    #[test]
    fn grouping_dashes_does_not_change_the_topic() {
        // A user copies the code as it is displayed, dashes and all.
        let code = generate_code().expect("generates");
        assert_eq!(rendezvous_topic(&code), rendezvous_topic(&group(&code)));
        assert_eq!(
            rendezvous_topic(&code),
            rendezvous_topic(&code.to_uppercase())
        );
    }

    #[test]
    fn every_code_is_different() {
        let a = generate_code().expect("generates");
        let b = generate_code().expect("generates");
        assert_ne!(a, b);
    }

    #[test]
    fn a_typed_code_is_cleaned_up() {
        let cleaned = normalize_code("ABCD-EFGH IJKL MNOP").expect("normalizes");
        assert_eq!(cleaned, "abcdefghijklmnop");
    }

    #[test]
    fn a_short_code_is_rejected() {
        assert!(normalize_code("abcd").is_err());
        assert!(normalize_code("").is_err());
    }

    #[test]
    fn a_code_with_an_invalid_character_is_rejected() {
        // '0' and '1' are not in the Base32 alphabet.
        assert!(normalize_code("0000-0000-0000-0000").is_err());
        assert!(normalize_code("1111-1111-1111-1111").is_err());
    }

    #[test]
    fn the_topic_depends_on_the_code() {
        let a = rendezvous_topic("abcdefghijklmnop");
        let b = rendezvous_topic("abcdefghijklmnop");
        let c = rendezvous_topic("abcdefghijklmnoq");

        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with(TOPIC_PREFIX));
    }

    #[test]
    fn the_topic_reveals_nothing_about_the_code() {
        let code = "abcdefghijklmnop";
        let topic = rendezvous_topic(code);
        assert!(!topic.contains(code));
        assert_eq!(topic.len(), TOPIC_PREFIX.len() + 32);
    }

    #[test]
    fn two_devices_pair_and_agree_on_the_code() {
        let (mut alpha, mut beta) = pair("abcdefghijklmnop");

        let alpha_hello = alpha.hello().expect("hello");
        let beta_hello = beta.hello().expect("hello");

        assert!(matches!(
            alpha.handle(&beta_hello).expect("handles"),
            PairingStep::Send(_)
        ));
        assert!(matches!(
            beta.handle(&alpha_hello).expect("handles"),
            PairingStep::Send(_)
        ));

        assert!(alpha.is_established());
        assert!(beta.is_established());
        assert_eq!(alpha.sas(), beta.sas());
        assert_eq!(alpha.sas().map(str::len), Some(6));
    }

    #[test]
    fn the_identity_message_completes_the_pairing() {
        let (mut alpha, mut beta) = pair("abcdefghijklmnop");

        let alpha_hello = alpha.hello().expect("hello");
        let beta_hello = beta.hello().expect("hello");

        let step = alpha.handle(&beta_hello).expect("handles");
        let PairingStep::Send(alpha_identity) = step else {
            panic!("expected the identity, got {step:?}");
        };

        let step = beta.handle(&alpha_hello).expect("handles");
        let PairingStep::Send(beta_identity) = step else {
            panic!("expected the identity, got {step:?}");
        };

        assert_eq!(
            alpha.handle(&beta_identity).expect("handles"),
            PairingStep::Ready
        );
        assert_eq!(
            beta.handle(&alpha_identity).expect("handles"),
            PairingStep::Ready
        );

        let peer = alpha.peer().expect("the peer is known");
        assert_eq!(peer.device_id, identity(2).device_id());
        assert_eq!(peer.name, "Beta");
        assert_eq!(peer.device_type, DeviceType::Phone);
        // The capabilities came from the hello.
        assert_eq!(
            peer.capabilities_out,
            vec!["cosync.clipboard.set".to_owned()]
        );
    }

    #[test]
    fn a_different_code_never_pairs() {
        let mut alpha = PairingSession::new(
            "abcdefghijklmnop",
            &identity(1),
            "Alpha",
            DeviceType::Desktop,
            Vec::new(),
            Vec::new(),
        )
        .expect("session");
        let mut beta = PairingSession::new(
            "ponmlkjihgfedcba",
            &identity(2),
            "Beta",
            DeviceType::Phone,
            Vec::new(),
            Vec::new(),
        )
        .expect("session");

        let beta_hello = beta.hello().expect("hello");
        assert!(alpha.handle(&beta_hello).is_err());
    }

    /// A broker that behaves like the real ones: every message is delivered
    /// to every subscriber, including the sender, and twice, because CoSync
    /// talks to two brokers.
    #[derive(Default)]
    struct Bus {
        queue: std::collections::VecDeque<Vec<u8>>,
    }

    impl Bus {
        fn publish(&mut self, payload: Vec<u8>) {
            self.queue.push_back(payload.clone());
            self.queue.push_back(payload);
        }

        /// Delivers one queued message to both sessions.
        ///
        /// The queue is first in, first out, like a real broker: the order a
        /// publisher sent in is the order a subscriber receives in.
        fn deliver(&mut self, a: &mut PairingSession, b: &mut PairingSession) -> bool {
            let Some(payload) = self.queue.pop_front() else {
                return false;
            };

            for session in [a, b] {
                match session.handle(&payload) {
                    Ok(PairingStep::Send(reply)) => self.publish(reply),
                    Ok(_) => {}
                    Err(_) => {}
                }
            }

            true
        }

        /// Runs until both sessions are ready or the queue is empty.
        fn drain(&mut self, a: &mut PairingSession, b: &mut PairingSession) {
            while self.deliver(a, b) {}
        }
    }

    /// Runs the exchange the way the CLI does: every few seconds a session
    /// that has not met the peer yet announces again (the hello before the
    /// session exists, the identity after).
    fn pump(bus: &mut Bus, a: &mut PairingSession, b: &mut PairingSession, rounds: usize) {
        for _ in 0..rounds {
            for session in [&mut *a, &mut *b] {
                if session.peer().is_some() {
                    continue;
                }
                if let Ok(hello) = session.hello() {
                    bus.publish(hello);
                }
                if let Some(identity) = session.repeat_identity() {
                    bus.publish(identity);
                }
            }

            bus.drain(a, b);
        }
    }

    #[test]
    fn the_exchange_survives_the_broker_echo_and_duplicates() {
        let (mut alpha, mut beta) = pair("abcdefghijklmnop");
        let mut bus = Bus::default();

        pump(&mut bus, &mut alpha, &mut beta, 5);

        assert!(alpha.peer().is_some(), "alpha did not get the peer");
        assert!(beta.peer().is_some(), "beta did not get the peer");
        assert_eq!(alpha.sas(), beta.sas());
    }

    #[test]
    fn a_late_joiner_still_pairs() {
        // The first device announces and establishes before the second one
        // has even subscribed, which is what happens when two people open the
        // app at different moments.
        let (mut alpha, mut beta) = pair("abcdefghijklmnop");
        let mut bus = Bus::default();

        bus.publish(alpha.hello().expect("hello"));

        // Alpha hears its own echo only.
        bus.deliver(&mut alpha, &mut beta);

        // Beta arrives later.
        pump(&mut bus, &mut alpha, &mut beta, 5);

        assert!(alpha.peer().is_some(), "alpha did not get the peer");
        assert!(beta.peer().is_some(), "beta did not get the peer");
    }

    #[test]
    fn our_own_hello_is_ignored() {
        let (mut alpha, _) = pair("abcdefghijklmnop");
        let hello = alpha.hello().expect("hello");

        assert_eq!(alpha.handle(&hello).expect("handles"), PairingStep::Nothing);
    }

    #[test]
    fn a_copy_from_a_second_broker_is_ignored() {
        let (mut alpha, mut beta) = pair("abcdefghijklmnop");
        let beta_hello = beta.hello().expect("hello");

        assert_ne!(
            alpha.handle(&beta_hello).expect("handles"),
            PairingStep::Nothing
        );
        // The same bytes again, as delivered by the second broker.
        assert_eq!(
            alpha.handle(&beta_hello).expect("handles"),
            PairingStep::Nothing
        );
    }
}
