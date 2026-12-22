//! The headless node.
//!
//! This is the daemon without any user interface: it discovers peers on the
//! local network, pairs with them, and keeps the sessions alive. It is what
//! `cosync run` starts.
//!
//! The protocol work lives in `cosync-core`; this file only turns the node's
//! events into text on a terminal.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use cosync_core::device::DeviceType;
use cosync_core::node::{Node, NodeConfig, NodeEvent};
use cosync_core::plugin::clipboard::{ClipboardPlugin, FileClipboard};
use cosync_core::plugin::share::{default_download_dir, ShareEvent, SharePlugin};
use cosync_core::store::{identity_path, load_or_create, trust_store_path};

/// Options for the node.
#[derive(Debug, Clone)]
pub struct Options {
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
    pub use_lan: bool,
    /// A file to use as the clipboard.
    ///
    /// The daemon has no user interface, so it cannot reach the system
    /// clipboard. A file gives it one, and lets two instances on the same
    /// machine have separate clipboards.
    pub clipboard: Option<PathBuf>,
    /// Download directory for received files.
    pub download_dir: Option<PathBuf>,
}

/// Starts the node and runs it until the process is stopped.
pub async fn run(options: Options) -> Result<()> {
    let identity = load_or_create(&identity_path()?)?;
    let trust_path = trust_store_path()?;

    let mut builder = Node::builder(NodeConfig {
        name: options.name.clone(),
        device_type: options.device_type,
        port: options.port,
        accept_first: options.accept_first,
        use_lan: options.use_lan,
    });

    if let Some(path) = &options.clipboard {
        builder = builder.plugin(Box::new(ClipboardPlugin::new(Arc::new(
            FileClipboard::new(path.clone()),
        ))));
    }

    let download_dir = options
        .download_dir
        .clone()
        .unwrap_or_else(default_download_dir);
    let share = SharePlugin::new(&download_dir);
    builder = builder.plugin(Box::new(share.clone()));
    let mut share_rx = share.subscribe();

    let mut node = builder.start().await?;
    let mut events = node
        .take_events()
        .expect("the node always hands out its events");

    // Bind the Unix domain socket for IPC (`cosync send`) with an atomic
    // lockfile guard. Windows has no Unix sockets; the tray app owns the node
    // directly and does not need daemon IPC.
    #[cfg(unix)]
    let (listener, _cleanup) = {
        let run_dir = identity_path()?.parent().unwrap().to_path_buf();
        let lock_path = run_dir.join("cosync.lock");
        let sock_path = run_dir.join("cosync.sock");

        let lock_file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;

        {
            use std::os::unix::io::AsRawFd;
            let ret = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if ret != 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EWOULDBLOCK)
                    || err.raw_os_error() == Some(libc::EAGAIN)
                {
                    anyhow::bail!(
                        "another cosync daemon is already running (locked {})",
                        lock_path.display()
                    );
                }
                return Err(err.into());
            }
        }

        // Only the socket is removed on exit. The lock file stays: unlinking
        // it while the flock is still held lets a daemon that starts in
        // between create a new inode and run next to this one. The flock is
        // released when the file is closed.
        struct DaemonCleanup(PathBuf, #[allow(dead_code)] std::fs::File);
        impl Drop for DaemonCleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        // Declared before the listener, so it is dropped after it (locals
        // drop in reverse order) and the socket file is gone only once
        // nothing listens on it any more.
        let cleanup = DaemonCleanup(sock_path.clone(), lock_file);

        let _ = std::fs::remove_file(&sock_path);
        let listener = tokio::net::UnixListener::bind(&sock_path)?;
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600))?;
        }
        (listener, cleanup)
    };

    println!("cosync node {}", identity.device_id());
    println!("  name      {}", options.name);
    println!("  identity  {}", identity_path()?.display());
    println!("  trust     {}", trust_path.display());
    println!("  downloads {}", download_dir.display());
    if let Some(path) = &options.clipboard {
        println!("  clipboard {}", path.display());
    }
    println!();

    #[cfg(unix)]
    let plugin_sender = node.plugin_sender();
    #[cfg(unix)]
    tokio::spawn(serve_ipc(listener, plugin_sender.clone(), share.clone()));
    let (pairing_tx, mut pairing_rx) = tokio::sync::mpsc::channel::<(String, bool)>(4);
    let mut share_rx_active = true;

    // One reader owns stdin for the whole process. A reader per prompt would
    // race for the typed line (the user could confirm the wrong device) and
    // each BufReader could swallow the lines buffered behind the one it read.
    let mut lines_rx = spawn_stdin_reader();

    // Prompts are answered one at a time, in the order they were queued.
    let (prompt_tx, mut prompt_rx) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
    {
        let pairing_tx = pairing_tx.clone();
        tokio::spawn(async move {
            while let Some((device_id, code)) = prompt_rx.recv().await {
                println!("a device wants to pair: {device_id}");
                println!("the code on both screens must match: {code}");
                print!("type `yes` to accept: ");
                use std::io::Write;
                std::io::stdout().flush().ok();

                let Some(line) = lines_rx.recv().await else {
                    break;
                };
                let accept = line.eq_ignore_ascii_case("yes");
                if pairing_tx.send((device_id, accept)).await.is_err() {
                    break;
                }
            }
        });
    }

    loop {
        tokio::select! {
            share_res = share_rx.recv(), if share_rx_active => {
                match share_res {
                    Ok(share_event) => match share_event {
                        ShareEvent::Received { kind, name, path, content, size, .. } => {
                            if let Some(path) = path {
                                println!("received {kind}: {name} -> {} ({size} bytes)", path.display());
                            } else if let Some(content) = content {
                                println!("received {kind}: {name} ({} bytes)", content.len());
                            }
                        }
                        ShareEvent::Completed { id } => {
                            println!("share transfer {id} completed successfully");
                        }
                        ShareEvent::Failed { id, error } => {
                            eprintln!("share transfer {id} failed: {error}");
                        }
                        _ => {}
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("share stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        tracing::debug!("share stream closed");
                        share_rx_active = false;
                    }
                }
            }

            Some((device_id, accept)) = pairing_rx.recv() => {
                if accept {
                    let _ = node.confirm_pairing(&device_id);
                } else {
                    let _ = node.reject_pairing(&device_id);
                }
            }

            Some(event) = events.recv() => {
                match event {
                    NodeEvent::Notice(notice) => println!("{notice}"),
                    NodeEvent::PeerConnected(peer) => {
                        println!("connected: {} ({})", peer.name, peer.device_type);
                    }
                    NodeEvent::PeerDisconnected { device_id } => {
                        println!("disconnected: {device_id}");
                    }
                    NodeEvent::PairingNeeded { device_id, code } => {
                        if options.accept_first {
                            println!("pairing with {device_id}, code {code} (auto accepted)");
                            let _ = node.confirm_pairing(&device_id);
                        } else {
                            let _ = prompt_tx.send((device_id, code));
                        }
                    }
                    NodeEvent::Paired { device_id } => {
                        println!("paired with {device_id}");
                    }
                    NodeEvent::PairingExpired { device_id } => {
                        println!("the pairing with {device_id} expired");
                    }
                    NodeEvent::DeviceList(devices) => {
                if devices.is_empty() {
                    println!("devices: none yet");
                } else {
                    println!("devices:");
                    for device in devices {
                        let state = if device.connected {
                            "connected"
                        } else if device.paired {
                            "paired, not connected"
                        } else {
                            "unpaired"
                        };
                        println!("  {}  {}  [{}]", device.device_id, device.name, state);
                    }
                }
            }
            NodeEvent::UnhandledPacket {
                        device_id,
                        packet_type,
                    } => {
                        println!("{device_id} sent {packet_type}, which nothing handles");
                    }
                }
            }

            else => break,
        }
    }

    Ok(())
}

