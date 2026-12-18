//! End-to-end tests for the LAN link.
//!
//! Two links are established over a loopback TCP connection and then used to
//! exchange packets. The tests cover the pairing flow as well: an unpaired
//! peer produces a code to confirm, a pinned peer does not.

use std::net::SocketAddr;

use cosync_core::crypto::DeviceIdentity;
use cosync_core::device::{DeviceType, TrustStore, TrustedPeer};
use cosync_core::protocol::PacketType;
use cosync_core::transport::lan::Link;
use cosync_core::transport::Capabilities;
use tokio::net::TcpListener;

/// Starts a listener and returns its address.
async fn listener() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("address");
    (listener, address)
}

fn peer_from(identity: &DeviceIdentity, name: &str) -> TrustedPeer {
    TrustedPeer {
        device_id: identity.device_id(),
        signing_public: identity.signing_public(),
        agreement_public: identity.agreement_public(),
        name: name.to_owned(),
        device_type: DeviceType::Phone,
        paired_at: 0,
    }
}

#[tokio::test]
async fn two_links_handshake_and_exchange_packets() {
    let (listener, address) = listener().await;

    let identity_a = DeviceIdentity::from_seed([0x21; 32]);
    let identity_b = DeviceIdentity::from_seed([0x22; 32]);
    let trust = TrustStore::new();

    let server = tokio::spawn({
        let identity_b = identity_b.clone();
        let trust = trust.clone();
        async move {
            let (stream, _) = listener.accept().await.expect("accepts");
            Link::accept(
                stream,
                &identity_b,
                "Beta",
                DeviceType::Phone,
                &trust,
                &Capabilities::default(),
            )
            .await
        }
    });

    let client = Link::connect(
        address,
        &identity_a,
        "Alpha",
        DeviceType::Desktop,
        &trust,
        &Capabilities::default(),
    )
    .await
    .expect("connects");

    let (server, server_sas) = server.await.expect("joins").expect("handshakes");
    let (client, client_sas) = client;

    // The peer details crossed over correctly.
    assert_eq!(client.peer().device_id, identity_b.device_id());
    assert_eq!(client.peer().name, "Beta");
    assert_eq!(client.peer().device_type, DeviceType::Phone);
    assert_eq!(server.peer().device_id, identity_a.device_id());
    assert_eq!(server.peer().name, "Alpha");

    // Neither side is pinned, so both show a code and they agree.
    let client_code = client_sas.expect("a code to confirm");
    let server_code = server_sas.expect("a code to confirm");
    assert_eq!(client_code, server_code);
    assert_eq!(client_code.len(), 6);

    // Packets travel in both directions over the encrypted session.
    let (mut client_send, mut client_recv) = client.split();
    let (mut server_send, mut server_recv) = server.split();

    let mut packet = cosync_core::protocol::Packet::data("cosync.ping");
    packet.body_mut().insert_str("message", "hello there");
    client_send.send(&packet).await.expect("sends");

    let received = server_recv.recv().await.expect("receives");
    assert_eq!(received.ptype(), PacketType::Data);
    assert_eq!(received.plugin_type(), Some("cosync.ping"));
    assert_eq!(received.body().get_str("message"), Some("hello there"));

    let mut reply = cosync_core::protocol::Packet::data("cosync.pong");
    reply.body_mut().insert_str("message", "and back");
    server_send.send(&reply).await.expect("sends");

    let received = client_recv.recv().await.expect("receives");
    assert_eq!(received.body().get_str("message"), Some("and back"));
}

#[tokio::test]
async fn a_pinned_peer_needs_no_confirmation() {
    let (listener, address) = listener().await;

    let identity_a = DeviceIdentity::from_seed([0x31; 32]);
    let identity_b = DeviceIdentity::from_seed([0x32; 32]);

    // Both sides have already paired with each other.
    let mut trust = TrustStore::new();
    trust.pin(peer_from(&identity_a, "Alpha"));
    trust.pin(peer_from(&identity_b, "Beta"));

    let server = tokio::spawn({
        let identity_b = identity_b.clone();
        let trust = trust.clone();
        async move {
            let (stream, _) = listener.accept().await.expect("accepts");
            Link::accept(
                stream,
                &identity_b,
                "Beta",
                DeviceType::Phone,
                &trust,
                &Capabilities::default(),
            )
            .await
        }
    });

    let client = Link::connect(
        address,
        &identity_a,
        "Alpha",
        DeviceType::Desktop,
        &trust,
        &Capabilities::default(),
    )
    .await
    .expect("connects");

    let (server, server_sas) = server.await.expect("joins").expect("handshakes");
    let (client, client_sas) = client;

    assert!(client_sas.is_none(), "a pinned peer needs no code");
    assert!(server_sas.is_none(), "a pinned peer needs no code");

    // The link still works.
    let (mut client_send, _client_recv) = client.split();
    let (_server_send, mut server_recv) = server.split();
    client_send
        .send(&cosync_core::protocol::Packet::data("cosync.ping"))
        .await
        .expect("sends");
    server_recv.recv().await.expect("receives");
}

