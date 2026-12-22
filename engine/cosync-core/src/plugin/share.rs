//! The share plugin.
//!
//! Transfers files, text snippets, and URLs across devices.
//!
//! # Protocol flow
//!
//! A file transfer moves in three stages:
//!
//! 1. `cosync.share.request` announces the transfer: the file name, the total
//!    size, and the SHA-256 checksum of the whole file.
//! 2. `cosync.share.stream` frames ([`PacketType::Stream`]) carry the payload
//!    in chunks (<= 64 KiB) with sliding-window [`PacketType::Ack`] frames for
//!    flow control.
//! 3. `cosync.share.done` closes the transfer. The receiver verifies the SHA-256
//!    checksum before moving the file from a temporary location to the final
//!    download folder.
//!
//! Small text snippets and URLs are carried directly in the request packet
//! without entering the streaming stage.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tokio::sync::{broadcast, Notify};

use crate::plugin::{Plugin, PluginContext, PluginSender};
use crate::protocol::{Body, Packet, PacketType};
use crate::transport::error::{Result, TransportError};

/// Packet type announcing a share request.
pub const SHARE_REQUEST: &str = "cosync.share.request";

/// Packet type for chunked stream transfer.
pub const SHARE_STREAM: &str = "cosync.share.stream";

/// Packet type acknowledging stream chunks.
pub const SHARE_ACK: &str = "cosync.share.ack";

/// Packet type signalling transfer completion.
pub const SHARE_DONE: &str = "cosync.share.done";

/// Default chunk size for file transfers (32 KiB).
pub const DEFAULT_CHUNK_SIZE: usize = 32 * 1024;

/// Sliding-window size: number of chunks in flight before requiring an ACK.
pub const WINDOW_SIZE: usize = 8;

/// How many early chunks a receiver keeps while waiting for a gap to fill.
///
/// The sender never has more than a window in flight, so a larger buffer
/// would only be filled by a peer that is not following the protocol.
pub const MAX_PENDING_CHUNKS: usize = WINDOW_SIZE * 4;

/// The longest transfer id accepted from a peer.
///
/// The id becomes part of a file name, so it is limited to a safe alphabet
/// and a sane length (see [`sanitize_transfer_id`]).
pub const MAX_ID_LEN: usize = 64;

/// Events emitted by the share plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareEvent {
    /// A file or text snippet was received.
    Received {
        device_id: String,
        kind: String,
        name: String,
        path: Option<PathBuf>,
        content: Option<String>,
        size: u64,
    },
    /// Transfer progress update.
    Progress {
        id: String,
        current: u64,
        total: u64,
    },
    /// A transfer completed successfully.
    Completed { id: String },
    /// A transfer failed.
    Failed { id: String, error: String },
}

/// In-progress incoming file transfer.
struct IncomingTransfer {
    _id: String,
    device_id: String,
    name: String,
    size: u64,
    expected_sha256: [u8; 32],
    received_bytes: u64,
    next_seq: u64,
    /// Chunks that arrived before the gap in front of them was filled.
    pending: BTreeMap<u64, Vec<u8>>,
    file: File,
    hasher: Sha256,
    temp_path: PathBuf,
    _started_at: Instant,
}

#[derive(Default)]
struct ShareState {
    incoming: HashMap<String, IncomingTransfer>,
    ack_notifiers: HashMap<String, Arc<Notify>>,
    last_acks: HashMap<String, u64>,
    done_notifiers: HashMap<String, Arc<Notify>>,
    done_results: HashMap<String, bool>,
}

struct ShareInner {
    download_dir: PathBuf,
    state: Mutex<ShareState>,
    events: broadcast::Sender<ShareEvent>,
}

/// The share plugin.
#[derive(Clone)]
pub struct SharePlugin {
    inner: Arc<ShareInner>,
}

impl std::fmt::Debug for SharePlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharePlugin")
            .field("download_dir", &self.inner.download_dir)
            .finish_non_exhaustive()
    }
}

impl SharePlugin {
    /// Creates a share plugin that stores received files in `download_dir`.
    pub fn new(download_dir: impl Into<PathBuf>) -> Self {
        let download_dir = download_dir.into();
        let _ = fs::create_dir_all(&download_dir);
        let (events, _) = broadcast::channel(64);

        Self {
            inner: Arc::new(ShareInner {
                download_dir,
                state: Mutex::new(ShareState::default()),
                events,
            }),
        }
    }

