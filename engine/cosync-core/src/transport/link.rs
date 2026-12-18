//! Choosing which link to use.
//!
//! A device may hold several links to the same peer at once: a direct TCP
//! connection inside the local network and a relay connection over the
//! internet. The selector keeps them all and picks the cheapest one.
//!
//! ```text
//! cost(link) = base_cost(scope) + rtt_ms / 20 + staleness_penalty
//! base_cost: Local = 0     Internet = 500
//! ```
//!
//! A local link always wins while it is healthy, which is what makes CoSync
//! feel like a local application when both devices share a network. When the
//! local link dies the internet link takes over without a visible pause,
//! because it was already warm.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::transport::{Endpoint, Scope, TransportId};

/// How much a link of each scope costs before the latency is taken into
/// account.
pub const BASE_COST_LOCAL: u32 = 0;

/// The extra cost of a link that leaves the local network.
pub const BASE_COST_INTERNET: u32 = 500;

/// How much the latency is divided by when it is turned into a cost.
pub const LATENCY_DIVISOR: u32 = 20;

/// A link that has been idle for longer than this is considered stale.
pub const STALE_AFTER: Duration = Duration::from_secs(60);

/// The penalty a stale link gets.
pub const STALENESS_PENALTY: u32 = 200;

/// The state of one link to a peer.
#[derive(Debug, Clone)]
pub struct LinkState {
    /// Where the peer can be reached.
    pub endpoint: Endpoint,
    /// The last measured round trip time.
    pub rtt: Option<Duration>,
    /// When the link was last heard from.
    pub last_seen: Instant,
}

impl LinkState {
    /// Creates a link state.
    #[must_use]
    pub fn new(endpoint: Endpoint, now: Instant) -> Self {
        Self {
            endpoint,
            rtt: None,
            last_seen: now,
        }
    }

    /// The cost of using this link.
    #[must_use]
    pub fn cost(&self, now: Instant) -> u32 {
        let base = match self.endpoint.scope {
            Scope::Local => BASE_COST_LOCAL,
            Scope::Internet => BASE_COST_INTERNET,
        };

        let latency = self
            .rtt
            .map(|rtt| (rtt.as_millis() as u32) / LATENCY_DIVISOR)
            .unwrap_or(0);

        let staleness = if now.duration_since(self.last_seen) > STALE_AFTER {
            STALENESS_PENALTY
        } else {
            0
        };

        base.saturating_add(latency).saturating_add(staleness)
    }

    /// Whether the link is alive.
    #[must_use]
    pub fn is_fresh(&self, now: Instant) -> bool {
        now.duration_since(self.last_seen) <= STALE_AFTER
    }
}

/// Picks the best link to each peer.
#[derive(Debug, Default)]
pub struct LinkSelector {
    links: HashMap<String, Vec<LinkState>>,
}

impl LinkSelector {
    /// An empty selector.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a link, replacing an older one to the same address.
    pub fn upsert(&mut self, device_id: &str, endpoint: Endpoint, now: Instant) {
        let entries = self.links.entry(device_id.to_owned()).or_default();

        // The round trip time is read before the old entry is dropped, so an
        // announcement that repeats an address does not lose the measurement.
        let previous_rtt = entries
            .iter()
            .find(|state| state.endpoint.addr == endpoint.addr)
            .and_then(|state| state.rtt);

        entries.retain(|state| state.endpoint.addr != endpoint.addr);

        let mut state = LinkState::new(endpoint, now);
        state.rtt = previous_rtt;

        entries.push(state);
    }

    /// Removes a link.
    pub fn remove(&mut self, device_id: &str, addr: std::net::SocketAddr) {
        if let Some(entries) = self.links.get_mut(device_id) {
            entries.retain(|state| state.endpoint.addr != addr);
            if entries.is_empty() {
                self.links.remove(device_id);
            }
        }
    }

    /// Removes every link to a peer.
    pub fn remove_device(&mut self, device_id: &str) {
        self.links.remove(device_id);
    }

    /// Records a round trip time.
    pub fn record_rtt(&mut self, device_id: &str, addr: std::net::SocketAddr, rtt: Duration) {
        if let Some(entries) = self.links.get_mut(device_id) {
            if let Some(state) = entries.iter_mut().find(|s| s.endpoint.addr == addr) {
                state.rtt = Some(rtt);
                state.last_seen = Instant::now();
            }
        }
    }

    /// Marks a link as heard from.
    pub fn touch(&mut self, device_id: &str, addr: std::net::SocketAddr) {
        if let Some(entries) = self.links.get_mut(device_id) {
            if let Some(state) = entries.iter_mut().find(|s| s.endpoint.addr == addr) {
                state.last_seen = Instant::now();
            }
        }
    }

    /// The best link to a peer.
    #[must_use]
    pub fn best(&self, device_id: &str) -> Option<&LinkState> {
        let now = Instant::now();
        self.links
            .get(device_id)?
            .iter()
            .filter(|state| state.is_fresh(now))
            .min_by_key(|state| state.cost(now))
    }

