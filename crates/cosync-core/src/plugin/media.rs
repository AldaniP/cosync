//! Media control plugin.
//!
//! Like KDE Connect's MPRIS remote: the device that plays something reports
//! what is playing, the other one shows it and can send commands back. The
//! packets are tiny and stateless, so the sender simply repeats them: a lost
//! one costs nothing.

use crate::plugin::{Plugin, PluginContext, PluginSender};
use crate::protocol::Packet;
use crate::transport::error::Result;

/// Packet type for the now-playing state.
pub const MEDIA_INFO: &str = "cosync.media.info";

/// Packet type for a playback command.
pub const MEDIA_COMMAND: &str = "cosync.media.command";

/// A playback command sent to the device that plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    /// Start or resume playback.
    Play,
    /// Pause playback.
    Pause,
    /// Skip to the next track.
    Next,
    /// Go back to the previous track.
    Previous,
    /// Stop playback.
    Stop,
}

impl MediaCommand {
    /// The command as it travels in a packet.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Next => "next",
            Self::Previous => "previous",
            Self::Stop => "stop",
        }
    }

    /// Reads a command back.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "play" => Some(Self::Play),
            "pause" => Some(Self::Pause),
            "next" => Some(Self::Next),
            "previous" => Some(Self::Previous),
            "stop" => Some(Self::Stop),
            _ => None,
        }
    }
}

/// What a device is playing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NowPlaying {
    /// The track title.
    pub title: String,
    /// The artist.
    pub artist: String,
    /// The album.
    pub album: String,
    /// Whether playback is running.
    pub playing: bool,
    /// How far into the track, in milliseconds.
    pub position_ms: u64,
    /// The track length, in milliseconds.
    pub duration_ms: u64,
}

/// An event emitted by the media plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaEvent {
    /// A peer reported what it plays.
    Info {
        /// The device that reported it.
        device_id: String,
        /// Its now-playing state.
        now_playing: NowPlaying,
    },
    /// A peer asked us to control playback.
    Command {
        /// The device that sent the command.
        device_id: String,
        /// What it asked for.
        command: MediaCommand,
    },
}

/// The media plugin.
#[derive(Debug, Clone)]
pub struct MediaPlugin {
    events: tokio::sync::broadcast::Sender<MediaEvent>,
}

impl Default for MediaPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaPlugin {
    /// Creates the plugin.
    #[must_use]
    pub fn new() -> Self {
        let (events, _) = tokio::sync::broadcast::channel(16);
        Self { events }
    }

    /// Listens for media events.
    #[must_use]
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<MediaEvent> {
        self.events.subscribe()
    }

    /// Reports what a device is playing.
    ///
    /// # Errors
    ///
    /// Returns an error when the state cannot be encoded.
    pub fn send_info(
        &self,
        sender: &PluginSender,
        device_id: &str,
        now_playing: &NowPlaying,
    ) -> Result<()> {
        let mut packet = Packet::data(MEDIA_INFO);
        packet
            .body_mut()
            .insert_str("title", &now_playing.title)
            .insert_str("artist", &now_playing.artist)
            .insert_str("album", &now_playing.album)
            .insert_bool("playing", now_playing.playing)
            .insert_u64("position", now_playing.position_ms)
            .insert_u64("duration", now_playing.duration_ms);

        sender.send(device_id, packet);
        Ok(())
    }

    /// Asks a device to control its playback.
    ///
    /// # Errors
    ///
    /// Returns an error when the command cannot be encoded.
    pub fn send_command(
        &self,
        sender: &PluginSender,
        device_id: &str,
        command: MediaCommand,
    ) -> Result<()> {
        let mut packet = Packet::data(MEDIA_COMMAND);
        packet.body_mut().insert_str("command", command.as_str());

        sender.send(device_id, packet);
        Ok(())
    }
}

