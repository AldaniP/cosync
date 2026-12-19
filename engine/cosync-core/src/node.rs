//! The node: discovery, links, plugins and trust, all in one place.
//!
//! Both the headless daemon and the macOS menu bar app run the same node.
//! The app adds a user interface; the daemon adds a command line. Neither
//! adds protocol logic.
//!
//! # The life of a peer
//!
//! ```text
//!   discovered ──► connecting ──► pairing ──► connected
//!                       │             │
//!                       └─────────────┴──► rejected, the link is dropped
//! ```
//!
//! A peer we have paired with before skips the pairing step: the pin proves
//! its identity, so the link is accepted straight away.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::net::TcpListener;
use tokio::sync::mpsc;

use crate::crypto::DeviceIdentity;
use crate::device::peer::PeerDevice;
use crate::device::{DeviceType, TrustStore, TrustedPeer};
use crate::plugin::{Plugin, PluginCommand, PluginContext, PluginRegistry, PluginSender};
use crate::protocol::{Packet, PacketType};
use crate::store::{identity_path, load_or_create, trust_store_path};
use crate::transport::error::{Result, TransportError};
use crate::transport::lan::discovery::{broadcast_addresses, Announcement, Discovery};
use crate::transport::lan::{Link, LinkReader, LinkWriter};
use crate::transport::wan::broker::Broker;
use crate::transport::wan::session::WanSession;
use crate::transport::wan::{WanPublisher, WanTransport};
use crate::transport::{Capabilities, Scope};

/// How often the node announces itself.
const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(3);

/// How often a keepalive is sent.
const PING_INTERVAL: Duration = Duration::from_secs(5);

/// How long a peer may stay silent before its links are dropped.
///
/// Five keepalives: a peer that misses all of them is not merely idle.
const SILENT_AFTER: Duration = Duration::from_secs(25);

/// How often the plugins are asked whether something changed locally.
const POLL_INTERVAL: Duration = Duration::from_millis(400);

/// How often a hello is published to look for a peer on the relay.
const WAN_HELLO_INTERVAL: Duration = Duration::from_secs(3);

/// The brokers the relay uses.
///
/// They are used in turn and every message goes to both, so a peer finds the
/// other one no matter which broker each of them ended up on.
const WAN_BROKERS: [Broker; 2] = crate::transport::wan::broker::DEFAULT_BROKERS;

/// How often the trust store is read again from disk.
///
/// Pairing can happen outside this process: the command line, or the menu bar
/// app while the daemon runs. Reloading is cheap (a small file) and makes such
/// a pairing take effect without a restart.
const TRUST_RELOAD_INTERVAL: Duration = Duration::from_secs(5);

/// How long we wait for the peer to connect to us before we do it ourselves.
///
/// The peer with the smaller identifier opens the connection, so the two
/// devices never open two connections at the same time. This is the safety
/// net for the case where an announcement was lost.
const CONNECT_FALLBACK: Duration = Duration::from_secs(4);

/// How long a pairing prompt may wait for the user before it is dropped.
///
/// An unanswered prompt would otherwise hold the link and block every
/// later connection attempt from that device.
const PENDING_TIMEOUT: Duration = Duration::from_secs(120);

/// How many incoming connections may be in their handshake at once.
///
/// A connection that has not completed the handshake costs a task, a socket
/// and a buffer, so the number is bounded. Beyond it new connections are
/// dropped instead of piling up.
const MAX_PENDING_HANDSHAKES: usize = 32;

/// How the node is set up.
#[derive(Debug, Clone)]
pub struct NodeConfig {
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
    /// Whether the local network may be used.
    ///
    /// Turning this off makes the node reach its peers through the relay only,
    /// which is how the relay path is tested and how a user keeps the
    /// traffic off a network they do not trust.
    pub use_lan: bool,
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            name: "CoSync".to_owned(),
            device_type: DeviceType::Unknown,
            port: 0,
            accept_first: false,
            use_lan: true,
        }
    }
}

/// A device the app knows about.
///
/// The list holds both the devices that are reachable right now and the ones
/// that were paired before and are simply not around, which is what the
/// device management screen shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceEntry {
    /// The device identifier.
    pub device_id: String,
    /// The display name.
    pub name: String,
    /// The kind of device.
    pub device_type: DeviceType,
    /// Whether it is reachable right now.
    pub connected: bool,
    /// Whether it is paired, i.e. in the trust store.
    pub paired: bool,
}

impl DeviceEntry {
    /// A short label, with the connection state.
    #[must_use]
    pub fn label(&self) -> String {
        let marker = if self.connected {
            "\u{25cf}"
        } else {
            "\u{25cb}"
        };
        format!("{marker} {}", self.name)
    }
}

/// Something the user interface should know about.
#[derive(Debug, Clone)]
pub enum NodeEvent {
    /// A peer is ready to use.
    PeerConnected(PeerDevice),
    /// A peer went away.
    PeerDisconnected {
        /// The peer that went away.
        device_id: String,
    },
    /// A peer wants to pair and the user has to confirm the code.
    PairingNeeded {
        /// The peer that wants to pair.
        device_id: String,
        /// The code both devices show.
        code: String,
    },
    /// A peer was paired and pinned.
    Paired {
        /// The peer that was paired.
        device_id: String,
    },
    /// A peer sent something that no plugin wanted.
    UnhandledPacket {
        /// The peer that sent it.
        device_id: String,
        /// The packet type.
        packet_type: String,
    },
    /// A pairing prompt expired unanswered, so the peer is no longer pending.
    PairingExpired {
        /// The peer whose prompt expired.
        device_id: String,
    },
    /// Something worth telling the user about.
    Notice(String),
    /// The devices that are connected or were paired, sent when the list
    /// changes.
    DeviceList(Vec<DeviceEntry>),
}

/// What the user interface asks the node to do.
#[derive(Debug, Clone)]
pub enum NodeCommand {
    /// Send a packet to a peer.
    Send {
        /// The peer to send to.
        device_id: String,
        /// The packet to send.
        packet: Packet,
    },
    /// The user confirmed the pairing code.
    ConfirmPairing {
        /// The peer to pair with.
        device_id: String,
    },
    /// The user rejected the pairing.
    RejectPairing {
        /// The peer to reject.
        device_id: String,
    },
    /// Forget a device.
    ///
    /// It is removed from the trust store and disconnected, so it has to be
    /// paired again before it can talk to us.
    ForgetDevice {
        /// The device to forget.
        device_id: String,
    },
    /// The node should stop.
    Shutdown,
}

/// A running node.
pub struct Node {
    commands: mpsc::UnboundedSender<NodeCommand>,
    events: Option<mpsc::UnboundedReceiver<NodeEvent>>,
    peers: Arc<Mutex<Vec<PeerDevice>>>,
    plugin_sender: PluginSender,
}

