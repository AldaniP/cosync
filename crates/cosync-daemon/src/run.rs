//! The headless node.
//!
//! This is the daemon without any user interface: it discovers peers on the
//! local network, pairs with them, and keeps the sessions alive. It is what
//! `cosync run` starts, and it is the part of the daemon that the macOS menu
//! bar app embeds.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use cosync_core::crypto::DeviceIdentity;
use cosync_core::device::{DeviceType, TrustStore, TrustedPeer};
use cosync_core::protocol::{Packet, PacketType};
use cosync_core::store::{identity_path, load_or_create, trust_store_path};
use cosync_core::transport::lan::discovery::{broadcast_addresses, Announcement, Discovery};
use cosync_core::transport::lan::{Link, PeerInfo};
use cosync_core::transport::{Endpoint, LinkSelector, Scope, TransportId};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

/// How often the node announces itself.
const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(3);

/// How often a keepalive is sent.
const PING_INTERVAL: Duration = Duration::from_secs(5);

/// How long we wait for the peer to connect to us before we do it ourselves.
///
/// The peer with the smaller identifier opens the connection, so the two
/// devices never open two connections at the same time. This is the safety
/// net for the case where an announcement was lost.
const CONNECT_FALLBACK: Duration = Duration::from_secs(4);

/// Options for the node.
#[derive(Debug, Clone)]
pub struct Options {
    /// The name other devices see.
    pub name: String,
    /// The kind of device this is.
    pub device_type: DeviceType,
    /// The TCP port to listen on. Zero picks a free one.
    pub port: u16,
    /// Accept a new peer without asking the user to confirm the code.
    ///
    /// This is what the automated tests use. A real installation always asks.
    pub accept_first: bool,
}

/// Something that happened.
enum Event {
    /// A peer announced itself on the local network.
    Discovered(SocketAddr, Announcement),
    /// A peer finished the handshake.
    Connected(Box<Link>, Option<String>),
    /// Time to send a keepalive.
    Tick,
}

