//! `cosync pair` - pairing over the relay with a shared code.
//!
//! One device shows a code, the other one types it in. Nothing has to be on
//! the same network: the two find each other on a rendezvous topic derived
//! from the code.

use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use cosync_core::device::{DeviceType, TrustStore, TrustedPeer};
use cosync_core::pairing::{
    generate_code, group, normalize_code, rendezvous_topic, PairingSession, PairingStep,
};
use cosync_core::store::{identity_path, load_or_create, trust_store_path};
use cosync_core::transport::wan::broker::DEFAULT_BROKERS;
use cosync_core::transport::WanTransport;

/// How often the hello is repeated while nobody answers.
const HELLO_INTERVAL: Duration = Duration::from_secs(3);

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
    let mut trust = TrustStore::load(&trust_path)?;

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

    let topic = rendezvous_topic(&code);
    tracing::debug!("rendezvous topic {topic}");

    let mut transport = WanTransport::connect(&DEFAULT_BROKERS, &identity.device_id())?;
    let publisher = transport.publisher();
    publisher.subscribe(&topic)?;

    // Read the incoming messages in the background so the hello can be
    // repeated while we wait.
    let (incoming_tx, mut incoming_rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((topic, payload)) = transport.recv().await {
            if incoming_tx.send((topic, payload)).is_err() {
                break;
            }
        }
    });

    let mut session = PairingSession::new(
        &code,
        &identity,
        &options.name,
        DeviceType::Desktop,
        Vec::new(),
        Vec::new(),
    )?;

    let deadline = Instant::now() + Duration::from_secs(options.timeout);
    let mut next_hello = Instant::now();

    loop {
        if Instant::now() >= deadline {
            bail!("no device joined within {} seconds", options.timeout);
        }

        // Establishment is one-sided: it only means that *we* have the peer's
        // hello. The peer may still be waiting for ours, for instance because
        // it subscribed a moment after we last announced. So the hello is
        // repeated until the peer answers, and once the session is up the
        // identity is repeated instead: the peer may not have been ready when
        // it was first sent.
        if Instant::now() >= next_hello && session.peer().is_none() {
            next_hello = Instant::now() + HELLO_INTERVAL;

            // The hello keeps going out even after the session is up: the
            // peer may not have received one yet, and without it the peer
            // cannot establish and cannot open the identity below.
            publisher.publish(&topic, session.hello()?)?;

            // The identity is repeated with the very same bytes, so the
            // frame counter stays in step.
            if let Some(identity) = session.repeat_identity() {
                publisher.publish(&topic, identity)?;
            }
        }

        let wait = next_hello.saturating_duration_since(Instant::now());
        let wait = wait.min(deadline.saturating_duration_since(Instant::now()));

        let message = tokio::time::timeout(wait, incoming_rx.recv()).await;

        let Ok(Some((_topic, payload))) = message else {
            continue;
        };

        tracing::debug!("received {} bytes", payload.len());

        let step = session.handle(&payload);
        tracing::debug!(
            "step={} established={} peer={:?}",
            match &step {
                Ok(PairingStep::Nothing) => "nothing",
                Ok(PairingStep::Send(_)) => "send",
                Ok(PairingStep::Ready) => "ready",
                Err(_) => "error",
            },
            session.is_established(),
            session.peer().map(|p| p.name.as_str()),
        );

        match step {
            Ok(PairingStep::Nothing) => {}
            Ok(PairingStep::Send(bytes)) => {
                publisher.publish(&topic, bytes)?;
            }
            Ok(PairingStep::Ready) => {
                let peer = session
                    .peer()
                    .ok_or_else(|| anyhow::anyhow!("the peer is missing"))?
                    .clone();
                let sas = session.sas().unwrap_or_default().to_owned();

                println!("Device: {} ({})", peer.name, peer.device_id);
                println!("Code to compare on both screens: {sas}");

                if !confirm(options.yes).await? {
                    bail!("the pairing was rejected");
                }

                trust.pin(TrustedPeer {
                    device_id: peer.device_id.clone(),
                    signing_public: peer.signing_public,
                    agreement_public: peer.agreement_public,
                    name: peer.name.clone(),
                    device_type: peer.device_type,
                    paired_at: now_seconds(),
                });
                trust.save(&trust_path)?;

                println!();
                println!("Paired with {}.", peer.name);
                println!("Restart the CoSync app so it picks up the new device.");
                return Ok(());
            }
            Err(error) => {
                tracing::debug!("ignoring a message: {error}");
            }
        }
    }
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
