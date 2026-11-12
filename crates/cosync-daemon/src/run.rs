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

    let mut node = builder.start().await?;
    let mut events = node
        .take_events()
        .expect("the node always hands out its events");

    println!("cosync node {}", identity.device_id());
    println!("  name     {}", options.name);
    println!("  identity {}", identity_path()?.display());
    println!("  trust    {}", trust_path.display());
    if let Some(path) = &options.clipboard {
        println!("  clipboard {}", path.display());
    }
    println!();

    while let Some(event) = events.recv().await {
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
                    println!("a device wants to pair: {device_id}");
                    println!("the code on both screens must match: {code}");
                    print!("type `yes` to accept: ");
                    use std::io::Write;
                    std::io::stdout().flush().ok();

                    if read_line().await?.eq_ignore_ascii_case("yes") {
                        let _ = node.confirm_pairing(&device_id);
                    } else {
                        let _ = node.reject_pairing(&device_id);
                    }
                }
            }
            NodeEvent::Paired { device_id } => {
                println!("paired with {device_id}");
            }
            NodeEvent::UnhandledPacket {
                device_id,
                packet_type,
            } => {
                println!("{device_id} sent {packet_type}, which nothing handles");
            }
        }
    }

    Ok(())
}

/// Reads a line from the terminal.
async fn read_line() -> Result<String> {
    let line = tokio::task::spawn_blocking(|| {
        use std::io::BufRead;
        let mut reader = std::io::BufReader::new(std::io::stdin());
        let mut line = String::new();
        reader.read_line(&mut line).ok();
        line
    })
    .await?;

    Ok(line.trim().to_owned())
}