    /// Subscribes to share events.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<ShareEvent> {
        self.inner.events.subscribe()
    }

    /// The folder where received files are placed.
    #[must_use]
    pub fn download_dir(&self) -> &Path {
        &self.inner.download_dir
    }

    /// Sends a file to a peer in chunked stream frames.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read, the peer rejects the transfer,
    /// or an unrecoverable transmission error occurs.
    pub async fn send_file(
        &self,
        sender: &PluginSender,
        target_device_id: &str,
        path: impl AsRef<Path>,
    ) -> Result<String> {
        let path = path.as_ref();
        let metadata = fs::metadata(path).map_err(TransportError::Io)?;
        if !metadata.is_file() {
            return Err(TransportError::Unexpected(format!(
                "{} is not a regular file",
                path.display()
            )));
        }

        let size = metadata.len();
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_owned();

        // 1. Calculate the SHA-256 checksum in chunks.
        let mut file = File::open(path).map_err(TransportError::Io)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; DEFAULT_CHUNK_SIZE];
        loop {
            let n = file.read(&mut buffer).map_err(TransportError::Io)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
        }
        let sha256: [u8; 32] = hasher.finalize().into();
        file.seek(SeekFrom::Start(0)).map_err(TransportError::Io)?;

        // 2. Generate a random transfer ID.
        let mut id_bytes = [0u8; 8];
        getrandom::fill(&mut id_bytes).map_err(|e| TransportError::Unexpected(e.to_string()))?;
        let id = crate::crypto::base32::encode(&id_bytes)
            .map_err(|e| TransportError::Unexpected(e.to_string()))?;

        // Register notifiers.
        let ack_notify = Arc::new(Notify::new());
        let done_notify = Arc::new(Notify::new());
        {
            let mut state =
                self.inner.state.lock().map_err(|_| {
                    TransportError::Unexpected("share state lock poisoned".to_owned())
                })?;
            state
                .ack_notifiers
                .insert(id.clone(), Arc::clone(&ack_notify));
            state
                .done_notifiers
                .insert(id.clone(), Arc::clone(&done_notify));
        }

        // 3. Announce the transfer.
        let mut req = Packet::data(SHARE_REQUEST);
        req.body_mut()
            .insert_str("id", &id)
            .insert_str("kind", "file")
            .insert_str("name", &file_name)
            .insert_u64("size", size)
            .insert_bytes("sha256", &sha256);
        sender.send(target_device_id, req);

        // 4. Stream the chunks.
        let mut seq: u64 = 0;
        let mut sent_bytes: u64 = 0;

        loop {
            let n = file.read(&mut buffer).map_err(TransportError::Io)?;
            if n == 0 {
                break;
            }
            let chunk = &buffer[..n];

            let mut body = Body::new();
            body.insert_str("t", SHARE_STREAM)
                .insert_str("id", &id)
                .insert_u64("seq", seq)
                .insert_bytes("data", chunk);
            let packet = Packet::with_body(PacketType::Stream, body);
            tracing::debug!("sending chunk id={id} seq={seq} len={n}");
            sender.send(target_device_id, packet);

            sent_bytes += n as u64;
            let _ = self.inner.events.send(ShareEvent::Progress {
                id: id.clone(),
                current: sent_bytes,
                total: size,
            });

            seq += 1;

            // Flow control: wait for an ACK when the unacknowledged window fills.
            if seq % (WINDOW_SIZE as u64) == 0 && sent_bytes < size {
                let target_ack = seq - 1;
                let _ = tokio::time::timeout(
                    Duration::from_secs(4),
                    self.wait_ack(&id, target_ack, &ack_notify),
                )
                .await;
            }
        }

        // 5. Complete the transfer.
        let mut done = Packet::data(SHARE_DONE);
        done.body_mut()
            .insert_str("id", &id)
            .insert_bool("ok", true)
            .insert_bytes("sha256", &sha256);
        sender.send(target_device_id, done);

        // 6. Wait for receiver confirmation.
        let confirmed =
            tokio::time::timeout(Duration::from_secs(8), self.wait_done(&id, &done_notify))
                .await
                .map_err(|_| {
                    TransportError::Unexpected("transfer confirmation timed out".to_owned())
                })?
                .unwrap_or(false);

        // Cleanup notifiers.
        {
            if let Ok(mut state) = self.inner.state.lock() {
                state.ack_notifiers.remove(&id);
                state.last_acks.remove(&id);
                state.done_notifiers.remove(&id);
                state.done_results.remove(&id);
            }
        }

        if !confirmed {
            let _ = self.inner.events.send(ShareEvent::Failed {
                id: id.clone(),
                error: "receiver rejected file verification".to_owned(),
            });
            return Err(TransportError::Unexpected(
                "receiver rejected file verification".to_owned(),
            ));
        }

        let _ = self
            .inner
            .events
            .send(ShareEvent::Completed { id: id.clone() });
        Ok(id)
    }

    /// Sends a text snippet to a peer.
    ///
    /// # Errors
    ///
    /// Returns an error if ID generation fails.
    pub fn send_text(
        &self,
        sender: &PluginSender,
        target_device_id: &str,
        text: &str,
    ) -> Result<String> {
        let mut id_bytes = [0u8; 8];
        getrandom::fill(&mut id_bytes).map_err(|e| TransportError::Unexpected(e.to_string()))?;
        let id = crate::crypto::base32::encode(&id_bytes)
            .map_err(|e| TransportError::Unexpected(e.to_string()))?;
        let sha256: [u8; 32] = Sha256::digest(text.as_bytes()).into();

        let mut req = Packet::data(SHARE_REQUEST);
        req.body_mut()
            .insert_str("id", &id)
            .insert_str("kind", "text")
            .insert_str("name", "Shared Text")
            .insert_u64("size", text.len() as u64)
            .insert_str("text", text)
            .insert_bytes("sha256", &sha256);
        sender.send(target_device_id, req);

        let _ = self
            .inner
            .events
            .send(ShareEvent::Completed { id: id.clone() });
        Ok(id)
    }

    /// Sends a URL to a peer.
    ///
    /// # Errors
    ///
    /// Returns an error if ID generation fails.
    pub fn send_url(
        &self,
        sender: &PluginSender,
        target_device_id: &str,
        url: &str,
    ) -> Result<String> {
        let mut id_bytes = [0u8; 8];
        getrandom::fill(&mut id_bytes).map_err(|e| TransportError::Unexpected(e.to_string()))?;
        let id = crate::crypto::base32::encode(&id_bytes)
            .map_err(|e| TransportError::Unexpected(e.to_string()))?;
        let sha256: [u8; 32] = Sha256::digest(url.as_bytes()).into();

        let mut req = Packet::data(SHARE_REQUEST);
        req.body_mut()
            .insert_str("id", &id)
            .insert_str("kind", "url")
            .insert_str("name", url)
            .insert_u64("size", url.len() as u64)
            .insert_str("url", url)
            .insert_bytes("sha256", &sha256);
        sender.send(target_device_id, req);

        let _ = self
            .inner
            .events
            .send(ShareEvent::Completed { id: id.clone() });
        Ok(id)
    }

    async fn wait_ack(&self, id: &str, target_seq: u64, notify: &Notify) {
        loop {
            // The future is created before the state is read: a notification
            // that arrives in between is then not lost (notify_waiters does
            // not store a permit for a waiter that does not exist yet).
            let notified = notify.notified();
            {
                if let Ok(state) = self.inner.state.lock() {
                    if let Some(&last) = state.last_acks.get(id) {
                        if last >= target_seq {
                            return;
                        }
                    }
                }
            }
            notified.await;
        }
    }

    async fn wait_done(&self, id: &str, notify: &Notify) -> Option<bool> {
        loop {
            let notified = notify.notified();
            {
                if let Ok(state) = self.inner.state.lock() {
                    if let Some(&res) = state.done_results.get(id) {
                        return Some(res);
                    }
                }
            }
            notified.await;
        }
    }
}

