//! Watches the relay topic of one device, for diagnostics.
//!
//! The topic a device publishes on is derived from the secret it shares with
//! its peer, so this tool needs the identity and trust store of the peer:
//! it computes the same topic and subscribes to it, printing the size of
//! every message the device sends.
//!
//! Usage:
//!
//! ```text
//! cargo run -p cosync-daemon --example relay_watch -- <device_id> [seconds]
//! ```

use std::time::{Duration, Instant};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let device_id = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("usage: relay_watch <device_id> [seconds]"))?;
    let seconds: u64 = std::env::args()
        .nth(2)
        .and_then(|value| value.parse().ok())
        .unwrap_or(30);

    let identity = cosync_core::store::load_or_create(&cosync_core::store::identity_path()?)?;
    let trust = cosync_core::device::TrustStore::load(&cosync_core::store::trust_store_path()?)?;

    let peer = trust
        .get(&device_id)
        .ok_or_else(|| anyhow::anyhow!("{device_id} is not paired with this device"))?;

    let pair = identity.pair_secret(&peer.agreement_public)?;
    let topic = cosync_core::transport::wan::topic::current_topic(&pair, &device_id);

    println!("watching {topic} for {seconds} seconds");

    let mut transport = cosync_core::transport::WanTransport::connect(
        &cosync_core::transport::wan::broker::DEFAULT_BROKERS,
        &format!("watch-{}", device_id.chars().take(8).collect::<String>()),
    )?;
    transport.publisher().subscribe(&topic)?;

    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut total = 0usize;

    while Instant::now() < deadline {
        let wait = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(wait, transport.recv()).await {
            Ok(Ok((_topic, payload))) => {
                total += payload.len();
                println!(
                    "{:>8} ms  {:>7} bytes  first={:02x?}",
                    (seconds as usize * 1000).saturating_sub(wait.as_millis() as usize),
                    payload.len(),
                    &payload[..payload.len().min(4)]
                );
            }
            Ok(Err(error)) => {
                println!("the transport stopped: {error}");
                break;
            }
            Err(_) => break,
        }
    }

    println!("{total} bytes in total");
    Ok(())
}