/// Starts the node and runs it until the process is stopped.
pub async fn run(options: Options) -> Result<()> {
    let identity_path = identity_path()?;
    let trust_path = trust_store_path()?;

    let identity = load_or_create(&identity_path)?;
    let mut trust = TrustStore::load(&trust_path)?;

    let listener = TcpListener::bind(("0.0.0.0", options.port))
        .await
        .context("could not open the TCP listener")?;
    let tcp_port = listener.local_addr()?.port();

    let discovery = Arc::new(Discovery::bind().context("could not open the discovery socket")?);

    println!("cosync node {}", identity.device_id());
    println!("  name     {}", options.name);
    println!("  identity {}", identity_path.display());
    println!("  trust    {}", trust_path.display());
    println!("  tcp      {tcp_port}");
    println!();

    let (events_tx, mut events_rx) = mpsc::channel::<Event>(64);

    // Accept incoming connections.
    {
        let events_tx = events_tx.clone();
        let identity = identity.clone();
        let trust = trust.clone();
        let options = options.clone();

        tokio::spawn(async move {
            loop {
                let Ok((stream, peer_addr)) = listener.accept().await else {
                    continue;
                };

                let events_tx = events_tx.clone();
                let identity = identity.clone();
                let trust = trust.clone();
                let options = options.clone();

                tokio::spawn(async move {
                    match Link::accept(
                        stream,
                        &identity,
                        &options.name,
                        options.device_type,
                        &trust,
                    )
                    .await
                    {
                        Ok((link, sas)) => {
                            println!("connection from {peer_addr}");
                            let _ = events_tx.send(Event::Connected(Box::new(link), sas)).await;
                        }
                        Err(error) => {
                            eprintln!("connection from {peer_addr} failed: {error}");
                        }
                    }
                });
            }
        });
    }

    // Listen for announcements.
    {
        let events_tx = events_tx.clone();
        let identity = identity.clone();
        let discovery = Arc::clone(&discovery);

        tokio::spawn(async move {
            loop {
                match discovery.recv().await {
                    Ok((addr, announcement)) => {
                        if announcement.device_id == identity.device_id() {
                            continue;
                        }
                        let _ = events_tx.send(Event::Discovered(addr, announcement)).await;
                    }
                    Err(error) => {
                        // A malformed announcement is ignored: the port is
                        // shared with other software and stray traffic is
                        // normal.
                        tracing::debug!("ignoring a discovery packet: {error}");
                    }
                }
            }
        });
    }

    // Announce ourselves.
    {
        let identity = identity.clone();
        let discovery = Arc::clone(&discovery);

        tokio::spawn(async move {
            let fingerprint = fingerprint_of(&identity);
            let targets = broadcast_addresses();

            loop {
                let announcement = Announcement::new(&identity.device_id(), fingerprint, tcp_port);
                let _ = discovery.announce(&targets, &announcement).await;

                tokio::time::sleep(ANNOUNCE_INTERVAL).await;
            }
        });
    }

    // Keepalive.
    {
        let events_tx = events_tx.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(PING_INTERVAL);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let _ = events_tx.send(Event::Tick).await;
            }
        });
    }

    // The main loop.
    //
    // Exactly one link is kept per peer. Both devices would otherwise open a
    // connection at the same time, which produces two links, two handshakes
    // and two pairing codes for one peer. The rule is simple: the device with
    // the smaller identifier opens the connection.
    let mut links: HashMap<String, ()> = HashMap::new();
    let mut waiting: HashMap<String, (SocketAddr, Instant)> = HashMap::new();
    let mut selector = LinkSelector::new();

    while let Some(event) = events_rx.recv().await {
        match event {
            Event::Discovered(addr, announcement) => {
                if announcement.tcp_port == 0 || links.contains_key(&announcement.device_id) {
                    continue;
                }

                let target = SocketAddr::new(addr.ip(), announcement.tcp_port);

                if identity.device_id() < announcement.device_id {
                    // We are the one that opens the connection.
                    if let Some(link) = open_link(
                        target,
                        &announcement.device_id,
                        &identity,
                        &options,
                        &mut trust,
                        &trust_path,
                    )
                    .await
                    {
                        selector.upsert(
                            &link.peer().device_id,
                            Endpoint::new(TransportId::Lan, target, Scope::Local),
                            Instant::now(),
                        );
                        let id = link.peer().device_id.clone();
                        spawn_link(link);
                        links.insert(id, ());
                    }
                } else {
                    // We wait for the peer to connect to us, but remember it
                    // so we can do it ourselves if the announcement was lost.
                    waiting
                        .entry(announcement.device_id.clone())
                        .or_insert((target, Instant::now()));
                }
            }
            Event::Connected(link, sas) => {
                let device_id = link.peer().device_id.clone();

                if links.contains_key(&device_id) {
                    println!("ignoring a duplicate connection to {device_id}");
                    continue;
                }
                waiting.remove(&device_id);

                if let Some(code) = sas {
                    if !confirm(&device_id, &code, options.accept_first).await? {
                        continue;
                    }
                    pin_peer(&mut trust, &trust_path, &link)?;
                }

                println!("paired with {device_id}");
                spawn_link(link);
                links.insert(device_id, ());
            }
            Event::Tick => {
                // Peers that never connected to us: do it ourselves.
                let overdue: Vec<(String, SocketAddr)> = waiting
                    .iter()
                    .filter(|(_, (_, since))| since.elapsed() > CONNECT_FALLBACK)
                    .map(|(id, (addr, _))| (id.clone(), *addr))
                    .collect();

                for (device_id, target) in overdue {
                    waiting.remove(&device_id);
                    if links.contains_key(&device_id) {
                        continue;
                    }

                    if let Some(link) = open_link(
                        target,
                        &device_id,
                        &identity,
                        &options,
                        &mut trust,
                        &trust_path,
                    )
                    .await
                    {
                        selector.upsert(
                            &link.peer().device_id,
                            Endpoint::new(TransportId::Lan, target, Scope::Local),
                            Instant::now(),
                        );
                        let id = link.peer().device_id.clone();
                        spawn_link(link);
                        links.insert(id, ());
                    }
                }
            }
        }
    }

    Ok(())
}

