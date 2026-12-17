//! The clipboard plugin.
//!
//! Keeps the clipboard of two devices in sync. The plugin is deliberately
//! small: it moves plain text, and it never moves the same value twice.
//!
//! # The loop problem
//!
//! When device A copies something, A sends it to B. B puts it on its
//! clipboard, which B's own watcher notices, which would send it back to A.
//! The two devices would then bounce the value back and forth forever.
//!
//! Two guards prevent that:
//!
//! * every value is hashed, and a value that was just received is not sent
//!   back for a short while,
//! * the same hash is never sent twice in a row.

use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::plugin::{Plugin, PluginContext};
use crate::protocol::Packet;
use crate::transport::error::{Result, TransportError};

/// The packet type used to carry clipboard contents.
pub const CLIPBOARD_SET: &str = "cosync.clipboard.set";

/// The local clipboard.
///
/// The core does not know anything about macOS or Android, so the platform
/// provides the implementation.
pub trait ClipboardAccess: Send + Sync {
    /// The current contents, or `None` when the clipboard is empty.
    fn read(&self) -> Option<String>;

    /// Replaces the contents.
    ///
    /// # Errors
    ///
    /// Returns an error when the clipboard cannot be written.
    fn write(&self, text: &str) -> Result<()>;

    /// A number that changes whenever the contents change.
    ///
    /// macOS has this: `NSPasteboard` keeps a change counter that is bumped
    /// on every write. Reading it is much cheaper than reading the text, so
    /// the plugin only looks at the clipboard when the counter moved.
    ///
    /// `None` means the platform cannot tell, and the plugin has to read the
    /// clipboard every time.
    fn change_token(&self) -> Option<u64> {
        None
    }
}

/// A clipboard backed by a text file.
///
/// Useful for the headless daemon and for tests: two instances on one machine
/// can each have their own file, which is exactly what a real pair of
/// devices has.
#[derive(Debug, Clone)]
pub struct FileClipboard {
    path: std::path::PathBuf,
}

impl FileClipboard {
    /// Opens the clipboard stored in `path`.
    #[must_use]
    pub fn new(path: impl Into<std::path::PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The file the clipboard lives in.
    #[must_use]
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl ClipboardAccess for FileClipboard {
    fn read(&self) -> Option<String> {
        std::fs::read_to_string(&self.path)
            .ok()
            .map(|text| text.trim_end().to_owned())
    }

    fn write(&self, text: &str) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&self.path, text).map_err(TransportError::Io)
    }
}

/// What the plugin remembers to avoid sending a value back.
#[derive(Debug, Default)]
struct ClipboardState {
    /// The hash of the value that was last sent or received.
    ///
    /// A value equal to this one is never sent again: it either came from
    /// the peer (an echo) or was already sent. The hash changes when the
    /// clipboard holds something else, which is the only moment there is
    /// something new to sync. A time based window would re-send the same
    /// value every few seconds, and two devices would bounce it back and
    /// forth forever.
    last_hash: Option<[u8; 32]>,
    /// The change token of the platform, when it has one.
    last_token: Option<u64>,
}

impl ClipboardState {
    /// Whether this value was already seen, sent or received.
    fn is_last(&self, hash: &[u8; 32]) -> bool {
        self.last_hash == Some(*hash)
    }

    fn remember(&mut self, hash: [u8; 32]) {
        self.last_hash = Some(hash);
    }
}

/// Keeps the clipboard of two devices in sync.
pub struct ClipboardPlugin {
    clipboard: std::sync::Arc<dyn ClipboardAccess>,
    state: Mutex<ClipboardState>,
}

impl std::fmt::Debug for ClipboardPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipboardPlugin").finish_non_exhaustive()
    }
}

impl ClipboardPlugin {
    /// Creates the plugin.
    #[must_use]
    pub fn new(clipboard: std::sync::Arc<dyn ClipboardAccess>) -> Self {
        Self {
            clipboard,
            state: Mutex::new(ClipboardState::default()),
        }
    }

    /// The text of a clipboard packet.
    fn text_of(packet: &Packet) -> Option<&str> {
        packet.body().get_str("text")
    }
}

impl Plugin for ClipboardPlugin {
    fn id(&self) -> &'static str {
        "clipboard"
    }

    fn capabilities_in(&self) -> &[&'static str] {
        &[CLIPBOARD_SET]
    }

    fn capabilities_out(&self) -> &[&'static str] {
        &[CLIPBOARD_SET]
    }

    fn on_packet(&self, _context: &PluginContext, packet: &Packet) -> Result<()> {
        let Some(text) = Self::text_of(packet) else {
            return Ok(());
        };

        // Remember the value before writing it, so the watcher that fires
        // right afterwards recognises it as our own.
        let hash = hash_of(text);
        if let Ok(mut state) = self.state.lock() {
            state.remember(hash);
        }

        self.clipboard.write(text)?;

        // The write changed the clipboard, so the token moved.
        if let Ok(mut state) = self.state.lock() {
            state.last_token = self.clipboard.change_token();
        }

        Ok(())
    }

    fn poll(&self, context: &PluginContext) {
        // When the platform can tell us that nothing changed, there is no
        // reason to read the clipboard at all.
        let token = self.clipboard.change_token();
        if let Some(token) = token {
            if let Ok(state) = self.state.lock() {
                if state.last_token == Some(token) {
                    return;
                }
            }
        }

        let Some(text) = self.clipboard.read() else {
            return;
        };

        if text.is_empty() {
            return;
        }

        let hash = hash_of(&text);

        let should_send = {
            let Ok(mut state) = self.state.lock() else {
                return;
            };

            // A value we just received is our own echo, and one we already
            // sent has nothing new: do not send it again.
            if state.is_last(&hash) {
                return;
            }

            state.remember(hash);
            state.last_token = token;
            true
        };

        if !should_send {
            return;
        }

        let mut packet = Packet::data(CLIPBOARD_SET);
        packet.body_mut().insert_str("text", &text);

        // Send to every peer that can receive it.
        for device_id in &context.recipients {
            context.sender.send(device_id, packet.clone());
        }
    }
}

