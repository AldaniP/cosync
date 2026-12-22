//! Pairing over the relay, driven from the tray app.
//!
//! The protocol itself lives in `cosync_core::pairing`; this module only asks
//! the user for the code, confirms the six-digit SAS, and pins the peer in the
//! trust store.

use std::time::Duration;

use anyhow::{anyhow, Result};
use cosync_core::device::{DeviceType, TrustStore, TrustedPeer};
use cosync_core::pairing::{generate_code, group, run_pairing, PairingRequest};
use cosync_core::store::{identity_path, load_or_create, trust_store_path};
use cosync_core::transport::wan::broker::DEFAULT_BROKERS;

use super::{dialogs, host_name, tray};

/// Runs a pairing and reports success or failure to the user.
///
/// When `show_code` is true a fresh code is generated and shown for the other
/// device to type; otherwise the user is asked for the code the other device
/// shows.
pub async fn pair_with_code(show_code: bool) {
    let outcome = pair_with_code_inner(show_code).await;

    // Never leave a stale code in the menu after the attempt ends.
    tray::set_status(String::new());

    if let Err(error) = outcome {
        tracing::warn!("pairing failed: {error:#}");
        tray::notify("CoSync Pairing", &format!("{error}"));
    }
}

async fn pair_with_code_inner(show_code: bool) -> Result<()> {
    let typed = if show_code {
        let code = generate_code()?;
        let grouped = group(&code);
        tray::set_status(format!("Pairing code {grouped}"));
        tray::notify(
            "CoSync Pairing",
            &format!("Type this code on the other device: {grouped}"),
        );
        code
    } else {
        tokio::task::spawn_blocking(|| {
            dialogs::ask_text(
                "CoSync Pairing",
                "Enter the pairing code shown on the other device:",
                "",
                false,
            )
        })
        .await?
        .ok_or_else(|| anyhow!("cancelled"))?
    };

    let identity = load_or_create(&identity_path()?)?;
    let trust_path = trust_store_path()?;
    let name = host_name();

    let request = PairingRequest {
        code: &typed,
        name: &name,
        device_type: DeviceType::Desktop,
        capabilities_in: Vec::new(),
        capabilities_out: Vec::new(),
        brokers: &DEFAULT_BROKERS,
        timeout: Duration::from_secs(120),
    };

    let peer = run_pairing(&identity, request, |peer, sas| async move {
        tokio::task::spawn_blocking(move || dialogs::confirm_pairing(&peer.name, &sas))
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

    // The node reloads the trust store every few seconds, so the new device
    // is picked up without a restart.
    tray::notify("CoSync", &format!("Paired with {}", peer.name));
    Ok(())
}

/// Seconds since the Unix epoch.
fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}