impl std::fmt::Debug for Node {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Node")
            .field("peers", &self.peers.lock().map(|p| p.len()).unwrap_or(0))
            .finish_non_exhaustive()
    }
}

/// Builds a node.
pub struct NodeBuilder {
    config: NodeConfig,
    plugins: Vec<Box<dyn Plugin>>,
}

impl std::fmt::Debug for NodeBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeBuilder")
            .field("config", &self.config)
            .field("plugins", &self.plugins.len())
            .finish()
    }
}

impl NodeBuilder {
    /// Starts building a node.
    #[must_use]
    pub fn new(config: NodeConfig) -> Self {
        Self {
            config,
            plugins: Vec::new(),
        }
    }

    /// Adds a plugin.
    ///
    /// The plugins have to be registered before the node starts, because
    /// their capabilities are advertised during the handshake.
    #[must_use]
    pub fn plugin(mut self, plugin: Box<dyn Plugin>) -> Self {
        self.plugins.push(plugin);
        self
    }

    /// Starts the node.
    ///
    /// # Errors
    ///
    /// Returns an error when the identity cannot be loaded.
    pub async fn start(self) -> Result<Node> {
        let identity_path = identity_path()?;
        let trust_path = trust_store_path()?;

        let identity = load_or_create(&identity_path)?;
        let trust = TrustStore::load(&trust_path)?;

        let peers = Arc::new(Mutex::new(Vec::new()));

        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (commands_tx, commands_rx) = mpsc::unbounded_channel();
        let (plugin_tx, plugin_rx) = mpsc::unbounded_channel();

        let plugin_sender = PluginSender::channel(plugin_tx.clone());

        tokio::spawn(run(
            self.config,
            self.plugins,
            identity,
            trust,
            trust_path,
            Arc::clone(&peers),
            events_tx,
            commands_rx,
            plugin_rx,
            plugin_tx,
        ));

        Ok(Node {
            commands: commands_tx,
            events: Some(events_rx),
            peers,
            plugin_sender,
        })
    }
}

impl Node {
    /// Starts building a node.
    #[must_use]
    pub fn builder(config: NodeConfig) -> NodeBuilder {
        NodeBuilder::new(config)
    }

    /// The events the user interface should react to.
    pub fn events(&mut self) -> Option<&mut mpsc::UnboundedReceiver<NodeEvent>> {
        self.events.as_mut()
    }

    /// Takes the events out of the node.
    ///
    /// This frees the node, so the caller can use it while it waits for
    /// events.
    #[must_use]
    pub fn take_events(&mut self) -> Option<mpsc::UnboundedReceiver<NodeEvent>> {
        self.events.take()
    }

    /// The peers that are ready to use.
    #[must_use]
    pub fn peers(&self) -> Vec<PeerDevice> {
        self.peers
            .lock()
            .map(|peers| peers.clone())
            .unwrap_or_default()
    }

    /// Sends a packet to a peer.
    ///
    /// # Errors
    ///
    /// Returns an error when the node has stopped.
    pub fn send(&self, device_id: &str, packet: Packet) -> Result<()> {
        self.commands
            .send(NodeCommand::Send {
                device_id: device_id.to_owned(),
                packet,
            })
            .map_err(|_| TransportError::Unexpected("the node has stopped".to_owned()))
    }

    /// Confirms a pairing code.
    ///
    /// # Errors
    ///
    /// Returns an error when the node has stopped.
    pub fn confirm_pairing(&self, device_id: &str) -> Result<()> {
        self.commands
            .send(NodeCommand::ConfirmPairing {
                device_id: device_id.to_owned(),
            })
            .map_err(|_| TransportError::Unexpected("the node has stopped".to_owned()))
    }

    /// Forgets a device.
    ///
    /// It is removed from the trust store and disconnected, so it has to be
    /// paired again before it can talk to us.
    ///
    /// # Errors
    ///
    /// Returns an error when the node has stopped.
    pub fn forget_device(&self, device_id: &str) -> Result<()> {
        self.commands
            .send(NodeCommand::ForgetDevice {
                device_id: device_id.to_owned(),
            })
            .map_err(|_| TransportError::Unexpected("the node has stopped".to_owned()))
    }

    /// Rejects a pairing.
    ///
    /// # Errors
    ///
    /// Returns an error when the node has stopped.
    pub fn reject_pairing(&self, device_id: &str) -> Result<()> {
        self.commands
            .send(NodeCommand::RejectPairing {
                device_id: device_id.to_owned(),
            })
            .map_err(|_| TransportError::Unexpected("the node has stopped".to_owned()))
    }

    /// Tells the node to stop.
    ///
    /// # Errors
    ///
    /// Returns an error when the node has already stopped.
    pub fn shutdown(&self) -> Result<()> {
        self.commands
            .send(NodeCommand::Shutdown)
            .map_err(|_| TransportError::Unexpected("the node has stopped".to_owned()))
    }

    /// The sender the plugins use.
    #[must_use]
    pub fn plugin_sender(&self) -> PluginSender {
        self.plugin_sender.clone()
    }
}

/// A link that is waiting for the user to confirm the pairing code.
struct PendingLink {
    writer: LinkWriter,
    peer: PeerDevice,
    /// When the prompt was created, used to expire it.
    since: Instant,
}

/// How a peer is reached right now.
///
/// A peer can be reachable both ways at the same time: directly over the
/// local network, and through the relay. Both are kept, and the link selector
/// decides which one to use.
struct PeerLinks {
    /// The direct connection, when both devices are on the same network.
    lan: Option<LinkWriter>,
    /// Whether the relay session is up.
    wan: bool,
    /// When something was last heard from the peer.
    last_seen: Instant,
}

impl Default for PeerLinks {
    fn default() -> Self {
        Self {
            lan: None,
            wan: false,
            last_seen: Instant::now(),
        }
    }
}

impl PeerLinks {
    /// The scope of the best link.
    ///
    /// A local link always wins over the relay, which is the whole point of
    /// the ladder: when both devices share a network the traffic stays
    /// inside it.
    fn scope(&self) -> Scope {
        if self.lan.is_some() {
            Scope::Local
        } else {
            Scope::Internet
        }
    }

    /// Whether the peer can be reached at all.
    fn is_reachable(&self) -> bool {
        self.lan.is_some() || self.wan
    }
}

/// The answer to a ping, or `None` when the packet is not a ping that wants
/// one.
///
/// Without an answer a peer that has nothing to say stays silent, and the
/// other side cannot tell a quiet peer from a dead link. The answer is a ping
/// with `ack` set, which is never answered itself, so the two cannot ping-pong.
fn ping_reply(packet: &Packet) -> Option<Packet> {
    if packet.ptype() != PacketType::Ping || packet.body().get_bool("ack").is_some() {
        return None;
    }

    let mut reply = Packet::new(PacketType::Ping);
    reply.body_mut().insert_bool("ack", true);
    if let Some(at) = packet.body().get_u64("at") {
        reply.body_mut().insert_u64("at", at);
    }
    Some(reply)
}

