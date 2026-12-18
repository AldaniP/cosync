//! The WAN transport: a link that goes through an MQTT broker.
//!
//! # What the broker sees
//!
//! The broker sees a topic name that is derived from a secret only the two
//! devices share, and a payload it cannot read. The payload is a sealed
//! frame: ChaCha20-Poly1305 under the session key, which is derived from the
//! secret *and* from an ephemeral key that never leaves the two devices in
//! the clear.
//!
//! So the broker can see how much traffic there is and when, and it can drop
//! packets. It cannot read the traffic, forge a packet, or replay one.
//!
//! # Why several brokers
//!
//! Every message is published to every broker and every broker is
//! subscribed. A peer therefore finds the other one no matter which broker
//! each of them happens to be connected to, and a broker that goes away only
//! costs redundancy, not the link.

pub mod broker;
pub mod session;
pub mod topic;

use std::time::Duration;

use rumqttc::v5::mqttbytes::v5::Packet;
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::{AsyncClient, Event, MqttOptions};
use rumqttc::Transport;
use tokio::sync::mpsc;

use crate::transport::error::{Result, TransportError};
use broker::Broker;

/// The largest MQTT packet this client accepts.
///
/// rumqttc defaults to advertising 10 KiB to the broker, and a broker does not
/// send anything larger than that to the client. A CoSync frame carrying a
/// 32 KiB file chunk is well over it, so every chunk was silently dropped by
/// the broker while small packets went through. One megabyte matches what the
/// public brokers allow and comfortably covers the 128 KiB frame limit plus
/// the MQTT overhead.
pub const MAX_MQTT_PACKET: u32 = 1024 * 1024;

/// What the transport asks a broker connection to do.
#[derive(Debug)]
enum Command {
    /// Subscribe to a topic.
    Subscribe(String),
    /// Unsubscribe from a topic.
    Unsubscribe(String),
    /// Publish a payload to a topic.
    Publish(String, Vec<u8>),
}

/// What a broker connection reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrokerState {
    /// The broker accepted the connection.
    Connected {
        /// Which broker it is.
        broker: String,
    },
    /// The connection failed or was lost.
    Disconnected {
        /// Which broker it is.
        broker: String,
        /// What went wrong.
        reason: String,
    },
}

/// The WAN transport.
#[derive(Debug)]
pub struct WanTransport {
    commands: Vec<mpsc::UnboundedSender<Command>>,
    incoming: mpsc::UnboundedReceiver<(String, Vec<u8>)>,
    state: mpsc::UnboundedReceiver<BrokerState>,
}

impl WanTransport {
    /// A handle that can publish and subscribe.
    ///
    /// The publisher can be copied, so the part that reads the incoming
    /// messages and the parts that send them do not have to own the same
    /// object.
    #[must_use]
    pub fn publisher(&self) -> WanPublisher {
        WanPublisher {
            commands: self.commands.clone(),
        }
    }

    /// Connects to every broker and keeps the connections alive.
    ///
    /// # Errors
    ///
    /// Returns an error when no broker could be started at all.
    pub fn connect(brokers: &[Broker], client_id: &str) -> Result<Self> {
        // The cryptography provider has to be installed once per process.
        // `ring` is used rather than the default provider of rustls, which
        // needs cmake.
        let _ = rustls::crypto::ring::default_provider().install_default();

        let (incoming_tx, incoming_rx) = mpsc::unbounded_channel();
        let (state_tx, state_rx) = mpsc::unbounded_channel();

        let mut commands = Vec::new();

        for broker in brokers {
            let (command_tx, command_rx) = mpsc::unbounded_channel();
            let incoming_tx = incoming_tx.clone();
            let state_tx = state_tx.clone();
            let broker = broker.clone();
            let client_id = client_id.to_owned();

            tokio::spawn(async move {
                run_broker(broker, client_id, command_rx, incoming_tx, state_tx).await;
            });

            commands.push(command_tx);
        }

        if commands.is_empty() {
            return Err(TransportError::Unexpected(
                "no broker is configured".to_owned(),
            ));
        }

        Ok(Self {
            commands,
            incoming: incoming_rx,
            state: state_rx,
        })
    }

    /// Waits for the next incoming message.
    ///
    /// # Errors
    ///
    /// Returns an error when the transport has stopped.
    pub async fn recv(&mut self) -> Result<(String, Vec<u8>)> {
        self.incoming
            .recv()
            .await
            .ok_or_else(|| TransportError::Unexpected("the transport has stopped".to_owned()))
    }

    /// Takes the next broker state report, if there is one.
    pub fn poll_state(&mut self) -> Option<BrokerState> {
        self.state.try_recv().ok()
    }

    /// How many brokers are in use.
    #[must_use]
    pub fn broker_count(&self) -> usize {
        self.commands.len()
    }
}

/// A handle that can publish to the relay.
///
/// It is cheap to copy, so every session can hold one.
#[derive(Debug, Clone)]
pub struct WanPublisher {
    commands: Vec<mpsc::UnboundedSender<Command>>,
}

impl WanPublisher {
    /// Subscribes to a topic on every broker.
    ///
    /// # Errors
    ///
    /// Returns an error when the transport has stopped.
    pub fn subscribe(&self, topic: &str) -> Result<()> {
        for command in &self.commands {
            command
                .send(Command::Subscribe(topic.to_owned()))
                .map_err(|_| TransportError::Unexpected("the transport has stopped".to_owned()))?;
        }
        Ok(())
    }

