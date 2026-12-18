//! Notification synchronization plugin.
//!
//! Mirrors incoming notifications from Android devices to macOS, and enables
//! remote reply back to the active conversation on Android.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::plugin::{Plugin, PluginContext, PluginSender};
use crate::protocol::{Body, Packet};
use crate::transport::error::{Result, TransportError};

/// Packet type for sending/receiving notifications.
pub const NOTIFICATION_POST: &str = "cosync.notification.post";

/// Packet type for dismissing a notification.
pub const NOTIFICATION_DISMISS: &str = "cosync.notification.dismiss";

/// Packet type for sending a reply to an interactive notification.
pub const NOTIFICATION_REPLY: &str = "cosync.notification.reply";

/// A notification payload exchanged between devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationPayload {
    /// Unique key / ID for this notification on the origin device.
    pub id: String,
    /// Origin application package or bundle ID (e.g. `com.whatsapp`, `org.telegram.messenger`).
    pub package_name: String,
    /// Human-readable application name (e.g. "WhatsApp", "Telegram").
    pub app_name: String,
    /// Title of the notification (e.g. sender name or group title).
    pub title: String,
    /// Body / message content of the notification.
    pub text: String,
    /// Unix timestamp in milliseconds when the notification occurred.
    pub timestamp: u64,
    /// Whether this notification supports inline remote reply.
    pub can_reply: bool,
    /// Optional conversation or group title.
    pub conversation_title: Option<String>,
}

/// A remote reply to a notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationReplyPayload {
    /// The ID / key of the notification being replied to.
    pub id: String,
    /// The message text to send as the reply.
    pub text: String,
}

/// An event emitted by the notification plugin for listeners (UI or native handlers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationEvent {
    /// A notification was received from a remote peer.
    Posted {
        device_id: String,
        notification: NotificationPayload,
    },
    /// A notification was dismissed on the remote peer.
    Dismissed { device_id: String, id: String },
    /// A remote reply was received from a remote peer (e.g. sent from macOS to Android).
    ReplyReceived {
        device_id: String,
        reply: NotificationReplyPayload,
    },
}

/// The notification plugin.
#[derive(Clone, Default, Debug)]
pub struct NotificationPlugin {
    event_tx: Arc<Mutex<Option<tokio::sync::broadcast::Sender<NotificationEvent>>>>,
    history: Arc<Mutex<VecDeque<(String, NotificationPayload)>>>,
}

impl NotificationPlugin {
    /// Maximum number of notification items stored in in-memory history.
    pub const MAX_HISTORY: usize = 50;

    /// Creates a new notification plugin.
    #[must_use]
    pub fn new() -> Self {
        let (tx, _) = tokio::sync::broadcast::channel(64);
        Self {
            event_tx: Arc::new(Mutex::new(Some(tx))),
            history: Arc::new(Mutex::new(VecDeque::with_capacity(Self::MAX_HISTORY))),
        }
    }

