//! The plugin system.
//!
//! A plugin implements one feature. It declares the packet types it can
//! receive and the ones it can send, and the node routes packets to it and
//! calls it when something changes locally.
//!
//! The split between "receive" and "send" matters: two devices only use a
//! feature when at least one of them can do the thing and the other can
//! receive it. The negotiation happens during the handshake, so a plugin
//! that is not usable is never even offered to the user.

pub mod battery;
pub mod clipboard;
pub mod findmyphone;
pub mod lock;
pub mod media;
pub mod notification;
pub mod ping;
pub mod remoteinput;
pub mod share;

use std::sync::Arc;

use crate::protocol::Packet;

/// What a recording sender collected.
pub type SentPackets = Arc<std::sync::Mutex<Vec<(String, Packet)>>>;

/// Sends packets from a plugin back into the node.
#[derive(Clone, Debug)]
pub struct PluginSender {
    inner: PluginSenderInner,
}

#[derive(Clone, Debug)]
enum PluginSenderInner {
    /// A real node that owns the command channel.
    Channel(tokio::sync::mpsc::UnboundedSender<PluginCommand>),
    /// A test double that records what was sent.
    Recorder(std::sync::Arc<std::sync::Mutex<Vec<(String, Packet)>>>),
}

/// What a plugin asks the node to do.
#[derive(Debug, Clone)]
pub enum PluginCommand {
    /// Send a packet to a peer.
    Send {
        /// The peer to send to.
        device_id: String,
        /// The packet to send.
        packet: Packet,
    },
    /// Pin a peer after the user confirmed the pairing code.
    Pin {
        /// The peer to pin.
        device_id: String,
    },
}

impl PluginSender {
    /// Creates a sender that talks to the node.
    #[must_use]
    pub fn channel(sender: tokio::sync::mpsc::UnboundedSender<PluginCommand>) -> Self {
        Self {
            inner: PluginSenderInner::Channel(sender),
        }
    }

    /// Creates a sender that only records, for tests.
    #[must_use]
    pub fn recorder() -> (Self, SentPackets) {
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        (
            Self {
                inner: PluginSenderInner::Recorder(Arc::clone(&sent)),
            },
            sent,
        )
    }

    /// Sends a packet to a peer.
    pub fn send(&self, device_id: &str, packet: Packet) {
        match &self.inner {
            PluginSenderInner::Channel(sender) => {
                let _ = sender.send(PluginCommand::Send {
                    device_id: device_id.to_owned(),
                    packet,
                });
            }
            PluginSenderInner::Recorder(sent) => {
                if let Ok(mut sent) = sent.lock() {
                    sent.push((device_id.to_owned(), packet));
                }
            }
        }
    }

    /// Asks the node to pin a peer.
    pub fn pin(&self, device_id: &str) {
        match &self.inner {
            PluginSenderInner::Channel(sender) => {
                let _ = sender.send(PluginCommand::Pin {
                    device_id: device_id.to_owned(),
                });
            }
            PluginSenderInner::Recorder(_) => {}
        }
    }
}

/// What a plugin gets when it is called.
#[derive(Clone, Debug)]
pub struct PluginContext {
    /// The peer the packet came from, or an empty string for a local event.
    pub device_id: String,
    /// How the plugin talks back to the node.
    pub sender: PluginSender,
    /// The peers that are able to receive what this plugin sends.
    ///
    /// The list is the result of the capability negotiation, so a plugin
    /// never sends something nobody can use.
    pub recipients: Vec<String>,
}

impl PluginContext {
    /// A context for a local event, with no peer attached.
    #[must_use]
    pub fn local(sender: PluginSender, recipients: Vec<String>) -> Self {
        Self {
            device_id: String::new(),
            sender,
            recipients,
        }
    }
}

/// One feature of CoSync.
pub trait Plugin: Send + Sync {
    /// The plugin's identifier, used in the logs.
    fn id(&self) -> &'static str;