    /// Every link to a peer, cheapest first.
    #[must_use]
    pub fn links(&self, device_id: &str) -> Vec<&LinkState> {
        let now = Instant::now();
        let mut states: Vec<&LinkState> = self
            .links
            .get(device_id)
            .map(|entries| entries.iter().filter(|state| state.is_fresh(now)).collect())
            .unwrap_or_default();

        states.sort_by_key(|state| state.cost(now));
        states
    }

    /// The identifiers of every peer we have a link to.
    #[must_use]
    pub fn devices(&self) -> Vec<&str> {
        self.links.keys().map(String::as_str).collect()
    }

    /// Whether we hold any link to a peer.
    #[must_use]
    pub fn has(&self, device_id: &str) -> bool {
        self.links
            .get(device_id)
            .is_some_and(|entries| !entries.is_empty())
    }

    /// The number of links to a peer.
    #[must_use]
    pub fn count(&self, device_id: &str) -> usize {
        self.links.get(device_id).map_or(0, Vec::len)
    }

    /// Whether a transport is present among the links.
    #[must_use]
    pub fn has_transport(&self, device_id: &str, transport: TransportId) -> bool {
        self.links
            .get(device_id)
            .is_some_and(|entries| entries.iter().any(|s| s.endpoint.transport == transport))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    fn endpoint(port: u16, scope: Scope) -> Endpoint {
        Endpoint::new(
            TransportId::Lan,
            SocketAddr::from(([192, 168, 1, 10], port)),
            scope,
        )
    }

    #[test]
    fn a_local_link_is_cheaper_than_an_internet_link() {
        let now = Instant::now();
        let local = LinkState::new(endpoint(1, Scope::Local), now);
        let internet = LinkState::new(endpoint(2, Scope::Internet), now);

        assert!(local.cost(now) < internet.cost(now));
    }

    #[test]
    fn the_selector_prefers_the_local_link() {
        let mut selector = LinkSelector::new();
        let now = Instant::now();

        selector.upsert("peer", endpoint(1, Scope::Internet), now);
        selector.upsert("peer", endpoint(2, Scope::Local), now);

        let best = selector.best("peer").expect("a link");
        assert_eq!(best.endpoint.scope, Scope::Local);
    }

    #[test]
    fn the_selector_falls_back_to_the_internet_link() {
        let mut selector = LinkSelector::new();
        let now = Instant::now();

        selector.upsert("peer", endpoint(1, Scope::Internet), now);
        selector.upsert("peer", endpoint(2, Scope::Local), now);

        // The local link goes stale.
        if let Some(entries) = selector.links.get_mut("peer") {
            entries[1].last_seen = now - STALE_AFTER - Duration::from_secs(1);
        }

        let best = selector.best("peer").expect("a link");
        assert_eq!(best.endpoint.scope, Scope::Internet);
    }

    #[test]
    fn latency_makes_a_slower_link_more_expensive() {
        let now = Instant::now();
        let mut fast = LinkState::new(endpoint(1, Scope::Local), now);
        let mut slow = LinkState::new(endpoint(2, Scope::Local), now);

        fast.rtt = Some(Duration::from_millis(5));
        slow.rtt = Some(Duration::from_millis(200));

        assert!(fast.cost(now) < slow.cost(now));
    }

    #[test]
    fn a_stale_link_costs_more() {
        let now = Instant::now();
        let fresh = LinkState::new(endpoint(1, Scope::Local), now);
        let mut stale = LinkState::new(endpoint(2, Scope::Local), now);

        stale.last_seen = now - STALE_AFTER - Duration::from_secs(1);

        assert!(fresh.cost(now) < stale.cost(now));
    }

    #[test]
    fn removing_a_link_leaves_the_others() {
        let mut selector = LinkSelector::new();
        let now = Instant::now();

        selector.upsert("peer", endpoint(1, Scope::Local), now);
        selector.upsert("peer", endpoint(2, Scope::Internet), now);
        assert_eq!(selector.count("peer"), 2);

        selector.remove("peer", endpoint(1, Scope::Local).addr);
        assert_eq!(selector.count("peer"), 1);
        assert!(selector.has("peer"));
    }

    #[test]
    fn removing_the_last_link_drops_the_peer() {
        let mut selector = LinkSelector::new();
        let now = Instant::now();

        selector.upsert("peer", endpoint(1, Scope::Local), now);
        selector.remove("peer", endpoint(1, Scope::Local).addr);

        assert!(!selector.has("peer"));
        assert!(selector.best("peer").is_none());
    }

    #[test]
    fn upserting_the_same_address_replaces_it() {
        let mut selector = LinkSelector::new();
        let now = Instant::now();

        selector.upsert("peer", endpoint(1, Scope::Local), now);
        selector.upsert("peer", endpoint(1, Scope::Local), now);

        assert_eq!(selector.count("peer"), 1);
    }

    #[test]
    fn a_recorded_round_trip_time_is_kept_across_an_update() {
        let mut selector = LinkSelector::new();
        let now = Instant::now();
        let addr = endpoint(1, Scope::Local).addr;

        selector.upsert("peer", endpoint(1, Scope::Local), now);
        selector.record_rtt("peer", addr, Duration::from_millis(42));

        selector.upsert("peer", endpoint(1, Scope::Local), now);

        let state = selector.best("peer").expect("a link");
        assert_eq!(state.rtt, Some(Duration::from_millis(42)));
    }
}