    /// Subscribes to notification events.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<NotificationEvent> {
        let mut tx_lock = self.event_tx.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = tx_lock.as_ref() {
            tx.subscribe()
        } else {
            let (tx, rx) = tokio::sync::broadcast::channel(64);
            *tx_lock = Some(tx);
            rx
        }
    }

    /// Posts a notification to all capable peers, or a specific peer.
    pub fn post_notification(
        &self,
        sender: &PluginSender,
        target_device_id: Option<&str>,
        recipients: &[String],
        notification: NotificationPayload,
    ) -> Result<()> {
        let mut body = Body::new();
        body.insert_str("id", &notification.id);
        body.insert_str("pkg", &notification.package_name);
        body.insert_str("app", &notification.app_name);
        body.insert_str("title", &notification.title);
        body.insert_str("text", &notification.text);
        body.insert_u64("time", notification.timestamp);
        body.insert_bool("reply", notification.can_reply);
        if let Some(ref conv) = notification.conversation_title {
            body.insert_str("conv", conv);
        }

        let mut packet = Packet::data(NOTIFICATION_POST);
        *packet.body_mut() = body;
        packet
            .body_mut()
            .insert_str(crate::protocol::packet::DATA_TYPE_FIELD, NOTIFICATION_POST);

        if let Some(target) = target_device_id {
            sender.send(target, packet);
        } else {
            for peer in recipients {
                sender.send(peer, packet.clone());
            }
        }
        Ok(())
    }

    /// Sends a dismiss packet for a given notification ID.
    pub fn dismiss_notification(
        &self,
        sender: &PluginSender,
        target_device_id: &str,
        id: &str,
    ) -> Result<()> {
        let mut body = Body::new();
        body.insert_str("id", id);
        let mut packet = Packet::data(NOTIFICATION_DISMISS);
        *packet.body_mut() = body;
        packet.body_mut().insert_str(
            crate::protocol::packet::DATA_TYPE_FIELD,
            NOTIFICATION_DISMISS,
        );
        sender.send(target_device_id, packet);
        Ok(())
    }

    /// Sends a reply to a notification on the target device.
    pub fn send_reply(
        &self,
        sender: &PluginSender,
        target_device_id: &str,
        id: &str,
        reply_text: &str,
    ) -> Result<()> {
        let mut body = Body::new();
        body.insert_str("id", id);
        body.insert_str("text", reply_text);
        let mut packet = Packet::data(NOTIFICATION_REPLY);
        *packet.body_mut() = body;
        packet
            .body_mut()
            .insert_str(crate::protocol::packet::DATA_TYPE_FIELD, NOTIFICATION_REPLY);
        sender.send(target_device_id, packet);
        Ok(())
    }

    /// Returns the recent notification history.
    pub fn history(&self) -> Vec<(String, NotificationPayload)> {
        self.history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    fn broadcast_event(&self, event: NotificationEvent) {
        if let Ok(tx_lock) = self.event_tx.lock() {
            if let Some(tx) = tx_lock.as_ref() {
                let _ = tx.send(event);
            }
        }
    }
}