#[tokio::test]
async fn an_unknown_peer_is_asked_to_confirm_rather_than_refused() {
    let (listener, address) = listener().await;

    let identity_a = DeviceIdentity::from_seed([0x41; 32]);
    let identity_b = DeviceIdentity::from_seed([0x42; 32]);

    // The store pins a completely different device.
    let other = DeviceIdentity::from_seed([0x43; 32]);
    let mut trust = TrustStore::new();
    trust.pin(peer_from(&other, "Somebody Else"));

    let server = tokio::spawn({
        let identity_b = identity_b.clone();
        let trust = trust.clone();
        async move {
            let (stream, _) = listener.accept().await.expect("accepts");
            Link::accept(
                stream,
                &identity_b,
                "Beta",
                DeviceType::Phone,
                &trust,
                &Capabilities::default(),
            )
            .await
        }
    });

    let client = Link::connect(
        address,
        &identity_a,
        "Alpha",
        DeviceType::Desktop,
        &trust,
        &Capabilities::default(),
    )
    .await
    .expect("connects");
    let (server, _) = server.await.expect("joins").expect("handshakes");
    let (client, client_sas) = client;

    // The peer is unknown, so a code is shown rather than the connection
    // being refused. The user decides whether to trust it.
    assert!(client_sas.is_some(), "an unknown peer needs a code");

    let (mut client_send, _client_recv) = client.split();
    let (_server_send, mut server_recv) = server.split();
    client_send
        .send(&cosync_core::protocol::Packet::data("cosync.ping"))
        .await
        .expect("sends");
    server_recv.recv().await.expect("receives");
}

#[tokio::test]
async fn a_corrupted_pin_is_refused() {
    let (listener, address) = listener().await;

    let identity_a = DeviceIdentity::from_seed([0x51; 32]);
    let identity_b = DeviceIdentity::from_seed([0x52; 32]);
    let other = DeviceIdentity::from_seed([0x53; 32]);

    // The pin has the right identifier but the wrong keys, which is what a
    // damaged or tampered store looks like. The handshake must not continue.
    let mut trust = TrustStore::new();
    trust.pin(TrustedPeer {
        device_id: identity_a.device_id(),
        signing_public: other.signing_public(),
        agreement_public: other.agreement_public(),
        name: "Alpha".to_owned(),
        device_type: DeviceType::Desktop,
        paired_at: 0,
    });

    let server = tokio::spawn({
        let identity_b = identity_b.clone();
        let trust = trust.clone();
        async move {
            let (stream, _) = listener.accept().await.expect("accepts");
            Link::accept(
                stream,
                &identity_b,
                "Beta",
                DeviceType::Phone,
                &trust,
                &Capabilities::default(),
            )
            .await
        }
    });

    let client = Link::connect(
        address,
        &identity_a,
        "Alpha",
        DeviceType::Desktop,
        &trust,
        &Capabilities::default(),
    )
    .await;

    let server = server.await.expect("joins");

    assert!(
        server.is_err() || client.is_err(),
        "a pin mismatch must be refused"
    );
}

#[tokio::test]
async fn a_large_body_survives_the_round_trip() {
    let (listener, address) = listener().await;

    let identity_a = DeviceIdentity::from_seed([0x51; 32]);
    let identity_b = DeviceIdentity::from_seed([0x52; 32]);
    let trust = TrustStore::new();

    let server = tokio::spawn({
        let identity_b = identity_b.clone();
        let trust = trust.clone();
        async move {
            let (stream, _) = listener.accept().await.expect("accepts");
            Link::accept(
                stream,
                &identity_b,
                "Beta",
                DeviceType::Phone,
                &trust,
                &Capabilities::default(),
            )
            .await
        }
    });

    let (client, _) = Link::connect(
        address,
        &identity_a,
        "Alpha",
        DeviceType::Desktop,
        &trust,
        &Capabilities::default(),
    )
    .await
    .expect("connects");
    let (server, _) = server.await.expect("joins").expect("handshakes");

    let (mut client_send, _client_recv) = client.split();
    let (_server_send, mut server_recv) = server.split();

    // A body close to the frame limit.
    let payload = "x".repeat(100 * 1024);
    let mut packet = cosync_core::protocol::Packet::data("cosync.share.begin");
    packet.body_mut().insert_str("text", &payload);
    client_send.send(&packet).await.expect("sends");

    let received = server_recv.recv().await.expect("receives");
    assert_eq!(
        received.body().get_str("text").map(str::len),
        Some(payload.len())
    );
}
