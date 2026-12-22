//! `cosync` - headless daemon and command line interface.
//!
//! The daemon owns the device list, the transports and the plugins. It is
//! completely headless so it can also run on a NAS or a small server, and so
//! the macOS menu bar app can reuse the exact same core.

mod cli;
mod pair;
mod run;

use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use cosync_core::device::DeviceType;
use cosync_core::protocol::{Body, Frame, PacketType, HEADER_LEN, MAX_FRAME_LEN, PROTOCOL_VERSION};

use cli::Command;

#[tokio::main]
async fn main() -> ExitCode {
    init_logging();

    if let Err(err) = run().await {
        eprintln!("error: {err:#}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn run() -> Result<()> {
    let command = cli::parse(std::env::args().skip(1))?;

    match command {
        Command::Help => {
            print!("{}", cli::usage());
        }
        Command::Version => cmd_version(),
        Command::Protocol => cmd_protocol(),
        Command::Id => cmd_id()?,
        Command::Paths => cmd_paths()?,
        Command::Trust { args } => cmd_trust(&args)?,
        Command::Send { target, path } => cmd_send(&target, &path).await?,
        Command::Frame { args } => cmd_frame(&args)?,
        Command::Pair {
            code,
            yes,
            timeout,
            name,
        } => {
            pair::run(pair::Options {
                code,
                yes,
                timeout,
                name: name.unwrap_or_else(host_name),
            })
            .await?;
        }
        Command::Run {
            name,
            port,
            accept_first,
            clipboard,
            download_dir,
            use_lan,
        } => {
            let name = name.unwrap_or_else(host_name);
            run::run(run::Options {
                name,
                device_type: DeviceType::Desktop,
                port,
                accept_first,
                clipboard: clipboard.map(std::path::PathBuf::from),
                download_dir: download_dir.map(std::path::PathBuf::from),
                use_lan,
            })
            .await?;
        }
    }

    Ok(())
}

/// Sets up the log output.
///
/// The level comes from `COSYNC_LOG` and defaults to `info`.
fn init_logging() {
    use tracing_subscriber::filter::LevelFilter;

    let level = std::env::var("COSYNC_LOG").unwrap_or_else(|_| "info".to_owned());
    let filter = match level.to_ascii_lowercase().as_str() {
        "trace" => LevelFilter::TRACE,
        "debug" => LevelFilter::DEBUG,
        "warn" => LevelFilter::WARN,
        "error" => LevelFilter::ERROR,
        "off" => LevelFilter::OFF,
        _ => LevelFilter::INFO,
    };

    let _ = tracing_subscriber::fmt()
        .with_max_level(filter)
        .with_target(false)
        .with_writer(std::io::stderr)
        .try_init();
}

/// The name of this machine, used as the device name by default.
fn host_name() -> String {
    // `HOSTNAME` is a shell variable and is usually not exported, so the
    // system name is asked for first.
    #[cfg(unix)]
    {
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
    }

    // On Windows the machine name is exported as `COMPUTERNAME`.
    let env_name = if cfg!(target_os = "windows") {
        "COMPUTERNAME"
    } else {
        "HOSTNAME"
    };
    std::env::var(env_name)
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "CoSync".to_owned())
}

fn cmd_version() {
    println!("cosync {}", env!("CARGO_PKG_VERSION"));
    println!("protocol version: {PROTOCOL_VERSION}");
}

fn cmd_id() -> Result<()> {
    let path = cosync_core::store::identity_path()?;
    let identity = cosync_core::store::load_or_create(&path)?;

    println!("{}", identity.device_id());
    Ok(())
}

fn cmd_paths() -> Result<()> {
    println!("data        {}", cosync_core::store::data_dir()?.display());
    println!(
        "identity    {}",
        cosync_core::store::identity_path()?.display()
    );
    println!(
        "trust store {}",
        cosync_core::store::trust_store_path()?.display()
    );
    Ok(())
}

fn cmd_trust(args: &[String]) -> Result<()> {
    let (action, rest) = match args.split_first() {
        Some((a, r)) => (a.as_str(), r),
        None => bail!("trust: expected `list` or `remove`\n\n{}", cli::usage()),
    };

    let path = cosync_core::store::trust_store_path()?;
    let store = cosync_core::device::TrustStore::load(&path)?;

    match action {
        "list" => {
            if store.is_empty() {
                println!("no paired devices");
                return Ok(());
            }
            for peer in store.iter() {
                println!(
                    "{}  {:<10}  {:<24}  {}",
                    peer.device_id,
                    peer.device_type.as_str(),
                    peer.name,
                    paired_ago(peer.paired_at),
                );
            }
        }
        "remove" => {
            let device_id = rest.first().context("trust remove: expected a device id")?;
            // Locked: the node may be writing the same file right now.
            let (_store, removed) =
                cosync_core::device::TrustStore::update(&path, |store| store.unpin(device_id))?;
            if removed {
                println!("removed {device_id}");
            } else {
                println!("{device_id} was not paired");
            }
        }
        other => bail!("trust: unknown action {other:?}"),
    }

    Ok(())
}

/// Formats a pairing timestamp as a rough age.
fn paired_ago(timestamp: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let seconds = now.saturating_sub(timestamp);
    if seconds < 60 {
        "just now".to_owned()
    } else if seconds < 3600 {
        format!("{} min ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{} h ago", seconds / 3600)
    } else {
        format!("{} d ago", seconds / 86_400)
    }
}

fn cmd_protocol() {
    println!("CoSync wire protocol");
    println!();
    println!("  magic           CSY1");
    println!("  header          {HEADER_LEN} bytes");
    println!("  version         {PROTOCOL_VERSION}");
    println!("  max frame body  {MAX_FRAME_LEN} bytes");
    println!("  body encoding   CBOR map (native byte strings, no base64)");
    println!();
    println!("packet types:");
    for ptype in PacketType::ALL {
        println!("  0x{:02x}  {}", ptype.as_u8(), ptype.as_str());
    }
}

fn cmd_frame(args: &[String]) -> Result<()> {
    let (action, rest) = match args.split_first() {
        Some((a, r)) => (a.as_str(), r),
        None => bail!("frame: expected `encode` or `decode`\n\n{}", cli::usage()),
    };

    match action {
        "encode" => frame_encode(rest),
        "decode" => frame_decode(rest),
        other => bail!("frame: unknown action {other:?}"),
    }
}

/// `cosync frame encode <TYPE> [key=value ...]`
fn frame_encode(args: &[String]) -> Result<()> {
    let (type_arg, pairs) = args
        .split_first()
        .context("frame encode: expected a packet type")?;

    let ptype = parse_packet_type(type_arg)?;
    let mut body = Body::new();

    for pair in pairs {
        let (key, value) = pair
            .split_once('=')
            .with_context(|| format!("frame encode: expected key=value, got {pair:?}"))?;
        body.insert_str(key, value);
    }

    let frame = Frame::new(ptype, body.encode()?).map_err(anyhow::Error::from)?;
    println!("{}", hex_encode(&frame.encode()));
    Ok(())
}

/// `cosync frame decode <hex>`
fn frame_decode(args: &[String]) -> Result<()> {
    let hex = args
        .first()
        .context("frame decode: expected a hex string")?
        .trim();

    let bytes = hex_decode(hex).context("frame decode: invalid hex input")?;
    let frame = Frame::decode_exact(&bytes)?;

    println!("type    {}", frame.ptype());
    println!("version {}", frame.version());
    println!("flags   {}", frame.flags());
    println!("body    {} bytes", frame.body().len());
    println!();

    match Body::decode(frame.body()) {
        Ok(body) => {
            for (key, value) in body.entries() {
                println!("  {key} = {value}");
            }
        }
        Err(err) => {
            println!("  <body is not a CBOR map: {err}>");
            println!("  raw: {}", hex_encode(frame.body()));
        }
    }

    Ok(())
}

fn parse_packet_type(name: &str) -> Result<PacketType> {
    if let Some(hex) = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")) {
        let value = u8::from_str_radix(hex, 16).context("frame: invalid hex packet type")?;
        return PacketType::try_from(value).map_err(anyhow::Error::from);
    }

    let upper = name.to_ascii_uppercase();
    PacketType::ALL
        .into_iter()
        .find(|p| p.as_str() == upper)
        .with_context(|| format!("frame: unknown packet type {name:?}"))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn hex_decode(hex: &str) -> Result<Vec<u8>> {
    let hex = hex.trim();
    if hex.len() % 2 != 0 {
        bail!("hex string has an odd length");
    }

    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let text = std::str::from_utf8(pair).context("invalid hex characters")?;
        out.push(u8::from_str_radix(text, 16).context("invalid hex characters")?);
    }
    Ok(out)
}

