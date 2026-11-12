//! Finding peers on the local network.
//!
//! Discovery is a UDP broadcast on a fixed port. It is deliberately cheap:
//! the announcement is a few dozen bytes and is sent rarely, on start up and
//! whenever the network changes.
//!
//! Broadcast only reaches the local link, which is exactly what we want. It
//! also means a device behind a router is invisible here, which is why the
//! WAN transport exists.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;

use crate::protocol::Body;
use crate::transport::error::{Result, TransportError};

/// The UDP port CoSync announces itself on.
pub const DISCOVERY_PORT: u16 = 17416;

/// The largest announcement we will read.
pub const MAX_ANNOUNCEMENT_LEN: usize = 512;

/// How often a discovery announcement is repeated.
pub const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(30);

/// The public announcement a device broadcasts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    /// The sending device's identifier.
    pub device_id: String,
    /// The first eight bytes of the hash of the device's signing key, so a
    /// peer can recognise a device it has already paired with without
    /// exchanging keys yet.
    pub fingerprint: [u8; 8],
    /// The TCP port the device listens on.
    pub tcp_port: u16,
    /// A random value that makes every announcement unique.
    pub nonce: [u8; 8],
}

impl Announcement {
    /// Builds an announcement.
    #[must_use]
    pub fn new(device_id: &str, fingerprint: [u8; 8], tcp_port: u16) -> Self {
        let mut nonce = [0u8; 8];
        // A failure here is not fatal: the announcement still works, it just
        // repeats. The system random source does not fail in practice.
        let _ = getrandom::fill(&mut nonce);

        Self {
            device_id: device_id.to_owned(),
            fingerprint,
            tcp_port,
            nonce,
        }
    }

    /// Encodes the announcement.
    ///
    /// # Errors
    ///
    /// Returns an error when the body cannot be encoded.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut body = Body::new();
        body.insert_str("device_id", &self.device_id);
        body.insert_bytes("fp", &self.fingerprint);
        body.insert_u64("port", u64::from(self.tcp_port));
        body.insert_bytes("nonce", &self.nonce);
        Ok(body.encode()?)
    }

    /// Decodes an announcement.
    ///
    /// # Errors
    ///
    /// Returns an error when the announcement is malformed.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let body = Body::decode(bytes)?;

        let device_id = body.require_str("device_id")?.to_owned();
        let fingerprint_bytes = body.require_bytes("fp")?;
        let nonce_bytes = body.require_bytes("nonce")?;
        let tcp_port = body.require_u64("port")?;

        if fingerprint_bytes.len() != 8 || nonce_bytes.len() != 8 {
            return Err(TransportError::Protocol(
                crate::protocol::ProtocolError::InvalidField {
                    field: "fp",
                    reason: "the fingerprint and the nonce must be 8 bytes".to_owned(),
                },
            ));
        }

        if tcp_port > u64::from(u16::MAX) {
            return Err(TransportError::Protocol(
                crate::protocol::ProtocolError::InvalidField {
                    field: "port",
                    reason: "the port is out of range".to_owned(),
                },
            ));
        }

        let mut fingerprint = [0u8; 8];
        fingerprint.copy_from_slice(fingerprint_bytes);
        let mut nonce = [0u8; 8];
        nonce.copy_from_slice(nonce_bytes);

        Ok(Self {
            device_id,
            fingerprint,
            tcp_port: tcp_port as u16,
            nonce,
        })
    }
}

/// The UDP socket used for discovery.
#[derive(Debug)]
pub struct Discovery {
    socket: UdpSocket,
}

impl Discovery {
    /// Binds the discovery socket.
    ///
    /// # Errors
    ///
    /// Returns an error when the port cannot be bound.
    pub fn bind() -> Result<Self> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;

        // Several instances on one machine must be able to listen at the same
        // time, otherwise a second daemon would silently fail to discover
        // anything.
        socket.set_reuse_address(true)?;
        socket.set_broadcast(true)?;

        // Without this, a broadcast datagram would only reach one of the
        // sockets bound to the port. With it, every instance on the machine
        // sees the announcement, which is what a test run and a second
        // daemon both need.
        #[cfg(unix)]
        socket.set_reuse_port(true)?;

