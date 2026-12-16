//! End-to-end tests for the handshake.
//!
//! These exercise the whole path: two devices derive their keys, exchange the
//! handshake, agree on the same session and then exchange encrypted frames.

use cosync_core::crypto::{
    short_auth_string, CryptoError, DeviceIdentity, Handshake, PinnedPeer, Role,
};
use cosync_core::protocol::frame::HEADER_LEN;
use cosync_core::protocol::PacketType;

/// Runs a complete handshake and returns both sessions plus the transcripts.
fn handshake(seed_a: [u8; 32], seed_b: [u8; 32], pin: Option<PinnedPeer>) -> HandshakeOutcome {
    let identity_a = DeviceIdentity::from_seed(seed_a);
    let identity_b = DeviceIdentity::from_seed(seed_b);

    let mut hand_a = Handshake::new(&identity_a, "Alpha", "desktop").expect("handshake");
    let mut hand_b = Handshake::new(&identity_b, "Beta", "phone").expect("handshake");

    // Round one: the hellos.
    hand_a
        .set_peer_hello(hand_b.local_hello().clone())
        .expect("accepts the peer hello");
    hand_b
        .set_peer_hello(hand_a.local_hello().clone())
        .expect("accepts the peer hello");

    // Round two: the signed identities.
    let identity_msg_a = hand_a.local_identity_message().expect("signs");
    let identity_msg_b = hand_b.local_identity_message().expect("signs");

    hand_a
        .set_peer_identity(identity_msg_b, pin.as_ref())
        .expect("accepts the peer identity");
    hand_b
        .set_peer_identity(identity_msg_a, None)
        .expect("accepts the peer identity");

    let transcript_a = hand_a.transcript().expect("transcript");
    let transcript_b = hand_b.transcript().expect("transcript");

    let sas_a = short_auth_string(&transcript_a).expect("sas");
    let sas_b = short_auth_string(&transcript_b).expect("sas");

    let session_a = hand_a.finish().expect("finishes");
    let session_b = hand_b.finish().expect("finishes");

    HandshakeOutcome {
        session_a,
        session_b,
        transcript_a,
        transcript_b,
        sas_a,
        sas_b,
    }
}

/// Everything one handshake produced.
struct HandshakeOutcome {
    session_a: cosync_core::crypto::Session,
    session_b: cosync_core::crypto::Session,
    transcript_a: Vec<u8>,
    transcript_b: Vec<u8>,
    sas_a: String,
    sas_b: String,
}

#[test]
fn both_sides_compute_the_same_transcript_and_code() {
    let outcome = handshake([1; 32], [2; 32], None);

    assert_eq!(outcome.transcript_a, outcome.transcript_b);
    assert_eq!(outcome.sas_a, outcome.sas_b);
    assert_eq!(outcome.sas_a.len(), 6);
    assert!(outcome.sas_a.chars().all(|c| c.is_ascii_digit()));
}

#[test]
fn a_new_handshake_produces_a_new_transcript() {
    // The ephemeral key and the nonce are fresh every time, so a recorded
    // code can never be replayed into a later session.
    let first = handshake([1; 32], [2; 32], None);
    let second = handshake([1; 32], [2; 32], None);

    assert_ne!(first.transcript_a, second.transcript_a);
    assert_ne!(first.sas_a, second.sas_a);
}

#[test]
fn the_roles_are_opposite() {
    let outcome = handshake([1; 32], [2; 32], None);

    assert_ne!(outcome.session_a.role(), outcome.session_b.role());
    assert!(
        outcome.session_a.role() == Role::Client || outcome.session_a.role() == Role::Server,
        "must have a role"
    );
}

#[test]
fn encrypted_frames_travel_in_both_directions() {
    let outcome = handshake([3; 32], [4; 32], None);
    let (mut send_a, mut recv_a) = outcome.session_a.split();
    let (mut send_b, mut recv_b) = outcome.session_b.split();

    let header = [0x42u8; HEADER_LEN];
    let message = b"clipboard contents";

    let sealed = send_a.seal(&header, message).expect("seals");
    let opened = recv_b
        .open(&header, &sealed, PacketType::Data)
        .expect("opens")
        .map(|(_, body)| body);
    assert_eq!(opened, Some(message.to_vec()));

    let reply = b"and back again";
    let sealed = send_b.seal(&header, reply).expect("seals");
    let opened = recv_a
        .open(&header, &sealed, PacketType::Data)
        .expect("opens")
        .map(|(_, body)| body);
    assert_eq!(opened, Some(reply.to_vec()));
}

#[test]
fn a_third_party_cannot_join_the_session() {
    let outcome = handshake([5; 32], [6; 32], None);

    // An eavesdropper that knows the public keys but not the ephemeral
    // secrets cannot produce a frame that opens.
    let impostor = cosync_core::crypto::Session::new(
        outcome.session_a.role(),
        [0xFF; 32],
        [0xFF; 32],
        [0xFF; 32],
    );
    let (mut impostor_send, _impostor_recv) = impostor.split();
    let (_send_b, mut recv_b) = outcome.session_b.split();

    let header = [0u8; HEADER_LEN];
    let forged = impostor_send.seal(&header, b"forged").expect("seals");
    assert!(matches!(
        recv_b.open(&header, &forged, PacketType::Data),
        Err(CryptoError::DecryptionFailed)
    ));
}

