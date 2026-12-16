//! Find my phone plugin.
//!
//! One device asks another to make a sound, so a lost phone can be found.
//! The request is tiny and stateless: the receiver decides what "ring"
//! means on its platform - an alarm on a phone, a notification on a
//! computer.

use crate::plugin::{Plugin, PluginContext, PluginSender};
use crate::protocol::{Body, Packet};
use crate::transport::error::Result;

/// Packet type for asking a device to ring.
pub const FIND_MY_PHONE_REQUEST: &str = "cosync.findmyphone.request";

/// An event emitted by the plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindMyPhoneEvent {
    /// A peer asked us to ring.
    Ring {
        /// The device that asked.
        device_id: String,
    },
    /// A peer asked us to stop ringing.
    Stop {
        /// The device that asked.
        device_id: String,
    },
}

/// The find my phone plugin.
#[derive(Debug, Clone)]
pub struct FindMyPhonePlugin {
    events: tokio::sync::broadcast::Sender<FindMyPhoneEvent>,
}

impl Default for FindMyPhonePlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl FindMyPhonePlugin {
    /// Creates the plugin.
    #[must_use]
    pub fn new() -> Self {
        let (events, _) = tokio::sync::broadcast::channel(16);
        Self { events }
    }

    /// Listens for ring requests.
    #[must_use]
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<FindMyPhoneEvent> {
        self.events.subscribe()
    }

    /// Asks a device to ring.
    ///
    /// # Errors
    ///
    /// Returns an error when the request cannot be encoded.
    pub fn ring(&self, sender: &PluginSender, device_id: &str) -> Result<()> {
        let mut packet = Packet::data(FIND_MY_PHONE_REQUEST);
        packet.body_mut().insert_str("action", "ring");

        sender.send(device_id, packet);
        Ok(())
    }

    /// Stops a ring that is still going.
    ///
    /// # Errors
    ///
    /// Returns an error when the request cannot be encoded.
    pub fn stop(&self, sender: &PluginSender, device_id: &str) -> Result<()> {
        let mut packet = Packet::data(FIND_MY_PHONE_REQUEST);
        packet.body_mut().insert_str("action", "stop");

        sender.send(device_id, packet);
        Ok(())
    }
}

impl Plugin for FindMyPhonePlugin {
    fn id(&self) -> &'static str {
        "findmyphone"
    }

    fn capabilities_in(&self) -> &[&'static str] {
        &[FIND_MY_PHONE_REQUEST]
    }

    fn capabilities_out(&self) -> &[&'static str] {
        &[FIND_MY_PHONE_REQUEST]
    }

    fn on_packet(&self, context: &PluginContext, packet: &Packet) -> Result<()> {
        let body: &Body = packet.body();
        let device_id = context.device_id.clone();

        let event = match body.get_str("action").unwrap_or("ring") {
            "stop" => FindMyPhoneEvent::Stop { device_id },
            _ => FindMyPhoneEvent::Ring { device_id },
        };

        let _ = self.events.send(event);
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
    fn a_ring_request_emits_an_event() {
        let plugin = FindMyPhonePlugin::new();
        let mut events = plugin.subscribe();

        let (context, _sent) = context();
        let packet = Packet::data(FIND_MY_PHONE_REQUEST);
        plugin.on_packet(&context, &packet).expect("handles");

        assert_eq!(
            events.try_recv().expect("an event"),
            FindMyPhoneEvent::Ring {
                device_id: "peer".to_owned()
            }
        );
    }

    #[test]
    fn a_stop_request_emits_a_stop_event() {
        let plugin = FindMyPhonePlugin::new();
        let mut events = plugin.subscribe();

        let (context, _sent) = context();
        let mut packet = Packet::data(FIND_MY_PHONE_REQUEST);
        packet.body_mut().insert_str("action", "stop");
        plugin.on_packet(&context, &packet).expect("handles");

        assert_eq!(
            events.try_recv().expect("an event"),
            FindMyPhoneEvent::Stop {
                device_id: "peer".to_owned()
            }
        );
    }

    #[test]
    fn ringing_targets_the_device() {
        let plugin = FindMyPhonePlugin::new();
        let (context, sent) = context();

        plugin.ring(&context.sender, "peer").expect("rings");

        let sent = sent.lock().expect("lock");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "peer");
        assert_eq!(sent[0].1.plugin_type(), Some(FIND_MY_PHONE_REQUEST));
    }

    #[test]
    fn the_plugin_declares_its_capabilities() {
        let plugin = FindMyPhonePlugin::new();
        assert_eq!(plugin.id(), "findmyphone");
        assert_eq!(plugin.capabilities_in(), &[FIND_MY_PHONE_REQUEST]);
        assert_eq!(plugin.capabilities_out(), &[FIND_MY_PHONE_REQUEST]);
    }
}