/// Starts a task that owns a link: it reads what the peer sends and sends a
/// keepalive every so often.
fn spawn_link(mut link: Box<Link>) {
    tokio::spawn(async move {
        let peer = link.peer().device_id.clone();
        let mut next_ping = Instant::now() + PING_INTERVAL;

        loop {
            match tokio::time::timeout(Duration::from_secs(1), link.recv()).await {
                Ok(Ok(packet)) => {
                    if packet.ptype() == PacketType::Ping {
                        // A keepalive is not worth printing.
                    } else {
                        println!("{peer} sent {}: {:?}", packet.ptype(), packet.plugin_type());
                    }
                }
                Ok(Err(error)) => {
                    tracing::debug!("the link to {peer} failed: {error}");
                    break;
                }
                Err(_) => {}
            }

            if Instant::now() >= next_ping {
                if let Err(error) = link.send(&ping_packet()).await {
                    tracing::debug!("could not ping {peer}: {error}");
                    break;
                }
                next_ping = Instant::now() + PING_INTERVAL;
            }
        }
    });
}

/// Opens a connection to a peer and completes the pairing.
async fn open_link(
    target: SocketAddr,
    device_id: &str,
    identity: &DeviceIdentity,
    options: &Options,
    trust: &mut TrustStore,
    trust_path: &Path,
) -> Option<Box<Link>> {
    match Link::connect(target, identity, &options.name, options.device_type, trust).await {
        Ok((link, sas)) => {
            println!("discovered {device_id} at {target}");
            if let Some(code) = sas {
                let accepted = confirm(device_id, &code, options.accept_first)
                    .await
                    .unwrap_or(false);
                if !accepted {
                    return None;
                }
                if let Err(error) = pin_peer(trust, trust_path, &link) {
                    eprintln!("could not pin {device_id}: {error}");
                    return None;
                }
            }
            println!("paired with {device_id}");
            Some(Box::new(link))
        }
        Err(error) => {
            tracing::debug!("could not connect to {target}: {error}");
            None
        }
    }
}

/// Asks the user to confirm the code shown by both devices.
async fn confirm(device_id: &str, code: &str, accept_first: bool) -> Result<bool> {
    if accept_first {
        println!("  pairing with {device_id}, code {code} (auto accepted)");
        return Ok(true);
    }

    println!("  a device wants to pair: {device_id}");
    println!("  the code on both screens must match: {code}");
    print!("  type `yes` to accept: ");
    use std::io::Write;
    std::io::stdout().flush().ok();

    let answer = tokio::task::spawn_blocking(move || {
        use std::io::BufRead;
        let mut reader = std::io::BufReader::new(std::io::stdin());
        let mut line = String::new();
        reader.read_line(&mut line).ok();
        line
    })
    .await?;

    Ok(answer.trim().eq_ignore_ascii_case("yes"))
}

/// Pins the peer so later connections need no confirmation.
fn pin_peer(trust: &mut TrustStore, trust_path: &Path, link: &Link) -> Result<()> {
    let peer: &PeerInfo = link.peer();
    trust.pin(TrustedPeer {
        device_id: peer.device_id.clone(),
        signing_public: peer.signing_public,
        agreement_public: peer.agreement_public,
        name: peer.name.clone(),
        device_type: peer.device_type,
        paired_at: now_seconds(),
    });
    trust.save(trust_path)?;
    Ok(())
}

/// The first eight bytes of the hash of the device's signing key.
fn fingerprint_of(identity: &DeviceIdentity) -> [u8; 8] {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(identity.signing_public());
    let mut fingerprint = [0u8; 8];
    fingerprint.copy_from_slice(&digest[..8]);
    fingerprint
}

/// The ping packet the node sends.
fn ping_packet() -> Packet {
    let mut packet = Packet::new(PacketType::Ping);
    packet.body_mut().insert_u64("at", now_millis());
    packet
}

/// Milliseconds since the Unix epoch.
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Seconds since the Unix epoch.
fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
