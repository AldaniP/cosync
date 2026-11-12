//! Choosing a broker.
//!
//! CoSync talks to a public MQTT broker. The broker is never trusted with
//! anything: the traffic on it is sealed end to end and the topic it carries
//! is derived from a secret only the two devices know. What the broker *can*
//! see is the timing and the size of the traffic, so it is worth picking one
//! that does not hand out wildcard subscriptions to anybody who asks.

/// A broker CoSync can talk to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Broker {
    /// A short name, used in the logs.
    pub name: &'static str,
    /// The host name.
    pub host: &'static str,
    /// The port. TLS is always used.
    pub port: u16,
}

impl Broker {
    /// Builds a broker description.
    #[must_use]
    pub const fn new(name: &'static str, host: &'static str, port: u16) -> Self {
        Self { name, host, port }
    }
}

/// The brokers CoSync uses when the user has not configured their own.
///
/// Both are reachable over TLS and both refuse wildcard subscriptions, so a
/// stranger cannot even enumerate the topics that are in use.
pub const DEFAULT_BROKERS: [Broker; 2] = [
    Broker::new("emqx", "broker.emqx.io", 8883),
    Broker::new("hivemq", "broker.hivemq.com", 8883),
];

/// Brokers CoSync refuses to use.
///
/// `test.mosquitto.org` grants a wildcard subscription to every anonymous
/// client, which means a stranger can watch every topic that passes through
/// it and log who is talking to whom and when. The contents stay encrypted,
/// but that is more metadata than CoSync is willing to hand out. It is also
/// explicitly a test server, without any promise that it keeps running.
///
/// The other one has been unreachable for a long time.
pub const REFUSED_BROKERS: [&str; 2] = ["test.mosquitto.org", "mqtt.eclipseprojects.io"];

/// Whether a broker may be used.
///
/// # Errors
///
/// Returns an error when the broker is on the refused list.
pub fn check(broker: &Broker) -> Result<(), String> {
    if REFUSED_BROKERS
        .iter()
        .any(|refused| refused.eq_ignore_ascii_case(broker.host))
    {
        return Err(format!(
            "the broker {} is not used by CoSync, because it lets anybody watch every topic",
            broker.host
        ));
    }
    Ok(())
}

/// Parses a broker from a `host:port` string.
///
/// # Errors
///
/// Returns an error when the string is malformed or the broker is refused.
pub fn parse(text: &str) -> Result<Broker, String> {
    let (host, port) = text
        .rsplit_once(':')
        .ok_or_else(|| format!("{text:?} is not a host:port"))?;

    let port: u16 = port
        .parse()
        .map_err(|_| format!("{port:?} is not a port number"))?;

    // The name is not part of the wire protocol, so a static name is enough.
    let broker = Broker::new("custom", leak_host(host), port);
    check(&broker)?;
    Ok(broker)
}

/// Keeps the host name alive for the lifetime of the process.
///
/// The broker list is small and fixed, so this is a handful of bytes that
/// never gets freed.
fn leak_host(host: &str) -> &'static str {
    Box::leak(host.to_owned().into_boxed_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_brokers_are_accepted() {
        for broker in &DEFAULT_BROKERS {
            assert!(check(broker).is_ok(), "{} was refused", broker.host);
        }
    }

    #[test]
    fn the_refused_brokers_are_refused() {
        for host in REFUSED_BROKERS {
            let broker = Broker::new("test", leak_host(host), 8883);
            let error = check(&broker).expect_err("must be refused");
            assert!(error.contains(host), "{error}");
        }
    }

    #[test]
    fn the_default_brokers_are_not_on_the_refused_list() {
        for broker in &DEFAULT_BROKERS {
            assert!(
                !REFUSED_BROKERS.contains(&broker.host),
                "{} is on the refused list",
                broker.host
            );
        }
    }

    #[test]
    fn a_broker_can_be_parsed() {
        let broker = parse("my.broker.example:8883").expect("parses");
        assert_eq!(broker.host, "my.broker.example");
        assert_eq!(broker.port, 8883);
    }

    #[test]
    fn a_malformed_broker_is_rejected() {
        assert!(parse("no-port").is_err());
        assert!(parse("host:not-a-port").is_err());
    }

    #[test]
    fn a_refused_broker_cannot_be_parsed() {
        assert!(parse("test.mosquitto.org:8883").is_err());
    }
}
