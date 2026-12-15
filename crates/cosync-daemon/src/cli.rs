//! A tiny hand-rolled argument parser.
//!
//! The daemon is the lightest of the three binaries and is expected to run on
//! small machines, so we avoid pulling a CLI framework into the dependency
//! tree. The surface is a handful of verbs, which is small enough to parse by
//! hand and keep the build cache (and the binary) small.

use anyhow::{bail, Result};

/// A parsed verb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Print version information.
    Version,
    /// Print protocol facts and the known packet types.
    Protocol,
    /// Print this device's identifier.
    Id,
    /// Print where CoSync keeps its data.
    Paths,
    /// Inspect or modify the trust store.
    Trust {
        /// Arguments after the `trust` verb.
        args: Vec<String>,
    },
    /// Run the headless node.
    Run {
        /// The name other devices see.
        name: Option<String>,
        /// The TCP port to listen on.
        port: u16,
        /// Accept a new peer without asking for a confirmation.
        accept_first: bool,
        /// Whether the local network may be used.
        use_lan: bool,
        /// A file to use as the clipboard.
        clipboard: Option<String>,
        /// Directory for received files.
        download_dir: Option<String>,
    },
    /// Send a file to a connected peer.
    Send {
        /// The target peer identifier.
        target: String,
        /// The path to the file.
        path: String,
    },
    /// Pair with a device over the relay, using a shared code.
    Pair {
        /// The code to join with. When absent, one is generated.
        code: Option<String>,
        /// Accept without asking.
        yes: bool,
        /// How long to wait for the other device.
        timeout: u64,
        /// The name other devices see.
        name: Option<String>,
    },
    /// Encode or decode a wire frame.
    Frame {
        /// Arguments after the `frame` verb.
        args: Vec<String>,
    },
    /// Print usage.
    Help,
}

const USAGE: &str = "\
cosync - cross-network device sync

USAGE:
    cosync <COMMAND> [OPTIONS]

COMMANDS:
    version              Print version information
    protocol             Print protocol facts and packet types
    id                   Print this device's identifier
    paths                Print where CoSync keeps its data
    trust <list|remove>  Inspect or modify the trust store
    send <TARGET> <FILE> Send a file to a connected peer
    run                  Run the headless node
    pair [CODE]          Pair with a device over the relay
    frame <encode|decode> ...
                         Inspect the wire format
    help                 Print this message

PAIR:
    cosync pair [CODE] [--yes] [--timeout SECONDS] [--name NAME]

    Without CODE a code is generated and shown; type it on the other device.
    With CODE the device joins the pairing that code belongs to. The two
    devices do not have to be on the same network.

RUN:
    cosync run [--name NAME] [--port PORT] [--accept-first] [--clipboard FILE] [--download-dir DIR] [--no-lan]

    --name         The name other devices see (default: the host name)
    --port         The TCP port to listen on (default: a free one)
    --accept-first Accept a new peer without asking for a confirmation
    --clipboard    A file to use as the clipboard
    --download-dir Directory to store received files (default: ~/Downloads/cosystem)
    --no-lan       Do not use the local network, reach peers through the relay

SEND:
    cosync send <DEVICE_ID> <FILE_PATH>

TRUST:
    cosync trust list              List the pinned peers
    cosync trust remove <DEVICE>   Remove the pin for a device

FRAME:
    cosync frame encode <TYPE> [key=value ...]
    cosync frame decode <hex>

    <TYPE> is a packet type name (HELLO, IDENTITY, PAIR, DATA, ACK, PING,
    CLOSE, STREAM) or its numeric value.
";

/// Parses the process arguments (without the program name).
///
/// # Errors
///
/// Returns an error when the verb is unknown or an argument is malformed.
pub fn parse<I>(args: I) -> Result<Command>
where
    I: IntoIterator<Item = String>,
{
    let mut args = args.into_iter();
    let verb = match args.next() {
        Some(v) => v,
        None => return Ok(Command::Help),
    };

    match verb.as_str() {
        "-h" | "--help" | "help" => Ok(Command::Help),
        "-V" | "--version" | "version" => Ok(Command::Version),
        "protocol" => Ok(Command::Protocol),
        "id" => Ok(Command::Id),
        "paths" => Ok(Command::Paths),
        "trust" => Ok(Command::Trust {
            args: args.collect(),
        }),
        "send" => {
            let target = args.next().ok_or_else(|| {
                anyhow::anyhow!("`send` requires a target device ID: cosync send <TARGET> <FILE>")
            })?;
            let path = args.next().ok_or_else(|| {
                anyhow::anyhow!("`send` requires a file path: cosync send <TARGET> <FILE>")
            })?;
            Ok(Command::Send { target, path })
        }
        "run" => parse_run(args),
        "pair" => parse_pair(args),
        "frame" => Ok(Command::Frame {
            args: args.collect(),
        }),
        other => bail!("unknown command {other:?}\n\n{USAGE}"),
    }
}