#[cfg(unix)]
async fn cmd_send(target: &str, path: &str) -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let sock_path = cosync_core::store::identity_path()?
        .parent()
        .unwrap()
        .join("cosync.sock");
    if !sock_path.exists() {
        bail!("cosync daemon is not running. Please start it with 'cosync run' first.");
    }

    let file_path = std::path::Path::new(path);
    if !file_path.exists() {
        bail!("file not found: {path}");
    }
    let abs_path = std::fs::canonicalize(file_path)?;
    let path_text = abs_path.display().to_string();

    // The command is a single line: a file name with a line break in it
    // would be cut in half by the daemon.
    if path_text.contains(['\n', '\r']) {
        bail!("a file name with a line break cannot be sent over the daemon socket");
    }

    let mut stream = tokio::net::UnixStream::connect(&sock_path)
        .await
        .context("could not connect to running cosync daemon")?;

    let cmd = format!("SEND {} {}\n", target, path_text);
    stream.write_all(cmd.as_bytes()).await?;

    let mut reader = BufReader::new(stream);
    let mut response = String::new();
    reader.read_line(&mut response).await?;

    let response = response.trim();
    if let Some(id) = response.strip_prefix("OK ") {
        println!(
            "File {} delivered and verified successfully! (transfer ID: {id})",
            abs_path.display()
        );
        Ok(())
    } else if let Some(err) = response.strip_prefix("ERROR ") {
        bail!("{err}")
    } else {
        bail!("unexpected response from daemon: {response}")
    }
}

#[cfg(not(unix))]
async fn cmd_send(_target: &str, _path: &str) -> Result<()> {
    bail!("`cosync send` uses the Unix daemon socket and is not available on Windows yet")
}
