//! Lock device plugin.
//!
//! One device asks another to lock its screen. On Android that means the
//! device administrator policy, which the user has to enable once; the phone
//! asks for it the first time a lock request arrives.

use crate::plugin::{Plugin, PluginContext, PluginSender};
use crate::protocol::Packet;
use crate::transport::error::Result;

/// Packet type for a lock request.
pub const LOCK_REQUEST: &str = "cosync.lock";

/// An event emitted by the lock plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockEvent {
    /// A peer asked us to lock or unlock.
    Requested {
        /// The device that asked.
        device_id: String,
        /// `true` to lock, `false` to leave it unlocked.
        lock: bool,
    },
}

/// The lock plugin.
#[derive(Debug, Clone)]
pub struct LockPlugin {
    events: tokio::sync::broadcast::Sender<LockEvent>,
}

impl Default for LockPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl LockPlugin {
    /// Creates the plugin.
    #[must_use]
    pub fn new() -> Self {
        let (events, _) = tokio::sync::broadcast::channel(16);
        Self { events }
    }

    /// Listens for lock requests.
    #[must_use]
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<LockEvent> {
        self.events.subscribe()
    }

    /// Asks a device to lock, or to stay unlocked.
    ///
    /// # Errors
    ///
    /// Returns an error when the request cannot be encoded.
    pub fn request(&self, sender: &PluginSender, device_id: &str, lock: bool) -> Result<()> {
        let mut packet = Packet::data(LOCK_REQUEST);
        packet.body_mut().insert_bool("lock", lock);

        sender.send(device_id, packet);
        Ok(())
    }
}

impl Plugin for LockPlugin {
    fn id(&self) -> &'static str {
        "lock"
    }

    fn capabilities_in(&self) -> &[&'static str] {
        &[LOCK_REQUEST]
    }

    fn capabilities_out(&self) -> &[&'static str] {
        &[LOCK_REQUEST]
    }

    fn on_packet(&self, context: &PluginContext, packet: &Packet) -> Result<()> {
        let lock = packet.body().get_bool("lock").unwrap_or(true);

        let _ = self.events.send(LockEvent::Requested {
            device_id: context.device_id.clone(),
            lock,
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
    fn a_lock_request_round_trips() {
        let plugin = LockPlugin::new();
        let mut events = plugin.subscribe();
        let (context, sent) = context();

        plugin
            .request(&context.sender, "peer", true)
            .expect("requests");

        let packet = {
            let sent = sent.lock().expect("lock");
            sent[0].1.clone()
        };
        plugin.on_packet(&context, &packet).expect("handles");

        assert_eq!(
            events.try_recv().expect("an event"),
            LockEvent::Requested {
                device_id: "peer".to_owned(),
                lock: true,
            }
        );
    }

    #[test]
    fn an_unlock_request_is_carried_too() {
        let plugin = LockPlugin::new();
        let mut events = plugin.subscribe();
        let (context, sent) = context();

        plugin
            .request(&context.sender, "peer", false)
            .expect("requests");

        let packet = {
            let sent = sent.lock().expect("lock");
            sent[0].1.clone()
        };
        plugin.on_packet(&context, &packet).expect("handles");

        let LockEvent::Requested { lock, .. } = events.try_recv().expect("an event");
        assert!(!lock);
    }

    #[test]
    fn a_missing_field_locks() {
        let plugin = LockPlugin::new();
        let mut events = plugin.subscribe();
        let (context, _sent) = context();

        plugin
            .on_packet(&context, &Packet::data(LOCK_REQUEST))
            .expect("handles");

        let LockEvent::Requested { lock, .. } = events.try_recv().expect("an event");
        assert!(lock, "the safe default is to lock");
    }

    #[test]
    fn the_plugin_declares_its_capabilities() {
        let plugin = LockPlugin::new();
        assert_eq!(plugin.id(), "lock");
        assert_eq!(plugin.capabilities_in(), &[LOCK_REQUEST]);
        assert_eq!(plugin.capabilities_out(), &[LOCK_REQUEST]);
    }
}
