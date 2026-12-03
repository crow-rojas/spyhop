// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! The peer client behind `GET /api/v1/fleet` (spec §5): each peer's `/api/v1/machine`, fetched
//! in parallel over its `tailscale serve` URL with a 2 s timeout. A peer that does not answer in
//! time, refuses, or answers with an error is marked unreachable with the reason; it never
//! fails the whole fleet answer.
//!
//! Peers are asked for `/machine`, never `/fleet`, so fan-out is one hop and cannot loop.
//! Identity is `tailscale serve`'s: the peer sees this device's owner in `Tailscale-User-Login`
//! (spec D3), so the peer's `[auth].allow` must list the owner of this machine.

use std::time::{Duration, Instant};

use spyhop_core::api::{FleetEntry, MachineState};
use spyhop_core::config::Fleet as FleetConfig;
use tokio::task::JoinSet;

/// How long a peer has to answer (spec §5).
pub const TIMEOUT: Duration = Duration::from_secs(2);

/// One peer, as `fleet.toml` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub name: String,
    /// Its serve URL, `https://<host>.<tailnet>.ts.net`.
    pub url: String,
}

/// `[machines.<me>].peers`, resolved to URLs, in config order. Validation guarantees every
/// name is a machine of the file.
pub fn from_config(fleet: &FleetConfig, me: &str) -> Vec<Peer> {
    let Some(machine) = fleet.machines.get(me) else {
        return Vec::new();
    };
    machine
        .peers
        .iter()
        .filter(|p| p.as_str() != me)
        .filter_map(|p| {
            fleet.machines.get(p).map(|m| Peer {
                name: p.clone(),
                url: m.url.clone(),
            })
        })
        .collect()
}

/// HTTP client for peers.
#[derive(Clone)]
pub struct PeerClient {
    client: reqwest::Client,
    timeout: Duration,
    /// Tests reach each peer on its own Unix socket instead of over the tailnet.
    #[cfg(test)]
    sockets: std::collections::HashMap<String, reqwest::Client>,
}

impl PeerClient {
    pub fn new() -> Result<PeerClient, String> {
        Ok(PeerClient {
            client: builder()
                .build()
                .map_err(|e| format!("peer HTTP client: {e}"))?,
            timeout: TIMEOUT,
            #[cfg(test)]
            sockets: Default::default(),
        })
    }

    /// Test transport: requests to `peer` go to the Unix socket `path` with `login` in
    /// `Tailscale-User-Login`, as `tailscale serve` would add it.
    #[cfg(all(test, unix))]
    pub fn with_socket(mut self, peer: &str, path: &std::path::Path, login: &str) -> Self {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            crate::server::LOGIN_HEADER,
            login.parse().expect("a valid header value"),
        );
        let client = builder()
            .unix_socket(path)
            .default_headers(headers)
            .build()
            .expect("test client");
        self.sockets.insert(peer.to_owned(), client);
        self
    }

    #[cfg(all(test, unix))]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn client_for(&self, _peer: &Peer) -> &reqwest::Client {
        #[cfg(test)]
        if let Some(c) = self.sockets.get(&_peer.name) {
            return c;
        }
        &self.client
    }

    /// Every peer at once; the answer keeps the order of `peers`.
    pub async fn fetch_all(&self, peers: &[Peer]) -> Vec<FleetEntry> {
        let mut set = JoinSet::new();
        for (i, peer) in peers.iter().enumerate() {
            let this = self.clone();
            let peer = peer.clone();
            set.spawn(async move { (i, this.fetch(&peer).await) });
        }
        let mut out: Vec<Option<FleetEntry>> = vec![None; peers.len()];
        while let Some(joined) = set.join_next().await {
            if let Ok((i, entry)) = joined {
                out[i] = Some(entry);
            }
        }
        out.into_iter()
            .zip(peers)
            .map(|(entry, peer)| {
                entry.unwrap_or_else(|| unreachable(peer, "peer request panicked".into(), None))
            })
            .collect()
    }

    /// One peer's `/api/v1/machine`.
    pub async fn fetch(&self, peer: &Peer) -> FleetEntry {
        let started = Instant::now();
        let result = tokio::time::timeout(self.timeout, self.get_machine(peer)).await;
        let latency = Some(started.elapsed().as_millis() as u64);
        let result = match result {
            Ok(r) => r,
            Err(_) => Err(format!("no answer within {} ms", self.timeout.as_millis())),
        };
        match result {
            Ok(machine) if machine.name != peer.name => unreachable(
                peer,
                format!(
                    "{} answered as machine {:?}: check its fleet.toml or --machine",
                    peer.url, machine.name
                ),
                latency,
            ),
            Ok(machine) => FleetEntry {
                name: peer.name.clone(),
                url: peer.url.clone(),
                reachable: true,
                machine: Some(machine),
                error: None,
                latency_ms: latency,
            },
            Err(e) => {
                tracing::debug!(peer = peer.name, "unreachable: {e}");
                unreachable(peer, e, latency)
            }
        }
    }

    async fn get_machine(&self, peer: &Peer) -> Result<MachineState, String> {
        let url = format!("{}/api/v1/machine", peer.url.trim_end_matches('/'));
        let res = self
            .client_for(peer)
            .get(&url)
            .send()
            .await
            .map_err(|e| describe(&e))?;
        let status = res.status();
        if !status.is_success() {
            // The peer's own error text when it sent one (403: this login is not allowed there).
            let detail = res
                .json::<spyhop_core::api::ApiError>()
                .await
                .map(|e| format!(": {}", e.error))
                .unwrap_or_default();
            return Err(format!("HTTP {status}{detail}"));
        }
        res.json::<MachineState>()
            .await
            .map_err(|e| format!("bad answer: {}", describe(&e)))
    }
}

