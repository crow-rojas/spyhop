// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! What an OS backend gives the agent's HTTP server. The server checks the allowlist before
//! calling in; a backend never sees a unit outside `watch`.

use std::collections::BTreeMap;
use std::future::Future;

use crate::allowlist::UnitRef;
use crate::api::{
    ApplyReport, BackendStatus, Container, GameSignal, LogLine, PauseAction, TaskAction,
    TaskActionResult, UnitAction, UnitActionResult, UnitState, WindowsReport,
};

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

    /// Game detection's current sample (spec §9); `None` where this OS does not detect.
    fn game_signal(&self) -> impl Future<Output = Option<GameSignal>> + Send {
        async { None }
    }

    /// What game mode would pause now: running things that match this machine's
    /// `[game_mode]` lists (active timers, running services, running tasks).
    fn pause_targets(&self) -> impl Future<Output = Result<Vec<PauseAction>, String>> + Send {
        async { Ok(Vec::new()) }
    }

    /// Does one pause step (stop a timer, freeze a service, end a task).
    fn pause(&self, action: &PauseAction) -> impl Future<Output = Result<(), String>> + Send {
        let _ = action;
        async { Err("game mode cannot pause on this OS".to_owned()) }
    }

    /// Undoes one pause step (start the timer, thaw the service, run the task).
    fn resume(&self, action: &PauseAction) -> impl Future<Output = Result<(), String>> + Send {
        let _ = action;
        async { Err("game mode cannot resume on this OS".to_owned()) }
    }

    /// Windows and the rule each matches: `None` when this machine has no window rules.
    fn windows(&self) -> impl Future<Output = Option<Result<WindowsReport, String>>> + Send {
        async { None }
    }

    /// Runs the window rules now: `None` when this machine has no window rules.
    fn apply_windows(&self) -> impl Future<Output = Option<Result<ApplyReport, String>>> + Send {
        async { None }
    }

    /// Runs or ends a scheduled task the server already checked against `control` and `watch`.
    fn task_action(
        &self,
        _task: &str,
        _action: TaskAction,
    ) -> impl Future<Output = Result<TaskActionResult, ControlError>> + Send {
        async {
            Err(ControlError::Unavailable(
                "scheduled tasks exist on Windows agents only".into(),
            ))
        }
    }
}
