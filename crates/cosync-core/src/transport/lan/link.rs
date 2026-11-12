//! The LAN link: a TCP connection with an encrypted session on top.
//!
//! The handshake happens in the clear, because the session keys do not exist
//! yet. Everything after it is sealed.

use std::net::SocketAddr;

use tokio::net::TcpStream;

use crate::crypto::handshake::{Hello, IdentityMessage};
use crate::crypto::{DeviceIdentity, PinnedPeer, Session};
use crate::device::{DeviceType, TrustStore};
use crate::protocol::{Body, Packet, PacketType};
use crate::transport::error::{Result, TransportError};
use crate::transport::frame_io::{read_frame, read_sealed, write_frame, write_sealed};

/// What we learned about the peer during the handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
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
    /// Plugin packet types the peer can receive.
    pub capabilities_in: Vec<String>,
    /// Plugin packet types the peer can send.
    pub capabilities_out: Vec<String>,
}

/// An encrypted connection to a peer.
#[derive(Debug)]
pub struct Link {
    stream: TcpStream,
    session: Session,
    buffer: Vec<u8>,
    peer: PeerInfo,
}

impl Link {
    /// Connects to a peer and performs the handshake.
    ///
    /// # Errors
    ///
    /// Returns an error when the connection fails or the handshake does not
    /// complete.
    pub async fn connect(
        addr: SocketAddr,
        identity: &DeviceIdentity,
        name: &str,
        device_type: DeviceType,
        trust: &TrustStore,
    ) -> Result<(Self, Option<String>)> {
        let stream = TcpStream::connect(addr).await?;
        stream.set_nodelay(true)?;

        let outcome = handshake(stream, identity, name, device_type, trust).await?;

        let link = Self {
            stream: outcome.0,
            session: outcome.1,
            buffer: Vec::new(),
            peer: outcome.2,
        };

        Ok((link, outcome.3))
    }

    /// Accepts an incoming connection and performs the handshake.
    ///
    /// # Errors
    ///
    /// Returns an error when the handshake does not complete.
    pub async fn accept(
        stream: TcpStream,
        identity: &DeviceIdentity,
        name: &str,
        device_type: DeviceType,
        trust: &TrustStore,
    ) -> Result<(Self, Option<String>)> {
        stream.set_nodelay(true)?;

        let outcome = handshake(stream, identity, name, device_type, trust).await?;

        let link = Self {
            stream: outcome.0,
            session: outcome.1,
            buffer: Vec::new(),
            peer: outcome.2,
        };

        Ok((link, outcome.3))
    }

    /// What we know about the peer.
    #[must_use]
    pub fn peer(&self) -> &PeerInfo {
        &self.peer
    }

    /// The address of the peer.
    ///
    /// # Errors
    ///
    /// Returns an error when the socket address cannot be read.
    pub fn peer_addr(&self) -> Result<SocketAddr> {
        Ok(self.stream.peer_addr()?)
    }

    /// The session, for example to reach the file transfer key.
    pub fn session(&mut self) -> &mut Session {
        &mut self.session
    }

    /// Sends a packet.
    ///
    /// # Errors
    ///
    /// Returns an error when the packet cannot be sealed or written.
    pub async fn send(&mut self, packet: &Packet) -> Result<()> {
        let body = packet.body().encode()?;
        write_sealed(&mut self.stream, &mut self.session, packet.ptype(), &body).await
    }

    /// Receives a packet.
    ///
    /// # Errors
    ///
    /// Returns an error when the frame cannot be read or decrypted.
    pub async fn recv(&mut self) -> Result<Packet> {
        let (ptype, body) =
            read_sealed(&mut self.stream, &mut self.session, &mut self.buffer).await?;
        Ok(Packet::with_body(ptype, Body::decode(&body)?))
    }
}

/// Runs the handshake over an established stream.
///
/// The tuple is `(stream, session, peer info, sas)`.
async fn handshake(
    mut stream: TcpStream,
    identity: &DeviceIdentity,
    name: &str,
    device_type: DeviceType,
    trust: &TrustStore,
) -> Result<(TcpStream, Session, PeerInfo, Option<String>)> {
    let mut handshake = crate::crypto::Handshake::new(identity, name, device_type.as_str())?;
    let mut buffer = Vec::new();

    // Round one: both sides announce their public material.
    let hello_packet = Packet::with_body(PacketType::Hello, handshake.local_hello().to_body());
    write_frame(
        &mut stream,
        &crate::protocol::Frame::new(PacketType::Hello, hello_packet.body().encode()?)?,
    )
    .await?;

    let peer_hello_frame = read_frame(&mut stream, &mut buffer).await?;
    if peer_hello_frame.ptype() != PacketType::Hello {
        return Err(TransportError::Unexpected(format!(
            "expected HELLO, got {}",
            peer_hello_frame.ptype()
        )));
    }
    let peer_hello = Hello::from_body(&Body::decode(peer_hello_frame.body())?)?;
    handshake.set_peer_hello(peer_hello)?;

    // The pin, if we have one for this peer.
    let pin: Option<PinnedPeer> = trust.pin_for(&handshake.peer_device_id()?);

    // Round two: the signature over the transcript.
    let identity_message = handshake.local_identity_message()?;
    write_frame(
        &mut stream,
        &crate::protocol::Frame::new(PacketType::Identity, identity_message.to_body().encode()?)?,
    )
    .await?;

    let peer_identity_frame = read_frame(&mut stream, &mut buffer).await?;
    if peer_identity_frame.ptype() != PacketType::Identity {
        return Err(TransportError::Unexpected(format!(
            "expected IDENTITY, got {}",
            peer_identity_frame.ptype()
        )));
    }
    let peer_identity = IdentityMessage::from_body(&Body::decode(peer_identity_frame.body())?)?;
    handshake.set_peer_identity(peer_identity, pin.as_ref())?;

    let session = handshake.finish()?;

    let peer_hello = handshake.peer_hello()?;
    let peer = PeerInfo {
        device_id: peer_hello.device_id.clone(),
        name: handshake.peer_identity()?.name.clone(),
        device_type: DeviceType::parse(&handshake.peer_identity()?.device_type),
        signing_public: peer_hello.signing_public,
        agreement_public: peer_hello.agreement_public,
        capabilities_in: handshake.peer_identity()?.capabilities_in.clone(),
        capabilities_out: handshake.peer_identity()?.capabilities_out.clone(),
    };

    // A peer we have not pinned yet needs the code confirmed by the user.
    let sas = if pin.is_none() {
        Some(crate::crypto::short_auth_string(&handshake.transcript()?)?)
    } else {
        None
    };

    Ok((stream, session, peer, sas))
}
