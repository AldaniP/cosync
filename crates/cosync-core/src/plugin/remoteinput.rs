//! Remote input plugin.
//!
//! Turns one device into a pointer and keyboard for another: the phone sends
//! a `cosync.remoteinput` packet for every move, click, scroll or key, and the
//! desktop injects it into the system. The core only carries the events, the
//! platform side does the injecting.
//!
//! Events are plain CBOR maps with a `kind` field, so an older peer can
//! ignore a kind it does not know instead of failing the session.

use ciborium::value::Value;

use crate::plugin::{Plugin, PluginContext, PluginSender};
use crate::protocol::{Body, Packet};
use crate::transport::error::Result;

/// Packet type for remote pointer and keyboard events.
pub const REMOTE_INPUT: &str = "cosync.remoteinput";

/// One pointer or keyboard action.
#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    /// The pointer moved by a relative offset.
    Move {
        /// Horizontal offset.
        dx: f64,
        /// Vertical offset.
        dy: f64,
    },
    /// A mouse button was pressed.
    Click {
        /// The button number, as the platform reports it.
        button: u8,
    },
    /// The scroll wheel turned.
    Scroll {
        /// Horizontal amount.
        dx: f64,
        /// Vertical amount.
        dy: f64,
    },
    /// A key was pressed or released.
    Key {
        /// The platform keysym.
        keysym: u32,
        /// `true` for a press, `false` for a release.
        pressed: bool,
        /// The text the key produced, when there is any.
        text: Option<String>,
    },
}

impl InputEvent {
    /// Writes the event into a packet body.
    fn write_to(&self, body: &mut Body) {
        match self {
            Self::Move { dx, dy } => {
                body.insert_str("kind", "move");
                body.insert("dx", Value::Float(*dx));
                body.insert("dy", Value::Float(*dy));
            }
            Self::Click { button } => {
                body.insert_str("kind", "click");
                body.insert_u64("button", u64::from(*button));
            }
            Self::Scroll { dx, dy } => {
                body.insert_str("kind", "scroll");
                body.insert("dx", Value::Float(*dx));
                body.insert("dy", Value::Float(*dy));
            }
            Self::Key {
                keysym,
                pressed,
                text,
            } => {
                body.insert_str("kind", "key");
                body.insert_u64("keysym", u64::from(*keysym));
                body.insert_bool("pressed", *pressed);
                if let Some(text) = text {
                    body.insert_str("text", text);
                }
            }
        }
    }

    /// Reads an event from a packet body.
    ///
    /// Returns `None` for an unknown kind or a missing field: a peer sending
    /// something we cannot use must not take the plugin down.
    fn read_from(body: &Body) -> Option<Self> {
        match body.get_str("kind")? {
            "move" => Some(Self::Move {
                dx: get_f64(body, "dx")?,
                dy: get_f64(body, "dy")?,
            }),
            "click" => Some(Self::Click {
                button: u8::try_from(body.get_u64("button")?).ok()?,
            }),
            "scroll" => Some(Self::Scroll {
                dx: get_f64(body, "dx")?,
                dy: get_f64(body, "dy")?,
            }),
            "key" => Some(Self::Key {
                keysym: u32::try_from(body.get_u64("keysym")?).ok()?,
                pressed: body.get_bool("pressed")?,
                text: body.get_str("text").map(str::to_owned),
            }),
            _ => None,
        }
    }
}

/// Reads a floating point field.
///
/// We write [`Value::Float`], but CBOR does not tell `2.0` apart from the
/// integer `2` once a peer has normalised it, and some encoders write whole
/// numbers as integers. Accept both so a peer's `dx: 2` is not dropped.
fn get_f64(body: &Body, key: &str) -> Option<f64> {
    match body.get(key)? {
        Value::Float(value) => Some(*value),
        Value::Integer(value) => Some(i128::from(*value) as f64),
        _ => None,
    }
}

/// An event emitted by the remote input plugin.
#[derive(Debug, Clone, PartialEq)]
pub enum RemoteInputEvent {
    /// A peer sent an input event.
    Input {
        /// The device that sent it.
        device_id: String,
        /// What it asked us to inject.
        event: InputEvent,
    },
}

/// The remote input plugin.
#[derive(Debug, Clone)]
pub struct RemoteInputPlugin {
    events: tokio::sync::broadcast::Sender<RemoteInputEvent>,
}

impl Default for RemoteInputPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteInputPlugin {
    /// Creates the plugin.
    #[must_use]
    pub fn new() -> Self {
        let (events, _) = tokio::sync::broadcast::channel(16);
        Self { events }
    }

    /// Listens for input events from peers.
    #[must_use]
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<RemoteInputEvent> {
        self.events.subscribe()
    }