/// Serves the one-line `SEND <device> <path>` IPC protocol over the Unix
/// socket. Each connection is handled in its own task.
#[cfg(unix)]
async fn serve_ipc(
    listener: tokio::net::UnixListener,
    sender: cosync_core::plugin::PluginSender,
    share: SharePlugin,
) {
    loop {
        match listener.accept().await {
            Ok((mut stream, _)) => {
                let sender = sender.clone();
                let share_clone = share.clone();
                tokio::spawn(async move {
                    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
                    let (read_half, mut write_half) = stream.split();
                    let mut lines = BufReader::new(read_half).lines();
                    // A client that connects and never sends a line must not
                    // hold this task forever.
                    let line = match tokio::time::timeout(
                        std::time::Duration::from_secs(10),
                        lines.next_line(),
                    )
                    .await
                    {
                        Ok(Ok(Some(line))) => line,
                        _ => return,
                    };
                    let line = line
                        .strip_suffix("\r\n")
                        .or_else(|| line.strip_suffix('\n'))
                        .unwrap_or(&line);
                    let parts: Vec<&str> = line.splitn(3, ' ').collect();
                    if parts.len() == 3 && parts[0] == "SEND" {
                        let target = parts[1];
                        let file_path = PathBuf::from(parts[2]);
                        match share_clone.send_file(&sender, target, &file_path).await {
                            Ok(id) => {
                                let _ = write_half.write_all(format!("OK {id}\n").as_bytes()).await;
                            }
                            Err(e) => {
                                let _ = write_half
                                    .write_all(format!("ERROR {e}\n").as_bytes())
                                    .await;
                            }
                        }
                    } else {
                        let _ = write_half.write_all(b"ERROR invalid command\n").await;
                    }
                });
            }
            Err(e) => {
                tracing::warn!("failed to accept IPC connection: {e}");
            }
        }
    }
}

/// Reads stdin lines on a dedicated thread and forwards them.
///
/// A single `BufReader` lives for the whole process, so no line that was
/// buffered behind another one is lost.
fn spawn_stdin_reader() -> tokio::sync::mpsc::UnboundedReceiver<String> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();

    std::thread::spawn(move || {
        use std::io::BufRead;
        let stdin = std::io::stdin();
        let mut reader = std::io::BufReader::new(stdin);

        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if tx.send(line.trim().to_owned()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    rx
}