impl Plugin for SharePlugin {
    fn id(&self) -> &'static str {
        "share"
    }

    fn capabilities_in(&self) -> &[&'static str] {
        &[SHARE_REQUEST, SHARE_STREAM, SHARE_ACK, SHARE_DONE]
    }

    fn capabilities_out(&self) -> &[&'static str] {
        &[SHARE_REQUEST, SHARE_STREAM, SHARE_ACK, SHARE_DONE]
    }

    fn on_packet(&self, context: &PluginContext, packet: &Packet) -> Result<()> {
        let packet_type = packet
            .plugin_type()
            .unwrap_or_else(|| match packet.ptype() {
                PacketType::Stream => SHARE_STREAM,
                PacketType::Ack => SHARE_ACK,
                _ => "",
            });

        match packet_type {
            SHARE_REQUEST => self.handle_request(context, packet),
            SHARE_STREAM => self.handle_stream(context, packet),
            SHARE_ACK => self.handle_ack(context, packet),
            SHARE_DONE => self.handle_done(context, packet),
            _ => Ok(()),
        }
    }
}

impl SharePlugin {
    fn handle_request(&self, context: &PluginContext, packet: &Packet) -> Result<()> {
        let body = packet.body();
        let Some(id) = body.get_str("id") else {
            return Ok(());
        };
        let kind = body.get_str("kind").unwrap_or("file");
        let name = body.get_str("name").unwrap_or("file");
        let size = body.get_u64("size").unwrap_or(0);

        tracing::debug!(
            "share request from {}: id={id} kind={kind} name={name} size={size}",
            context.device_id
        );

        // Immediate text snippet or URL.
        if kind == "text" || kind == "url" {
            let content = body.get_str(kind).unwrap_or("").to_owned();
            let _ = self.inner.events.send(ShareEvent::Received {
                device_id: context.device_id.clone(),
                kind: kind.to_owned(),
                name: name.to_owned(),
                path: None,
                content: Some(content),
                size,
            });

            // Send confirmation done.
            let mut done = Packet::data(SHARE_DONE);
            done.body_mut().insert_str("id", id).insert_bool("ok", true);
            context.sender.send(&context.device_id, done);
            return Ok(());
        }

        // File transfer: prepare temporary file.
        let mut expected_sha256 = [0u8; 32];
        if let Some(bytes) = body.get_bytes("sha256") {
            if bytes.len() == 32 {
                expected_sha256.copy_from_slice(bytes);
            }
        }

        let clean_name = sanitize_filename(name);
        let Some(safe_id) = sanitize_transfer_id(id) else {
            tracing::debug!("share request with an unsafe transfer id ignored");
            return Ok(());
        };
        let temp_name = format!(".cosync-share-{safe_id}.tmp");
        let temp_path = self.inner.download_dir.join(temp_name);

        let file = File::create(&temp_path).map_err(TransportError::Io)?;
        let incoming = IncomingTransfer {
            _id: id.to_owned(),
            device_id: context.device_id.clone(),
            name: clean_name,
            size,
            expected_sha256,
            received_bytes: 0,
            next_seq: 0,
            pending: BTreeMap::new(),
            file,
            hasher: Sha256::new(),
            temp_path,
            _started_at: Instant::now(),
        };

        if let Ok(mut state) = self.inner.state.lock() {
            state.incoming.insert(id.to_owned(), incoming);
        }

        // Acknowledge the start of the transfer.
        let mut ack = Packet::with_body(PacketType::Ack, Body::new());
        ack.body_mut()
            .insert_str("t", SHARE_ACK)
            .insert_str("id", id)
            .insert_u64("ack_seq", 0)
            .insert_u64("win", WINDOW_SIZE as u64);
        context.sender.send(&context.device_id, ack);

        Ok(())
    }