    /// Sends an input event to a device.
    ///
    /// # Errors
    ///
    /// Returns an error when the event cannot be encoded. Every event is
    /// encodable today, so this returns `Ok`; the signature matches the other
    /// plugins and leaves room for transport failures.
    pub fn send(&self, sender: &PluginSender, device_id: &str, event: &InputEvent) -> Result<()> {
        let mut packet = Packet::data(REMOTE_INPUT);
        event.write_to(packet.body_mut());

        sender.send(device_id, packet);
        Ok(())
    }
}

impl Plugin for RemoteInputPlugin {
    fn id(&self) -> &'static str {
        "remoteinput"
    }

    fn capabilities_in(&self) -> &[&'static str] {
        &[REMOTE_INPUT]
    }

    fn capabilities_out(&self) -> &[&'static str] {
        &[REMOTE_INPUT]
    }

    fn on_packet(&self, context: &PluginContext, packet: &Packet) -> Result<()> {
        let Some(event) = InputEvent::read_from(packet.body()) else {
            return Ok(());
        };

        let _ = self.events.send(RemoteInputEvent::Input {
            device_id: context.device_id.clone(),
            event,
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

    /// Sends an event, feeds the recorded packet back in, and checks that the
    /// event that comes out is the one that went in.
    fn round_trip(event: InputEvent) {
        let plugin = RemoteInputPlugin::new();
        let mut events = plugin.subscribe();
        let (context, sent) = context();

        plugin.send(&context.sender, "peer", &event).expect("sends");

        let packet = {
            let sent = sent.lock().expect("lock");
            assert_eq!(sent[0].0, "peer");
            sent[0].1.clone()
        };
        assert_eq!(packet.plugin_type(), Some(REMOTE_INPUT));

        plugin.on_packet(&context, &packet).expect("handles");

        assert_eq!(
            events.try_recv().expect("an event"),
            RemoteInputEvent::Input {
                device_id: "peer".to_owned(),
                event,
            }
        );
    }

    #[test]
    fn a_move_round_trips() {
        round_trip(InputEvent::Move {
            dx: 12.5,
            dy: -3.25,
        });
    }

    #[test]
    fn a_click_round_trips() {
        round_trip(InputEvent::Click { button: 2 });
    }

    #[test]
    fn a_scroll_round_trips() {
        round_trip(InputEvent::Scroll { dx: -0.5, dy: 4.75 });
    }

    #[test]
    fn a_key_with_text_round_trips() {
        round_trip(InputEvent::Key {
            keysym: 0xff0d,
            pressed: true,
            text: Some("a".to_owned()),
        });
    }

    #[test]
    fn a_key_release_without_text_round_trips() {
        round_trip(InputEvent::Key {
            keysym: 0xffe1,
            pressed: false,
            text: None,
        });
    }

    #[test]
    fn an_unknown_kind_is_ignored() {
        let plugin = RemoteInputPlugin::new();
        let mut events = plugin.subscribe();
        let (context, _sent) = context();

        let mut packet = Packet::data(REMOTE_INPUT);
        packet.body_mut().insert_str("kind", "teleport");

        plugin.on_packet(&context, &packet).expect("handles");
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn a_packet_missing_a_field_is_ignored() {
        let plugin = RemoteInputPlugin::new();
        let mut events = plugin.subscribe();
        let (context, _sent) = context();

        // A move without `dy` cannot be injected, so it is dropped instead of
        // moving the pointer by a made up amount.
        let mut packet = Packet::data(REMOTE_INPUT);
        packet.body_mut().insert_str("kind", "move");
        packet
            .body_mut()
            .insert("dx", ciborium::value::Value::Float(1.0));

        plugin.on_packet(&context, &packet).expect("handles");
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn whole_number_coordinates_are_read_as_floats() {
        let plugin = RemoteInputPlugin::new();
        let mut events = plugin.subscribe();
        let (context, _sent) = context();

        // Some CBOR encoders write 2.0 as the integer 2.
        let mut packet = Packet::data(REMOTE_INPUT);
        packet.body_mut().insert_str("kind", "move");
        packet.body_mut().insert_u64("dx", 2);
        packet.body_mut().insert_i64("dy", -1);

        plugin.on_packet(&context, &packet).expect("handles");

        assert_eq!(
            events.try_recv().expect("an event"),
            RemoteInputEvent::Input {
                device_id: "peer".to_owned(),
                event: InputEvent::Move { dx: 2.0, dy: -1.0 },
            }
        );
    }

    #[test]
    fn the_plugin_declares_its_capabilities() {
        let plugin = RemoteInputPlugin::new();
        assert_eq!(plugin.id(), "remoteinput");
        assert_eq!(plugin.capabilities_in(), &[REMOTE_INPUT]);
        assert_eq!(plugin.capabilities_out(), &[REMOTE_INPUT]);
    }
}