impl Plugin for NotificationPlugin {
    fn id(&self) -> &'static str {
        "notification"
    }

    fn capabilities_in(&self) -> &[&'static str] {
        &[NOTIFICATION_POST, NOTIFICATION_DISMISS, NOTIFICATION_REPLY]
    }

    fn capabilities_out(&self) -> &[&'static str] {
        &[NOTIFICATION_POST, NOTIFICATION_DISMISS, NOTIFICATION_REPLY]
    }

    fn on_packet(&self, context: &PluginContext, packet: &Packet) -> Result<()> {
        let Some(ptype) = packet.plugin_type() else {
            return Ok(());
        };

        match ptype {
            NOTIFICATION_POST => {
                let body = packet.body();
                let Some(id) = body.get_str("id") else {
                    return Err(TransportError::Unexpected("missing notification id".into()));
                };
                let package_name = body.get_str("pkg").unwrap_or_default().to_owned();
                let app_name = body.get_str("app").unwrap_or_default().to_owned();
                let title = body.get_str("title").unwrap_or_default().to_owned();
                let text = body.get_str("text").unwrap_or_default().to_owned();
                let timestamp = body.get_u64("time").unwrap_or_else(|| {
                    SystemTime::now()
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0)
                });
                let can_reply = body.get_bool("reply").unwrap_or(false);
                let conversation_title = body.get_str("conv").map(str::to_owned);

                let notification = NotificationPayload {
                    id: id.to_owned(),
                    package_name,
                    app_name,
                    title,
                    text,
                    timestamp,
                    can_reply,
                    conversation_title,
                };

                // Record to history
                if let Ok(mut hist) = self.history.lock() {
                    if hist.len() >= Self::MAX_HISTORY {
                        hist.pop_front();
                    }
                    hist.push_back((context.device_id.clone(), notification.clone()));
                }

                self.broadcast_event(NotificationEvent::Posted {
                    device_id: context.device_id.clone(),
                    notification,
                });
            }
            NOTIFICATION_DISMISS => {
                let body = packet.body();
                let Some(id) = body.get_str("id") else {
                    return Err(TransportError::Unexpected(
                        "missing notification id in dismiss".into(),
                    ));
                };

                self.broadcast_event(NotificationEvent::Dismissed {
                    device_id: context.device_id.clone(),
                    id: id.to_owned(),
                });
            }
            NOTIFICATION_REPLY => {
                let body = packet.body();
                let Some(id) = body.get_str("id") else {
                    return Err(TransportError::Unexpected(
                        "missing notification id in reply".into(),
                    ));
                };
                let Some(text) = body.get_str("text") else {
                    return Err(TransportError::Unexpected("missing text in reply".into()));
                };

                self.broadcast_event(NotificationEvent::ReplyReceived {
                    device_id: context.device_id.clone(),
                    reply: NotificationReplyPayload {
                        id: id.to_owned(),
                        text: text.to_owned(),
                    },
                });
            }
            _ => {}
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declares_expected_capabilities() {
        let plugin = NotificationPlugin::new();
        assert_eq!(plugin.id(), "notification");
        assert!(plugin.capabilities_in().contains(&NOTIFICATION_POST));
        assert!(plugin.capabilities_in().contains(&NOTIFICATION_DISMISS));
        assert!(plugin.capabilities_in().contains(&NOTIFICATION_REPLY));
        assert!(plugin.capabilities_out().contains(&NOTIFICATION_POST));
        assert!(plugin.capabilities_out().contains(&NOTIFICATION_REPLY));
    }

    #[tokio::test]
    async fn receives_and_dispatches_posted_notification() {
        let plugin = NotificationPlugin::new();
        let mut rx = plugin.subscribe();

        let (sender, _sent) = PluginSender::recorder();
        let context = PluginContext {
            device_id: "phone-123".to_owned(),
            sender,
            recipients: Vec::new(),
        };

        let notif = NotificationPayload {
            id: "msg_999".into(),
            package_name: "com.whatsapp".into(),
            app_name: "WhatsApp".into(),
            title: "Alice".into(),
            text: "Hello from CoSync!".into(),
            timestamp: 1700000000000,
            can_reply: true,
            conversation_title: Some("Alice".into()),
        };

        let mut body = Body::new();
        body.insert_str("id", &notif.id);
        body.insert_str("pkg", &notif.package_name);
        body.insert_str("app", &notif.app_name);
        body.insert_str("title", &notif.title);
        body.insert_str("text", &notif.text);
        body.insert_u64("time", notif.timestamp);
        body.insert_bool("reply", notif.can_reply);
        body.insert_str("conv", "Alice");

        let mut packet = Packet::data(NOTIFICATION_POST);
        *packet.body_mut() = body;
        packet
            .body_mut()
            .insert_str(crate::protocol::packet::DATA_TYPE_FIELD, NOTIFICATION_POST);

        plugin.on_packet(&context, &packet).expect("packet handled");

        let event = rx.try_recv().expect("event received");
        match event {
            NotificationEvent::Posted {
                device_id,
                notification,
            } => {
                assert_eq!(device_id, "phone-123");
                assert_eq!(notification.id, "msg_999");
                assert_eq!(notification.app_name, "WhatsApp");
                assert_eq!(notification.title, "Alice");
                assert_eq!(notification.text, "Hello from CoSync!");
                assert!(notification.can_reply);
            }
            _ => panic!("unexpected event"),
        }

        assert_eq!(plugin.history().len(), 1);
    }

    #[tokio::test]
    async fn sends_reply_packet() {
        let plugin = NotificationPlugin::new();
        let (sender, sent) = PluginSender::recorder();

        plugin
            .send_reply(&sender, "phone-123", "msg_999", "I am on Mac!")
            .expect("reply sent");

        let packets = sent.lock().unwrap();
        assert_eq!(packets.len(), 1);
        let (dest, packet) = &packets[0];
        assert_eq!(dest, "phone-123");
        assert_eq!(packet.plugin_type(), Some(NOTIFICATION_REPLY));
        assert_eq!(packet.body().get_str("id"), Some("msg_999"));
        assert_eq!(packet.body().get_str("text"), Some("I am on Mac!"));
    }
}
