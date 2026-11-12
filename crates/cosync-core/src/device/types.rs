//! Device types and pairing states.

use std::fmt;

/// The kind of device on the other end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DeviceType {
    /// A desktop computer.
    Desktop,
    /// A laptop.
    Laptop,
    /// A phone.
    Phone,
    /// A tablet.
    Tablet,
    /// A television.
    Tv,
    /// Anything we could not classify.
    #[default]
    Unknown,
}

impl DeviceType {
    /// Every known device type.
    pub const ALL: [DeviceType; 6] = [
        DeviceType::Desktop,
        DeviceType::Laptop,
        DeviceType::Phone,
        DeviceType::Tablet,
        DeviceType::Tv,
        DeviceType::Unknown,
    ];

    /// The wire representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            DeviceType::Desktop => "desktop",
            DeviceType::Laptop => "laptop",
            DeviceType::Phone => "phone",
            DeviceType::Tablet => "tablet",
            DeviceType::Tv => "tv",
            DeviceType::Unknown => "unknown",
        }
    }

    /// Parses the wire representation.
    ///
    /// Unknown values map to [`DeviceType::Unknown`] rather than failing: a
    /// newer peer may send a type this build does not know, and refusing the
    /// whole connection over a cosmetic detail would be unhelpful.
    #[must_use]
    pub fn parse(value: &str) -> Self {
        match value {
            "desktop" => DeviceType::Desktop,
            "laptop" => DeviceType::Laptop,
            "phone" | "smartphone" => DeviceType::Phone,
            "tablet" => DeviceType::Tablet,
            "tv" => DeviceType::Tv,
            _ => DeviceType::Unknown,
        }
    }
}

impl std::str::FromStr for DeviceType {
    type Err = std::convert::Infallible;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ok(DeviceType::parse(value))
    }
}

impl fmt::Display for DeviceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where a device is in the pairing process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PairState {
    /// The devices have never been paired.
    #[default]
    NotPaired,
    /// We asked the peer to pair and are waiting for an answer.
    Requested,
    /// The peer asked us to pair and is waiting for an answer.
    RequestedByPeer,
    /// The devices are paired and the peer's keys are pinned.
    Paired,
}

impl PairState {
    /// The wire representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            PairState::NotPaired => "not_paired",
            PairState::Requested => "requested",
            PairState::RequestedByPeer => "requested_by_peer",
            PairState::Paired => "paired",
        }
    }

    /// Whether the peer's keys are pinned.
    #[must_use]
    pub const fn is_paired(self) -> bool {
        matches!(self, PairState::Paired)
    }
}

impl fmt::Display for PairState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_types_round_trip() {
        for kind in DeviceType::ALL {
            assert_eq!(DeviceType::parse(kind.as_str()), kind);
        }
    }

    #[test]
    fn unknown_device_types_do_not_fail() {
        assert_eq!(DeviceType::parse("toaster"), DeviceType::Unknown);
        assert_eq!(DeviceType::parse(""), DeviceType::Unknown);
    }

    #[test]
    fn smartphone_is_accepted_for_phone() {
        assert_eq!(DeviceType::parse("smartphone"), DeviceType::Phone);
    }

    #[test]
    fn only_paired_counts_as_paired() {
        assert!(PairState::Paired.is_paired());
        assert!(!PairState::NotPaired.is_paired());
        assert!(!PairState::Requested.is_paired());
        assert!(!PairState::RequestedByPeer.is_paired());
    }
}
