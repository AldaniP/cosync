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
    frame <encode|decode> ...
                         Inspect the wire format
    help                 Print this message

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
        assert_eq!(parse(args(&["help"])).unwrap(), Command::Help);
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
