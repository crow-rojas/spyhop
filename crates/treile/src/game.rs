// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Game mode on one agent (spec §9, plan task 8), the same code on every OS:
//!
//! - **Detector** (the `[game_mode].detect_on` machine): samples the backend's game signal every
//!   2 s through [`Detector`]'s hysteresis, pauses its own `pause_tasks`, and tells each of its
//!   `game_mode.peers` `on` (renewed every 60 s) or `off`. A person's `on`/`off` wins until `auto`.
//! - **Peer**: pauses when told `on`, for a lease of 5 minutes that each `on` renews; `off`, `auto`
//!   or a lapsed lease restores. A crashed or unreachable detector never leaves work paused.
//!
//! Every step is written to the state file (`game-mode.json`) before it is done, and restore
//! undoes exactly the recorded steps; an agent that starts with a non-empty file restores it, so a
//! crash mid-game loses nothing. Pausing is refused when the file cannot be written.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use treile_core::api::{
    GameModeRole, GameModeSetting, GameModeSource, GameModeStatus, PauseAction, PauseKind,
};
use treile_core::backend::Backend;
use treile_core::config::{Fleet, GameMode as GameConfig};
use treile_core::game::{Detector, is_game};

use crate::peers::{Peer, PeerClient};

/// How often the detector samples (spec §14: Windows sends no event when full screen starts).
pub const SAMPLE: Duration = Duration::from_secs(2);
/// The detector re-sends `on` this often while on.
pub const RENEW: Duration = Duration::from_secs(60);
/// A peer restores by itself after this long without `on`.
pub const LEASE: Duration = Duration::from_secs(5 * 60);
/// How often a peer checks its lease.
pub const LEASE_CHECK: Duration = Duration::from_secs(10);

pub const STATE_FILE: &str = "game-mode.json";

/// `$STATE_DIRECTORY` (systemd `StateDirectory=treile`), else the platform's state directory.
pub fn state_dir() -> PathBuf {
    if let Some(dir) = std::env::var("STATE_DIRECTORY")
        .ok()
        .and_then(|d| d.split(':').next().map(str::to_owned))
        .filter(|d| !d.is_empty())
    {
        return PathBuf::from(dir);
    }
    if cfg!(windows) {
        let base = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
        PathBuf::from(base).join("Treile")
    } else {
        PathBuf::from("/var/lib/treile")
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The state file: what is paused right now, in the order it was paused.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct StateFile {
    paused: Vec<PauseAction>,
}

fn read_state(path: &Path) -> Result<Vec<PauseAction>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<StateFile>(&bytes)
            .map(|s| s.paused)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Written to a temporary file and renamed, so a crash leaves the old or the new list.
fn write_state(path: &Path, paused: &[PauseAction]) -> Result<(), String> {
    if paused.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("{}: {e}", path.display()))
            }
            _ => Ok(()),
        };
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(&StateFile {
        paused: paused.to_vec(),
    })
    .expect("serializable");
    std::fs::write(&tmp, body).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// What one agent does for game mode.
pub struct Game {
    pub role: GameModeRole,
    /// The `detect_on` machine.
    detector_name: Option<String>,
    config: Option<GameConfig>,
    /// Detector: the peers to tell.
    peers: Vec<Peer>,
    client: PeerClient,
    state_path: PathBuf,
    inner: Mutex<Inner>,
}

struct Inner {
    on: bool,
    source: GameModeSource,
    since_ms: Option<u64>,
    lease_until_ms: Option<u64>,
    paused: Vec<PauseAction>,
    errors: Vec<String>,
    detector: Option<Detector>,
    last_announce_ms: Option<u64>,
}

