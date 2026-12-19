//! `cosync-macos` - the CoSync menu bar app.
//!
//! The app lives in the system menu bar. It has no window and no Dock icon:
//! it is a background service that shows its state in a small icon and offers
//! the devices that are reachable.
//!
//! AppKit may only be used from the main thread, so the main thread runs the
//! AppKit event loop and a background thread runs the node. They talk through
//! two channels: one for the menu actions, one for the state the menu shows.

#[cfg(target_os = "macos")]
mod clipboard;
#[cfg(target_os = "macos")]
mod inject;

/// Playback commands for the system media session.
#[cfg(target_os = "macos")]
mod mediaremote;
#[cfg(target_os = "macos")]
mod menu;
#[cfg(target_os = "macos")]
mod updater;

#[cfg(target_os = "macos")]
use std::sync::Arc;

#[cfg(target_os = "macos")]
use anyhow::Result;
#[cfg(target_os = "macos")]
use cosync_core::device::DeviceType;
#[cfg(target_os = "macos")]
use cosync_core::device::{TrustStore, TrustedPeer};
#[cfg(target_os = "macos")]
use cosync_core::node::{Node, NodeConfig, NodeEvent};
#[cfg(target_os = "macos")]
use cosync_core::plugin::clipboard::{ClipboardAccess, ClipboardPlugin, CLIPBOARD_SET};
#[cfg(target_os = "macos")]
use cosync_core::protocol::Packet;
#[cfg(target_os = "macos")]
use cosync_core::store::{identity_path, load_or_create, trust_store_path};
#[cfg(target_os = "macos")]
use cosync_core::transport::wan::broker::DEFAULT_BROKERS;
#[cfg(target_os = "macos")]
use objc2_foundation::MainThreadMarker;

#[cfg(target_os = "macos")]
use clipboard::MacClipboard;
#[cfg(target_os = "macos")]
use menu::{Action, MenuState};

#[cfg(target_os = "macos")]
fn main() -> Result<()> {
    init_logging();

    let mtm = MainThreadMarker::new().expect("the app runs on the main thread");

    // Where the menu clicks go.
    let (action_tx, action_rx) = tokio::sync::mpsc::unbounded_channel::<Action>();
    menu::set_action_sender(action_tx);

    // The node runs on its own thread with its own runtime.
    let worker = std::thread::Builder::new()
        .name("cosync-node".to_owned())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("a runtime");
            runtime.block_on(node_main(action_rx))
        })?;

    // The menu bar.
    menu::set_accessory_policy(mtm);
    let _item = menu::install(mtm);

    // The AppKit event loop takes over the main thread.
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    app.run();

    worker
        .join()
        .map_err(|_| anyhow::anyhow!("the node thread panicked"))??;
    Ok(())
}