impl Plugin for MediaPlugin {
    fn id(&self) -> &'static str {
        "media"
    }

    fn capabilities_in(&self) -> &[&'static str] {
        &[MEDIA_INFO, MEDIA_COMMAND]
    }

    fn capabilities_out(&self) -> &[&'static str] {
        &[MEDIA_INFO, MEDIA_COMMAND]
    }

    fn on_packet(&self, context: &PluginContext, packet: &Packet) -> Result<()> {
        let Some(packet_type) = packet.plugin_type() else {
            return Ok(());
        };
        let body = packet.body();

        match packet_type {
            MEDIA_COMMAND => {
                // An unknown command is ignored: a newer peer may know more
                // commands than we do, and that must not be an error.
                if let Some(command) = body.get_str("command").and_then(MediaCommand::parse) {
                    let _ = self.events.send(MediaEvent::Command {
                        device_id: context.device_id.clone(),
                        command,
                    });
                }
            }
            MEDIA_INFO => {
                let _ = self.events.send(MediaEvent::Info {
                    device_id: context.device_id.clone(),
                    now_playing: NowPlaying {
                        title: body.get_str("title").unwrap_or_default().to_owned(),
                        artist: body.get_str("artist").unwrap_or_default().to_owned(),
                        album: body.get_str("album").unwrap_or_default().to_owned(),
                        playing: body.get_bool("playing").unwrap_or(false),
                        position_ms: body.get_u64("position").unwrap_or(0),
                        duration_ms: body.get_u64("duration").unwrap_or(0),
                    },
                });
            }
            _ => {}
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::{PluginSender, SentPackets};

    fn context() -> (PluginContext, SentPackets) {
        let (sender, sent) = PluginSender::recorder();
        (
            PluginContext {
                device_id: "peer".to_owned(),
                sender,
                recipients: vec!["peer".to_owned()],
            },
            sent,
        )
    }

    #[test]
    fn a_command_round_trips() {
        let plugin = MediaPlugin::new();
        let mut events = plugin.subscribe();
        let (context, sent) = context();

        plugin
            .send_command(&context.sender, "peer", MediaCommand::Next)
            .expect("sends");

        // What was sent is what the peer would receive.
        let packet = {
            let sent = sent.lock().expect("lock");
            sent[0].1.clone()
        };
        plugin.on_packet(&context, &packet).expect("handles");

        assert_eq!(
            events.try_recv().expect("an event"),
            MediaEvent::Command {
                device_id: "peer".to_owned(),
                command: MediaCommand::Next,
            }
        );
    }

    #[test]
    fn an_info_round_trips() {
        let plugin = MediaPlugin::new();
        let mut events = plugin.subscribe();
        let (context, sent) = context();

        let now_playing = NowPlaying {
            title: "Song".to_owned(),
            artist: "Artist".to_owned(),
            album: "Album".to_owned(),
            playing: true,
            position_ms: 12_000,
            duration_ms: 300_000,
        };
        plugin
            .send_info(&context.sender, "peer", &now_playing)
            .expect("sends");

        let packet = {
            let sent = sent.lock().expect("lock");
            sent[0].1.clone()
        };
        plugin.on_packet(&context, &packet).expect("handles");

        assert_eq!(
            events.try_recv().expect("an event"),
            MediaEvent::Info {
                device_id: "peer".to_owned(),
                now_playing,
            }
        );
    }

    #[test]
    fn an_unknown_command_is_ignored() {
        let plugin = MediaPlugin::new();
        let mut events = plugin.subscribe();
        let (context, _sent) = context();

        let mut packet = Packet::data(MEDIA_COMMAND);
        packet.body_mut().insert_str("command", "rewind");

        plugin.on_packet(&context, &packet).expect("handles");

        assert!(events.try_recv().is_err());
    }

    #[test]
    fn a_missing_field_is_read_as_empty() {
        let plugin = MediaPlugin::new();
        let mut events = plugin.subscribe();
        let (context, _sent) = context();

        plugin
            .on_packet(&context, &Packet::data(MEDIA_INFO))
            .expect("handles");

        match events.try_recv().expect("an event") {
            MediaEvent::Info { now_playing, .. } => {
                assert_eq!(now_playing, NowPlaying::default());
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn every_command_round_trips_through_text() {
        for command in [
            MediaCommand::Play,
            MediaCommand::Pause,
            MediaCommand::Next,
            MediaCommand::Previous,
            MediaCommand::Stop,
        ] {
            assert_eq!(MediaCommand::parse(command.as_str()), Some(command));
        }
        assert_eq!(MediaCommand::parse("rewind"), None);
    }

    #[test]
    fn the_plugin_declares_its_capabilities() {
        let plugin = MediaPlugin::new();
        assert_eq!(plugin.id(), "media");
        assert!(plugin.capabilities_in().contains(&MEDIA_INFO));
        assert!(plugin.capabilities_in().contains(&MEDIA_COMMAND));
        assert!(plugin.capabilities_out().contains(&MEDIA_INFO));
        assert!(plugin.capabilities_out().contains(&MEDIA_COMMAND));
    }
}