    fn handle_stream(&self, context: &PluginContext, packet: &Packet) -> Result<()> {
        let body = packet.body();
        let Some(id) = body.get_str("id") else {
            return Ok(());
        };
        let seq = body.get_u64("seq").unwrap_or(0);
        let Some(data) = body.get_bytes("data") else {
            return Ok(());
        };

        tracing::debug!("share chunk id={id} seq={seq} len={}", data.len());

        let (should_ack, ack_seq) = {
            let mut state =
                self.inner.state.lock().map_err(|_| {
                    TransportError::Unexpected("share state lock poisoned".to_owned())
                })?;
            let Some(transfer) = state.incoming.get_mut(id) else {
                return Ok(());
            };

            tracing::debug!(
                "share chunk id={id} seq={seq} expected={} received={}/{}",
                transfer.next_seq,
                transfer.received_bytes,
                transfer.size
            );

            // Write the chunk if it is the next one, and flush whatever was
            // buffered behind it. Chunks can arrive out of order: the relay
            // publishes every message to two brokers and the session layer
            // reorders them, so an early chunk is kept until the gap in front
            // of it is filled. A chunk below the sequence was already written
            // (a duplicate) and is dropped.
            let mut progressed = false;
            if seq == transfer.next_seq {
                write_chunk(transfer, data)?;
                while let Some(buffered) = transfer.pending.remove(&transfer.next_seq) {
                    write_chunk(transfer, &buffered)?;
                }
                progressed = true;
            } else if seq > transfer.next_seq && transfer.pending.len() < MAX_PENDING_CHUNKS {
                transfer.pending.insert(seq, data.to_vec());
            }

            if progressed {
                let _ = self.inner.events.send(ShareEvent::Progress {
                    id: id.to_owned(),
                    current: transfer.received_bytes,
                    total: transfer.size,
                });
            }

            let ack_needed = transfer.next_seq % (WINDOW_SIZE as u64) == 0
                || transfer.received_bytes >= transfer.size;
            (ack_needed, transfer.next_seq.saturating_sub(1))
        };

        if should_ack {
            let mut ack = Packet::with_body(PacketType::Ack, Body::new());
            ack.body_mut()
                .insert_str("t", SHARE_ACK)
                .insert_str("id", id)
                .insert_u64("ack_seq", ack_seq)
                .insert_u64("win", WINDOW_SIZE as u64);
            context.sender.send(&context.device_id, ack);
        }

        Ok(())
    }