/// The hash used to recognise a value.
fn hash_of(text: &str) -> [u8; 32] {
    let digest = Sha256::digest(text.as_bytes());
    let mut hash = [0u8; 32];
    hash.copy_from_slice(&digest);
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::{PluginCommand, PluginSender, SentPackets};
    use std::sync::Arc;

    /// A clipboard that lives in memory.
    #[derive(Debug, Default)]
    struct MemoryClipboard {
        contents: Mutex<Option<String>>,
    }

    impl ClipboardAccess for MemoryClipboard {
        fn read(&self) -> Option<String> {
            self.contents.lock().expect("lock").clone()
        }

        fn write(&self, text: &str) -> Result<()> {
            *self.contents.lock().expect("lock") = Some(text.to_owned());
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
    fn a_received_value_lands_on_the_local_clipboard() {
        let clipboard = Arc::new(MemoryClipboard::default());
        let plugin = ClipboardPlugin::new(Arc::clone(&clipboard) as Arc<dyn ClipboardAccess>);

        let mut packet = Packet::data(CLIPBOARD_SET);
        packet.body_mut().insert_str("text", "copied text");

        let (context, _sent) = context();
        plugin.on_packet(&context, &packet).expect("handles");

        assert_eq!(clipboard.read().as_deref(), Some("copied text"));
    }

    #[test]
    fn a_local_change_is_sent_out() {
        let clipboard = Arc::new(MemoryClipboard::default());
        let plugin = ClipboardPlugin::new(Arc::clone(&clipboard) as Arc<dyn ClipboardAccess>);

        clipboard.write("new value").expect("writes");

        let (context, sent) = context();
        plugin.poll(&context);

        let sent = sent.lock().expect("lock");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1.plugin_type(), Some(CLIPBOARD_SET));
        assert_eq!(sent[0].1.body().get_str("text"), Some("new value"));
    }

    #[test]
    fn a_value_that_arrives_is_not_sent_back() {
        let clipboard = Arc::new(MemoryClipboard::default());
        let plugin = ClipboardPlugin::new(Arc::clone(&clipboard) as Arc<dyn ClipboardAccess>);

        let mut packet = Packet::data(CLIPBOARD_SET);
        packet.body_mut().insert_str("text", "from the peer");

        let (context, sent) = context();
        plugin.on_packet(&context, &packet).expect("handles");

        // The write above changed the local clipboard. The watcher must
        // recognise it as an echo and stay quiet.
        plugin.poll(&context);
        plugin.poll(&context);

        assert!(sent.lock().expect("lock").is_empty());
    }

    #[test]
    fn the_same_value_is_not_sent_twice() {
        let clipboard = Arc::new(MemoryClipboard::default());
        let plugin = ClipboardPlugin::new(Arc::clone(&clipboard) as Arc<dyn ClipboardAccess>);

        clipboard.write("stable value").expect("writes");

        let (context, sent) = context();
        plugin.poll(&context);
        plugin.poll(&context);
        plugin.poll(&context);

        assert_eq!(sent.lock().expect("lock").len(), 1);
    }

    #[test]
    fn a_different_value_is_sent_again() {
        let clipboard = Arc::new(MemoryClipboard::default());
        let plugin = ClipboardPlugin::new(Arc::clone(&clipboard) as Arc<dyn ClipboardAccess>);

        let (context, sent) = context();

        clipboard.write("first").expect("writes");
        plugin.poll(&context);

        clipboard.write("second").expect("writes");
        plugin.poll(&context);

        assert_eq!(sent.lock().expect("lock").len(), 2);
    }

    #[test]
    fn an_empty_clipboard_is_ignored() {
        let clipboard = Arc::new(MemoryClipboard::default());
        let plugin = ClipboardPlugin::new(Arc::clone(&clipboard) as Arc<dyn ClipboardAccess>);

        let (context, sent) = context();
        plugin.poll(&context);

        assert!(sent.lock().expect("lock").is_empty());
    }

    #[test]
    fn the_file_clipboard_round_trips() {
        let dir = std::env::temp_dir().join(format!("cosync-clip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("clipboard.txt");

        let clipboard = FileClipboard::new(&path);
        assert_eq!(clipboard.read(), None);

        clipboard.write("hello").expect("writes");
        assert_eq!(clipboard.read().as_deref(), Some("hello"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_plugin_declares_its_capabilities() {
        let clipboard = Arc::new(MemoryClipboard::default());
        let plugin = ClipboardPlugin::new(Arc::clone(&clipboard) as Arc<dyn ClipboardAccess>);

        assert_eq!(plugin.id(), "clipboard");
        assert_eq!(plugin.capabilities_in(), &[CLIPBOARD_SET]);
        assert_eq!(plugin.capabilities_out(), &[CLIPBOARD_SET]);
    }

    #[test]
    fn the_command_channel_carries_the_packet() {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<PluginCommand>();
        let plugin_sender = PluginSender::channel(sender);

        let mut packet = Packet::data(CLIPBOARD_SET);
        packet.body_mut().insert_str("text", "x");
        plugin_sender.send("peer", packet);

        let command = receiver.try_recv().expect("a command");
        match command {
            PluginCommand::Send { device_id, packet } => {
                assert_eq!(device_id, "peer");
                assert_eq!(packet.plugin_type(), Some(CLIPBOARD_SET));
            }
            PluginCommand::Pin { .. } => panic!("expected a send"),
        }
    }
}