/// Drops the links that have been silent for too long.
///
/// A link that looks connected but carries nothing is worse than no link:
/// the device stays in the list and every send goes nowhere. When a peer has
/// not been heard from for a few keepalives, its link and its relay session
/// are dropped, so discovery and the relay can build them again.
///
/// Returns the devices that were dropped.
fn expire_silent_links(
    links: &mut HashMap<String, PeerLinks>,
    wan_sessions: &mut HashMap<String, WanHandle>,
    now: Instant,
) -> Vec<String> {
    let mut dropped = Vec::new();

    links.retain(|device_id, peer| {
        if now.saturating_duration_since(peer.last_seen) <= SILENT_AFTER {
            return true;
        }

        tracing::debug!("{device_id} went silent, dropping its links");
        wan_sessions.remove(device_id);
        dropped.push(device_id.clone());
        false
    });

    dropped
}

/// Whether a pairing prompt created at `since` has waited too long.
fn pending_expired(since: Instant, now: Instant) -> bool {
    now.saturating_duration_since(since) > PENDING_TIMEOUT
}

/// Drops the pairing prompts that waited too long and returns their devices.
///
/// The caller still has to tell the user interface: the prompt it shows would
/// otherwise stay on screen for a peer that is gone.
fn expire_pending(pending: &mut HashMap<String, PendingLink>, now: Instant) -> Vec<String> {
    let expired: Vec<String> = pending
        .iter()
        .filter(|(_, entry)| pending_expired(entry.since, now))
        .map(|(device_id, _)| device_id.clone())
        .collect();

    for device_id in &expired {
        pending.remove(device_id);
    }

    expired
}

/// A relay session and the publisher it uses.
#[derive(Debug)]
struct WanHandle {
    publisher: crate::transport::wan::WanPublisher,
    session: WanSession,
    subscribed_topic: String,
    /// How many hellos have been sent for this session.
    hellos_sent: u32,
}

/// Sends a packet to a peer over the best link it has.
///
/// The local network comes first. The relay is only used when there is no
/// direct connection, which happens when the two devices are on different
/// networks.
async fn send_to(
    links: &mut HashMap<String, PeerLinks>,
    wan_sessions: &mut HashMap<String, WanHandle>,
    device_id: &str,
    packet: &Packet,
) -> Result<()> {
    let Some(peer) = links.get_mut(device_id) else {
        // The entry can be dropped when a local link closes, while the relay
        // session is still alive. Falling back to it keeps the device usable.
        if let Some(handle) = wan_sessions.get_mut(device_id) {
            let bytes = handle.session.seal(packet)?;
            return handle
                .publisher
                .publish(&handle.session.publish_topic(), bytes);
        }

        return Err(TransportError::Unexpected(format!(
            "{device_id} is not connected"
        )));
    };

    // The ladder: the local network first, the relay second.
    match peer.scope() {
        Scope::Local => {
            if let Some(writer) = peer.lan.as_mut() {
                tracing::debug!("sending {} over the local link", packet.ptype());
                return writer.send(packet).await;
            }
        }
        Scope::Internet => {}
    }

    if peer.wan {
        tracing::debug!("sending {} over the relay", packet.ptype());
        let Some(handle) = wan_sessions.get_mut(device_id) else {
            return Err(TransportError::Unexpected(
                "the relay session is missing".to_owned(),
            ));
        };
        let bytes = handle.session.seal(packet)?;
        return handle
            .publisher
            .publish(&handle.session.publish_topic(), bytes);
    }

    // The relay is not up yet, but there is a direct connection.
    if let Some(writer) = peer.lan.as_mut() {
        tracing::debug!("sending {} over the fallback local link", packet.ptype());
        return writer.send(packet).await;
    }

    Err(TransportError::Unexpected(format!(
        "{device_id} is not connected"
    )))
}

/// Messages the node's own tasks send to the main loop.
enum Internal {
    Accepted(Box<Link>, Option<String>),
    Discovered(SocketAddr, Announcement),
    Packet(String, Packet),
    LinkClosed(String),
    /// A message that arrived through the relay.
    WanMessage(String, Vec<u8>),
}

/// The result of trying to reach a peer.
enum ConnectOutcome {
    /// The peer is trusted and the link is ready.
    Ready(LinkWriter, LinkReader, PeerDevice),
    /// The peer is unknown and the user has to confirm the code.
    NeedsPairing(LinkWriter, LinkReader, PeerDevice, String),
}