impl Game {
    /// `None` when this machine takes no part in game mode.
    pub fn from_config(
        fleet: &Fleet,
        me: &str,
        client: PeerClient,
        state_dir: &Path,
    ) -> Option<Game> {
        let config = fleet.game_mode.clone();
        let machine = fleet.machines.get(me)?;
        let local = machine.game_mode.as_ref();
        let is_detector = config.as_ref().is_some_and(|g| g.detect_on == me);
        let told_by_detector = config
            .as_ref()
            .and_then(|g| fleet.machines.get(&g.detect_on))
            .and_then(|d| d.game_mode.as_ref())
            .is_some_and(|g| g.peers.iter().any(|p| p == me));
        let pauses_something = local.is_some_and(|g| {
            !g.pause_tasks.is_empty() || !g.pause_timers.is_empty() || !g.freeze_units.is_empty()
        });
        if !is_detector && !told_by_detector && !pauses_something {
            return None;
        }
        let peers = if is_detector {
            local
                .map(|g| g.peers.as_slice())
                .unwrap_or_default()
                .iter()
                .filter_map(|p| {
                    fleet.machines.get(p).map(|m| Peer {
                        name: p.clone(),
                        url: m.url.clone(),
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        Some(Game::new(
            if is_detector {
                GameModeRole::Detector
            } else {
                GameModeRole::Peer
            },
            config,
            peers,
            client,
            state_dir.join(STATE_FILE),
        ))
    }

    pub fn new(
        role: GameModeRole,
        config: Option<GameConfig>,
        peers: Vec<Peer>,
        client: PeerClient,
        state_path: PathBuf,
    ) -> Game {
        let detector = (role == GameModeRole::Detector)
            .then(|| config.as_ref().map(Detector::new))
            .flatten();
        Game {
            role,
            detector_name: config.as_ref().map(|g| g.detect_on.clone()),
            config,
            peers,
            client,
            state_path,
            inner: Mutex::new(Inner {
                on: false,
                source: GameModeSource::Auto,
                since_ms: None,
                lease_until_ms: None,
                paused: Vec::new(),
                errors: Vec::new(),
                detector,
                last_announce_ms: None,
            }),
        }
    }

    pub async fn status(&self) -> GameModeStatus {
        let inner = self.inner.lock().await;
        GameModeStatus {
            role: self.role,
            state: if inner.on {
                GameModeSetting::On
            } else {
                GameModeSetting::Off
            },
            source: inner.source,
            detector: self.detector_name.clone(),
            since_ms: inner.since_ms,
            lease_until_ms: inner.lease_until_ms,
            paused: inner.paused.clone(),
            errors: inner.errors.clone(),
        }
    }

    /// On start: undo whatever a previous run left paused (spec §9, crash safety).
    pub async fn recover<B: Backend>(&self, backend: &B) {
        let mut inner = self.inner.lock().await;
        match read_state(&self.state_path) {
            Ok(paused) if paused.is_empty() => {}
            Ok(paused) => {
                tracing::warn!(
                    steps = paused.len(),
                    "game mode: restoring what a previous run left paused"
                );
                inner.paused = paused;
                self.release(backend, &mut inner, now_ms()).await;
            }
            Err(e) => {
                tracing::error!("game mode state file unreadable, nothing restored: {e}");
                inner.errors = vec![format!("state file unreadable: {e}")];
            }
        }
    }

    /// `POST /api/v1/game-mode`. On a peer, `on` pauses and renews the lease, `off` and `auto`
    /// restore. On the detector it sets the manual override (or `auto`) and acts on the result.
    pub async fn request<B: Backend>(
        &self,
        backend: &B,
        setting: GameModeSetting,
    ) -> GameModeStatus {
        self.request_at(backend, setting, now_ms()).await;
        self.status().await
    }

    async fn request_at<B: Backend>(&self, backend: &B, setting: GameModeSetting, now: u64) {
        match self.role {
            GameModeRole::Peer => {
                let mut inner = self.inner.lock().await;
                if setting == GameModeSetting::On {
                    inner.lease_until_ms = Some(now + LEASE.as_millis() as u64);
                    inner.source = GameModeSource::Peer;
                    self.engage(backend, &mut inner, now).await;
                } else {
                    self.release(backend, &mut inner, now).await;
                }
            }
            GameModeRole::Detector => {
                {
                    let mut inner = self.inner.lock().await;
                    if let Some(d) = inner.detector.as_mut() {
                        d.set(setting);
                    }
                }
                self.evaluate(backend, now).await;
            }
        }
    }

    /// Detector: one sample of the backend's signal.
    pub async fn sample<B: Backend>(&self, backend: &B) {
        let signal = backend.game_signal().await.unwrap_or_default();
        let game = self.config.as_ref().is_some_and(|c| is_game(c, &signal));
        self.observe_at(backend, game, now_ms()).await;
    }

    async fn observe_at<B: Backend>(&self, backend: &B, game: bool, now: u64) {
        {
            let mut inner = self.inner.lock().await;
            if let Some(d) = inner.detector.as_mut() {
                d.observe(now, game);
            }
        }
        self.evaluate(backend, now).await;
    }

    /// Detector: acts when the decision changed, and renews peers' leases while on.
    async fn evaluate<B: Backend>(&self, backend: &B, now: u64) {
        let announce = {
            let mut inner = self.inner.lock().await;
            let Some(d) = inner.detector.as_ref() else {
                return;
            };
            let (want, source) = (d.is_on(), d.source());
            inner.source = source;
            if want != inner.on {
                tracing::info!(on = want, ?source, "game mode");
                if want {
                    self.engage(backend, &mut inner, now).await;
                } else {
                    self.release(backend, &mut inner, now).await;
                }
                Some(want)
            } else if !want {
                self.retry_restore(backend, &mut inner).await;
                None
            } else if inner
                    .last_announce_ms
                    .is_none_or(|t| now.saturating_sub(t) >= RENEW.as_millis() as u64)
            {
                Some(true)
            } else {
                None
            }
        };
        if let Some(on) = announce {
            self.announce(on, now).await;
        }
    }

    /// Detector: tells every peer, in parallel; failures are reported, not retried here (the
    /// next renewal is).
    async fn announce(&self, on: bool, now: u64) {
        let setting = if on {
            GameModeSetting::On
        } else {
            GameModeSetting::Off
        };
        let results = self.client.post_game_mode_all(&self.peers, setting).await;
        let mut inner = self.inner.lock().await;
        inner.last_announce_ms = Some(now);
        inner.errors.retain(|e| !e.starts_with("peer "));
        for (peer, result) in results {
            if let Err(e) = result {
                tracing::warn!(peer = peer.name, "game mode {setting:?} not taken: {e}");
                inner.errors.push(format!("peer {}: {e}", peer.name));
            }
        }
    }

    /// Peer: restores when the lease lapsed.
    pub async fn check_lease<B: Backend>(&self, backend: &B) {
        self.check_lease_at(backend, now_ms()).await;
    }

    async fn check_lease_at<B: Backend>(&self, backend: &B, now: u64) {
        let mut inner = self.inner.lock().await;
        if inner.on && inner.lease_until_ms.is_some_and(|until| now >= until) {
            tracing::warn!("game mode lease lapsed: the detector went quiet; restoring");
            self.release(backend, &mut inner, now).await;
        } else {
            self.retry_restore(backend, &mut inner).await;
        }
    }

    /// Pauses what is running now and not yet paused: recorded first, then done.
    async fn engage<B: Backend>(&self, backend: &B, inner: &mut Inner, now: u64) {
        inner.errors.retain(|e| e.starts_with("peer "));
        if !inner.on {
            inner.since_ms = Some(now);
        }
        inner.on = true;
        let targets = match backend.pause_targets().await {
            Ok(t) => t,
            Err(e) => {
                inner.errors.push(format!("listing what to pause: {e}"));
                return;
            }
        };
        let new: Vec<PauseAction> = targets
            .into_iter()
            .filter(|a| !inner.paused.contains(a))
            .collect();
        if new.is_empty() {
            return;
        }
        let mut record = inner.paused.clone();
        record.extend(new.iter().cloned());
        if let Err(e) = write_state(&self.state_path, &record) {
            tracing::error!("game mode: not pausing, the state file cannot be written: {e}");
            inner.errors.push(format!("not paused, state file: {e}"));
            return;
        }
        inner.paused = record;
        for action in &new {
            match backend.pause(action).await {
                Ok(()) => {
                    tracing::info!(unit = action.unit, kind = ?action.kind, "game mode: paused")
                }
                Err(e) => {
                    tracing::warn!(unit = action.unit, "game mode: pause failed: {e}");
                    inner.errors.push(format!("pause {}: {e}", action.unit));
                }
            }
        }
    }

    /// Undoes every recorded step: services and tasks first, then timers (a timer started
    /// before its frozen service is thawed could fire into it).
    async fn release<B: Backend>(&self, backend: &B, inner: &mut Inner, now: u64) {
        inner.errors.retain(|e| e.starts_with("peer "));
        if inner.on {
            inner.since_ms = Some(now);
        }
        inner.on = false;
        inner.lease_until_ms = None;
        if self.role == GameModeRole::Peer {
            inner.source = GameModeSource::Auto;
        }
        self.restore(backend, inner).await;
    }

    /// Restores every recorded step, services and tasks first, then timers (a timer started
    /// before its frozen service is thawed could fire into it). A step that fails stays recorded,
    /// in memory and in the state file, and is retried on the next tick.
    async fn restore<B: Backend>(&self, backend: &B, inner: &mut Inner) {
        let mut steps = std::mem::take(&mut inner.paused);
        steps.sort_by_key(|a| a.kind == PauseKind::StopTimer);
        let mut failed = Vec::new();
        for action in steps {
            match backend.resume(&action).await {
                Ok(()) => {
                    tracing::info!(unit = action.unit, kind = ?action.kind, "game mode: restored")
                }
                Err(e) => {
                    tracing::warn!(unit = action.unit, "game mode: restore failed: {e}");
                    inner.errors.push(format!("restore {}: {e}", action.unit));
                    failed.push(action);
                }
            }
        }
        if let Err(e) = write_state(&self.state_path, &failed) {
            inner.errors.push(format!("state file: {e}"));
        }
        inner.paused = failed;
    }

    /// Off, with steps a previous restore could not undo: tries them again.
    async fn retry_restore<B: Backend>(&self, backend: &B, inner: &mut Inner) {
        if !inner.on && !inner.paused.is_empty() {
            inner.errors.retain(|e| e.starts_with("peer "));
            self.restore(backend, inner).await;
        }
    }
}

/// Runs the agent's game mode: recovery once, then the detector's sampling or the peer's lease
/// check, forever.
pub async fn run<B: Backend>(app: Arc<crate::server::App<B>>) {
    let Some(game) = app.game.clone() else {
        return;
    };
    game.recover(&app.backend).await;
    let period = match game.role {
        GameModeRole::Detector => SAMPLE,
        GameModeRole::Peer => LEASE_CHECK,
    };
    let mut tick = tokio::time::interval(period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        match game.role {
            GameModeRole::Detector => game.sample(&app.backend).await,
            GameModeRole::Peer => game.check_lease(&app.backend).await,
        }
    }
}

#[cfg(test)]
mod tests;