impl PeerClient {
    /// `POST /api/v1/game-mode {mode}` to every peer at once (spec §9), in the order of `peers`.
    pub async fn post_game_mode_all(
        &self,
        peers: &[Peer],
        mode: spyhop_core::api::GameModeSetting,
    ) -> Vec<(Peer, Result<(), String>)> {
        let mut set = JoinSet::new();
        for (i, peer) in peers.iter().enumerate() {
            let this = self.clone();
            let peer = peer.clone();
            set.spawn(async move {
                let r = tokio::time::timeout(this.timeout * 5, this.post_game_mode(&peer, mode))
                    .await
                    .unwrap_or_else(|_| Err("no answer in time".into()));
                (i, peer, r)
            });
        }
        let mut out = Vec::with_capacity(peers.len());
        while let Some(joined) = set.join_next().await {
            if let Ok(entry) = joined {
                out.push(entry);
            }
        }
        out.sort_by_key(|(i, ..)| *i);
        out.into_iter().map(|(_, p, r)| (p, r)).collect()
    }

    async fn post_game_mode(
        &self,
        peer: &Peer,
        mode: spyhop_core::api::GameModeSetting,
    ) -> Result<(), String> {
        let url = format!("{}/api/v1/game-mode", peer.url.trim_end_matches('/'));
        let res = self
            .client_for(peer)
            .post(&url)
            // Pausing a peer waits for its systemd jobs; allow more than a read.
            .timeout(self.timeout * 5)
            .json(&spyhop_core::api::GameModeRequest { mode })
            .send()
            .await
            .map_err(|e| describe(&e))?;
        let status = res.status();
        if status.is_success() {
            return Ok(());
        }
        let detail = res
            .json::<spyhop_core::api::ApiError>()
            .await
            .map(|e| format!(": {}", e.error))
            .unwrap_or_default();
        Err(format!("HTTP {status}{detail}"))
    }
}

fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .connect_timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("spyhop/", env!("CARGO_PKG_VERSION")))
}

fn unreachable(peer: &Peer, error: String, latency_ms: Option<u64>) -> FleetEntry {
    FleetEntry {
        name: peer.name.clone(),
        url: peer.url.clone(),
        reachable: false,
        machine: None,
        error: Some(error),
        latency_ms,
    }
}

/// reqwest's error with its causes, which carry the useful part ("connection refused").
fn describe(e: &reqwest::Error) -> String {
    let mut s = if e.is_timeout() {
        "timed out".to_owned()
    } else if e.is_connect() {
        "cannot connect".to_owned()
    } else {
        e.to_string()
    };
    let mut source = std::error::Error::source(e);
    while let Some(cause) = source {
        let text = cause.to_string();
        if !s.contains(&text) {
            s.push_str(": ");
            s.push_str(&text);
        }
        source = cause.source();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peers_from_the_worked_example() {
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/fleet.toml"
        ))
        .unwrap();
        let fleet = FleetConfig::parse(&text).unwrap();
        let peers = from_config(&fleet, "crowpc-dev");
        let names: Vec<_> = peers.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["crowpc", "mac"]);
        assert_eq!(peers[0].url, fleet.machines["crowpc"].url);
        assert!(from_config(&fleet, "nope").is_empty());
    }
}
