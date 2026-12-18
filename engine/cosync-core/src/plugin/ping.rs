//! Ping plugin.
//!
//! A user ping, not the keepalive: the transport already sends a `PING` frame
//! every few seconds, and those must never turn into notifications. This
//! plugin carries an explicit `cosync.ping` packet with an optional message,
//! so "ping this device" means "show something on the other screen".

use crate::plugin::{Plugin, PluginContext, PluginSender};
use crate::protocol::Packet;
use crate::transport::error::Result;

/// Packet type for a user ping.
pub const PING: &str = "cosync.ping";

/// The message shown when the sender did not write one.
pub const DEFAULT_MESSAGE: &str = "Ping!";

/// An event emitted by the ping plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PingEvent {
    /// A peer pinged us.
    Received {
        /// The device that pinged.
        device_id: String,
        /// What it said.
        message: String,
    },
}

/// The ping plugin.
#[derive(Debug, Clone)]
pub struct PingPlugin {
    events: tokio::sync::broadcast::Sender<PingEvent>,
}

impl Default for PingPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl PingPlugin {
    /// Creates the plugin.
    #[must_use]
    pub fn new() -> Self {
        let (events, _) = tokio::sync::broadcast::channel(16);
        Self { events }
    }

    /// Listens for pings.
    #[must_use]
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<PingEvent> {
        self.events.subscribe()
    }

    /// Pings a device.
    ///
    /// # Errors
    ///
    /// Returns an error when the message cannot be encoded.
    pub fn ping(&self, sender: &PluginSender, device_id: &str, message: &str) -> Result<()> {
        let mut packet = Packet::data(PING);
        packet.body_mut().insert_str("message", message);

        sender.send(device_id, packet);
        Ok(())
    }
}

impl Plugin for PingPlugin {
    fn id(&self) -> &'static str {
        "ping"
    }

    fn capabilities_in(&self) -> &[&'static str] {
        &[PING]
    }

    fn capabilities_out(&self) -> &[&'static str] {
        &[PING]
    }

    fn on_packet(&self, context: &PluginContext, packet: &Packet) -> Result<()> {
        let message = packet
            .body()
            .get_str("message")
            .unwrap_or(DEFAULT_MESSAGE)
            .to_owned();

        let _ = self.events.send(PingEvent::Received {
            device_id: context.device_id.clone(),
            message,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::{PluginSender, SentPackets};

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
    fn a_ping_round_trips() {
        let plugin = PingPlugin::new();
        let mut events = plugin.subscribe();
        let (context, sent) = context();

        plugin
            .ping(&context.sender, "peer", "hello there")
            .expect("pings");

        let packet = {
            let sent = sent.lock().expect("lock");
            sent[0].1.clone()
        };
        plugin.on_packet(&context, &packet).expect("handles");

        assert_eq!(
            events.try_recv().expect("an event"),
            PingEvent::Received {
                device_id: "peer".to_owned(),
                message: "hello there".to_owned(),
            }
        );
    }

    #[test]
    fn a_ping_without_a_message_still_says_something() {
        let plugin = PingPlugin::new();
        let mut events = plugin.subscribe();
        let (context, _sent) = context();

        plugin
            .on_packet(&context, &Packet::data(PING))
            .expect("handles");

        let PingEvent::Received { message, .. } = events.try_recv().expect("an event");
        assert_eq!(message, DEFAULT_MESSAGE);
    }

    #[test]
    fn the_plugin_declares_its_capabilities() {
        let plugin = PingPlugin::new();
        assert_eq!(plugin.id(), "ping");
        assert_eq!(plugin.capabilities_in(), &[PING]);
        assert_eq!(plugin.capabilities_out(), &[PING]);
    }
}