    /// Unsubscribes from a topic on every broker.
    ///
    /// # Errors
    ///
    /// Returns an error when the transport has stopped.
    pub fn unsubscribe(&self, topic: &str) -> Result<()> {
        for command in &self.commands {
            command
                .send(Command::Unsubscribe(topic.to_owned()))
                .map_err(|_| TransportError::Unexpected("the transport has stopped".to_owned()))?;
        }
        Ok(())
    }

    /// Publishes a payload to a topic on every broker.
    ///
    /// # Errors
    ///
    /// Returns an error when the transport has stopped.
    pub fn publish(&self, topic: &str, payload: Vec<u8>) -> Result<()> {
        for command in &self.commands {
            command
                .send(Command::Publish(topic.to_owned(), payload.clone()))
                .map_err(|_| TransportError::Unexpected("the transport has stopped".to_owned()))?;
        }
        Ok(())
    }
}

/// The TLS configuration used for the broker connections.
///
/// The roots are compiled in rather than read from the platform. On Android
/// there is no OpenSSL-style certificate directory, so the platform store
/// cannot be found: rustls-native-certs fails and rumqttc's default
/// configuration panics inside the connection task, which leaves the relay
/// silently dead while everything else keeps working. The Mozilla bundle is
/// the same set of authorities the system trusts, and it behaves identically
/// on every platform CoSync runs on.
fn tls_config() -> rumqttc::TlsConfiguration {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    let config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();

    rumqttc::TlsConfiguration::Rustls(std::sync::Arc::new(config))
}

/// Keeps one broker connection alive.
///
/// The connection is retried with a growing pause, so a broker that is down
/// does not turn into a busy loop.
async fn run_broker(
    broker: Broker,
    client_id: String,
    mut commands: mpsc::UnboundedReceiver<Command>,
    incoming: mpsc::UnboundedSender<(String, Vec<u8>)>,
    state: mpsc::UnboundedSender<BrokerState>,
) {
    let mut backoff = Duration::from_secs(1);
    let mut subscribed: Vec<String> = Vec::new();

    loop {
        let mut options = MqttOptions::new(client_id.clone(), broker.host.to_owned(), broker.port);
        options.set_transport(Transport::tls_with_config(tls_config()));
        options.set_keep_alive(Duration::from_secs(30));
        options.set_max_packet_size(Some(MAX_MQTT_PACKET));
        options.set_clean_start(true);
        options.set_connection_timeout(15);

        let (client, mut eventloop) = AsyncClient::new(options, 16);
        let mut connected = false;

        loop {
            tokio::select! {
                event = eventloop.poll() => {
                    match event {
                        Ok(Event::Incoming(Packet::ConnAck(_))) => {
                            if !connected {
                                connected = true;
                                let _ = state.send(BrokerState::Connected {
                                    broker: broker.name.to_owned(),
                                });
                                backoff = Duration::from_secs(1);

                                // The session was started clean, so the
                                // subscriptions have to be made again.
                                for topic in &subscribed {
                                    let _ = client
                                        .subscribe(topic.clone(), QoS::AtLeastOnce)
                                        .await;
                                }
                            }
                        }
                        Ok(Event::Incoming(Packet::Publish(publish))) => {
                            let topic = String::from_utf8_lossy(&publish.topic).into_owned();
                            let _ = incoming.send((topic, publish.payload.to_vec()));
                        }
                        Ok(_) => {}
                        Err(error) => {
                            let _ = state.send(BrokerState::Disconnected {
                                broker: broker.name.to_owned(),
                                reason: error.to_string(),
                            });
                            break;
                        }
                    }
                }
                Some(command) = commands.recv() => {
                    match command {
                        Command::Subscribe(topic) => {
                            if !subscribed.contains(&topic) {
                                subscribed.push(topic.clone());
                            }
                            if let Err(error) =
                                client.subscribe(topic, QoS::AtLeastOnce).await
                            {
                                let _ = state.send(BrokerState::Disconnected {
                                    broker: broker.name.to_owned(),
                                    reason: error.to_string(),
                                });
                                break;
                            }
                        }
                        Command::Unsubscribe(topic) => {
                            subscribed.retain(|t| t != &topic);
                            if let Err(error) = client.unsubscribe(topic).await {
                                let _ = state.send(BrokerState::Disconnected {
                                    broker: broker.name.to_owned(),
                                    reason: error.to_string(),
                                });
                                break;
                            }
                        }
                        Command::Publish(topic, payload) => {
                            tracing::debug!(
                                "mqtt publish {} bytes on {}",
                                payload.len(),
                                topic
                            );
                            if let Err(error) = client
                                .publish(topic, QoS::AtLeastOnce, false, payload)
                                .await
                            {
                                tracing::warn!("mqtt publish failed: {error}");
                                let _ = state.send(BrokerState::Disconnected {
                                    broker: broker.name.to_owned(),
                                    reason: error.to_string(),
                                });
                                break;
                            }
                        }
                    }
                }
            }
        }

        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tls_configuration_uses_the_bundled_roots() {
        // The platform store is deliberately not used: on Android it cannot
        // even be located. If the bundle ever went missing, every TLS
        // connection would fail, so it is checked here.
        assert!(!webpki_roots::TLS_SERVER_ROOTS.is_empty());

        let _ = rustls::crypto::ring::default_provider().install_default();
        let _ = tls_config();
    }

    #[test]
    fn the_transport_needs_at_least_one_broker() {
        let result = WanTransport::connect(&[], "cosync");
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn the_transport_keeps_a_command_channel_per_broker() {
        let transport =
            WanTransport::connect(&broker::DEFAULT_BROKERS, "cosync").expect("connects");
        assert_eq!(transport.broker_count(), 2);
    }
}