        let address = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT));
        socket.bind(&address.into())?;
        socket.set_nonblocking(true)?;

        Ok(Self {
            socket: UdpSocket::from_std(socket.into())?,
        })
    }

    /// The port the socket is bound to.
    #[must_use]
    pub fn local_port(&self) -> u16 {
        self.socket.local_addr().map(|a| a.port()).unwrap_or(0)
    }

    /// Sends an announcement to the given addresses.
    ///
    /// Returns the number of datagrams that were sent.
    ///
    /// # Errors
    ///
    /// Returns an error when the datagram cannot be sent.
    pub async fn announce(
        &self,
        targets: &[SocketAddr],
        announcement: &Announcement,
    ) -> Result<usize> {
        let payload = announcement.encode()?;
        let mut sent = 0;

        for target in targets {
            if self.socket.send_to(&payload, target).await.is_ok() {
                sent += 1;
            }
        }

        Ok(sent)
    }

    /// Reads the next announcement.
    ///
    /// # Errors
    ///
    /// Returns an error when the socket fails. A malformed announcement is
    /// reported as an error too; the caller decides whether to keep going.
    pub async fn recv(&self) -> Result<(SocketAddr, Announcement)> {
        let mut buffer = vec![0u8; MAX_ANNOUNCEMENT_LEN];
        let (read, from) = self.socket.recv_from(&mut buffer).await?;

        buffer.truncate(read);
        Ok((from, Announcement::decode(&buffer)?))
    }
}

/// The broadcast addresses of every usable interface.
///
/// The loopback interface is skipped: announcing on it only reaches this
/// machine.
#[must_use]
pub fn broadcast_addresses() -> Vec<SocketAddr> {
    let mut addresses = Vec::new();

    let interfaces = match if_addrs::get_if_addrs() {
        Ok(interfaces) => interfaces,
        Err(_) => return addresses,
    };

    for interface in interfaces {
        if interface.is_loopback() {
            continue;
        }

        let if_addrs::IfAddr::V4(address) = interface.addr else {
            continue;
        };

        // Some platforms know the broadcast address, others do not, and some
        // interfaces (a point to point link, for instance) have neither.
        let broadcast = address.broadcast.unwrap_or_else(|| {
            let ip = u32::from(address.ip);
            let mask = u32::from(address.netmask);
            Ipv4Addr::from(ip | !mask)
        });

        addresses.push(SocketAddr::V4(SocketAddrV4::new(broadcast, DISCOVERY_PORT)));
    }

    // The global broadcast address reaches interfaces that did not report
    // their own, such as some virtual adapters.
    addresses.push(SocketAddr::V4(SocketAddrV4::new(
        Ipv4Addr::BROADCAST,
        DISCOVERY_PORT,
    )));

    addresses.sort();
    addresses.dedup();
    addresses
}

/// The IPv4 addresses of this machine, excluding loopback.
#[must_use]
pub fn local_addresses() -> Vec<Ipv4Addr> {
    let mut addresses = Vec::new();

    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return addresses;
    };

    for interface in interfaces {
        if interface.is_loopback() {
            continue;
        }
        if let if_addrs::IfAddr::V4(address) = interface.addr {
            addresses.push(address.ip);
        }
    }

    addresses
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announcements_round_trip() {
        let announcement = Announcement::new("abcd", [1; 8], 17_416);

        let bytes = announcement.encode().expect("encodes");
        assert!(bytes.len() < MAX_ANNOUNCEMENT_LEN);

        let decoded = Announcement::decode(&bytes).expect("decodes");
        assert_eq!(decoded, announcement);
    }

    #[test]
    fn every_announcement_has_a_fresh_nonce() {
        let a = Announcement::new("abcd", [1; 8], 17_416);
        let b = Announcement::new("abcd", [1; 8], 17_416);
        assert_ne!(a.nonce, b.nonce);
    }

    #[test]
    fn a_truncated_announcement_is_rejected() {
        let bytes = Announcement::new("abcd", [1; 8], 17_416)
            .encode()
            .expect("encodes");
        assert!(Announcement::decode(&bytes[..5]).is_err());
    }

    #[test]
    fn a_garbage_announcement_is_rejected() {
        assert!(Announcement::decode(&[0xff, 0xff, 0xff]).is_err());
    }

    #[test]
    fn the_broadcast_list_contains_the_global_address() {
        let addresses = broadcast_addresses();
        assert!(addresses
            .iter()
            .any(|a| a.ip() == std::net::Ipv4Addr::BROADCAST));
    }

    #[test]
    fn the_broadcast_list_has_no_duplicates() {
        let addresses = broadcast_addresses();
        let mut sorted = addresses.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(addresses, sorted);
    }
}