    /// The packet types this plugin can receive.
    fn capabilities_in(&self) -> &[&'static str];

    /// The packet types this plugin can send.
    fn capabilities_out(&self) -> &[&'static str];

    /// Handles a packet from a peer.
    ///
    /// # Errors
    ///
    /// Returns an error when the packet cannot be handled. The node logs it
    /// and carries on: one broken plugin must not take the session down.
    fn on_packet(
        &self,
        context: &PluginContext,
        packet: &Packet,
    ) -> crate::transport::error::Result<()>;

    /// Called regularly so the plugin can notice local changes.
    ///
    /// The default does nothing. A plugin that watches the system clipboard
    /// overrides this.
    fn poll(&self, _context: &PluginContext) {}
}

/// The plugins a node runs.
#[derive(Default)]
pub struct PluginRegistry {
    plugins: Vec<Box<dyn Plugin>>,
}

impl std::fmt::Debug for PluginRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginRegistry")
            .field(
                "plugins",
                &self.plugins.iter().map(|p| p.id()).collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl PluginRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A registry holding the given plugins.
    #[must_use]
    pub fn with_plugins(plugins: Vec<Box<dyn Plugin>>) -> Self {
        Self { plugins }
    }

    /// Adds a plugin.
    pub fn register(&mut self, plugin: Box<dyn Plugin>) {
        self.plugins.push(plugin);
    }

    /// The identifiers of the registered plugins.
    #[must_use]
    pub fn ids(&self) -> Vec<&'static str> {
        self.plugins.iter().map(|plugin| plugin.id()).collect()
    }

    /// The packet types this node can receive.
    #[must_use]
    pub fn capabilities_in(&self) -> Vec<String> {
        let mut capabilities: Vec<String> = self
            .plugins
            .iter()
            .flat_map(|plugin| plugin.capabilities_in())
            .map(|capability| (*capability).to_owned())
            .collect();
        capabilities.sort();
        capabilities.dedup();
        capabilities
    }

    /// The packet types this node can send.
    #[must_use]
    pub fn capabilities_out(&self) -> Vec<String> {
        let mut capabilities: Vec<String> = self
            .plugins
            .iter()
            .flat_map(|plugin| plugin.capabilities_out())
            .map(|capability| (*capability).to_owned())
            .collect();
        capabilities.sort();
        capabilities.dedup();
        capabilities
    }

    /// Routes a packet to the plugin that handles it.
    ///
    /// Returns whether a plugin took the packet.
    pub fn dispatch(
        &self,
        context: &PluginContext,
        packet: &Packet,
    ) -> crate::transport::error::Result<bool> {
        let packet_type = packet.plugin_type();

        for plugin in &self.plugins {
            let handled = if let Some(ptype) = packet_type {
                plugin.capabilities_in().contains(&ptype)
            } else {
                (packet.ptype() == crate::protocol::PacketType::Stream
                    && plugin.capabilities_in().contains(&share::SHARE_STREAM))
                    || (packet.ptype() == crate::protocol::PacketType::Ack
                        && plugin.capabilities_in().contains(&share::SHARE_ACK))
            };

            if handled {
                plugin.on_packet(context, packet)?;
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Calls every plugin's poll method.
    ///
    /// The recipients are worked out per plugin: a plugin only ever sees the
    /// peers that can actually receive what it sends.
    pub fn poll(&self, sender: &PluginSender, peers: &[crate::device::PeerDevice]) {
        for plugin in &self.plugins {
            let recipients: Vec<String> = peers
                .iter()
                .filter(|peer| {
                    plugin
                        .capabilities_out()
                        .iter()
                        .any(|capability| peer.can_receive(capability))
                })
                .map(|peer| peer.device_id.clone())
                .collect();

            let context = PluginContext {
                device_id: String::new(),
                sender: sender.clone(),
                recipients,
            };
            plugin.poll(&context);
        }
    }
}

/// Whether a feature can be used between two devices.
///
/// A feature is usable when one side can send it and the other can receive
/// it. Either direction is enough.
#[must_use]
pub fn is_usable(
    our_in: &[String],
    our_out: &[String],
    their_in: &[String],
    their_out: &[String],
) -> bool {
    let ours = |list: &[String], other: &[String]| list.iter().any(|item| other.contains(item));

    ours(our_out, their_in) || ours(our_in, their_out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Body;

    struct Recorder {
        received: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl Plugin for Recorder {
        fn id(&self) -> &'static str {
            "recorder"
        }

        fn capabilities_in(&self) -> &[&'static str] {
            &["cosync.test"]
        }

        fn capabilities_out(&self) -> &[&'static str] {
            &["cosync.test.out"]
        }

        fn on_packet(
            &self,
            _context: &PluginContext,
            packet: &Packet,
        ) -> crate::transport::error::Result<()> {
            self.received
                .lock()
                .expect("lock")
                .push(packet.plugin_type().unwrap_or_default().to_owned());
            Ok(())
        }
    }

    fn context() -> (PluginContext, SentPackets) {
        let (sender, sent) = PluginSender::recorder();
        (
            PluginContext {
                device_id: "peer".to_owned(),
                sender,
                recipients: vec!["peer".to_owned()],
            },
            sent,
        )
    }

    #[test]
    fn a_packet_reaches_the_plugin_that_declares_it() {
        let received = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut registry = PluginRegistry::new();
        registry.register(Box::new(Recorder {
            received: Arc::clone(&received),
        }));

        let (context, _sent) = context();
        let mut packet = Packet::data("cosync.test");
        packet.body_mut().insert_str("value", "x");

        let handled = registry.dispatch(&context, &packet).expect("dispatches");
        assert!(handled);
        assert_eq!(received.lock().expect("lock").len(), 1);
    }

    #[test]
    fn an_unknown_packet_type_is_not_handled() {
        let received = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut registry = PluginRegistry::new();
        registry.register(Box::new(Recorder {
            received: Arc::clone(&received),
        }));

        let (context, _sent) = context();
        let handled = registry
            .dispatch(&context, &Packet::data("cosync.unknown"))
            .expect("dispatches");
        assert!(!handled);
    }

    #[test]
    fn capabilities_are_collected_and_deduplicated() {
        let received = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut registry = PluginRegistry::new();
        registry.register(Box::new(Recorder {
            received: Arc::clone(&received),
        }));
        registry.register(Box::new(Recorder {
            received: Arc::clone(&received),
        }));

        assert_eq!(registry.capabilities_in(), vec!["cosync.test".to_owned()]);
        assert_eq!(
            registry.capabilities_out(),
            vec!["cosync.test.out".to_owned()]
        );
    }

    #[test]
    fn a_feature_needs_one_side_to_send_and_the_other_to_receive() {
        // We send it, they receive it.
        let our_in = Vec::new();
        let our_out = vec!["cosync.clipboard.set".to_owned()];
        let their_in = vec!["cosync.clipboard.set".to_owned()];
        let their_out = Vec::new();

        assert!(is_usable(&our_in, &our_out, &their_in, &their_out));
    }

    #[test]
    fn a_feature_works_in_the_other_direction_too() {
        // They send it, we receive it.
        let our_in = vec!["cosync.clipboard.set".to_owned()];
        let our_out = Vec::new();
        let their_in = Vec::new();
        let their_out = vec!["cosync.clipboard.set".to_owned()];

        assert!(is_usable(&our_in, &our_out, &their_in, &their_out));
    }

    #[test]
    fn a_feature_that_only_one_side_can_receive_is_not_usable() {
        // Both sides can only receive, so nobody would send anything.
        let our_in = vec!["cosync.clipboard.set".to_owned()];
        let our_out = Vec::new();
        let their_in = vec!["cosync.clipboard.set".to_owned()];
        let their_out = Vec::new();

        assert!(!is_usable(&our_in, &our_out, &their_in, &their_out));
    }

    #[test]
    fn a_feature_needs_both_sides_to_agree() {
        let our_in = vec!["cosync.clipboard.set".to_owned()];
        let our_out = Vec::new();
        let their_in = Vec::new();
        let their_out = Vec::new();

        assert!(!is_usable(&our_in, &our_out, &their_in, &their_out));
    }

    #[test]
    fn a_body_without_a_type_is_ignored() {
        let received = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut registry = PluginRegistry::new();
        registry.register(Box::new(Recorder {
            received: Arc::clone(&received),
        }));

        let (context, _sent) = context();
        let mut packet = Packet::new(crate::protocol::PacketType::Data);
        packet.body_mut().insert_str("value", "x");

        let handled = registry.dispatch(&context, &packet).expect("dispatches");
        assert!(!handled);
    }

    #[test]
    fn a_recorder_sender_collects_what_was_sent() {
        let (sender, sent) = PluginSender::recorder();
        let mut packet = Packet::data("cosync.test");
        packet.body_mut().insert_str("value", "x");

        sender.send("peer", packet);
        assert_eq!(sent.lock().expect("lock").len(), 1);
        assert_eq!(sent.lock().expect("lock")[0].0, "peer");
    }

    #[test]
    fn a_body_helper_is_available_for_plugins() {
        // The plugins build their bodies with the same helpers as the rest
        // of the protocol.
        let mut body = Body::new();
        body.insert_str("text", "hello");
        assert_eq!(body.get_str("text"), Some("hello"));
    }
}
