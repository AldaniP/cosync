//! `cosync pair` - pairing over the relay with a shared code.
//!
//! One device shows a code, the other one types it in. Nothing has to be on
//! the same network: the two find each other on a rendezvous topic derived
//! from the code.
//!
//! The protocol itself lives in `cosync_core::pairing::run_pairing`; this file
//! only handles the command line.

use std::time::Duration;

use anyhow::Result;
use cosync_core::device::{DeviceType, TrustStore, TrustedPeer};
use cosync_core::pairing::{generate_code, group, normalize_code, run_pairing, PairingRequest};
use cosync_core::store::{identity_path, load_or_create, trust_store_path};
use cosync_core::transport::wan::broker::DEFAULT_BROKERS;

/// Options for the command.
#[derive(Debug, Clone)]
pub struct Options {
    /// The code to join with. When absent, a code is generated and shown.
    pub code: Option<String>,
    /// Accept without asking.
    pub yes: bool,
    /// How long to wait for the other device.
    pub timeout: u64,
    /// The name other devices see.
    pub name: String,
}

/// Runs the command.
pub async fn run(options: Options) -> Result<()> {
    let identity = load_or_create(&identity_path()?)?;
    let trust_path = trust_store_path()?;

    let generated = options.code.is_none();
    let code = match options.code {
        Some(code) => normalize_code(&code)?,
        None => generate_code()?,
    };

    if generated {
        println!("Pairing code: {}", group(&code));
        println!("Type it on the other device. It is valid for this session only.");
    } else {
        println!("Joining with code {}", group(&code));
    }
    println!();

    let yes = options.yes;
    let request = PairingRequest {
        code: &code,
        name: &options.name,
        device_type: DeviceType::Desktop,
        capabilities_in: Vec::new(),
        capabilities_out: Vec::new(),
        brokers: &DEFAULT_BROKERS,
        timeout: Duration::from_secs(options.timeout),
    };

    let peer = run_pairing(&identity, request, |peer, sas| async move {
        println!("Device: {} ({})", peer.name, peer.device_id);
        println!("Code to compare on both screens: {sas}");
        confirm(yes).await.unwrap_or(false)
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

    println!();
    println!("Paired with {}.", peer.name);
    println!("A running CoSync app picks up the new device within a few seconds.");
    Ok(())
}

/// Asks the user to confirm the code.
async fn confirm(yes: bool) -> Result<bool> {
    if yes {
        return Ok(true);
    }

    print!("Does the other device show the same code? type `yes`: ");
    use std::io::Write;
    std::io::stdout().flush().ok();

    let answer = tokio::task::spawn_blocking(|| {
        use std::io::BufRead;
        let mut reader = std::io::BufReader::new(std::io::stdin());
        let mut line = String::new();
        reader.read_line(&mut line).ok();
        line
    })
    .await?;

    Ok(answer.trim().eq_ignore_ascii_case("yes"))
}

/// Seconds since the Unix epoch.
fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