    fn handle_ack(&self, _context: &PluginContext, packet: &Packet) -> Result<()> {
        let body = packet.body();
        let Some(id) = body.get_str("id") else {
            return Ok(());
        };
        let ack_seq = body.get_u64("ack_seq").unwrap_or(0);

        if let Ok(mut state) = self.inner.state.lock() {
            // Only acks for a transfer we are actually sending are kept: an
            // ack with a random id would otherwise grow the map forever.
            if let Some(notifier) = state.ack_notifiers.get(id).cloned() {
                state.last_acks.insert(id.to_owned(), ack_seq);
                notifier.notify_waiters();
            }
        }

        Ok(())
    }

    fn handle_done(&self, context: &PluginContext, packet: &Packet) -> Result<()> {
        let body = packet.body();
        let Some(id) = body.get_str("id") else {
            return Ok(());
        };
        let ok = body.get_bool("ok").unwrap_or(false);

        // Case A: This is a response to our own outgoing transfer.
        {
            if let Ok(mut state) = self.inner.state.lock() {
                let notifier = state.done_notifiers.get(id).cloned();
                if let Some(notifier) = notifier {
                    state.done_results.insert(id.to_owned(), ok);
                    notifier.notify_waiters();
                    return Ok(());
                }
            }
        }

        // Case B: This is the peer completing an incoming transfer.
        let transfer = {
            let mut state =
                self.inner.state.lock().map_err(|_| {
                    TransportError::Unexpected("share state lock poisoned".to_owned())
                })?;
            state.incoming.remove(id)
        };

        let Some(mut transfer) = transfer else {
            return Ok(());
        };

        let _ = transfer.file.flush();
        drop(transfer.file);

        let digest: [u8; 32] = transfer.hasher.finalize().into();
        let verified = ok && digest == transfer.expected_sha256;

        if verified {
            let final_path = unique_path(&self.inner.download_dir, &transfer.name);
            fs::rename(&transfer.temp_path, &final_path).map_err(TransportError::Io)?;

            let _ = self.inner.events.send(ShareEvent::Received {
                device_id: transfer.device_id.clone(),
                kind: "file".to_owned(),
                name: transfer.name,
                path: Some(final_path),
                content: None,
                size: transfer.received_bytes,
            });

            // Confirm back to sender.
            let mut done_ack = Packet::data(SHARE_DONE);
            done_ack
                .body_mut()
                .insert_str("id", id)
                .insert_bool("ok", true);
            context.sender.send(&context.device_id, done_ack);
        } else {
            let _ = fs::remove_file(&transfer.temp_path);
            let mut done_err = Packet::data(SHARE_DONE);
            done_err
                .body_mut()
                .insert_str("id", id)
                .insert_bool("ok", false)
                .insert_str("error", "checksum mismatch");
            context.sender.send(&context.device_id, done_err);
        }

        Ok(())
    }
}

/// Appends one in-order chunk to the receiving file.
fn write_chunk(transfer: &mut IncomingTransfer, data: &[u8]) -> Result<()> {
    transfer.file.write_all(data).map_err(TransportError::Io)?;
    transfer.hasher.update(data);
    transfer.received_bytes += data.len() as u64;
    transfer.next_seq += 1;
    Ok(())
}

/// Cleans a transfer id before it is used in a file name.
///
/// The id comes from the peer and ends up in the temporary file name, so it
/// must never be able to escape the download folder. Only ASCII letters,
/// digits, `-` and `_` are accepted; anything else (path separators, `..`,
/// control characters) rejects the transfer.
#[must_use]
pub fn sanitize_transfer_id(id: &str) -> Option<String> {
    if id.is_empty() || id.len() > MAX_ID_LEN {
        return None;
    }

    if !id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return None;
    }

    Some(id.to_owned())
}

