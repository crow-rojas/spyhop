// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Spyhop Linux backends: systemd over D-Bus, the journal, X11 and KWin windows.
//!
//! Compiles to an empty crate on other targets, so a workspace build on any OS succeeds.
#![cfg(target_os = "linux")]

pub mod desktop;
pub mod docker;
pub mod journal;
pub mod kwin;
pub mod passwd;
pub mod systemd;
pub mod x11;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use spyhop_core::allowlist::{Allowlist, Manager, UnitRef, matches_any, split_patterns};
use spyhop_core::api::{
    BackendStatus, Container, LogLine, PauseAction, PauseKind, UnitAction, UnitActionResult,
    UnitState,
};
use spyhop_core::backend::{Backend, ControlError, LogsError, UnitsReport};
use spyhop_core::config::{
    Docker as DockerConfig, Systemd as SystemdConfig, Windows as WindowsConfig,
};
use tokio::sync::Mutex;

use crate::passwd::Account;
use crate::systemd::{RawUnit, Systemd};

/// `Manager::Task` units exist only on Windows agents.
const NO_TASKS: &str = "scheduled tasks exist on Windows agents only";

/// Unit state is read per request and cached this long (plan task 2).
const CACHE: Duration = Duration::from_secs(2);

/// How long a unit action waits for its job to finish before answering without a result.
const JOB_WAIT: Duration = Duration::from_secs(5);

/// systemd + journal backend for one Linux machine.
pub struct LinuxBackend {
    allow: Allowlist,
    system_patterns: Vec<String>,
    user_patterns: Vec<String>,
    /// `[systemd].user`, resolved; `None` when unset.
    user: Option<Result<(String, Account), String>>,
    system: Mutex<Option<Systemd>>,
    user_bus: Mutex<Option<Systemd>>,
    cache: Mutex<Option<(Instant, UnitsReport)>>,
    docker: Option<docker::Docker>,
    /// `[game_mode].pause_timers` and `freeze_units` (spec §9).
    pause_timers: Vec<String>,
    freeze_units: Vec<String>,
    /// `[windows]` rules and the last pass's outcome (plan task 10).
    windows: Option<WindowRules>,
}

struct WindowRules {
    config: WindowsConfig,
    rules: spyhop_core::windows::Rules,
    last: std::sync::Mutex<BackendStatus>,
}

impl LinuxBackend {
    pub fn new(
        config: Option<&SystemdConfig>,
        docker: Option<&DockerConfig>,
        windows: Option<&WindowsConfig>,
    ) -> LinuxBackend {
        let (watch, control, user) = match config {
            Some(c) => (c.watch.clone(), c.control.clone(), c.user.clone()),
            None => Default::default(),
        };
        let (system_patterns, user_patterns) = split_patterns(&watch);
        let user = user.map(|name| match passwd::lookup(&name) {
            Some(account) => Ok((name, account)),
            None => Err(format!("user {name:?} is not in /etc/passwd")),
        });
        LinuxBackend {
            allow: Allowlist { watch, control },
            system_patterns,
            user_patterns,
            user,
            system: Mutex::new(None),
            user_bus: Mutex::new(None),
            cache: Mutex::new(None),
            docker: docker.map(|d| docker::Docker::new(&d.socket)),
            pause_timers: Vec::new(),
            freeze_units: Vec::new(),
            windows: windows.filter(|w| !w.rules.is_empty()).and_then(|w| {
                // Validation already compiled every title regex.
                let rules = spyhop_core::windows::Rules::new(&w.rules).ok()?;
                Some(WindowRules {
                    config: w.clone(),
                    rules,
                    last: std::sync::Mutex::new(BackendStatus::degraded("no pass yet")),
                })
            }),
        }
    }

    /// Whether `[windows]` has rules to apply.
    pub fn has_window_rules(&self) -> bool {
        self.windows.is_some()
    }

    /// The desktop session (from the user manager's environment when `[systemd].user` is set)
    /// and, for KWin, the user's session bus.
    async fn session(&self) -> (desktop::Session, Option<(Account, zbus::Connection)>) {
        let mut session_lines = Vec::new();
        let mut user = None;
        if self.user.is_some() {
            let mut slot = self.user_bus.lock().await;
            if slot.is_none() {
                *slot = self.connect(Manager::User).await.ok();
            }
            if let Some(conn) = slot.as_ref() {
                match conn.environment().await {
                    Ok(lines) => session_lines = lines,
                    Err(_) => *slot = None,
                }
                if let (Some(c), Ok(account)) = (slot.as_ref(), self.account()) {
                    user = Some((account, c.connection()));
                }
            }
        }
        (
            desktop::Session::from_env_lines(&session_lines).or_process_env(),
            user,
        )
    }

