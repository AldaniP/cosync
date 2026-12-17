//! The LAN link: a TCP connection with an encrypted session on top.
//!
//! The handshake happens in the clear, because the session keys do not exist
//! yet. Everything after it is sealed.
//!
//! A link is split into a writing and a reading half, so one task can send
//! while another receives.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;

use crate::crypto::handshake::{Hello, IdentityMessage};
use crate::crypto::{DeviceIdentity, PinnedPeer, Session, SessionReceiver, SessionSender};
use crate::device::{DeviceType, TrustStore};
use crate::protocol::{Body, Packet, PacketType};
use crate::transport::error::{Result, TransportError};
use crate::transport::frame_io::{read_frame, read_sealed, write_frame, write_sealed};
use crate::transport::Capabilities;

/// How long a handshake may take before the connection is dropped.
///
/// Without it a peer that connects and then stays silent holds a task, a
/// socket and a buffer forever (a slowloris).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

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
    reader: OwnedReadHalf,
    writer: OwnedWriteHalf,
    sender: SessionSender,
    receiver: SessionReceiver,
    buffer: Vec<u8>,
    peer: PeerInfo,
}

/// The writing half of a link.
#[derive(Debug)]
pub struct LinkWriter {
    stream: OwnedWriteHalf,
    session: SessionSender,
}

/// The reading half of a link.
#[derive(Debug)]
pub struct LinkReader {
    stream: OwnedReadHalf,
    session: SessionReceiver,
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
        capabilities: &Capabilities,
    ) -> Result<(Self, Option<String>)> {
        let stream = tokio::time::timeout(HANDSHAKE_TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| TransportError::Unexpected("the connection timed out".to_owned()))??;
        stream.set_nodelay(true)?;

        let outcome = handshake(stream, identity, name, device_type, trust, capabilities).await?;

        let link = Self {
            reader: outcome.0,
            writer: outcome.1,
            sender: outcome.2,
            receiver: outcome.3,
            buffer: Vec::new(),
            peer: outcome.4,
        };

        Ok((link, outcome.5))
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
        capabilities: &Capabilities,
    ) -> Result<(Self, Option<String>)> {
        stream.set_nodelay(true)?;

        let outcome = handshake(stream, identity, name, device_type, trust, capabilities).await?;

        let link = Self {
            reader: outcome.0,
            writer: outcome.1,
            sender: outcome.2,
            receiver: outcome.3,
            buffer: Vec::new(),
            peer: outcome.4,
        };

        Ok((link, outcome.5))
    }

    /// What we know about the peer.
    #[must_use]
    pub fn peer(&self) -> &PeerInfo {
        &self.peer
    }

    /// Splits the link into its two halves.
    #[must_use]
    pub fn split(self) -> (LinkWriter, LinkReader) {
        let writer = LinkWriter {
            stream: self.writer,
            session: self.sender,
        };
        let reader = LinkReader {
            stream: self.reader,
            session: self.receiver,
            buffer: self.buffer,
            peer: self.peer,
        };
        (writer, reader)
    }
}

impl LinkWriter {
    /// Sends a packet.
    ///
    /// # Errors
    ///
    /// Returns an error when the packet cannot be sealed or written.
    pub async fn send(&mut self, packet: &Packet) -> Result<()> {
        let body = packet.body().encode()?;
        write_sealed(&mut self.stream, &mut self.session, packet.ptype(), &body).await
    }
}

impl LinkReader {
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

    /// What we know about the peer.
    #[must_use]
    pub fn peer(&self) -> &PeerInfo {
        &self.peer
    }
}

/// Runs the handshake over an established stream.
///
/// The tuple is `(reader, writer, sender, receiver, peer info, sas)`.
#[allow(clippy::type_complexity)]
async fn handshake(
    stream: TcpStream,
    identity: &DeviceIdentity,
    name: &str,
    device_type: DeviceType,
    trust: &TrustStore,
    capabilities: &Capabilities,
) -> Result<(
    OwnedReadHalf,
    OwnedWriteHalf,
    SessionSender,
    SessionReceiver,
    PeerInfo,
    Option<String>,
)> {
    let mut handshake = crate::crypto::Handshake::new(identity, name, device_type.as_str())?;
    handshake.set_capabilities(capabilities.incoming.clone(), capabilities.outgoing.clone());
    let mut buffer = Vec::new();

    let (mut reader, mut writer) = stream.into_split();

    // Round one: both sides announce their public material.
    let hello_body = handshake.local_hello().to_body().encode()?;
    let hello_frame = crate::protocol::Frame::new(PacketType::Hello, hello_body)?;
    write_frame(&mut writer, &hello_frame).await?;

    let peer_hello_frame =
        tokio::time::timeout(HANDSHAKE_TIMEOUT, read_frame(&mut reader, &mut buffer))
            .await
            .map_err(|_| TransportError::Unexpected("the handshake timed out".to_owned()))??;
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
    let identity_body = handshake.local_identity_message()?.to_body().encode()?;
    let identity_frame = crate::protocol::Frame::new(PacketType::Identity, identity_body)?;
    write_frame(&mut writer, &identity_frame).await?;

    let peer_identity_frame =
        tokio::time::timeout(HANDSHAKE_TIMEOUT, read_frame(&mut reader, &mut buffer))
            .await
            .map_err(|_| TransportError::Unexpected("the handshake timed out".to_owned()))??;
    if peer_identity_frame.ptype() != PacketType::Identity {
        return Err(TransportError::Unexpected(format!(
            "expected IDENTITY, got {}",
            peer_identity_frame.ptype()
        )));
    }
    let peer_identity = IdentityMessage::from_body(&Body::decode(peer_identity_frame.body())?)?;
    handshake.set_peer_identity(peer_identity, pin.as_ref())?;

    let session: Session = handshake.finish()?;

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

    let (sender, receiver) = session.split();

    Ok((reader, writer, sender, receiver, peer, sas))
}