/// Cleans a file name to prevent directory traversal or control characters.
#[must_use]
pub fn sanitize_filename(name: &str) -> String {
    let last = name
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .unwrap_or("received_file");

    let clean: String = last
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\' && *c != '\0' && *c != ':')
        .collect();

    if clean.is_empty() || clean.starts_with('.') {
        format!("file_{}", now_millis())
    } else {
        clean
    }
}

/// Resolves filename collisions by appending ` (1)`, ` (2)`, etc.
#[must_use]
pub fn unique_path(dir: &Path, file_name: &str) -> PathBuf {
    let base_name = sanitize_filename(file_name);
    let candidate = dir.join(&base_name);
    if !candidate.exists() {
        return candidate;
    }

    let path = Path::new(&base_name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = path.extension().and_then(|s| s.to_str());

    for counter in 1..=9999 {
        let new_name = match ext {
            Some(e) => format!("{stem} ({counter}).{e}"),
            None => format!("{stem} ({counter})"),
        };
        let new_candidate = dir.join(new_name);
        if !new_candidate.exists() {
            return new_candidate;
        }
    }

    dir.join(format!("{stem}_{}", now_millis()))
}

/// The name of the folder received files are stored in.
pub const DOWNLOAD_FOLDER: &str = "cosystem";

/// Returns the default download directory for CoSync files.
///
/// Everything that arrives lands in `Downloads/cosystem`, so a user always
/// finds it in the same place.
#[must_use]
pub fn default_download_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("COSYNC_DOWNLOAD_DIR") {
        return PathBuf::from(dir);
    }
    let home = if cfg!(target_os = "windows") {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    } else {
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    };
    if let Some(home) = home {
        return PathBuf::from(home).join("Downloads").join(DOWNLOAD_FOLDER);
    }
    PathBuf::from("downloads")
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn received_files_go_to_the_cosystem_folder() {
        // The variable overrides the default, so the check is skipped when it
        // is set.
        if std::env::var("COSYNC_DOWNLOAD_DIR").is_ok() {
            return;
        }

        let dir = default_download_dir();
        assert!(dir.ends_with("Downloads/cosystem"), "{dir:?}");
    }

    #[test]
    fn sanitizes_malicious_filenames() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(
            sanitize_filename("C:\\Windows\\System32\\cmd.exe"),
            "cmd.exe"
        );
        assert_eq!(sanitize_filename("valid_report.pdf"), "valid_report.pdf");
        assert!(!sanitize_filename("...").contains(".."));
    }

    #[test]
    fn an_unsafe_transfer_id_is_rejected() {
        assert!(sanitize_transfer_id("abc123").is_some());
        assert!(sanitize_transfer_id("a-b_c").is_some());

        // The id ends up in a file name, so a path must never pass.
        assert!(sanitize_transfer_id("../../etc/passwd").is_none());
        assert!(sanitize_transfer_id("a/b").is_none());
        assert!(sanitize_transfer_id("a\\b").is_none());
        assert!(sanitize_transfer_id("").is_none());
        assert!(sanitize_transfer_id(&"a".repeat(MAX_ID_LEN + 1)).is_none());
    }

    #[tokio::test]
    async fn out_of_order_chunks_are_reassembled() {
        let temp_dir = std::env::temp_dir().join(format!("cosync-test-ooo-{}", now_millis()));
        let recv_dir = temp_dir.join("receiver");
        let _ = fs::create_dir_all(&recv_dir);

        let receiver_plugin = SharePlugin::new(&recv_dir);
        let (sender, _) = PluginSender::recorder();
        let context = PluginContext {
            device_id: "sender-peer".to_owned(),
            sender: sender.clone(),
            recipients: vec!["target-peer".to_owned()],
        };

        let first: &[u8] = b"AAAA";
        let second: &[u8] = b"BBBB";
        let mut hasher = Sha256::new();
        hasher.update(first);
        hasher.update(second);
        let digest: [u8; 32] = hasher.finalize().into();

        let mut req = Packet::data(SHARE_REQUEST);
        req.body_mut()
            .insert_str("id", "transfer-ooo")
            .insert_str("kind", "file")
            .insert_str("name", "ooo.bin")
            .insert_u64("size", 8)
            .insert_bytes("sha256", &digest);
        receiver_plugin.on_packet(&context, &req).expect("request");

        // The second chunk arrives before the first one.
        for (seq, data) in [(1u64, second), (0, first)] {
            let mut stream = Packet::with_body(PacketType::Stream, Body::new());
            stream
                .body_mut()
                .insert_str("t", SHARE_STREAM)
                .insert_str("id", "transfer-ooo")
                .insert_u64("seq", seq)
                .insert_bytes("data", data);
            receiver_plugin
                .on_packet(&context, &stream)
                .expect("stream");
        }

        let mut done = Packet::data(SHARE_DONE);
        done.body_mut()
            .insert_str("id", "transfer-ooo")
            .insert_bool("ok", true);
        receiver_plugin.on_packet(&context, &done).expect("done");

        assert_eq!(
            fs::read(recv_dir.join("ooo.bin")).expect("the file was written"),
            b"AAAABBBB"
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn generates_unique_paths_on_collision() {
        let temp_dir = std::env::temp_dir().join(format!("cosync-test-unique-{}", now_millis()));
        let _ = fs::create_dir_all(&temp_dir);

        let p1 = unique_path(&temp_dir, "test.txt");
        assert_eq!(p1, temp_dir.join("test.txt"));
        File::create(&p1).expect("creates test file");

        let p2 = unique_path(&temp_dir, "test.txt");
        assert_eq!(p2, temp_dir.join("test (1).txt"));
        File::create(&p2).expect("creates test file (1)");

        let p3 = unique_path(&temp_dir, "test.txt");
        assert_eq!(p3, temp_dir.join("test (2).txt"));

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn transfers_small_file_round_trip() {
        let temp_dir = std::env::temp_dir().join(format!("cosync-test-share-{}", now_millis()));
        let send_dir = temp_dir.join("sender");
        let recv_dir = temp_dir.join("receiver");
        let _ = fs::create_dir_all(&send_dir);
        let _ = fs::create_dir_all(&recv_dir);

        let source_file = send_dir.join("document.txt");
        let sample_data = b"Hello from CoSync M3 share plugin! This is verified with SHA-256.";
        fs::write(&source_file, sample_data).expect("writes source file");

        let receiver_plugin = SharePlugin::new(&recv_dir);
        let (sender, recorded) = PluginSender::recorder();

        // Simulate sender building the request
        let sender_plugin = SharePlugin::new(&send_dir);
        let send_handle = {
            let sender = sender.clone();
            let source_file = source_file.clone();
            let sender_plugin = sender_plugin.clone();
            tokio::spawn(async move {
                sender_plugin
                    .send_file(&sender, "target-peer", &source_file)
                    .await
            })
        };

        // Deliver recorded packets to the receiver
        let context = PluginContext {
            device_id: "sender-peer".to_owned(),
            sender: sender.clone(),
            recipients: vec!["target-peer".to_owned()],
        };

        // Give the background send task time to queue packets and pump them
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let packets = {
                let Ok(mut guard) = recorded.lock() else {
                    continue;
                };
                let current = guard.clone();
                guard.clear();
                current
            };

            for (_to, packet) in packets {
                let _ = receiver_plugin.on_packet(&context, &packet);
                // Also deliver ACK / DONE responses back to the sender plugin
                let _ = sender_plugin.on_packet(&context, &packet);
            }

            if send_handle.is_finished() {
                break;
            }
        }

        let send_result = send_handle.await.expect("join");
        assert!(
            send_result.is_ok(),
            "transfer should succeed: {send_result:?}"
        );

        let received_file = recv_dir.join("document.txt");
        assert!(
            received_file.exists(),
            "received file must exist in download folder"
        );
        let contents = fs::read(&received_file).expect("reads received file");
        assert_eq!(contents, sample_data, "file content must match exactly");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn transfers_large_multi_chunk_file_with_sliding_window() {
        let temp_dir = std::env::temp_dir().join(format!("cosync-test-large-{}", now_millis()));
        let send_dir = temp_dir.join("sender");
        let recv_dir = temp_dir.join("receiver");
        let _ = fs::create_dir_all(&send_dir);
        let _ = fs::create_dir_all(&recv_dir);

        // 300 KiB file -> across 32 KiB chunks = ~10 chunks, triggering sliding-window ACKs
        let source_file = send_dir.join("large_payload.bin");
        let mut sample_data = vec![0u8; 300 * 1024];
        for (i, b) in sample_data.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        fs::write(&source_file, &sample_data).expect("writes source file");

        let receiver_plugin = SharePlugin::new(&recv_dir);
        let (sender, recorded) = PluginSender::recorder();
        let sender_plugin = SharePlugin::new(&send_dir);

        let send_handle = {
            let sender = sender.clone();
            let source_file = source_file.clone();
            let sender_plugin = sender_plugin.clone();
            tokio::spawn(async move {
                sender_plugin
                    .send_file(&sender, "target-peer", &source_file)
                    .await
            })
        };

        let context = PluginContext {
            device_id: "sender-peer".to_owned(),
            sender: sender.clone(),
            recipients: vec!["target-peer".to_owned()],
        };

        for _ in 0..150 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let packets = {
                let Ok(mut guard) = recorded.lock() else {
                    continue;
                };
                let current = guard.clone();
                guard.clear();
                current
            };

            for (_to, packet) in packets {
                let _ = receiver_plugin.on_packet(&context, &packet);
                let _ = sender_plugin.on_packet(&context, &packet);
            }

            if send_handle.is_finished() {
                break;
            }
        }

        let send_result = send_handle.await.expect("join");
        assert!(
            send_result.is_ok(),
            "transfer should succeed: {send_result:?}"
        );

        let received_file = recv_dir.join("large_payload.bin");
        assert!(received_file.exists(), "received file must exist");
        let contents = fs::read(&received_file).expect("reads received file");
        assert_eq!(contents.len(), sample_data.len(), "size must match");
        assert_eq!(contents, sample_data, "file content must match exactly");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn shares_text_and_url_directly() {
        let temp_dir = std::env::temp_dir().join(format!("cosync-test-text-{}", now_millis()));
        let receiver_plugin = SharePlugin::new(&temp_dir);
        let mut rx = receiver_plugin.subscribe();

        let (sender, recorded) = PluginSender::recorder();
        let sender_plugin = SharePlugin::new(&temp_dir);

        let context = PluginContext {
            device_id: "sender-peer".to_owned(),
            sender: sender.clone(),
            recipients: vec!["target-peer".to_owned()],
        };

        // Send text
        let id1 = sender_plugin
            .send_text(&sender, "target-peer", "Hello from CoSync text share!")
            .expect("sends text");
        assert!(!id1.is_empty());

        let packets = recorded.lock().expect("lock").clone();
        for (_to, packet) in packets {
            receiver_plugin
                .on_packet(&context, &packet)
                .expect("handles packet");
        }

        let event = rx.try_recv().expect("receives event");
        match event {
            ShareEvent::Received { kind, content, .. } => {
                assert_eq!(kind, "text");
                assert_eq!(content, Some("Hello from CoSync text share!".to_owned()));
            }
            other => panic!("unexpected event: {other:?}"),
        }

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn rejects_tampered_file_checksum_mismatch() {
        let temp_dir = std::env::temp_dir().join(format!("cosync-test-tamper-{}", now_millis()));
        let recv_dir = temp_dir.join("receiver");
        let _ = fs::create_dir_all(&recv_dir);

        let receiver_plugin = SharePlugin::new(&recv_dir);
        let (sender, _) = PluginSender::recorder();

        let context = PluginContext {
            device_id: "sender-peer".to_owned(),
            sender: sender.clone(),
            recipients: vec!["target-peer".to_owned()],
        };

        // 1. Announce with a dummy sha256
        let mut req = Packet::data(SHARE_REQUEST);
        req.body_mut()
            .insert_str("id", "transfer-tamper-1")
            .insert_str("kind", "file")
            .insert_str("name", "tampered.txt")
            .insert_u64("size", 10)
            .insert_bytes("sha256", &[0xAA; 32]);
        receiver_plugin
            .on_packet(&context, &req)
            .expect("request handled");

        // 2. Stream chunk with different bytes
        let mut stream = Packet::with_body(PacketType::Stream, Body::new());
        stream
            .body_mut()
            .insert_str("t", SHARE_STREAM)
            .insert_str("id", "transfer-tamper-1")
            .insert_u64("seq", 0)
            .insert_bytes("data", b"0123456789");
        receiver_plugin
            .on_packet(&context, &stream)
            .expect("stream handled");

        // 3. Done
        let mut done = Packet::data(SHARE_DONE);
        done.body_mut()
            .insert_str("id", "transfer-tamper-1")
            .insert_bool("ok", true);
        receiver_plugin
            .on_packet(&context, &done)
            .expect("done handled");

        // File must NOT exist in recv_dir!
        assert!(
            !recv_dir.join("tampered.txt").exists(),
            "tampered file must be rejected and deleted"
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