/// The main loop of a node.
#[allow(clippy::too_many_arguments)]
async fn run(
    config: NodeConfig,
    plugins: Vec<Box<dyn Plugin>>,
    identity: DeviceIdentity,
    mut trust: TrustStore,
    trust_path: PathBuf,
    peers: Arc<Mutex<Vec<PeerDevice>>>,
    events_tx: mpsc::UnboundedSender<NodeEvent>,
    mut commands_rx: mpsc::UnboundedReceiver<NodeCommand>,
    mut plugin_rx: mpsc::UnboundedReceiver<PluginCommand>,
    plugin_tx: mpsc::UnboundedSender<PluginCommand>,
) {
    let registry = PluginRegistry::with_plugins(plugins);
    let capabilities = Arc::new(Capabilities {
        incoming: registry.capabilities_in(),
        outgoing: registry.capabilities_out(),
    });

    let listener = if config.use_lan {
        match TcpListener::bind(("0.0.0.0", config.port)).await {
            Ok(listener) => Some(listener),
            Err(error) => {
                let _ = events_tx.send(NodeEvent::Notice(format!(
                    "could not open the TCP listener: {error}"
                )));
                return;
            }
        }
    } else {
        None
    };

    let tcp_port = listener
        .as_ref()
        .and_then(|listener| listener.local_addr().ok())
        .map(|address| address.port())
        .unwrap_or(0);

    let _ = events_tx.send(NodeEvent::Notice(if config.use_lan {
        format!("listening on TCP port {tcp_port}")
    } else {
        "the local network is switched off".to_owned()
    }));

    let discovery = match Discovery::bind() {
        Ok(discovery) => Arc::new(discovery),
        Err(error) => {
            let _ = events_tx.send(NodeEvent::Notice(format!(
                "could not open the discovery socket: {error}"
            )));
            return;
        }
    };

    let (internal_tx, mut internal_rx) = mpsc::unbounded_channel::<Internal>();

    // Accept incoming connections.
    if let Some(listener) = listener {
        let internal_tx = internal_tx.clone();
        let identity = identity.clone();
        let trust = trust.clone();
        let config = config.clone();
        let capabilities = Arc::clone(&capabilities);
        let handshake_slots = Arc::new(tokio::sync::Semaphore::new(MAX_PENDING_HANDSHAKES));

        tokio::spawn(async move {
            loop {
                let Ok((stream, _peer_addr)) = listener.accept().await else {
                    continue;
                };

                // The permit lives until the handshake is over: a flood of
                // half-open connections cannot grow the task count.
                let Ok(permit) = Arc::clone(&handshake_slots).try_acquire_owned() else {
                    tracing::debug!("too many pending handshakes, dropping a connection");
                    drop(stream);
                    continue;
                };

                let internal_tx = internal_tx.clone();
                let identity = identity.clone();
                let trust = trust.clone();
                let config = config.clone();
                let capabilities = Arc::clone(&capabilities);

                tokio::spawn(async move {
                    let _permit = permit;

                    match Link::accept(
                        stream,
                        &identity,
                        &config.name,
                        config.device_type,
                        &trust,
                        &capabilities,
                    )
                    .await
                    {
                        Ok((link, sas)) => {
                            let _ = internal_tx.send(Internal::Accepted(Box::new(link), sas));
                        }
                        Err(error) => {
                            tracing::debug!("an incoming connection failed: {error}");
                        }
                    }
                });
            }
        });
    }

    // Listen for announcements.
    if config.use_lan {
        let internal_tx = internal_tx.clone();
        let identity = identity.clone();
        let discovery = Arc::clone(&discovery);

        tokio::spawn(async move {
            loop {
                match discovery.recv().await {
                    Ok((addr, announcement)) => {
                        if announcement.device_id == identity.device_id() {
                            continue;
                        }
                        let _ = internal_tx.send(Internal::Discovered(addr, announcement));
                    }
                    Err(error) => {
                        tracing::debug!("ignoring a discovery packet: {error}");
                    }
                }
            }
        });
    }

    // Announce ourselves.
    if config.use_lan {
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

    let mut links: HashMap<String, PeerLinks> = HashMap::new();
    let mut pending: HashMap<String, PendingLink> = HashMap::new();
    let mut waiting: HashMap<String, (SocketAddr, Instant)> = HashMap::new();
    let mut known: Vec<PeerDevice> = Vec::new();

    // The relay sessions, one for every peer we have paired with. They are
    // kept warm even while the local network is working, so the switch to the
    // relay does not have to wait for a connection to be set up.
    let mut wan_sessions: HashMap<String, WanHandle> = HashMap::new();
    let mut wan_publisher: Option<WanPublisher> = None;

    match WanTransport::connect(&WAN_BROKERS, &identity.device_id()) {
        Ok(mut transport) => {
            let publisher = transport.publisher();
            wan_publisher = Some(publisher.clone());

            // Every peer we have paired with gets a relay session. They are
            // kept warm even while the local network works, so the switch to
            // the relay does not have to wait for a connection.
            for peer in trust.iter() {
                let Ok(pair) = identity.pair_secret(&peer.agreement_public) else {
                    continue;
                };
                let Ok(session) = WanSession::new(
                    pair,
                    &identity.device_id(),
                    &peer.device_id,
                    &peer.name,
                    registry.capabilities_in(),
                    registry.capabilities_out(),
                ) else {
                    continue;
                };

                let sub_topic = session.subscribe_topic();
                let _ = publisher.subscribe(&sub_topic);
                wan_sessions.insert(
                    peer.device_id.clone(),
                    WanHandle {
                        publisher: publisher.clone(),
                        session,
                        subscribed_topic: sub_topic,
                        hellos_sent: 0,
                    },
                );
            }

            // Read whatever arrives through the relay.
            {
                let internal_tx = internal_tx.clone();
                tokio::spawn(async move {
                    while let Ok((topic, payload)) = transport.recv().await {
                        let _ = internal_tx.send(Internal::WanMessage(topic, payload));
                    }
                });
            }
        }
        Err(error) => {
            let _ = events_tx.send(NodeEvent::Notice(format!(
                "the relay is not available: {error}"
            )));
        }
    }

    let mut ticker = tokio::time::interval(POLL_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let mut next_ping = Instant::now() + PING_INTERVAL;
    let mut next_hello = Instant::now() + WAN_HELLO_INTERVAL;
    let mut next_reload = Instant::now() + TRUST_RELOAD_INTERVAL;
    let mut last_devices: Vec<DeviceEntry> = Vec::new();

    loop {
        tokio::select! {
            biased;

            Some(command) = commands_rx.recv() => {
                match command {
                    NodeCommand::Send { device_id, packet } => {
                        if let Err(error) =
                            send_to(&mut links, &mut wan_sessions, &device_id, &packet).await
                        {
                            tracing::debug!("could not send to {device_id}: {error}");
                        }
                    }
                    NodeCommand::ConfirmPairing { device_id } => {
                        confirm_pairing(
                            &device_id,
                            &mut pending,
                            &mut trust,
                            &trust_path,
                            &mut links,
                            &mut known,
                            &peers,
                            &events_tx,
                            &mut wan_sessions,
                            wan_publisher.as_ref(),
                            &identity,
                            &registry,
                        );
                    }
                    NodeCommand::RejectPairing { device_id } => {
                        pending.remove(&device_id);
                        let _ = events_tx.send(NodeEvent::Notice(format!(
                            "the pairing with {device_id} was rejected"
                        )));
                    }
                    NodeCommand::ForgetDevice { device_id } => {
                        if trust.unpin(&device_id) {
                            let _ = trust.save(&trust_path);
                        }
                        // Dropping the link closes the connection. The relay
                        // session is dropped as well, so a message from the
                        // old peer cannot bring it back.
                        links.remove(&device_id);
                        wan_sessions.remove(&device_id);
                        known.retain(|peer| peer.device_id != device_id);
                        set_peers(&peers, &known);
                        let _ = events_tx.send(NodeEvent::PeerDisconnected {
                            device_id: device_id.clone(),
                        });
                        let _ = events_tx.send(NodeEvent::Notice(format!(
                            "{device_id} was removed, pair it again to reconnect"
                        )));
                    }
                    NodeCommand::Shutdown => break,
                }
            }

            Some(command) = plugin_rx.recv() => {
                match command {
                    PluginCommand::Send { device_id, packet } => {
                        tracing::debug!(
                            "plugin send: {} plugin={:?} to {device_id}",
                            packet.ptype(),
                            packet.plugin_type()
                        );
                        if let Err(error) =
                            send_to(&mut links, &mut wan_sessions, &device_id, &packet).await
                        {
                            tracing::debug!("a plugin could not send to {device_id}: {error}");
                        }
                    }
                    PluginCommand::Pin { device_id } => {
                        confirm_pairing(
                            &device_id,
                            &mut pending,
                            &mut trust,
                            &trust_path,
                            &mut links,
                            &mut known,
                            &peers,
                            &events_tx,
                            &mut wan_sessions,
                            wan_publisher.as_ref(),
                            &identity,
                            &registry,
                        );
                    }
                }
            }

            Some(internal) = internal_rx.recv() => {
                match internal {
                    Internal::Accepted(link, sas) => {
                        let (writer, reader) = link.split();
                        let peer = peer_of(&reader);

                        // A relay session is not a reason to refuse the
                        // direct connection: the local link is faster and the
                        // ladder prefers it. Only a second local link is a
                        // duplicate.
                        if links.get(&peer.device_id).is_some_and(|link| link.lan.is_some()) {
                            let _ = events_tx.send(NodeEvent::Notice(format!(
                                "ignoring a duplicate connection to {}", peer.device_id
                            )));
                            continue;
                        }

                        // An incoming connection is treated exactly like an
                        // outgoing one, so the user is asked for a code in
                        // both directions.
                        let outcome = match sas {
                            Some(code) => {
                                ConnectOutcome::NeedsPairing(writer, reader, peer, code)
                            }
                            None => ConnectOutcome::Ready(writer, reader, peer),
                        };

                        settle(
                            outcome,
                            &config,
                            &mut trust,
                            &trust_path,
                            &mut links,
                            &mut pending,
                            &mut known,
                            &peers,
                            &events_tx,
                            &internal_tx,
                            &mut wan_sessions,
                            wan_publisher.as_ref(),
                            &identity,
                            &registry,
                        );
                    }
                    Internal::Discovered(addr, announcement) => {
                        // An established relay session does not make the
                        // direct link redundant: it is the cheap one, so it is
                        // still worth opening.
                        if announcement.tcp_port == 0
                            || links
                                .get(&announcement.device_id)
                                .is_some_and(|link| link.lan.is_some())
                            || pending.contains_key(&announcement.device_id)
                        {
                            continue;
                        }

                        let target = SocketAddr::new(addr.ip(), announcement.tcp_port);

                        if identity.device_id() < announcement.device_id {
                            // We are the one that opens the connection.
                            let Some(outcome) =
                                connect_to(target, &identity, &config, &trust, &capabilities).await
                            else {
                                continue;
                            };

                            settle(
                                outcome,
                                &config,
                                &mut trust,
                                &trust_path,
                                &mut links,
                                &mut pending,
                                &mut known,
                                &peers,
                                &events_tx,
                                &internal_tx,
                                &mut wan_sessions,
                                wan_publisher.as_ref(),
                                &identity,
                                &registry,
                            );
                        } else {
                            // We wait for the peer to connect to us, but
                            // remember it so we can do it ourselves if the
                            // announcement was lost.
                            waiting
                                .entry(announcement.device_id.clone())
                                .or_insert((target, Instant::now()));
                        }
                    }
                    Internal::Packet(device_id, packet) => {
                        tracing::debug!(
                            "packet from {device_id}: type={} plugin={:?}",
                            packet.ptype(),
                            packet.plugin_type()
                        );

                        // Anything from the peer proves the link is alive.
                        if let Some(peer) = links.get_mut(&device_id) {
                            peer.last_seen = Instant::now();
                        }

                        // A keepalive is answered, so the sender hears from
                        // us as well, and a quiet peer never looks dead.
                        if let Some(reply) = ping_reply(&packet) {
                            let _ = send_to(&mut links, &mut wan_sessions, &device_id, &reply).await;
                            continue;
                        }

                        if !links.contains_key(&device_id) {
                            // The peer has not been confirmed yet.
                            continue;
                        }

                        let context = PluginContext {
                            device_id: device_id.clone(),
                            sender: PluginSender::channel(plugin_tx.clone()),
                            recipients: Vec::new(),
                        };

                        match registry.dispatch(&context, &packet) {
                            Ok(true) => {}
                            Ok(false) => {
                                // Keepalives and the like are not meant for
                                // a plugin, so they are not worth reporting.
                                if packet.ptype() == PacketType::Data {
                                    let _ = events_tx.send(NodeEvent::UnhandledPacket {
                                        device_id,
                                        packet_type: packet
                                            .plugin_type()
                                            .unwrap_or_default()
                                            .to_owned(),
                                    });
                                }
                            }
                            Err(error) => {
                                let _ = events_tx.send(NodeEvent::Notice(format!(
                                    "a plugin failed: {error}"
                                )));
                            }
                        }
                    }
                    Internal::WanMessage(topic, payload) => {
                        // Find the session this message belongs to.
                        let Some(wan_device_id) = wan_sessions
                            .keys()
                            .find(|id| {
                                wan_sessions
                                    .get(*id)
                                    .is_some_and(|handle| {
                                        handle.session.matches_subscribe_topic(&topic)
                                    })
                            })
                            .cloned()
                        else {
                            continue;
                        };

                        let Some(handle) = wan_sessions.get_mut(&wan_device_id) else {
                            continue;
                        };

                        let was_established = handle.session.is_established();
                        let sender_id = wan_device_id.clone();

                        match handle.session.handle(&payload) {
                            Ok(Some(packet)) => {
                                let _ = internal_tx.send(Internal::Packet(sender_id, packet));
                            }
                            Ok(None) => {}
                            Err(error) => {
                                tracing::debug!("a relay message was refused: {error}");

                                // The peer may have restarted with fresh keys, in which
                                // case this session can never work again: its ephemeral
                                // secret is not the one the peer derived from. Starting
                                // over re-runs the hello exchange. Nothing is lost if the
                                // message was merely corrupt, because a fresh session is
                                // cheap and the old one was unusable anyway.
                                if handle.session.is_established() {
                                    if let Some(trusted) = trust.get(&wan_device_id) {
                                        if let Ok(pair) =
                                            identity.pair_secret(&trusted.agreement_public)
                                        {
                                            if let Ok(fresh) = WanSession::new(
                                                pair,
                                                &identity.device_id(),
                                                &wan_device_id,
                                                &trusted.name,
                                                registry.capabilities_in(),
                                                registry.capabilities_out(),
                                            ) {
                                                let sub = fresh.subscribe_topic();
                                                let _ = handle.publisher.subscribe(&sub);
                                                handle.session = fresh;
                                                handle.subscribed_topic = sub;
                                                if let Some(link) = links.get_mut(&wan_device_id) {
                                                    link.wan = false;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // A message that just arrived proves the session is
                        // usable. The entry may have been dropped when a local
                        // link closed, so it is restored, not only created on
                        // the first transition.
                        if handle.session.is_established() {
                            links.entry(wan_device_id.clone()).or_default().wan = true;
                        }

                        // The peer has been found: the relay link becomes
                        // usable, and the local link is kept as well so the
                        // faster one wins.
                        if !was_established && handle.session.is_established() {
                            tracing::debug!(
                                "relay session up: role={:?} keys={} peer={}",
                                handle.session.role(),
                                handle.session.key_fingerprint(),
                                wan_device_id,
                            );
                            let peer = PeerDevice::new(
                                &wan_device_id,
                                handle.session.peer_name(),
                                crate::device::DeviceType::Unknown,
                                [0; 32],
                                [0; 32],
                                handle.session.peer_capabilities_in(),
                                handle.session.peer_capabilities_out(),
                            )
                            .with_scope(Scope::Internet);

                            links.entry(wan_device_id.clone()).or_default().wan = true;

                            if !known.iter().any(|p| p.device_id == wan_device_id) {
                                known.push(peer.clone());
                                set_peers(&peers, &known);
                            }

                            let _ = events_tx.send(NodeEvent::PeerConnected(peer));
                        }
                    }
                    Internal::LinkClosed(device_id) => {
                        // The direct connection is gone. The relay session
                        // stays up, so the peer is still reachable.
                        let mut gone = false;
                        if let Some(peer) = links.get_mut(&device_id) {
                            peer.lan = None;
                            gone = !peer.is_reachable();
                        }

                        if gone {
                            links.remove(&device_id);
                            known.retain(|peer| peer.device_id != device_id);
                            set_peers(&peers, &known);
                            let _ = events_tx.send(NodeEvent::PeerDisconnected { device_id });
                        }
                    }
                }
            }

            _ = ticker.tick() => {
                // Let the plugins look at the local state.
                let sender = PluginSender::channel(plugin_tx.clone());
                registry.poll(&sender, &known);

                // Look for the peers on the relay, and keep the sessions
                // alive. The hello is published a few times a second, which
                // is enough to find a peer within a moment without being a
                // burden on the broker.
                // The device list is rebuilt every tick and published when it
                // changed. That covers pairing, forgetting, connecting,
                // disconnecting and a trust store edited by another process, all
                // with one mechanism.
                let devices = device_entries(&trust, &known);
                if devices != last_devices {
                    last_devices = devices.clone();
                    let _ = events_tx.send(NodeEvent::DeviceList(devices));
                }

                // A pairing may have happened in another process.
                if Instant::now() >= next_reload {
                    next_reload = Instant::now() + TRUST_RELOAD_INTERVAL;
                    if let Ok(reloaded) = TrustStore::load(&trust_path) {
                        trust = reloaded;
                    }
                }

                // A peer that was paired while the node was running has no
                // relay session yet. Creating it here instead of at start up
                // means pairing takes effect immediately, without a restart.
                if let Some(publisher) = &wan_publisher {
                    for peer in trust.iter() {
                        if wan_sessions.contains_key(&peer.device_id) {
                            continue;
                        }
                        let Ok(pair) = identity.pair_secret(&peer.agreement_public) else {
                            continue;
                        };
                        let Ok(session) = WanSession::new(
                            pair,
                            &identity.device_id(),
                            &peer.device_id,
                            &peer.name,
                            registry.capabilities_in(),
                            registry.capabilities_out(),
                        ) else {
                            continue;
                        };

                        let sub_topic = session.subscribe_topic();
                        let _ = publisher.subscribe(&sub_topic);
                        tracing::debug!("relay session created for {}", peer.device_id);
                        wan_sessions.insert(
                            peer.device_id.clone(),
                            WanHandle {
                                publisher: publisher.clone(),
                                session,
                                subscribed_topic: sub_topic,
                                hellos_sent: 0,
                            },
                        );
                    }
                }

                if Instant::now() >= next_hello {
                    next_hello = Instant::now() + WAN_HELLO_INTERVAL;
                    for handle in wan_sessions.values_mut() {
                        // Re-subscribe if the topic rotated into a new hour bucket
                        let current_sub = handle.session.subscribe_topic();
                        if handle.subscribed_topic != current_sub {
                            let old_sub = handle.subscribed_topic.clone();
                            tracing::debug!(
                                "rotating WAN subscribe topic for peer {}: old={}, new={}",
                                handle.session.peer_device_id(),
                                old_sub,
                                current_sub
                            );
                            if let Err(e) = handle.publisher.subscribe(&current_sub) {
                                tracing::warn!("failed to re-subscribe to rotated WAN topic: {e}");
                            } else {
                                handle.subscribed_topic = current_sub;
                                let _ = handle.publisher.unsubscribe(&old_sub);
                            }
                        }

                        // A session that was just rebuilt needs its hello
                        // published again, so the peer can finish the new
                        // handshake.
                        if handle.session.take_restarted() {
                            handle.hellos_sent = 0;
                        }

                        // Establishment is one-sided, so a few extra hellos
                        // are sent after it: the peer may have subscribed a
                        // moment after our last announcement.
                        if handle.session.is_established() && handle.hellos_sent >= 6 {
                            continue;
                        }
                        if let Ok(hello) = handle.session.hello() {
                            handle.hellos_sent += 1;
                            let _ = handle
                                .publisher
                                .publish(&handle.session.publish_topic(), hello);
                        }
                    }
                }

                // Peers that never connected to us: do it ourselves.
                let overdue: Vec<(String, SocketAddr)> = waiting
                    .iter()
                    .filter(|(_, (_, since))| since.elapsed() > CONNECT_FALLBACK)
                    .map(|(id, (addr, _))| (id.clone(), *addr))
                    .collect();

                for (device_id, target) in overdue {
                    waiting.remove(&device_id);
                    if links.contains_key(&device_id) || pending.contains_key(&device_id) {
                        continue;
                    }

                    let Some(outcome) = connect_to(target, &identity, &config, &trust, &capabilities).await
                    else {
                        continue;
                    };

                    settle(
                        outcome,
                        &config,
                        &mut trust,
                        &trust_path,
                        &mut links,
                        &mut pending,
                        &mut known,
                        &peers,
                        &events_tx,
                        &internal_tx,
                        &mut wan_sessions,
                        wan_publisher.as_ref(),
                        &identity,
                        &registry,
                    );
                }

                // A pairing prompt that nobody answered must not hold the
                // link (and block the device) forever. The interface is told
                // as well, so the prompt it shows disappears with it.
                for device_id in expire_pending(&mut pending, Instant::now()) {
                    let _ = events_tx.send(NodeEvent::PairingExpired {
                        device_id: device_id.clone(),
                    });
                    let _ = events_tx.send(NodeEvent::Notice(format!(
                        "the pairing with {device_id} expired"
                    )));
                }

                // Drop the peers that stopped answering.
                let dropped = expire_silent_links(&mut links, &mut wan_sessions, Instant::now());
                for device_id in dropped {
                    known.retain(|peer| peer.device_id != device_id);
                    set_peers(&peers, &known);
                    let _ = events_tx.send(NodeEvent::PeerDisconnected {
                        device_id: device_id.clone(),
                    });
                    let _ = events_tx.send(NodeEvent::Notice(format!(
                        "{device_id} stopped answering and was disconnected"
                    )));
                }

                // Keepalive.
                if Instant::now() >= next_ping {
                    next_ping = Instant::now() + PING_INTERVAL;
                    let device_ids: Vec<String> = links.keys().cloned().collect();
                    for device_id in device_ids {
                        let mut packet = Packet::new(PacketType::Ping);
                        packet.body_mut().insert_u64("at", now_millis());
                        if let Err(error) = send_to(
                            &mut links,
                            &mut wan_sessions,
                            &device_id,
                            &packet,
                        )
                        .await
                        {
                            tracing::debug!("could not send a keepalive: {error}");
                        }
                    }
                }
            }
        }
    }
}

/// Reads from a peer in the background.
fn spawn_reader(mut reader: LinkReader, internal_tx: &mpsc::UnboundedSender<Internal>) {
    let device_id = reader.peer().device_id.clone();
    let internal_tx = internal_tx.clone();

    tokio::spawn(async move {
        loop {
            match reader.recv().await {
                Ok(packet) => {
                    let _ = internal_tx.send(Internal::Packet(device_id.clone(), packet));
                }
                Err(error) => {
                    tracing::debug!("the link to {device_id} failed: {error}");
                    break;
                }
            }
        }
        let _ = internal_tx.send(Internal::LinkClosed(device_id));
    });
}

/// Registers a WAN relay session for a newly paired peer.
fn register_wan_session(
    wan_sessions: &mut HashMap<String, WanHandle>,
    wan_publisher: Option<&WanPublisher>,
    identity: &DeviceIdentity,
    peer: &PeerDevice,
    registry: &PluginRegistry,
) {
    let Some(publisher) = wan_publisher else {
        return;
    };
    if wan_sessions.contains_key(&peer.device_id) {
        return;
    }
    let Ok(pair) = identity.pair_secret(&peer.agreement_public) else {
        return;
    };
    let Ok(session) = WanSession::new(
        pair,
        &identity.device_id(),
        &peer.device_id,
        &peer.name,
        registry.capabilities_in(),
        registry.capabilities_out(),
    ) else {
        return;
    };

    let sub_topic = session.subscribe_topic();
    if publisher.subscribe(&sub_topic).is_err() {
        tracing::warn!("failed to subscribe to WAN topic for {}", peer.device_id);
        return;
    }
    wan_sessions.insert(
        peer.device_id.clone(),
        WanHandle {
            publisher: publisher.clone(),
            session,
            subscribed_topic: sub_topic,
            hellos_sent: 0,
        },
    );
}

/// Pins a peer the user just confirmed and makes it usable.
#[allow(clippy::too_many_arguments)]
fn confirm_pairing(
    device_id: &str,
    pending: &mut HashMap<String, PendingLink>,
    trust: &mut TrustStore,
    trust_path: &Path,
    links: &mut HashMap<String, PeerLinks>,
    known: &mut Vec<PeerDevice>,
    peers: &Arc<Mutex<Vec<PeerDevice>>>,
    events_tx: &mpsc::UnboundedSender<NodeEvent>,
    wan_sessions: &mut HashMap<String, WanHandle>,
    wan_publisher: Option<&WanPublisher>,
    identity: &DeviceIdentity,
    registry: &PluginRegistry,
) {
    let Some(entry) = pending.remove(device_id) else {
        return;
    };

    let peer = entry.peer;
    if let Err(error) = pin_peer(trust, trust_path, &peer) {
        let _ = events_tx.send(NodeEvent::Notice(format!(
            "could not pin {device_id}: {error}"
        )));
        return;
    }

    register_wan_session(wan_sessions, wan_publisher, identity, &peer, registry);

    known.push(peer.clone());
    links.entry(device_id.to_owned()).or_default().lan = Some(entry.writer);
    set_peers(peers, known);

    let _ = events_tx.send(NodeEvent::Paired {
        device_id: device_id.to_owned(),
    });
    let _ = events_tx.send(NodeEvent::PeerConnected(peer));
}

/// Decides what to do with a freshly established link.
///
/// A trusted peer goes straight into the list of usable peers. An unknown
/// peer waits for the user to confirm the code, unless the node runs in the
/// automatic mode the tests use.
#[allow(clippy::too_many_arguments)]
fn settle(
    outcome: ConnectOutcome,
    config: &NodeConfig,
    trust: &mut TrustStore,
    trust_path: &Path,
    links: &mut HashMap<String, PeerLinks>,
    pending: &mut HashMap<String, PendingLink>,
    known: &mut Vec<PeerDevice>,
    peers: &Arc<Mutex<Vec<PeerDevice>>>,
    events_tx: &mpsc::UnboundedSender<NodeEvent>,
    internal_tx: &mpsc::UnboundedSender<Internal>,
    wan_sessions: &mut HashMap<String, WanHandle>,
    wan_publisher: Option<&WanPublisher>,
    identity: &DeviceIdentity,
    registry: &PluginRegistry,
) {
    let (writer, reader, peer, code) = match outcome {
        ConnectOutcome::Ready(writer, reader, peer) => (writer, reader, peer, None),
        ConnectOutcome::NeedsPairing(writer, reader, peer, code) => {
            (writer, reader, peer, Some(code))
        }
    };

    spawn_reader(reader, internal_tx);

    if let Some(code) = code {
        if config.accept_first {
            if let Err(error) = pin_peer(trust, trust_path, &peer) {
                tracing::debug!("could not pin {}: {error}", peer.device_id);
                return;
            }
            register_wan_session(wan_sessions, wan_publisher, identity, &peer, registry);
            let _ = events_tx.send(NodeEvent::Paired {
                device_id: peer.device_id.clone(),
            });
        } else {
            pending.insert(
                peer.device_id.clone(),
                PendingLink {
                    writer,
                    peer: peer.clone(),
                    since: Instant::now(),
                },
            );
            let _ = events_tx.send(NodeEvent::PairingNeeded {
                device_id: peer.device_id,
                code,
            });
            return;
        }
    }

    known.push(peer.clone());
    links.entry(peer.device_id.clone()).or_default().lan = Some(writer);
    set_peers(peers, known);
    let _ = events_tx.send(NodeEvent::PeerConnected(peer));
}

/// Builds a peer description from a link.
fn peer_of(reader: &LinkReader) -> PeerDevice {
    let peer = reader.peer();
    PeerDevice::new(
        &peer.device_id,
        &peer.name,
        peer.device_type,
        peer.signing_public,
        peer.agreement_public,
        peer.capabilities_in.clone(),
        peer.capabilities_out.clone(),
    )
}

/// Connects to a peer and reports whether the user has to confirm the code.
async fn connect_to(
    target: SocketAddr,
    identity: &DeviceIdentity,
    config: &NodeConfig,
    trust: &TrustStore,
    capabilities: &Capabilities,
) -> Option<ConnectOutcome> {
    match Link::connect(
        target,
        identity,
        &config.name,
        config.device_type,
        trust,
        capabilities,
    )
    .await
    {
        Ok((link, sas)) => {
            let (writer, reader) = link.split();
            let peer = peer_of(&reader);

            match sas {
                Some(code) => Some(ConnectOutcome::NeedsPairing(writer, reader, peer, code)),
                None => Some(ConnectOutcome::Ready(writer, reader, peer)),
            }
        }
        Err(error) => {
            tracing::debug!("could not connect to {target}: {error}");
            None
        }
    }
}

/// Pins the peer so later connections need no confirmation.
fn pin_peer(trust: &mut TrustStore, trust_path: &Path, peer: &PeerDevice) -> Result<()> {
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

/// Builds the list of devices for the user interface.
///
/// Every paired device is listed, connected or not, plus any device that is
/// connected without being paired (which is the state during pairing).
fn device_entries(trust: &TrustStore, known: &[PeerDevice]) -> Vec<DeviceEntry> {
    let mut entries: Vec<DeviceEntry> = trust
        .iter()
        .map(|peer| DeviceEntry {
            device_id: peer.device_id.clone(),
            name: peer.name.clone(),
            device_type: peer.device_type,
            connected: known.iter().any(|k| k.device_id == peer.device_id),
            paired: true,
        })
        .collect();

    for peer in known {
        if entries.iter().any(|e| e.device_id == peer.device_id) {
            continue;
        }
        entries.push(DeviceEntry {
            device_id: peer.device_id.clone(),
            name: peer.name.clone(),
            device_type: peer.device_type,
            connected: true,
            paired: trust.is_trusted(&peer.device_id),
        });
    }

    // The reachable devices come first, then by name.
    entries.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.name.cmp(&b.name))
    });
    entries
}

/// Publishes the peer list for the user interface.
fn set_peers(peers: &Arc<Mutex<Vec<PeerDevice>>>, known: &[PeerDevice]) {
    if let Ok(mut peers) = peers.lock() {
        *peers = known.to_vec();
    }
}

/// The first eight bytes of the hash of the device's signing key.
fn fingerprint_of(identity: &DeviceIdentity) -> [u8; 8] {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(identity.signing_public());
    let mut fingerprint = [0u8; 8];
    fingerprint.copy_from_slice(&digest[..8]);
    fingerprint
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

#[cfg(test)]
mod tests {
    use super::*;

    fn trusted(id: &str, name: &str) -> TrustedPeer {
        TrustedPeer {
            device_id: id.to_owned(),
            signing_public: [1; 32],
            agreement_public: [2; 32],
            name: name.to_owned(),
            device_type: DeviceType::Phone,
            paired_at: 0,
        }
    }

    fn peer(id: &str, name: &str) -> PeerDevice {
        PeerDevice::new(
            id,
            name,
            DeviceType::Phone,
            [1; 32],
            [2; 32],
            Vec::new(),
            Vec::new(),
        )
    }

    #[test]
    fn a_paired_device_is_listed_even_when_it_is_away() {
        // This is the "was connected" half of the list: the device is not
        // reachable, but the user still has to see it to manage it.
        let mut trust = TrustStore::new();
        trust.pin(trusted("aaaa", "Old Phone"));

        let entries = device_entries(&trust, &[]);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].device_id, "aaaa");
        assert_eq!(entries[0].name, "Old Phone");
        assert!(entries[0].paired);
        assert!(!entries[0].connected);
    }

    #[test]
    fn a_connected_device_is_marked_connected() {
        let mut trust = TrustStore::new();
        trust.pin(trusted("aaaa", "Phone"));

        let entries = device_entries(&trust, &[peer("aaaa", "Phone")]);

        assert_eq!(entries.len(), 1, "no duplicate for a connected pair");
        assert!(entries[0].connected);
        assert!(entries[0].paired);
    }

    #[test]
    fn a_device_that_is_not_paired_yet_is_still_listed() {
        // During pairing the device is connected but not trusted.
        let entries = device_entries(&TrustStore::new(), &[peer("bbbb", "New Phone")]);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].device_id, "bbbb");
        assert!(entries[0].connected);
        assert!(!entries[0].paired);
    }

    #[test]
    fn connected_devices_come_first_then_by_name() {
        let mut trust = TrustStore::new();
        trust.pin(trusted("aaaa", "Zulu Phone"));
        trust.pin(trusted("bbbb", "Alpha Laptop"));

        let entries = device_entries(&trust, &[peer("cccc", "Connected")]);

        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Connected", "Alpha Laptop", "Zulu Phone"]);
    }

    #[test]
    fn a_ping_is_answered_once() {
        let mut ping = Packet::new(PacketType::Ping);
        ping.body_mut().insert_u64("at", 1234);

        let reply = ping_reply(&ping).expect("a reply");
        assert_eq!(reply.ptype(), PacketType::Ping);
        assert_eq!(reply.body().get_bool("ack"), Some(true));
        assert_eq!(reply.body().get_u64("at"), Some(1234));

        // The answer is never answered, so the two cannot ping-pong.
        assert!(ping_reply(&reply).is_none());
    }

    #[test]
    fn other_packets_are_not_answered() {
        assert!(ping_reply(&Packet::data("cosync.clipboard.set")).is_none());
    }

    #[test]
    fn a_silent_peer_is_dropped() {
        let now = Instant::now();

        let mut links = HashMap::new();
        let mut wan_sessions = HashMap::new();

        links.insert(
            "fresh".to_owned(),
            PeerLinks {
                last_seen: now,
                ..Default::default()
            },
        );
        links.insert(
            "silent".to_owned(),
            PeerLinks {
                last_seen: now - SILENT_AFTER - Duration::from_secs(1),
                ..Default::default()
            },
        );

        let dropped = expire_silent_links(&mut links, &mut wan_sessions, now);

        assert_eq!(dropped, vec!["silent".to_owned()]);
        assert!(links.contains_key("fresh"));
        assert!(!links.contains_key("silent"));
    }

    #[test]
    fn a_pairing_prompt_expires_after_the_timeout() {
        let now = Instant::now();

        assert!(!pending_expired(now, now));
        // Exactly at the limit it is still alive, one second later it is not.
        assert!(!pending_expired(now, now + PENDING_TIMEOUT));
        assert!(pending_expired(
            now,
            now + PENDING_TIMEOUT + Duration::from_secs(1)
        ));
    }

    #[test]
    fn the_label_marks_the_connection() {
        let mut trust = TrustStore::new();
        trust.pin(trusted("aaaa", "Phone"));

        let connected = &device_entries(&trust, &[peer("aaaa", "Phone")])[0];
        let away = &device_entries(&trust, &[])[0];

        assert!(
            connected.label().starts_with('\u{25cf}'),
            "{}",
            connected.label()
        );
        assert!(away.label().starts_with('\u{25cb}'), "{}", away.label());
    }
}