    /// One pass of the window rules (plan task 10); `None` without rules.
    pub async fn window_pass(&self) -> Option<Result<desktop::PassReport, String>> {
        let w = self.windows.as_ref()?;
        let (session, user) = self.session().await;
        let result = desktop::pass(
            &w.config,
            &w.rules,
            &session,
            user.as_ref().map(|(a, c)| (*a, c)),
        )
        .await;
        let status = match &result {
            Ok(r) if r.errors.is_empty() => BackendStatus::ok(),
            Ok(r) => BackendStatus::degraded(r.errors.join("; ")),
            Err(e) => BackendStatus::degraded(e.clone()),
        };
        *w.last.lock().expect("not poisoned") = status;
        Some(result)
    }

    /// What game mode stops and freezes on this machine (`[machines.x.game_mode]`).
    pub fn with_game_mode(
        mut self,
        game_mode: Option<&spyhop_core::config::MachineGameMode>,
    ) -> Self {
        if let Some(g) = game_mode {
            self.pause_timers = g.pause_timers.clone();
            self.freeze_units = g.freeze_units.clone();
        }
        self
    }

    fn account(&self) -> Result<Account, String> {
        match &self.user {
            None => Err("[systemd].user is not set".into()),
            Some(Ok((_, a))) => Ok(*a),
            Some(Err(e)) => Err(e.clone()),
        }
    }

    /// Lists `patterns` on one manager, connecting (or reconnecting after an error) as needed.
    async fn list(&self, manager: Manager, patterns: &[String]) -> Result<Vec<RawUnit>, String> {
        if patterns.is_empty() {
            return Ok(Vec::new());
        }
        let slot = match manager {
            Manager::System => &self.system,
            Manager::User => &self.user_bus,
            Manager::Task => return Err(NO_TASKS.into()),
        };
        let mut conn = slot.lock().await;
        if conn.is_none() {
            *conn = Some(self.connect(manager).await?);
        }
        let result = conn.as_ref().expect("connected above").list(patterns).await;
        result.map_err(|e| {
            // Drop the connection so the next request starts a fresh one.
            *conn = None;
            format!("{manager:?} manager: {e}").to_lowercase()
        })
    }

    /// A connection to `manager`, made if needed; the lock is held only while connecting.
    async fn connection(&self, manager: Manager) -> Result<zbus::Connection, String> {
        let slot = match manager {
            Manager::System => &self.system,
            Manager::User => &self.user_bus,
            Manager::Task => return Err(NO_TASKS.into()),
        };
        let mut conn = slot.lock().await;
        if conn.is_none() {
            *conn = Some(self.connect(manager).await?);
        }
        Ok(conn.as_ref().expect("connected above").connection())
    }

    async fn connect(&self, manager: Manager) -> Result<Systemd, String> {
        match manager {
            Manager::System => Systemd::system().await,
            Manager::User => Systemd::user(self.account()?, passwd::effective_uid()).await,
            Manager::Task => Err(NO_TASKS.into()),
        }
    }

    fn to_state(&self, manager: Manager, raw: RawUnit) -> UnitState {
        let unit = UnitRef {
            manager,
            name: raw.name.clone(),
        };
        UnitState {
            failed: UnitState::compute_failed(&raw.active_state, raw.result.as_deref()),
            controllable: self.allow.is_controlled(&unit),
            name: unit.to_string(),
            manager,
            description: raw.description,
            load_state: raw.load_state,
            active_state: raw.active_state,
            sub_state: raw.sub_state,
            result: raw.result,
            exec_main_status: raw.exec_main_status,
            active_enter_usec: raw.active_enter_usec,
            next_elapse_usec: raw.next_elapse_usec,
            last_trigger_usec: raw.last_trigger_usec,
        }
    }

    async fn read_units(&self) -> UnitsReport {
        let mut report = UnitsReport::default();
        for (manager, patterns) in [
            (Manager::System, &self.system_patterns),
            (Manager::User, &self.user_patterns),
        ] {
            match self.list(manager, patterns).await {
                Ok(raw) => report
                    .units
                    .extend(raw.into_iter().map(|r| self.to_state(manager, r))),
                Err(e) => report.errors.push(e),
            }
        }
        report
    }
}

impl Backend for LinuxBackend {
    async fn health(&self) -> BTreeMap<String, BackendStatus> {
        let mut health = BTreeMap::new();
        let probe = |m: Manager| async move {
            let slot = if m == Manager::System {
                &self.system
            } else {
                &self.user_bus
            };
            let mut conn = slot.lock().await;
            if conn.is_none() {
                *conn = Some(self.connect(m).await?);
            }
            let v = conn.as_ref().expect("connected").version().await;
            v.map_err(|e| {
                *conn = None;
                e.to_string()
            })
        };
        let status = |r: Result<String, String>| match r {
            Ok(_) => BackendStatus::ok(),
            Err(e) => BackendStatus::off(e),
        };
        health.insert("systemd".into(), status(probe(Manager::System).await));
        let user = if self.user.is_none() {
            BackendStatus::off("[systemd].user is not set")
        } else {
            status(probe(Manager::User).await)
        };
        health.insert("systemd_user".into(), user);
        let journal = match journal::probe().await {
            Ok(()) => BackendStatus::ok(),
            Err(e) => BackendStatus::degraded(format!("cannot read the system journal: {e}")),
        };
        health.insert("journal".into(), journal);
        let docker = match self.containers().await {
            None => BackendStatus::off("[docker] is not configured"),
            Some(Ok(_)) => BackendStatus::ok(),
            Some(Err(e)) => BackendStatus::off(e),
        };
        health.insert("docker".into(), docker);
        let windows = match &self.windows {
            None => BackendStatus::off("no [windows] rules"),
            Some(w) => w.last.lock().expect("not poisoned").clone(),
        };
        health.insert("window_rules".into(), windows);
        health
    }

