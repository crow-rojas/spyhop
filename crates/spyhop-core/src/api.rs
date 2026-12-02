// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! JSON types of the agent API (`/api/v1`, spec §5). Shared by the agent, its peer client and
//! tests; the plugin worker reads the same shapes.
//!
//! Times are microseconds since the Unix epoch (`*_usec`), as systemd and the journal report
//! them; `None` when systemd reports 0 (never happened).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::allowlist::Manager;
use crate::config::Os;

/// State of one backend of an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendState {
    Ok,
    /// Working with reduced features; `detail` in [`BackendStatus`] says why.
    Degraded,
    /// Not configured, or not reachable.
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendStatus {
    pub state: BackendState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl BackendStatus {
    pub fn ok() -> Self {
        BackendStatus {
            state: BackendState::Ok,
            detail: None,
        }
    }
    pub fn off(detail: impl Into<String>) -> Self {
        BackendStatus {
            state: BackendState::Off,
            detail: Some(detail.into()),
        }
    }
    pub fn degraded(detail: impl Into<String>) -> Self {
        BackendStatus {
            state: BackendState::Degraded,
            detail: Some(detail.into()),
        }
    }
}

/// `GET /api/v1/health`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Health {
    pub version: String,
    pub machine: String,
    /// Keyed by backend: `systemd`, `systemd_user`, `journal`, ...
    pub backends: BTreeMap<String, BackendStatus>,
}

/// `GET /api/v1/machine`: this machine's live state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineState {
    pub name: String,
    pub os: Os,
    pub version: String,
    /// Watched units that are loaded, sorted by name.
    pub units: Vec<UnitState>,
    /// Problems reading state (a manager that did not answer, ...). Empty when all is well.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

/// One systemd unit (spec §6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnitState {
    /// As written in `fleet.toml`: `x.service`, or `user:x.service` for the user manager.
    pub name: String,
    pub manager: Manager,
    pub description: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    /// `Result` of services and timers (`success`, `exit-code`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// Services: exit status of the main process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exec_main_status: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_enter_usec: Option<u64>,
    /// Timers: next elapse, wall clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_elapse_usec: Option<u64>,
    /// Timers: last trigger, wall clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_trigger_usec: Option<u64>,
    /// May be started, stopped and restarted (matches `control` and `watch`).
    pub controllable: bool,
    /// Counts as a failure for the traffic light.
    pub failed: bool,
}

impl UnitState {
    /// Spec §6: failed when systemd says so, or when the unit's `Result` is not `success`
    /// (a service whose main process exited non-zero has `Result=exit-code`).
    pub fn compute_failed(active_state: &str, result: Option<&str>) -> bool {
        active_state == "failed" || result.is_some_and(|r| r != "success")
    }
}

/// `GET /api/v1/fleet`: this machine plus its peers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fleet {
    pub machines: Vec<FleetEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FleetEntry {
    pub name: String,
    pub url: String,
    pub reachable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One journal entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogLine {
    pub time_usec: u64,
    /// syslog priority, 0 (emerg) to 7 (debug).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub message: String,
    /// Journal cursor, to resume after this line later (`--after-cursor`).
    pub cursor: String,
}

/// `GET /api/v1/units/{unit}/logs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Logs {
    pub unit: String,
    pub lines: Vec<LogLine>,
}

/// Error body of every non-2xx answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}
