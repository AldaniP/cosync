//! `cosync-windows` - the CoSync tray app for Windows.
//!
//! It lives in the notification area and has no main window. The tray on the
//! main thread and the node on a background thread talk through two channels:
//! one carries user actions to the node, and shared state plus balloon
//! notifications carry status back.
//!
//! Everything protocol related lives in `cosync-core`; this crate adds only
//! the Windows platform glue (clipboard, dialogs, tray and notifications).

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod clipboard;
#[cfg(windows)]
mod dialogs;
#[cfg(windows)]
mod pairing;
#[cfg(windows)]
mod state;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod winutil;

#[cfg(not(windows))]
fn main() {
    eprintln!("cosync-windows is the Windows tray app; build it on Windows");
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    use state::Action;

    init_logging();

    // User actions go from the tray thread to the node thread.
    let (action_tx, action_rx) = tokio::sync::mpsc::unbounded_channel::<Action>();

    // The node runs on its own thread with its own runtime, mirroring how the
    // macOS app keeps AppKit on the main thread.
    let worker = match std::thread::Builder::new()
        .name("cosync-node".to_owned())
        .spawn(move || -> anyhow::Result<()> {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            runtime.block_on(node_main(action_rx))
        }) {
        Ok(handle) => handle,
        Err(error) => {
            tracing::error!("could not start the node thread: {error}");
            return ExitCode::FAILURE;
        }
    };

    let ui_result = tray::run(action_tx);
    // Dropping the action sender ends the node loop so the worker can join.
    tray::shutdown();
    let worker_result = worker.join();

    match (ui_result, worker_result) {
        (Ok(()), Ok(Ok(()))) => ExitCode::SUCCESS,
        (Err(error), _) => {
            tracing::error!("tray error: {error:#}");
            ExitCode::FAILURE
        }
        (_, Err(_)) => {
            tracing::error!("the node thread panicked");
            ExitCode::FAILURE
        }
        (_, Ok(Err(error))) => {
            tracing::error!("node error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// Runs the node and reacts to its events until the tray exits.
#[cfg(windows)]
async fn node_main(
    mut actions: tokio::sync::mpsc::UnboundedReceiver<state::Action>,
) -> anyhow::Result<()> {
    use std::sync::Arc;

    use anyhow::Context;
    use cosync_core::device::DeviceType;
    use cosync_core::node::{DeviceEntry, Node, NodeConfig, NodeEvent};
    use cosync_core::plugin::clipboard::ClipboardPlugin;
    use cosync_core::plugin::notification::{NotificationEvent, NotificationPlugin};
    use cosync_core::plugin::ping::{PingEvent, PingPlugin};
    use cosync_core::plugin::share::{default_download_dir, ShareEvent, SharePlugin};

    let clipboard = Arc::new(clipboard::WinClipboard);

    let mut builder = Node::builder(NodeConfig {
        name: host_name(),
        device_type: DeviceType::Desktop,
        port: 0,
        accept_first: false,
        use_lan: true,
    });
    builder = builder.plugin(Box::new(ClipboardPlugin::new(clipboard.clone())));

    let share = SharePlugin::new(default_download_dir());
    builder = builder.plugin(Box::new(share.clone()));
    let mut share_rx = share.subscribe();

    let notification = NotificationPlugin::new();
    builder = builder.plugin(Box::new(notification.clone()));
    let mut notif_rx = notification.subscribe();

    let ping = PingPlugin::new();
    builder = builder.plugin(Box::new(ping.clone()));
    let mut ping_rx = ping.subscribe();

    let mut node = builder.start().await?;
    let mut events = node
        .take_events()
        .context("the node did not hand out its events")?;

    let mut devices: Vec<DeviceEntry> = Vec::new();
    let mut pending_pairings: Vec<(String, String)> = Vec::new();

    loop {
        tokio::select! {
            maybe_action = actions.recv() => {
                let Some(action) = maybe_action else { break; };
                handle_action(
                    action,
                    &node,
                    &clipboard,
                    &share,
                    &ping,
                    &devices,
                    &mut pending_pairings,
                )
                .await;
                tray::set_devices(devices.clone(), pending_pairings.clone());
            }

            share_event = share_rx.recv() => {
                match share_event {
                    Ok(ShareEvent::Received {
                        kind,
                        name,
                        path,
                        content,
                        ..
                    }) => {
                        tracing::info!("received {kind}: {name}");
                        if let Some(path) = path {
                            tray::notify(
                                &format!("CoSync: Received {name}"),
                                &format!("Saved to {}", path.display()),
                            );
                        } else if let Some(text) = content {
                            use cosync_core::plugin::clipboard::ClipboardAccess;
                            let _ = clipboard.write(&text);
                            tray::notify(
                                &format!("CoSync: Received {kind}"),
                                "Copied to clipboard",
                            );
                        }
                    }
                    Ok(ShareEvent::Failed { id, error }) => {
                        tracing::warn!("share transfer {id} failed: {error}");
                        tray::notify(
                            "CoSync: Transfer Failed",
                            &format!("Transfer {id}: {error}"),
                        );
                    }
                    Ok(ShareEvent::Progress { .. } | ShareEvent::Completed { .. }) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("share event stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                }
            }

            notif_event = notif_rx.recv() => {
                match notif_event {
                    Ok(NotificationEvent::Posted { device_id, notification }) => {
                        let title = format!("{}: {}", notification.app_name, notification.title);
                        let body = match notification.conversation_title.as_deref() {
                            Some(conversation) if !conversation.is_empty() => {
                                format!("[{conversation}] {}", notification.text)
                            }
                            _ => notification.text,
                        };
                        tracing::info!("notification from {device_id}: {title}");
                        tray::notify(&title, &body);
                    }
                    Ok(NotificationEvent::ReplyReceived { device_id, reply }) => {
                        tracing::info!("reply for {} from {device_id}", reply.id);
                    }
                    Ok(NotificationEvent::Dismissed { device_id, id }) => {
                        tracing::debug!("notification {id} dismissed on {device_id}");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("notification event stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                }
            }

            ping_event = ping_rx.recv() => {
                match ping_event {
                    Ok(PingEvent::Received { device_id, message }) => {
                        tracing::info!("ping from {device_id}: {message}");
                        let sender = device_name(&devices, &device_id);
                        tray::notify(&format!("CoSync: ping from {sender}"), &message);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("ping event stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                }
            }

            maybe_event = events.recv() => {
                let Some(event) = maybe_event else { break; };
                match event {
                    NodeEvent::DeviceList(list) => {
                        devices = list;
                    }
                    NodeEvent::PairingNeeded { device_id, code } => {
                        tracing::info!("{device_id} wants to pair, code {code}");
                        pending_pairings.retain(|(id, _)| id != &device_id);
                        pending_pairings.push((device_id.clone(), code.clone()));
                        tray::notify(
                            "CoSync: Pairing Request",
                            &format!(
                                "Device {device_id} wants to pair. Open the CoSync menu to confirm code {code}."
                            ),
                        );
                    }
                    NodeEvent::Paired { device_id } => {
                        tracing::info!("paired with {device_id}");
                        pending_pairings.retain(|(id, _)| id != &device_id);
                        tray::notify("CoSync", "Device paired successfully");
                    }
                    NodeEvent::PairingExpired { device_id }
                    | NodeEvent::PeerDisconnected { device_id } => {
                        pending_pairings.retain(|(id, _)| id != &device_id);
                    }
                    NodeEvent::PeerConnected(peer) => {
                        tracing::info!("connected to {}", peer.name);
                        pending_pairings.retain(|(id, _)| id != &peer.device_id);
                    }
                    NodeEvent::Notice(notice) => tracing::info!("{notice}"),
                    NodeEvent::UnhandledPacket { .. } => {}
                }
                tray::set_devices(devices.clone(), pending_pairings.clone());
            }
        }
    }

    let _ = node.shutdown();
    Ok(())
}

/// Performs one tray action against the running node.
#[cfg(windows)]
async fn handle_action(
    action: state::Action,
    node: &cosync_core::node::Node,
    clipboard: &std::sync::Arc<clipboard::WinClipboard>,
    share: &cosync_core::plugin::share::SharePlugin,
    ping: &cosync_core::plugin::ping::PingPlugin,
    devices: &[cosync_core::node::DeviceEntry],
    pending_pairings: &mut Vec<(String, String)>,
) {
    use state::Action;

    match action {
        Action::SendClipboard(device_id) => {
            use cosync_core::plugin::clipboard::{ClipboardAccess, CLIPBOARD_SET};
            use cosync_core::protocol::Packet;

            match clipboard.read() {
                Some(text) if !text.is_empty() => {
                    let mut packet = Packet::data(CLIPBOARD_SET);
                    packet.body_mut().insert_str("text", &text);
                    if let Err(error) = node.send(&device_id, packet) {
                        tracing::warn!("could not send the clipboard: {error}");
                    }
                }
                _ => tray::notify("CoSync", "The clipboard is empty"),
            }
        }
        Action::SendFile(device_id) => {
            let share = share.clone();
            let sender = node.plugin_sender();
            tokio::spawn(async move {
                let picked =
                    tokio::task::spawn_blocking(|| dialogs::pick_file("Select a file to send"))
                        .await
                        .unwrap_or(None);
                let Some(path) = picked else {
                    return;
                };

                tracing::info!("sending {} to {device_id}...", path.display());
                if let Err(error) = share.send_file(&sender, &device_id, &path).await {
                    tracing::warn!("could not send {}: {error}", path.display());
                    tray::notify("CoSync: Send Failed", &format!("{error}"));
                }
            });
        }
        Action::SendText(device_id) => {
            let share = share.clone();
            let sender = node.plugin_sender();
            tokio::spawn(async move {
                let text = tokio::task::spawn_blocking(|| {
                    dialogs::ask_text("Send Text", "Text to send:", "", false)
                })
                .await
                .unwrap_or(None);
                let Some(text) = text else {
                    return;
                };

                if let Err(error) = share.send_text(&sender, &device_id, &text) {
                    tracing::warn!("could not send text: {error}");
                    tray::notify("CoSync: Send Failed", &format!("{error}"));
                }
            });
        }
        Action::SendUrl(device_id) => {
            let share = share.clone();
            let sender = node.plugin_sender();
            tokio::spawn(async move {
                let url = tokio::task::spawn_blocking(|| {
                    dialogs::ask_text("Send URL", "URL to send:", "https://", false)
                })
                .await
                .unwrap_or(None);
                let Some(url) = url else {
                    return;
                };

                if let Err(error) = share.send_url(&sender, &device_id, &url) {
                    tracing::warn!("could not send URL: {error}");
                    tray::notify("CoSync: Send Failed", &format!("{error}"));
                }
            });
        }
        Action::SendPing(device_id) => {
            let message = format!("Ping from {}", host_name());
            if let Err(error) = ping.ping(&node.plugin_sender(), &device_id, &message) {
                tracing::warn!("could not ping {device_id}: {error}");
            }
        }
        Action::ForgetDevice(device_id) => {
            let name = device_name(devices, &device_id);
            let confirmed = tokio::task::spawn_blocking(move || dialogs::confirm_forget(&name))
                .await
                .unwrap_or(false);
            if confirmed {
                tracing::info!("forgetting {device_id}");
                if let Err(error) = node.forget_device(&device_id) {
                    tracing::warn!("could not forget {device_id}: {error}");
                }
            }
        }
        Action::ConfirmPairing(device_id) => {
            tracing::info!("confirming pairing with {device_id}");
            if let Err(error) = node.confirm_pairing(&device_id) {
                tracing::warn!("could not confirm pairing: {error}");
                tray::notify(
                    "CoSync: Pairing Error",
                    &format!("Could not confirm pairing: {error}"),
                );
            } else {
                pending_pairings.retain(|(id, _)| id != &device_id);
            }
        }
        Action::RejectPairing(device_id) => {
            tracing::info!("rejecting pairing with {device_id}");
            let _ = node.reject_pairing(&device_id);
            pending_pairings.retain(|(id, _)| id != &device_id);
        }
        Action::PairWithCode => {
            tokio::spawn(pairing::pair_with_code(false));
        }
        Action::ShowPairingCode => {
            tokio::spawn(pairing::pair_with_code(true));
        }
    }
}

/// The display name of a device, falling back to its identifier.
#[cfg(windows)]
fn device_name(devices: &[cosync_core::node::DeviceEntry], device_id: &str) -> String {
    if let Some(entry) = devices.iter().find(|entry| entry.device_id == device_id) {
        return entry.name.clone();
    }

    cosync_core::store::trust_store_path()
        .ok()
        .and_then(|path| cosync_core::device::TrustStore::load(&path).ok())
        .and_then(|store| store.get(device_id).map(|peer| peer.name.clone()))
        .unwrap_or_else(|| device_id.to_owned())
}

/// The name of this machine, shown to other devices.
#[cfg(windows)]
pub(crate) fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "CoSync Windows".to_owned())
}

/// Sends the log to `%LOCALAPPDATA%\cosync\CoSync.log`.
///
/// A tray app has no terminal, so the log file is the only way to see what
/// went wrong after the fact. `COSYNC_LOG` selects the level.
#[cfg(windows)]
fn init_logging() {
    use tracing_subscriber::filter::LevelFilter;

    let level = match std::env::var("COSYNC_LOG")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "trace" => LevelFilter::TRACE,
        "debug" => LevelFilter::DEBUG,
        "warn" => LevelFilter::WARN,
        "error" => LevelFilter::ERROR,
        _ => LevelFilter::INFO,
    };

    let dir = cosync_core::store::data_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let _ = cosync_core::store::ensure_dir(&dir);
    let path = dir.join("CoSync.log");

    if let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = tracing_subscriber::fmt()
            .with_writer(std::sync::Mutex::new(file))
            .with_ansi(false)
            .with_target(false)
            .with_max_level(level)
            .try_init();
    } else {
        let _ = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_target(false)
            .with_max_level(level)
            .try_init();
    }
}