/// Returns the usage text.
#[must_use]
pub fn usage() -> &'static str {
    USAGE
}

/// Parses the options of the `pair` verb.
fn parse_pair(args: impl Iterator<Item = String>) -> Result<Command> {
    let mut code = None;
    let mut yes = false;
    let mut timeout = 120u64;
    let mut name = None;

    let mut args = args.into_iter();
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--yes" => yes = true,
            "--timeout" => {
                let value = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--timeout needs a value"))?;
                timeout = value
                    .parse()
                    .map_err(|_| anyhow::anyhow!("--timeout {value} is not a number"))?;
            }
            "--name" => {
                name = Some(
                    args.next()
                        .ok_or_else(|| anyhow::anyhow!("--name needs a value"))?,
                )
            }
            other if other.starts_with("--") => bail!("pair: unknown option {other:?}\n\n{USAGE}"),
            other => code = Some(other.to_owned()),
        }
    }

    Ok(Command::Pair {
        code,
        yes,
        timeout,
        name,
    })
}

/// Parses the options of the `run` verb.
fn parse_run(args: impl Iterator<Item = String>) -> Result<Command> {
    let mut name = None;
    let mut port = 0u16;
    let mut accept_first = false;
    let mut clipboard: Option<String> = None;
    let mut download_dir: Option<String> = None;
    let mut use_lan = true;

    let mut args = args.peekable();
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--name" => {
                name = Some(
                    args.next()
                        .ok_or_else(|| anyhow::anyhow!("--name needs a value"))?,
                );
            }
            "--port" => {
                let value = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--port needs a value"))?;
                port = value
                    .parse::<u16>()
                    .map_err(|_| anyhow::anyhow!("--port {value} is not a valid port"))?;
            }
            "--accept-first" => accept_first = true,
            "--no-lan" => use_lan = false,
            "--clipboard" => {
                clipboard = Some(
                    args.next()
                        .ok_or_else(|| anyhow::anyhow!("--clipboard needs a value"))?,
                );
            }
            "--download-dir" | "--downloads" => {
                download_dir = Some(
                    args.next()
                        .ok_or_else(|| anyhow::anyhow!("--download-dir needs a value"))?,
                );
            }
            other => bail!("run: unknown option {other:?}\n\n{USAGE}"),
        }
    }

    Ok(Command::Run {
        name,
        port,
        accept_first,
        clipboard,
        download_dir,
        use_lan,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_verbs() {
        assert_eq!(parse(args(&["version"])).unwrap(), Command::Version);
        assert_eq!(parse(args(&["protocol"])).unwrap(), Command::Protocol);
        assert_eq!(parse(args(&["id"])).unwrap(), Command::Id);
        assert_eq!(parse(args(&["paths"])).unwrap(), Command::Paths);
        assert_eq!(parse(args(&["help"])).unwrap(), Command::Help);
    }

    #[test]
    fn trust_subcommand_keeps_its_arguments() {
        assert_eq!(
            parse(args(&["trust", "remove", "abcd"])).unwrap(),
            Command::Trust {
                args: args(&["remove", "abcd"])
            }
        );
    }

    #[test]
    fn run_options_are_parsed() {
        let command = parse(args(&[
            "run",
            "--name",
            "Alpha",
            "--port",
            "1234",
            "--accept-first",
        ]))
        .unwrap();

        assert_eq!(
            command,
            Command::Run {
                name: Some("Alpha".to_owned()),
                port: 1234,
                accept_first: true,
                clipboard: None,
                download_dir: None,
                use_lan: true,
            }
        );
    }

    #[test]
    fn run_defaults_are_sensible() {
        assert_eq!(
            parse(args(&["run"])).unwrap(),
            Command::Run {
                name: None,
                port: 0,
                accept_first: false,
                clipboard: None,
                download_dir: None,
                use_lan: true,
            }
        );
    }

    #[test]
    fn send_subcommand_parses_target_and_file() {
        assert_eq!(
            parse(args(&[
                "send",
                "ou6xgpft5zognxpwh3cebwrpjej4eo2l",
                "/tmp/photo.jpg"
            ]))
            .unwrap(),
            Command::Send {
                target: "ou6xgpft5zognxpwh3cebwrpjej4eo2l".to_owned(),
                path: "/tmp/photo.jpg".to_owned(),
            }
        );
    }

    #[test]
    fn an_unknown_run_option_is_rejected() {
        assert!(parse(args(&["run", "--nope"])).is_err());
    }

    #[test]
    fn no_arguments_shows_help() {
        assert_eq!(parse(args(&[])).unwrap(), Command::Help);
    }

    #[test]
    fn frame_subcommand_keeps_its_arguments() {
        let parsed = parse(args(&["frame", "decode", "deadbeef"])).unwrap();
        assert_eq!(
            parsed,
            Command::Frame {
                args: args(&["decode", "deadbeef"])
            }
        );
    }

    #[test]
    fn unknown_verb_is_an_error() {
        assert!(parse(args(&["frobnicate"])).is_err());
    }
}