/// Runs the node and keeps the menu up to date.
#[cfg(target_os = "macos")]
async fn node_main(mut actions: tokio::sync::mpsc::UnboundedReceiver<Action>) -> Result<()> {
    let name = host_name();

    let clipboard = Arc::new(MacClipboard::general());
    let plugin_clipboard = Arc::clone(&clipboard);

    let mut builder = Node::builder(NodeConfig {
        name,
        device_type: DeviceType::Desktop,
        port: 0,
        accept_first: false,
        use_lan: true,
    });
    builder = builder.plugin(Box::new(ClipboardPlugin::new(plugin_clipboard)));

    let download_dir = cosync_core::plugin::share::default_download_dir();
    let share = cosync_core::plugin::share::SharePlugin::new(&download_dir);
    builder = builder.plugin(Box::new(share.clone()));
    let mut share_rx = share.subscribe();

    let notification = cosync_core::plugin::notification::NotificationPlugin::new();
    builder = builder.plugin(Box::new(notification.clone()));
    let mut notif_rx = notification.subscribe();

    let findmyphone = cosync_core::plugin::findmyphone::FindMyPhonePlugin::new();
    builder = builder.plugin(Box::new(findmyphone.clone()));
    let mut ring_rx = findmyphone.subscribe();

    let battery = cosync_core::plugin::battery::BatteryPlugin::new();
    builder = builder.plugin(Box::new(battery.clone()));
    let mut battery_rx = battery.subscribe();

    let ping = cosync_core::plugin::ping::PingPlugin::new();
    builder = builder.plugin(Box::new(ping.clone()));
    let mut ping_rx = ping.subscribe();

    let lock = cosync_core::plugin::lock::LockPlugin::new();
    builder = builder.plugin(Box::new(lock.clone()));
    let mut lock_rx = lock.subscribe();

    let media = cosync_core::plugin::media::MediaPlugin::new();
    builder = builder.plugin(Box::new(media.clone()));
    let mut media_rx = media.subscribe();

    let remoteinput = cosync_core::plugin::remoteinput::RemoteInputPlugin::new();
    builder = builder.plugin(Box::new(remoteinput.clone()));
    let mut input_rx = remoteinput.subscribe();

    // What each device is playing, as the menu shows it.
    let mut media_labels: Vec<(String, String)> = Vec::new();

    // What this Mac is playing, reported to the phones.
    let mut mac_media: Option<cosync_core::plugin::media::NowPlaying> = None;
    let mut mac_media_tick = tokio::time::interval(std::time::Duration::from_secs(5));

    // The last battery each device reported, as the menu shows it.
    let mut batteries: Vec<(String, String)> = Vec::new();

    let mut node = builder.start().await?;
    let mut events = node.take_events().expect("the node hands out its events");

    // Check for updates shortly after startup (silent)
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        let _ = tokio::task::spawn_blocking(|| {
            check_and_handle_updates(false);
        })
        .await;
    });

    let mut devices: Vec<cosync_core::node::DeviceEntry> = Vec::new();
    let mut pending_pairings: Vec<(String, String)> = Vec::new();
    let mut share_rx_active = true;
    let mut ring_rx_active = true;
    let mut battery_rx_active = true;
    let mut ping_rx_active = true;
    let mut lock_rx_active = true;
    let mut media_rx_active = true;
    let mut input_rx_active = true;
    let mut asked_for_accessibility = false;
    let mut notif_rx_active = true;

    loop {
        tokio::select! {
            _ = mac_media_tick.tick() => {
                // Reading the player runs osascript, which must not block the
                // runtime, so it happens on a blocking thread.
                let played = tokio::task::spawn_blocking(read_mac_media).await.unwrap_or(None);

                if played != mac_media {
                    tracing::info!("local media changed: {played:?}");
                    mac_media = played.clone();

                    // A player that stopped is reported too, as an empty
                    // state, so the peer does not keep showing a stale track.
                    let now_playing = played.unwrap_or_default();
                    let sender = node.plugin_sender();
                    for peer in node.peers() {
                        if let Err(error) = media.send_info(&sender, &peer.device_id, &now_playing) {
                            tracing::warn!("could not report the media: {error}");
                        }
                    }
                }
            }

            share_res = share_rx.recv(), if share_rx_active => {
                match share_res {
                    Ok(share_event) => match share_event {
                        cosync_core::plugin::share::ShareEvent::Received {
                            kind,
                            name,
                            path,
                            content,
                            ..
                        } => {
                            tracing::info!("received {kind}: {name}");
                            if let Some(path) = path {
                                let path_str = path.display().to_string();
                                show_notification(
                                    &format!("CoSync: Received {name}"),
                                    &format!("Saved to {path_str}"),
                                );
                            } else if let Some(text) = content {
                                let _ = clipboard.write(&text);
                                show_notification(
                                    &format!("CoSync: Received {kind}"),
                                    "Copied to clipboard",
                                );
                            }
                        }
                        cosync_core::plugin::share::ShareEvent::Completed { id } => {
                            tracing::info!("share transfer {id} completed successfully");
                            show_notification(
                                "CoSync: Transfer Complete",
                                &format!("Transfer {id} completed successfully"),
                            );
                        }
                        cosync_core::plugin::share::ShareEvent::Failed { id, error } => {
                            tracing::warn!("share transfer {id} failed: {error}");
                            show_notification("CoSync: Transfer Failed", &format!("Transfer {id}: {error}"));
                        }
                        _ => {}
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("share event stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        tracing::debug!("share event stream closed");
                        share_rx_active = false;
                    }
                }
            }
            notif_res = notif_rx.recv(), if notif_rx_active => {
                match notif_res {
                    Ok(notif_event) => match notif_event {
                        cosync_core::plugin::notification::NotificationEvent::Posted {
                            device_id,
                            notification: notif,
                        } => {
                            tracing::info!(
                                "notification received from peer={device_id} app={}",
                                notif.app_name
                            );
                            let title = format!("{}: {}", notif.app_name, notif.title);
                            let subtitle = notif.conversation_title.as_deref().unwrap_or("");
                            let full_body = if subtitle.is_empty() {
                                notif.text
                            } else {
                                format!("[{subtitle}] {}", notif.text)
                            };
                            show_notification(&title, &full_body);
                        }
                        cosync_core::plugin::notification::NotificationEvent::ReplyReceived {
                            device_id,
                            reply,
                        } => {
                            tracing::info!(
                                "reply received for notification_id={} from peer={device_id}",
                                reply.id
                            );
                        }
                        cosync_core::plugin::notification::NotificationEvent::Dismissed {
                            device_id,
                            id,
                        } => {
                            tracing::debug!("notification {id} dismissed on {device_id}");
                        }
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("notification stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        tracing::debug!("notification stream closed");
                        notif_rx_active = false;
                    }
                }
            }
            input = input_rx.recv(), if input_rx_active => {
                match input {
                    Ok(cosync_core::plugin::remoteinput::RemoteInputEvent::Input {
                        device_id,
                        event,
                    }) => {
                        tracing::debug!("input from {device_id}: {event:?}");

                        // Posting events needs the Accessibility permission,
                        // and macOS ignores them silently without it.
                        if !inject::is_trusted() {
                            if !asked_for_accessibility {
                                asked_for_accessibility = true;
                                tracing::warn!(
                                    "input from {device_id} needs the Accessibility permission"
                                );
                                inject::request_permission();
                            }
                            continue;
                        }

                        use cosync_core::plugin::remoteinput::InputEvent;
                        match event {
                            InputEvent::Move { dx, dy } => inject::move_pointer(dx, dy),
                            InputEvent::Click { button } => inject::click(button),
                            InputEvent::Scroll { dx, dy } => inject::scroll(dx, dy),
                            InputEvent::Key { text, .. } => {
                                if let Some(text) = text {
                                    inject::type_text(&text);
                                }
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("input event stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        input_rx_active = false;
                    }
                }
            }

            media = media_rx.recv(), if media_rx_active => {
                match media {
                    Ok(cosync_core::plugin::media::MediaEvent::Info { device_id, now_playing }) => {
                        let label = if now_playing.artist.is_empty() {
                            now_playing.title.clone()
                        } else {
                            format!("{} - {}", now_playing.artist, now_playing.title)
                        };
                        let label = if now_playing.playing { label } else { format!("(paused) {label}") };

                        tracing::info!("now playing on {device_id}: {label}");
                        media_labels.retain(|(id, _)| id != &device_id);
                        media_labels.push((device_id, label));

                        menu::publish(MenuState {
                            devices: devices.clone(),
                            batteries: batteries.clone(),
                            media: media_labels.clone(),
                            pending_pairings: pending_pairings.clone(),
                            status: String::new(),
                        });
                    }
                    Ok(cosync_core::plugin::media::MediaEvent::Command { device_id, command }) => {
                        tracing::info!("{device_id} asked for {command:?}");
                        // osascript can block (an Automation prompt, a slow
                        // player), so it runs off the runtime workers.
                        tokio::task::spawn_blocking(move || run_media_command(command))
                            .await
                            .ok();
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("media event stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        media_rx_active = false;
                    }
                }
            }

            lock = lock_rx.recv(), if lock_rx_active => {
                match lock {
                    Ok(cosync_core::plugin::lock::LockEvent::Requested { device_id, lock }) => {
                        tracing::info!("{device_id} asked to {} the screen", if lock { "lock" } else { "unlock" });
                        show_notification(
                            "CoSync: lock request",
                            if lock { "A device asked to lock this screen" } else { "A device asked to unlock" },
                        );
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("lock event stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        lock_rx_active = false;
                    }
                }
            }

            battery = battery_rx.recv(), if battery_rx_active => {
                match battery {
                    Ok(cosync_core::plugin::battery::BatteryEvent::Status { device_id, status }) => {
                        tracing::info!("battery of {device_id}: {}", status.label());

                        batteries.retain(|(id, _)| id != &device_id);
                        batteries.push((device_id, status.label()));

                        menu::publish(MenuState {
                            devices: devices.clone(),
                            batteries: batteries.clone(),
                            media: media_labels.clone(),
                            pending_pairings: pending_pairings.clone(),
                            status: String::new(),
                        });
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("battery event stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        battery_rx_active = false;
                    }
                }
            }

            ping = ping_rx.recv(), if ping_rx_active => {
                match ping {
                    Ok(cosync_core::plugin::ping::PingEvent::Received { device_id, message }) => {
                        tracing::info!("ping from {device_id}: {message}");
                        let sender = device_name(&device_id).unwrap_or_else(|| device_id.clone());
                        show_notification(&format!("CoSync: ping from {sender}"), &message);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("ping event stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        ping_rx_active = false;
                    }
                }
            }

            ring = ring_rx.recv(), if ring_rx_active => {
                match ring {
                    Ok(cosync_core::plugin::findmyphone::FindMyPhoneEvent::Ring { device_id }) => {
                        tracing::info!("ring requested by {device_id}");
                        show_notification("CoSync", "A device asked us to ring");
                    }
                    Ok(cosync_core::plugin::findmyphone::FindMyPhoneEvent::Stop { device_id }) => {
                        tracing::info!("stop requested by {device_id}");
                        // The ring is over, so the "Stop Ringing" item goes.
                        menu::set_ringing(None);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("ring event stream lagged by {missed} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        ring_rx_active = false;
                    }
                }
            }

            Some(event) = events.recv() => {
                match event {
                    NodeEvent::PeerConnected(peer) => {
                        tracing::info!("connected to {}", peer.name);
                        pending_pairings.retain(|(id, _)| id != &peer.device_id);
                    }
                    NodeEvent::PeerDisconnected { device_id } => {
                        pending_pairings.retain(|(id, _)| id != &device_id);
                    }
                    NodeEvent::PairingExpired { device_id } => {
                        // The prompt is gone on the node, so it goes here too.
                        pending_pairings.retain(|(id, _)| id != &device_id);
                    }
                    NodeEvent::DeviceList(list) => {
                        devices = list;
                    }
                    NodeEvent::PairingNeeded { device_id, code } => {
                        tracing::info!("{device_id} wants to pair, code {code}");
                        show_notification(
                            "CoSync: Pairing Request",
                            &format!("Code: {code} - Verify code matches other device before confirming"),
                        );
                        pending_pairings.retain(|(id, _)| id != &device_id);
                        pending_pairings.push((device_id, code));
                    }
                    NodeEvent::Paired { device_id } => {
                        tracing::info!("paired with {device_id}");
                        pending_pairings.retain(|(id, _)| id != &device_id);
                        show_notification("CoSync", "Device paired successfully");
                    }
                    NodeEvent::Notice(notice) => tracing::info!("{notice}"),
                    NodeEvent::UnhandledPacket { .. } => {}
                }

                menu::publish(MenuState {
                    devices: devices.clone(),
                    batteries: batteries.clone(),
                    media: media_labels.clone(),
                    pending_pairings: pending_pairings.clone(),
                    status: String::new(),
                });
            }

            Some(action) = actions.recv() => {
                match action {
                    Action::CopyTo(device_id) => {
                        if let Some(text) = clipboard.read() {
                            let mut packet = Packet::data(CLIPBOARD_SET);
                            packet.body_mut().insert_str("text", &text);
                            if let Err(error) = node.send(&device_id, packet) {
                                tracing::warn!("could not send the clipboard: {error}");
                            }
                        }
                    }
                    Action::SendFileTo(device_id) => {
                        let share = share.clone();
                        let plugin_sender = node.plugin_sender();
                        tokio::task::spawn_blocking(move || {
                            if let Some(path) = pick_file() {
                                tokio::spawn(async move {
                                    tracing::info!("sending {} to {device_id}...", path.display());
                                    if let Err(e) = share.send_file(&plugin_sender, &device_id, &path).await {
                                        tracing::warn!("could not send {}: {e}", path.display());
                                    }
                                });
                            }
                        });
                    }
                    Action::ConfirmPairing(device_id) => {
                        tracing::info!("confirming pairing with {device_id}");
                        if let Err(error) = node.confirm_pairing(&device_id) {
                            tracing::warn!("could not confirm pairing: {error}");
                            show_notification(
                                "CoSync: Pairing Error",
                                &format!("Could not confirm pairing: {error}"),
                            );
                        } else {
                            pending_pairings.retain(|(id, _)| id != &device_id);
                            menu::publish(MenuState {
                                devices: devices.clone(),
                                batteries: batteries.clone(),
                                media: media_labels.clone(),
                                pending_pairings: pending_pairings.clone(),
                                status: String::new(),
                            });
                        }
                    }
                    Action::RejectPairing(device_id) => {
                        tracing::info!("rejecting pairing with {device_id}");
                        let _ = node.reject_pairing(&device_id);
                        pending_pairings.retain(|(id, _)| id != &device_id);
                        menu::publish(MenuState {
                            devices: devices.clone(),
                            batteries: batteries.clone(),
                            media: media_labels.clone(),
                            pending_pairings: pending_pairings.clone(),
                            status: String::new(),
                        });
                    }
                    Action::RingDevice(device_id) => {
                        tracing::info!("ringing {device_id}");
                        if let Err(error) = findmyphone.ring(&node.plugin_sender(), &device_id) {
                            tracing::warn!("could not ring {device_id}: {error}");
                        } else {
                            menu::set_ringing(Some(device_id));
                        }
                    }
                    Action::StopRinging => {
                        if let Some(device_id) = menu::ringing() {
                            tracing::info!("stopping the ring on {device_id}");
                            if let Err(error) =
                                findmyphone.stop(&node.plugin_sender(), &device_id)
                            {
                                tracing::warn!("could not stop the ring: {error}");
                            }
                        }
                        menu::set_ringing(None);
                    }
                    Action::SendNotification(device_id) => {
                        let notification = notification.clone();
                        let plugin_sender = node.plugin_sender();

                        tokio::task::spawn_blocking(move || {
                            let Some(text) = ask_for_text("Text of the notification:") else {
                                return;
                            };

                            let payload = cosync_core::plugin::notification::NotificationPayload {
                                id: format!("mac-{}", now_millis()),
                                package_name: "com.cosync.macos".to_owned(),
                                app_name: "Mac".to_owned(),
                                title: "CoSync".to_owned(),
                                text,
                                timestamp: now_millis(),
                                can_reply: false,
                                conversation_title: None,
                            };

                            match notification.post_notification(
                                &plugin_sender,
                                Some(&device_id),
                                &[],
                                payload,
                            ) {
                                Ok(()) => tracing::info!("notification sent to {device_id}"),
                                Err(error) => {
                                    tracing::warn!("could not send the notification: {error}")
                                }
                            }
                        });
                    }
                    Action::LockDevice(device_id) => {
                        tracing::info!("asking {device_id} to lock");
                        if let Err(error) = lock.request(&node.plugin_sender(), &device_id, true) {
                            tracing::warn!("could not ask {device_id} to lock: {error}");
                        }
                    }
                    Action::MediaCommand { device_id, command } => {
                        use cosync_core::plugin::media::MediaCommand;

                        let command = match command {
                            "next" => MediaCommand::Next,
                            "previous" => MediaCommand::Previous,
                            "stop" => MediaCommand::Stop,
                            _ => MediaCommand::Play,
                        };

                        tracing::info!("sending {command:?} to {device_id}");
                        if let Err(error) =
                            media.send_command(&node.plugin_sender(), &device_id, command)
                        {
                            tracing::warn!("could not send the media command: {error}");
                        }
                    }
                    Action::PingDevice(device_id) => {
                        tracing::info!("pinging {device_id}");
                        let message = format!("Ping from {}", host_name());
                        if let Err(error) = ping.ping(&node.plugin_sender(), &device_id, &message) {
                            tracing::warn!("could not ping {device_id}: {error}");
                        }
                    }
                    Action::ForgetDevice(device_id) => {
                        tracing::info!("forgetting {device_id}");
                        if let Err(error) = node.forget_device(&device_id) {
                            tracing::warn!("could not forget {device_id}: {error}");
                        }
                    }
                    Action::PairWithCode => {
                        tokio::spawn(async move {
                            if let Err(error) = pair_with_code(false).await {
                                show_notification("CoSync Pairing", &format!("{error}"));
                            }
                        });
                    }
                    Action::ShowPairingCode => {
                        tokio::spawn(async move {
                            if let Err(error) = pair_with_code(true).await {
                                show_notification("CoSync Pairing", &format!("{error}"));
                            }
                        });
                    }
                    Action::CheckForUpdates => {
                        tokio::task::spawn_blocking(move || {
                            check_and_handle_updates(true);
                        });
                    }
                    Action::Quit => {
                        cancel_picker();
                        menu::request_quit();
                        return Ok(());
                    }
                }
            }
        }
    }
}

/// Pairs with another device using a code the user types.
///
/// The other device shows the code; nothing needs to be on the same network.
#[cfg(target_os = "macos")]
async fn pair_with_code(show_code: bool) -> Result<()> {
    let outcome = pair_with_code_inner(show_code).await;

    // The status line must not keep showing a code that is no longer valid:
    // it is cleared on every exit, success or not.
    let mut state = menu::current();
    state.status = String::new();
    menu::publish(state);

    outcome
}

/// The pairing itself; the caller clears the status line afterwards.
#[cfg(target_os = "macos")]
async fn pair_with_code_inner(show_code: bool) -> Result<()> {
    use std::time::Duration;

    let typed = if show_code {
        // The code is shown, not typed: the other device enters it. A modal
        // dialog would block the pairing itself, so the code goes to a
        // notification and to the menu, and the pairing starts right away.
        let code = cosync_core::pairing::generate_code()?;
        let grouped = cosync_core::pairing::group(&code);

        show_notification(
            "CoSync Pairing",
            &format!("Type this code on the other device: {grouped}"),
        );

        let mut state = menu::current();
        state.status = format!("Pairing code {grouped}");
        menu::publish(state);

        code
    } else {
        tokio::task::spawn_blocking(ask_for_code)
            .await?
            .ok_or_else(|| anyhow::anyhow!("cancelled"))?
    };

    let identity = load_or_create(&identity_path()?)?;
    let trust_path = trust_store_path()?;

    let name = host_name();
    let request = cosync_core::pairing::PairingRequest {
        code: &typed,
        name: &name,
        device_type: DeviceType::Desktop,
        capabilities_in: Vec::new(),
        capabilities_out: Vec::new(),
        brokers: &DEFAULT_BROKERS,
        timeout: Duration::from_secs(120),
    };

    let peer = cosync_core::pairing::run_pairing(&identity, request, |peer, sas| async move {
        tokio::task::spawn_blocking(move || confirm_pairing(&peer.name, &sas))
            .await
            .unwrap_or(false)
    })
    .await?;

    // Locked: the node may be writing the same file right now.
    TrustStore::update(&trust_path, |trust| {
        trust.pin(TrustedPeer {
            device_id: peer.device_id.clone(),
            signing_public: peer.signing_public,
            agreement_public: peer.agreement_public,
            name: peer.name.clone(),
            device_type: peer.device_type,
            paired_at: now_seconds(),
        });
    })?;

    // The node reads the trust store again every few seconds, so the new
    // device is picked up without a restart.
    show_notification("CoSync", &format!("Paired with {}", peer.name));

    Ok(())
}

/// Asks the user for the pairing code.
#[cfg(target_os = "macos")]
fn ask_for_code() -> Option<String> {
    let script = r#"display dialog "Enter the pairing code shown on the other device:" default answer "" with title "CoSync Pairing" buttons {"Cancel", "Continue"} default button "Continue""#;
    let output = std::process::Command::new("osascript")
        .arg("-e")
        .arg(script)
        .output()
        .ok()?;

    let text = String::from_utf8_lossy(&output.stdout);
    let code = text.split("text returned:").nth(1)?.trim().to_owned();
    if code.is_empty() {
        None
    } else {
        Some(code)
    }
}

/// Asks the user whether the six digit code matches.
#[cfg(target_os = "macos")]
fn confirm_pairing(name: &str, code: &str) -> bool {
    // The name and the code are passed as arguments, never pasted into the
    // script, so nothing from the network can become AppleScript code.
    let script = r#"on run argv
display dialog "Pair with " & (item 2 of argv) & "?" & linefeed & linefeed & "The code on both screens must match: " & (item 1 of argv) buttons {"Cancel", "Pair"} default button "Pair" with title "CoSync Pairing"
end run"#;

    let output = std::process::Command::new("osascript")
        .arg("-e")
        .arg(script)
        .arg("--")
        .arg(code)
        .arg(name)
        .output();

    match output {
        Ok(output) => String::from_utf8_lossy(&output.stdout).contains("button returned:Pair"),
        Err(_) => false,
    }
}

/// Seconds since the Unix epoch.
#[cfg(target_os = "macos")]
fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Sends the log to a file.
///
/// A menu bar app has no terminal, so without this nothing that goes wrong
/// in the field could be read afterwards. The file is
/// `~/Library/Logs/CoSync.log`, and `COSYNC_LOG` selects the level.
#[cfg(target_os = "macos")]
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

    let path = std::env::var("HOME")
        .map(|home| std::path::PathBuf::from(home).join("Library/Logs/CoSync.log"))
        .unwrap_or_else(|_| std::path::PathBuf::from("CoSync.log"));

    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };

    let _ = tracing_subscriber::fmt()
        .with_writer(std::sync::Mutex::new(file))
        .with_ansi(false)
        .with_target(false)
        .with_max_level(level)
        .try_init();
}

/// Asks for a line of text.
#[cfg(target_os = "macos")]
fn ask_for_text(prompt: &str) -> Option<String> {
    // The prompt is ours, never a value from the network.
    let script = format!(
        r#"display dialog "{prompt}" default answer "" with title "CoSync" buttons {{"Cancel", "Send"}} default button "Send""#
    );

    let output = std::process::Command::new("osascript")
        .arg("-e")
        .arg(script)
        .output()
        .ok()?;

    let text = String::from_utf8_lossy(&output.stdout);
    let value = text.split("text returned:").nth(1)?.trim().to_owned();

    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

/// Milliseconds since the Unix epoch.
#[cfg(target_os = "macos")]
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Runs an AppleScript and returns its output.
#[cfg(target_os = "macos")]
fn run_applescript(script: &str) -> Option<String> {
    let output = std::process::Command::new("osascript")
        .arg("-e")
        .arg(script)
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Makes sure events can be posted, asking for the permission once.
///
/// Without the Accessibility permission `CGEventPost` silently drops the
/// event, so the user would see nothing happen.
#[cfg(target_os = "macos")]
fn ensure_accessibility() -> bool {
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    if inject::is_trusted() {
        return true;
    }

    tracing::warn!("media control needs the Accessibility permission");
    if !ASKED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        inject::request_permission();
    }

    false
}

/// Runs a media command on whichever player is active.
#[cfg(target_os = "macos")]
fn run_media_command(command: cosync_core::plugin::media::MediaCommand) {
    use cosync_core::plugin::media::MediaCommand;

    // The command goes to the system media session, so it reaches Music,
    // Spotify, VLC and a YouTube tab in a browser alike, and needs no
    // Accessibility permission. An AppleScript command only ever reached the
    // app it named, which is why a browser player ignored it.
    let remote = match command {
        MediaCommand::Play | MediaCommand::Pause => mediaremote::TOGGLE_PLAY_PAUSE,
        MediaCommand::Next => mediaremote::NEXT_TRACK,
        MediaCommand::Previous => mediaremote::PREVIOUS_TRACK,
        MediaCommand::Stop => mediaremote::STOP,
    };

    if mediaremote::send(remote) {
        return;
    }

    // Fallback: a synthetic media key, which needs Accessibility.
    if !ensure_accessibility() {
        return;
    }

    let key = match command {
        MediaCommand::Play | MediaCommand::Pause | MediaCommand::Stop => inject::NX_KEYTYPE_PLAY,
        MediaCommand::Next => inject::NX_KEYTYPE_NEXT,
        MediaCommand::Previous => inject::NX_KEYTYPE_PREVIOUS,
    };

    inject::media_key(key);
}

/// What the Mac is playing, if anything.
///
/// Music and Spotify are asked first, but a paused app must not hide a
/// playing browser tab, and an app that errors (Music running without a
/// track does) must not abort the browser scan.
#[cfg(target_os = "macos")]
fn read_mac_media() -> Option<cosync_core::plugin::media::NowPlaying> {
    let app_media = read_music_or_spotify();

    if app_media.as_ref().is_some_and(|now| now.playing) {
        return app_media;
    }

    if let Some(browser_media) = read_browser_media() {
        return Some(browser_media);
    }

    app_media
}

/// What Music or Spotify plays, if one of them runs.
#[cfg(target_os = "macos")]
fn read_music_or_spotify() -> Option<cosync_core::plugin::media::NowPlaying> {
    let script = r#"set out to ""
if application "Music" is running then
    tell application "Music"
        if player state is not stopped then
            set out to (name of current track) & "|" & (artist of current track) & "|" & (album of current track) & "|" & ((player state is playing) as text)
        end if
    end tell
else if application "Spotify" is running then
    tell application "Spotify"
        if player state is not stopped then
            set out to (name of current track) & "|" & (artist of current track) & "|" & (album of current track) & "|" & ((player state is playing) as text)
        end if
    end tell
end if
return out"#;

    let output = run_applescript(script)?;
    if output.is_empty() {
        return None;
    }

    let mut parts = output.split('|');
    Some(cosync_core::plugin::media::NowPlaying {
        title: parts.next().unwrap_or_default().to_owned(),
        artist: parts.next().unwrap_or_default().to_owned(),
        album: parts.next().unwrap_or_default().to_owned(),
        playing: parts.next().unwrap_or_default() == "true",
        position_ms: 0,
        duration_ms: 0,
    })
}

/// The browsers that can be asked for their tabs, and the property that
/// holds a tab's title (Safari calls it `name`).
#[cfg(target_os = "macos")]
const SCRIPTABLE_BROWSERS: [(&str, &str); 5] = [
    ("Google Chrome", "title"),
    ("Brave Browser", "title"),
    ("Microsoft Edge", "title"),
    ("Vivaldi", "title"),
    ("Safari", "name"),
];

/// What a browser tab is playing, if one of them plays YouTube.
///
/// Music and Spotify answer through their own scripting, but a YouTube tab
/// has no API to ask: the tab list is scanned for a player URL and the tab
/// title is the track. It covers YouTube Music, normal videos and Shorts.
#[cfg(target_os = "macos")]
fn read_browser_media() -> Option<cosync_core::plugin::media::NowPlaying> {
    for (app, title_property) in SCRIPTABLE_BROWSERS {
        let script = format!(
            r#"if application "{app}" is running then
    with timeout of 3 seconds
        tell application "{app}"
            repeat with w in windows
                repeat with t in tabs of w
                    set u to URL of t
                    if u contains "youtube.com/watch" or u contains "music.youtube.com" or u contains "youtube.com/shorts" then
                        return ({title_property} of t) & "|" & u
                    end if
                end repeat
            end repeat
        end tell
    end timeout
end if
return """#
        );

        let Some(output) = run_applescript(&script) else {
            continue;
        };
        if output.is_empty() {
            continue;
        }

        let Some((title, url)) = output.rsplit_once('|') else {
            continue;
        };
        let title = clean_media_title(title);
        if title.is_empty() {
            continue;
        }

        // The tab title carries no artist, so the source is the artist half.
        let artist = if url.contains("music.youtube.com") {
            "YouTube Music"
        } else {
            "YouTube"
        };

        return Some(cosync_core::plugin::media::NowPlaying {
            title,
            artist: artist.to_owned(),
            album: String::new(),
            // A tab that is open but paused still looks like this; the
            // play/pause button on the other device is a toggle anyway.
            playing: true,
            position_ms: 0,
            duration_ms: 0,
        });
    }

    None
}

/// Strips the site name from a browser tab title.
#[cfg(target_os = "macos")]
fn clean_media_title(title: &str) -> String {
    let title = title.trim();
    for suffix in [
        " - YouTube Music",
        " | YouTube Music",
        " - YouTube",
        " | YouTube",
    ] {
        if let Some(stripped) = title.strip_suffix(suffix) {
            return stripped.trim().to_owned();
        }
    }
    title.to_owned()
}

/// The name of a device, if it is known.
#[cfg(target_os = "macos")]
fn device_name(device_id: &str) -> Option<String> {
    let trust = cosync_core::device::TrustStore::load(&trust_store_path().ok()?).ok()?;
    trust.get(device_id).map(|peer| peer.name.clone())
}

/// The name of this machine.
#[cfg(target_os = "macos")]
fn host_name() -> String {
    // `HOSTNAME` is a shell variable and is usually not exported, and a GUI
    // app started from Finder has almost no environment at all, so the name
    // comes from the system first.
    let mut buffer = [0u8; 256];
    // SAFETY: the buffer is valid for the length that is passed.
    let result = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
    if result == 0 {
        let end = buffer
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(buffer.len());
        if let Ok(name) = std::str::from_utf8(&buffer[..end]) {
            let name = name.trim_end_matches(".local");
            if !name.is_empty() {
                return name.to_owned();
            }
        }
    }

    std::env::var("HOSTNAME")
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Mac".to_owned())
}

/// Displays a system notification using osascript with argv parameter passing to prevent injection.
/// Rate-limits child processes to prevent exhaustion during notification bursts.
#[cfg(target_os = "macos")]
static NOTIF_SEMAPHORE: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> =
    std::sync::OnceLock::new();

/// Whether the notification authorization prompt was already shown.
#[cfg(target_os = "macos")]
static NOTIF_AUTH_REQUESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "macos")]
fn show_notification(title: &str, message: &str) {
    // `UNUserNotificationCenter` requires a bundle identifier. A process
    // that runs outside an `.app` bundle (a plain `cargo run` binary) makes
    // it raise an Objective-C exception that Rust cannot catch, so the
    // process would abort. The bundle is checked first and the fallback is
    // used when it is missing.
    if !runs_in_app_bundle() {
        show_notification_osascript(title, message);
        return;
    }

    use objc2_foundation::NSString;
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
        UNNotificationSound, UNUserNotificationCenter,
    };

    // A burst of incoming events should not flood the user, so only a few
    // notifications are allowed to be in flight.
    let sem = NOTIF_SEMAPHORE.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(4)));
    let Ok(permit) = Arc::clone(sem).try_acquire_owned() else {
        tracing::debug!("skipping notification display due to high burst rate");
        return;
    };

    // It goes through UNUserNotificationCenter rather than osascript, so it
    // appears as CoSync with the app's own icon instead of as Script Editor.
    let center = UNUserNotificationCenter::currentNotificationCenter();

    // The system prompt is shown once. Asking again for every notification
    // races with delivery: a notification queued before the user answered
    // could be dropped silently.
    if !NOTIF_AUTH_REQUESTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        let handler = block2::RcBlock::new(
            |_granted: objc2::runtime::Bool, _error: *mut objc2_foundation::NSError| {},
        );
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &handler,
        );
    }

    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(message));
    content.setSound(Some(&UNNotificationSound::defaultSound()));

    let identifier = NSString::from_str(&format!("cosync-{}", now_millis()));
    let request =
        UNNotificationRequest::requestWithIdentifier_content_trigger(&identifier, &content, None);

    // No trigger means: deliver now. The permit is released by the completion
    // handler, i.e. when the system is done with the request, not when it was
    // merely queued. The handler runs more than once in theory, so the permit
    // sits behind a mutex and is taken at most once.
    let permit = std::sync::Mutex::new(Some(permit));
    let done = block2::RcBlock::new(move |_error: *mut objc2_foundation::NSError| {
        if let Ok(mut slot) = permit.lock() {
            drop(slot.take());
        }
    });
    center.addNotificationRequest_withCompletionHandler(&request, Some(&done));
}

/// Whether the process runs inside an `.app` bundle.
///
/// `UNUserNotificationCenter` needs one: without a bundle identifier it
/// raises an exception that aborts the process.
#[cfg(target_os = "macos")]
fn runs_in_app_bundle() -> bool {
    use objc2_foundation::NSBundle;

    NSBundle::mainBundle().bundleIdentifier().is_some()
}

/// Shows a notification through `osascript`, for a process without a bundle.
///
/// The title and the message are passed as arguments, never pasted into the
/// script, so nothing from the network can become AppleScript code.
#[cfg(target_os = "macos")]
fn show_notification_osascript(title: &str, message: &str) {
    let script = r#"on run argv
display notification (item 2 of argv) with title (item 1 of argv)
end run"#;

    let _ = std::process::Command::new("osascript")
        .arg("-e")
        .arg(script)
        .arg("--")
        .arg(title)
        .arg(message)
        .status();
}

#[cfg(target_os = "macos")]
static PICKER_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(target_os = "macos")]
fn cancel_picker() {
    let pid = PICKER_PID.swap(0, std::sync::atomic::Ordering::SeqCst);
    if pid != 0 {
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
    }
}

/// Prompts the user to pick a file using the macOS native open panel.
#[cfg(target_os = "macos")]
fn pick_file() -> Option<std::path::PathBuf> {
    use std::sync::atomic::Ordering;

    // Only one picker at a time: two dialogs would fight over the pid slot.
    if PICKER_PID.load(Ordering::SeqCst) != 0 {
        return None;
    }

    let mut child = std::process::Command::new("osascript")
        .arg("-e")
        .arg("POSIX path of (choose file with prompt \"CoSync: Select file to send\")")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .ok()?;

    let pid = child.id();
    if PICKER_PID
        .compare_exchange(0, pid, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        // Another picker won the race: this one is redundant.
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }

    let output = child.wait_with_output().ok();
    // Only clear our own entry: cancel_picker may have taken it already.
    let _ = PICKER_PID.compare_exchange(pid, 0, Ordering::SeqCst, Ordering::SeqCst);

    if let Some(output) = output {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            // Strip only the trailing line terminator, preserving leading and trailing filename spaces.
            let path = stdout
                .strip_suffix("\r\n")
                .or_else(|| stdout.strip_suffix('\n'))
                .unwrap_or(&stdout);
            if !path.is_empty() {
                return Some(std::path::PathBuf::from(path));
            }
        }
    }
    None
}

/// Checks for application updates from GitHub releases and optionally prompts the user.
#[cfg(target_os = "macos")]
fn check_and_handle_updates(interactive: bool) {
    let Some(_lock) = updater::UpdateLock::try_acquire() else {
        if interactive {
            show_notification(
                "CoSync Update",
                "An update check or installation is already in progress.",
            );
        }
        return;
    };

    let current_version = env!("CARGO_PKG_VERSION");
    match updater::fetch_latest_release() {
        Ok(info) => {
            if updater::is_newer(&info.version, current_version) {
                if interactive {
                    if updater::ask_user_to_update(&info.version) {
                        show_notification("CoSync Update", "Downloading and applying update...");
                        if let Err(e) = updater::apply_update(&info) {
                            show_notification("CoSync Update Failed", &format!("{e}"));
                        }
                    }
                } else {
                    show_notification(
                        "CoSync Update Available",
                        &format!(
                            "Version v{} is available (current: v{current_version}). Click Menu -> Check for Updates to install.",
                            info.version
                        ),
                    );
                }
            } else if interactive {
                show_notification(
                    "CoSync",
                    &format!("You're up to date! CoSync v{current_version} is the latest version."),
                );
            }
        }
        Err(e) => {
            if interactive {
                show_notification(
                    "CoSync Update",
                    &format!("Failed to check for updates: {e}"),
                );
            } else {
                tracing::debug!("silent update check failed: {e}");
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("cosync-macos is only supported on macOS");
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn a_tab_title_loses_the_site_name() {
        assert_eq!(
            clean_media_title("Heat Waves | YouTube Music"),
            "Heat Waves"
        );
        assert_eq!(clean_media_title("Some Video - YouTube"), "Some Video");
        assert_eq!(clean_media_title("Just a title"), "Just a title");
    }
}