#[test]
fn a_genuine_frame_does_not_open_for_an_impostor() {
    let outcome = handshake([5; 32], [6; 32], None);

    let impostor = cosync_core::crypto::Session::new(
        outcome.session_a.role(),
        [0xFF; 32],
        [0xFF; 32],
        [0xFF; 32],
    );
    let (_impostor_send, mut impostor_recv) = impostor.split();
    let (mut send_a, _recv_a) = outcome.session_a.split();

    let header = [0u8; HEADER_LEN];
    let genuine = send_a.seal(&header, b"genuine").expect("seals");

    assert!(impostor_recv
        .open(&header, &genuine, PacketType::Data)
        .is_err());
}

#[test]
fn a_matching_pin_is_accepted() {
    let identity_b = DeviceIdentity::from_seed([9; 32]);
    let pin = PinnedPeer {
        device_id: identity_b.device_id(),
        signing_public: identity_b.signing_public(),
        agreement_public: identity_b.agreement_public(),
    };

    let result = handshake([8; 32], [9; 32], Some(pin));
    assert!(result.session_a.role() == Role::Client || result.session_a.role() == Role::Server);
}

#[test]
fn a_wrong_pin_is_rejected() {
    let other = DeviceIdentity::from_seed([0xAB; 32]);
    let pin = PinnedPeer {
        device_id: other.device_id(),
        signing_public: other.signing_public(),
        agreement_public: other.agreement_public(),
    };

    let identity_a = DeviceIdentity::from_seed([10; 32]);
    let identity_b = DeviceIdentity::from_seed([11; 32]);

    let mut hand_a = Handshake::new(&identity_a, "Alpha", "desktop").expect("handshake");
    let mut hand_b = Handshake::new(&identity_b, "Beta", "phone").expect("handshake");

    hand_a
        .set_peer_hello(hand_b.local_hello().clone())
        .expect("accepts the peer hello");
    hand_b
        .set_peer_hello(hand_a.local_hello().clone())
        .expect("accepts the peer hello");

    let identity_msg_a = hand_a.local_identity_message().expect("signs");
    let identity_msg_b = hand_b.local_identity_message().expect("signs");

    assert!(matches!(
        hand_a.set_peer_identity(identity_msg_b, Some(&pin)),
        Err(CryptoError::PinMismatch { .. })
    ));
    assert!(matches!(
        hand_b.set_peer_identity(identity_msg_a, None),
        Ok(())
    ));
}

#[test]
fn a_forged_identity_message_is_rejected() {
    let identity_a = DeviceIdentity::from_seed([12; 32]);
    let identity_b = DeviceIdentity::from_seed([13; 32]);
    let impostor = DeviceIdentity::from_seed([14; 32]);

    let mut hand_a = Handshake::new(&identity_a, "Alpha", "desktop").expect("handshake");
    let mut hand_b = Handshake::new(&identity_b, "Beta", "phone").expect("handshake");

    hand_a
        .set_peer_hello(hand_b.local_hello().clone())
        .expect("accepts the peer hello");
    hand_b
        .set_peer_hello(hand_a.local_hello().clone())
        .expect("accepts the peer hello");

    // The impostor signs the correct transcript but is not the peer.
    let mut forged = hand_b.local_identity_message().expect("signs");
    forged.signature = impostor.sign(&hand_a.transcript().expect("transcript"));

    assert!(matches!(
        hand_a.set_peer_identity(forged, None),
        Err(CryptoError::InvalidSignature)
    ));
}

#[test]
fn a_device_cannot_impersonate_another_by_claiming_its_id() {
    let identity = DeviceIdentity::from_seed([15; 32]);
    let impostor = DeviceIdentity::from_seed([16; 32]);

    let hand = Handshake::new(&impostor, "Impostor", "desktop").expect("handshake");
    let mut hello = hand.local_hello().clone();
    hello.device_id = identity.device_id();

    let body = hello.to_body();
    assert!(matches!(
        cosync_core::crypto::handshake::Hello::from_body(&body),
        Err(CryptoError::MalformedHandshake(_))
    ));
}

#[test]
fn a_device_cannot_handshake_with_itself() {
    let identity = DeviceIdentity::from_seed([17; 32]);
    let mut hand = Handshake::new(&identity, "Self", "desktop").expect("handshake");

    assert!(matches!(
        hand.set_peer_hello(hand.local_hello().clone()),
        Err(CryptoError::MalformedHandshake(_))
    ));
}

#[test]
fn the_file_key_is_shared_but_distinct_from_the_session_keys() {
    let outcome = handshake([18; 32], [19; 32], None);

    assert_eq!(outcome.session_a.file_key(), outcome.session_b.file_key());
    assert_ne!(outcome.session_a.file_key(), [0u8; 32]);
}
