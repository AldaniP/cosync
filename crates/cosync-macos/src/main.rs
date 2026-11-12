//! `cosync-macos` - the CoSync menu bar app.
//!
//! The app lives in the system menu bar. It has no window and no Dock icon:
//! it is a background service that shows its state in a small icon and offers
//! the devices that are reachable.
//!
//! AppKit may only be used from the main thread, so the main thread runs the
//! AppKit event loop and a background thread runs the node. They talk through
//! two channels: one for the menu actions, one for the state the menu shows.

#![cfg(target_os = "macos")]

mod clipboard;
mod menu;

use std::sync::Arc;

use anyhow::Result;
use cosync_core::device::DeviceType;
use cosync_core::node::{Node, NodeConfig, NodeEvent};
use cosync_core::plugin::clipboard::{ClipboardAccess, ClipboardPlugin, CLIPBOARD_SET};
use cosync_core::protocol::Packet;
use objc2_foundation::MainThreadMarker;

use clipboard::MacClipboard;
use menu::{Action, MenuState};

fn main() -> Result<()> {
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

    let mut node = builder.start().await?;
    let mut events = node.take_events().expect("the node hands out its events");

    let mut peers = Vec::new();

    loop {
        tokio::select! {
            Some(event) = events.recv() => {
                match event {
                    NodeEvent::PeerConnected(peer) => {
                        tracing::info!("connected to {}", peer.name);
                        peers.push(peer);
                    }
                    NodeEvent::PeerDisconnected { device_id } => {
                        peers.retain(|peer| peer.device_id != device_id);
                    }
                    NodeEvent::PairingNeeded { device_id, code } => {
                        // The code is shown in the menu, so the user can
                        // compare it with the other device.
                        tracing::info!("{device_id} wants to pair, code {code}");
                        peers.retain(|peer| peer.device_id != device_id);
                        peers.push(cosync_core::device::PeerDevice::new(
                            &device_id,
                            &format!("Pairing code {code}"),
                            DeviceType::Unknown,
                            [0; 32],
                            [0; 32],
                            Vec::new(),
                            Vec::new(),
                        ));
                    }
                    NodeEvent::Paired { device_id } => {
                        tracing::info!("paired with {device_id}");
                    }
                    NodeEvent::Notice(notice) => tracing::info!("{notice}"),
                    NodeEvent::UnhandledPacket { .. } => {}
                }

                menu::publish(MenuState {
                    peers: peers.clone(),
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
                    Action::Quit => {
                        menu::request_quit();
                        return Ok(());
                    }
                }
            }
        }
    }
}

/// The name of this machine.
fn host_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Mac".to_owned())
}
