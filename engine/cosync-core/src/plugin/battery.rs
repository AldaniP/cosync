//! Battery status plugin.
//!
//! A device sends its battery level now and then, the other one shows it.
//! The packet is tiny and stateless, so the sender simply repeats it: a lost
//! one costs nothing.

use crate::plugin::{Plugin, PluginContext, PluginSender};
use crate::protocol::Packet;
use crate::transport::error::Result;

/// Packet type for a battery status.
pub const BATTERY_STATUS: &str = "cosync.battery";

/// The battery of a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryStatus {
    /// The charge, in percent.
    pub level: u8,
    /// Whether the device is plugged in.
    pub charging: bool,
    /// Whether the system considers the charge low.
    pub low: bool,
}

impl BatteryStatus {
    /// The status as the menus show it.
    #[must_use]
    pub fn label(&self) -> String {
        let state = if self.charging {
            "charging"
        } else {
            "on battery"
        };
        format!("{}% ({state})", self.level)
    }
}

/// An event emitted by the battery plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatteryEvent {
    /// A peer reported its battery.
    Status {
        /// The device that reported it.
        device_id: String,
        /// Its battery.
        status: BatteryStatus,
    },
}

/// The battery plugin.
#[derive(Debug, Clone)]
pub struct BatteryPlugin {
    events: tokio::sync::broadcast::Sender<BatteryEvent>,
}

impl Default for BatteryPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl BatteryPlugin {
    /// Creates the plugin.
    #[must_use]
    pub fn new() -> Self {
        let (events, _) = tokio::sync::broadcast::channel(16);
        Self { events }
    }

    /// Listens for battery reports.
    #[must_use]
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<BatteryEvent> {
        self.events.subscribe()
    }

    /// Sends a battery status.
    ///
    /// # Errors
    ///
    /// Returns an error when the level is out of range.
    pub fn send_status(
        &self,
        sender: &PluginSender,
        device_id: &str,
        status: BatteryStatus,
    ) -> Result<()> {
        if status.level > 100 {
            return Err(crate::transport::error::TransportError::Unexpected(
                "the battery level is a percentage".to_owned(),
            ));
        }

        let mut packet = Packet::data(BATTERY_STATUS);
        packet
            .body_mut()
            .insert_u64("level", u64::from(status.level))
            .insert_bool("charging", status.charging)
            .insert_bool("low", status.low);

        sender.send(device_id, packet);
        Ok(())
    }
}

impl Plugin for BatteryPlugin {
    fn id(&self) -> &'static str {
        "battery"
    }

    fn capabilities_in(&self) -> &[&'static str] {
        &[BATTERY_STATUS]
    }

    fn capabilities_out(&self) -> &[&'static str] {
        &[BATTERY_STATUS]
    }

    fn on_packet(&self, context: &PluginContext, packet: &Packet) -> Result<()> {
        let body = packet.body();
        let level = body.get_u64("level").unwrap_or(0).min(100) as u8;

        let _ = self.events.send(BatteryEvent::Status {
            device_id: context.device_id.clone(),
            status: BatteryStatus {
                level,
                charging: body.get_bool("charging").unwrap_or(false),
                low: body.get_bool("low").unwrap_or(false),
            },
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
    fn a_status_round_trips() {
        let plugin = BatteryPlugin::new();
        let mut events = plugin.subscribe();
        let (context, sent) = context();

        let status = BatteryStatus {
            level: 78,
            charging: true,
            low: false,
        };
        plugin
            .send_status(&context.sender, "peer", status)
            .expect("sends");

        // What was sent is what the peer would receive.
        let packet = {
            let sent = sent.lock().expect("lock");
            sent[0].1.clone()
        };
        plugin.on_packet(&context, &packet).expect("handles");

        assert_eq!(
            events.try_recv().expect("an event"),
            BatteryEvent::Status {
                device_id: "peer".to_owned(),
                status,
            }
        );
    }

    #[test]
    fn a_level_above_hundred_is_refused() {
        let plugin = BatteryPlugin::new();
        let (context, _sent) = context();

        let status = BatteryStatus {
            level: 101,
            charging: false,
            low: false,
        };
        assert!(plugin.send_status(&context.sender, "peer", status).is_err());
    }

    #[test]
    fn a_missing_level_is_read_as_empty() {
        let plugin = BatteryPlugin::new();
        let mut events = plugin.subscribe();
        let (context, _sent) = context();

        plugin
            .on_packet(&context, &Packet::data(BATTERY_STATUS))
            .expect("handles");

        let BatteryEvent::Status { status, .. } = events.try_recv().expect("an event");
        assert_eq!(status.level, 0);
    }

    #[test]
    fn the_label_says_what_the_menus_show() {
        let charging = BatteryStatus {
            level: 78,
            charging: true,
            low: false,
        };
        let idle = BatteryStatus {
            level: 12,
            charging: false,
            low: true,
        };

        assert_eq!(charging.label(), "78% (charging)");
        assert_eq!(idle.label(), "12% (on battery)");
    }

    #[test]
    fn the_plugin_declares_its_capabilities() {
        let plugin = BatteryPlugin::new();
        assert_eq!(plugin.id(), "battery");
        assert_eq!(plugin.capabilities_in(), &[BATTERY_STATUS]);
        assert_eq!(plugin.capabilities_out(), &[BATTERY_STATUS]);
    }
}