    async fn windows(&self) -> Option<Result<spyhop_core::api::WindowsReport, String>> {
        let w = self.windows.as_ref()?;
        let (session, _) = self.session().await;
        Some(desktop::list(&w.config, &w.rules, &session).await)
    }

    async fn apply_windows(&self) -> Option<Result<spyhop_core::api::ApplyReport, String>> {
        self.window_pass().await
    }

    async fn units(&self) -> UnitsReport {
        let mut cache = self.cache.lock().await;
        if let Some((at, report)) = cache.as_ref()
            && at.elapsed() < CACHE
        {
            return report.clone();
        }
        let report = self.read_units().await;
        *cache = Some((Instant::now(), report.clone()));
        report
    }

    async fn logs(&self, unit: &UnitRef, lines: u32) -> Result<Vec<LogLine>, LogsError> {
        let uid = match unit.manager {
            Manager::System => None,
            Manager::User => Some(self.account().map_err(LogsError::Unavailable)?.uid),
            Manager::Task => return Err(LogsError::Unavailable(NO_TASKS.into())),
        };
        let argv = journal::argv(unit, lines, uid)
            .ok_or_else(|| LogsError::Unavailable("no uid for user: unit".into()))?;
        journal::read(&argv).await.map_err(LogsError::Failed)
    }

    async fn containers(&self) -> Option<Result<Vec<Container>, String>> {
        Some(self.docker.as_ref()?.containers().await)
    }

    async fn control(
        &self,
        unit: &UnitRef,
        action: UnitAction,
    ) -> Result<UnitActionResult, ControlError> {
        if unit.manager == Manager::User {
            self.account().map_err(ControlError::Unavailable)?;
        }
        let conn = self
            .connection(unit.manager)
            .await
            .map_err(ControlError::Unavailable)?;
        let outcome = systemd::control(&conn, &unit.name, action, JOB_WAIT).await;
        // The next read shows the new state, not a cached one.
        *self.cache.lock().await = None;
        let (job, result) = outcome?;
        Ok(UnitActionResult {
            unit: unit.to_string(),
            action,
            job,
            result,
        })
    }

    async fn pause_targets(&self) -> Result<Vec<PauseAction>, String> {
        let globs: Vec<String> = self
            .pause_timers
            .iter()
            .chain(&self.freeze_units)
            .cloned()
            .collect();
        let (system, user) = split_patterns(&globs);
        let mut out = Vec::new();
        for (manager, patterns) in [(Manager::System, system), (Manager::User, user)] {
            for raw in self.list(manager, &patterns).await? {
                let unit = UnitRef {
                    manager,
                    name: raw.name.clone(),
                };
                let kind = if raw.name.ends_with(".timer")
                    && matches_any(&self.pause_timers, &unit)
                    && raw.active_state == "active"
                {
                    PauseKind::StopTimer
                } else if raw.name.ends_with(".service")
                    && matches_any(&self.freeze_units, &unit)
                    && raw.active_state == "active"
                    && raw.sub_state == "running"
                    // Frozen by game mode already, or by someone else: not ours to record.
                    && raw.freezer_state == "running"
                {
                    PauseKind::Freeze
                } else {
                    continue;
                };
                out.push(PauseAction {
                    kind,
                    unit: unit.to_string(),
                });
            }
        }
        Ok(out)
    }

    async fn pause(&self, action: &PauseAction) -> Result<(), String> {
        self.game_step(action, true).await
    }

    async fn resume(&self, action: &PauseAction) -> Result<(), String> {
        self.game_step(action, false).await
    }
}

impl LinuxBackend {
    /// One game mode step on the unit's manager: stop/start a timer, freeze/thaw a service.
    async fn game_step(&self, action: &PauseAction, pause: bool) -> Result<(), String> {
        let unit = UnitRef::parse(&action.unit)
            .ok_or_else(|| format!("{:?} is not a unit name", action.unit))?;
        let conn = self.connection(unit.manager).await?;
        let result = systemd::game_step(&conn, &unit.name, action.kind, pause).await;
        *self.cache.lock().await = None;
        result
    }
}
