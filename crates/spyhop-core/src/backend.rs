// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! What an OS backend gives the agent's HTTP server. The server checks the allowlist before
//! calling in; a backend never sees a unit outside `watch`.

use std::collections::BTreeMap;
use std::future::Future;

use crate::allowlist::UnitRef;
use crate::api::{BackendStatus, Container, LogLine, UnitAction, UnitActionResult, UnitState};

/// Units read in one pass, with what went wrong on the way.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UnitsReport {
    pub units: Vec<UnitState>,
    pub errors: Vec<String>,
}

/// Why a log read failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogsError {
    /// The backend cannot serve logs for this unit (e.g. `user:` units without `systemd.user`).
    Unavailable(String),
    /// Reading failed.
    Failed(String),
}

/// Why a unit action failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlError {
    /// This backend cannot act on the unit (no systemd, no `systemd.user`).
    Unavailable(String),
    /// systemd refused: the agent lacks the privilege (not root, polkit said no).
    Denied(String),
    /// The call failed (no such unit, bus error, ...).
    Failed(String),
}

pub trait Backend: Send + Sync + 'static {
    /// Status of each backend, keyed by name (`systemd`, `systemd_user`, `journal`, `docker`).
    fn health(&self) -> impl Future<Output = BTreeMap<String, BackendStatus>> + Send;

    /// Every loaded unit that matches `watch`.
    fn units(&self) -> impl Future<Output = UnitsReport> + Send;

    /// The last `lines` journal entries of a watched unit, oldest first.
    fn logs(
        &self,
        unit: &UnitRef,
        lines: u32,
    ) -> impl Future<Output = Result<Vec<LogLine>, LogsError>> + Send;

    /// Docker containers: `None` when Docker is not configured, `Some(Err)` when the daemon did
    /// not answer.
    fn containers(&self) -> impl Future<Output = Option<Result<Vec<Container>, String>>> + Send;

    /// Queues `action` on a unit the server already checked against `control` and `watch`,
    /// and waits a few seconds for the job to finish.
    fn control(
        &self,
        unit: &UnitRef,
        action: UnitAction,
    ) -> impl Future<Output = Result<UnitActionResult, ControlError>> + Send;
}
