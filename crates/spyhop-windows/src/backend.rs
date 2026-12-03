// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! The Windows agent's backend (plan task 7): scheduled tasks as units, window rules with virtual
//! desktops, and game detection for the shared controller.
//!
//! Every Win32/COM call runs on a blocking thread (`spawn_blocking`) with its own COM apartment.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use spyhop_core::allowlist::UnitRef;
use spyhop_core::api::{
    ApplyReport, BackendStatus, Container, GameSignal, LogLine, PauseAction, PauseKind, TaskAction,
    TaskActionResult, UnitAction, UnitActionResult, WindowEntry, WindowsReport,
};
use spyhop_core::backend::{Backend, ControlError, LogsError, UnitsReport};
use spyhop_core::config::{MachineGameMode, Tasks as TasksConfig, Windows as WindowsConfig};
use spyhop_core::windows::{Rules, plan};

use crate::tasks::{self, Scheduler};
use crate::vdesk::VirtualDesktops;
use crate::wins;

pub struct WindowsBackend {
    tasks: Option<TasksConfig>,
    pause_tasks: Vec<String>,
    windows: Option<Engine>,
}

struct Engine {
    rules: Rules,
    wants_desktops: bool,
    desktops: Arc<dyn VirtualDesktops>,
    /// Why desktop moves are off, when they are (the probe failed).
    desktops_reason: Option<String>,
    last: Mutex<BackendStatus>,
}

impl WindowsBackend {
    /// `desktops` comes from the probe: [`crate::vdesk::Winvd`] only after a child process ran
    /// it safely, else [`crate::vdesk::ReadOnly`] with the reason.
    pub fn new(
        tasks: Option<&TasksConfig>,
        game: Option<&MachineGameMode>,
        windows: Option<&WindowsConfig>,
        desktops: Arc<dyn VirtualDesktops>,
        desktops_reason: Option<String>,
    ) -> WindowsBackend {
        let windows = windows.filter(|w| !w.rules.is_empty()).and_then(|w| {
            Some(Engine {
                rules: Rules::new(&w.rules).ok()?,
                wants_desktops: w.rules.iter().any(|r| r.desktop.is_some()),
                desktops,
                desktops_reason,
                last: Mutex::new(BackendStatus::degraded("no pass yet")),
            })
        });
        WindowsBackend {
            tasks: tasks.cloned(),
            pause_tasks: game.map(|g| g.pause_tasks.clone()).unwrap_or_default(),
            windows,
        }
    }

    pub fn has_window_rules(&self) -> bool {
        self.windows.is_some()
    }

    /// Wakes on window shows and title changes (spec §8); the agent also reconciles every 30 s.
    pub fn window_events(&self) -> Arc<tokio::sync::Notify> {
        crate::hook::events()
    }

    /// One pass of the window rules; `None` without rules.
    pub async fn window_pass(&self) -> Option<Result<ApplyReport, String>> {
        let e = self.windows.as_ref()?;
        let rules = e.rules.clone();
        let desktops = e.desktops.clone();
        let result = tokio::task::spawn_blocking(move || pass(&rules, desktops.as_ref()))
            .await
            .map_err(|err| format!("window pass panicked: {err}"));
        let status = match &result {
            Ok(r) if !r.errors.is_empty() => BackendStatus::degraded(r.errors.join("; ")),
            Ok(_) => match (&e.desktops_reason, e.wants_desktops) {
                (Some(reason), true) => BackendStatus::degraded(format!(
                    "desktop moves are off ({reason}); monitor placement works"
                )),
                _ => BackendStatus::ok(),
            },
            Err(err) => BackendStatus::degraded(err.clone()),
        };
        *e.last.lock().expect("not poisoned") = status;
        Some(result)
    }

    fn task_names(&self) -> (Vec<String>, Vec<String>) {
        self.tasks
            .as_ref()
            .map(|t| (t.watch.clone(), t.control.clone()))
            .unwrap_or_default()
    }
}

/// Lists windows, plans, and acts, all on this (blocking) thread.
fn pass(rules: &Rules, desktops: &dyn VirtualDesktops) -> ApplyReport {
    let monitors = wins::monitors();
    let mut windows = wins::list();
    for w in &mut windows {
        w.desktop = wins::parse_id(&w.id).and_then(|id| desktops.window_desktop(id));
    }
    let can_move = desktops.kind() == "winvd";
    let p = plan(rules, &windows);
    let before = wins::foreground();
    let mut report = ApplyReport {
        backend: desktops.kind().into(),
        skipped_active: p.skipped.len(),
        ..Default::default()
    };
    for action in &p.actions {
        let Some(id) = wins::parse_id(&action.window) else {
            continue;
        };
        if wins::foreground() == id {
            report.skipped_active += 1;
            continue;
        }
        if let Some(d) = action.desktop.filter(|_| can_move) {
            match desktops.move_window(id, d) {
                Ok(()) => report.changes.push(format!("{}: desktop {d}", action.rule)),
                Err(e) => report.errors.push(format!("{}: {e}", action.rule)),
            }
        }
        if let Some((monitor, rect)) = action.place {
            match wins::place(id, monitor, rect, &monitors) {
                Ok(true) => report
                    .changes
                    .push(format!("{}: {rect:?} on monitor {monitor}", action.rule)),
                Ok(false) => {}
                Err(e) => report.errors.push(format!("{}: {e}", action.rule)),
            }
        }
    }
    let after = wins::foreground();
    if before != after {
        // No call here activates a window; logged so a focus change is visible (spec §8).
        report.errors.push(format!(
            "the foreground window changed during the pass ({before:#x} -> {after:#x})"
        ));
    }
    report
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("worker thread: {e}"))
}

impl Backend for WindowsBackend {
    async fn health(&self) -> BTreeMap<String, BackendStatus> {
        let mut health = BTreeMap::new();
        let tasks = match &self.tasks {
            None => BackendStatus::off("no [tasks] configured"),
            Some(_) => match blocking(|| Scheduler::connect().map(|_| ())).await {
                Ok(Ok(_)) => BackendStatus::ok(),
                Ok(Err(e)) | Err(e) => BackendStatus::off(e),
            },
        };
        health.insert("tasks".into(), tasks);
        if let Some(e) = &self.windows {
            let vd = match &e.desktops_reason {
                None => BackendStatus::ok(),
                Some(r) => BackendStatus::degraded(r.clone()),
            };
            health.insert("virtual_desktops".into(), vd);
            health.insert(
                "window_rules".into(),
                e.last.lock().expect("not poisoned").clone(),
            );
        } else {
            health.insert(
                "window_rules".into(),
                BackendStatus::off("no [windows] rules"),
            );
        }
        health
    }

    async fn units(&self) -> UnitsReport {
        let (watch, control) = self.task_names();
        if watch.is_empty() {
            return UnitsReport::default();
        }
        match blocking(move || tasks::list(&watch, &control)).await {
            Ok((units, errors)) => UnitsReport { units, errors },
            Err(e) => UnitsReport {
                units: vec![],
                errors: vec![e],
            },
        }
    }

    async fn logs(&self, _unit: &UnitRef, _lines: u32) -> Result<Vec<LogLine>, LogsError> {
        Err(LogsError::Unavailable(
            "scheduled tasks have no journal; per-task log files are later".into(),
        ))
    }

    async fn containers(&self) -> Option<Result<Vec<Container>, String>> {
        None
    }

    async fn control(
        &self,
        _unit: &UnitRef,
        _action: UnitAction,
    ) -> Result<UnitActionResult, ControlError> {
        Err(ControlError::Unavailable(
            "no systemd here: scheduled tasks use /api/v1/tasks/{task}/{run,end}".into(),
        ))
    }

    async fn windows(&self) -> Option<Result<WindowsReport, String>> {
        let e = self.windows.as_ref()?;
        let rules = e.rules.clone();
        let desktops = e.desktops.clone();
        let report = blocking(move || {
            let monitors = wins::monitors();
            let windows = wins::list()
                .into_iter()
                .map(|mut w| {
                    let id = wins::parse_id(&w.id).unwrap_or_default();
                    w.desktop = desktops.window_desktop(id);
                    let rule = rules.find(&w).map(|r| r.name.clone());
                    WindowEntry {
                        monitor: wins::window_monitor(id, &monitors),
                        rule,
                        window: w,
                    }
                })
                .collect();
            WindowsReport {
                backend: desktops.kind().into(),
                desktops: desktops.count(),
                windows,
            }
        })
        .await;
        Some(report)
    }

    async fn apply_windows(&self) -> Option<Result<ApplyReport, String>> {
        self.window_pass().await
    }

    async fn task_action(
        &self,
        task: &str,
        action: TaskAction,
    ) -> Result<TaskActionResult, ControlError> {
        let name = task.to_owned();
        let result = blocking(move || -> Result<String, String> {
            let s = Scheduler::connect()?;
            match action {
                TaskAction::Run => s.run(&name)?,
                TaskAction::End => s.end(&name)?,
            }
            Ok(s.state(&name, true)?.sub_state)
        })
        .await
        .map_err(ControlError::Failed)?;
        match result {
            Ok(state) => Ok(TaskActionResult {
                task: task.to_owned(),
                action,
                state,
            }),
            Err(e) if e.contains("0x80070005") => Err(ControlError::Denied(e)),
            Err(e) => Err(ControlError::Failed(e)),
        }
    }

    async fn game_signal(&self) -> Option<GameSignal> {
        blocking(crate::game::signal).await.ok()
    }

    async fn pause_targets(&self) -> Result<Vec<PauseAction>, String> {
        let names = self.pause_tasks.clone();
        if names.is_empty() {
            return Ok(Vec::new());
        }
        blocking(move || -> Result<Vec<PauseAction>, String> {
            let s = Scheduler::connect()?;
            Ok(names
                .into_iter()
                .filter(|n| s.is_running(n).unwrap_or(false))
                .map(|unit| PauseAction {
                    kind: PauseKind::EndTask,
                    unit,
                })
                .collect())
        })
        .await?
    }

    async fn pause(&self, action: &PauseAction) -> Result<(), String> {
        let (kind, name) = (action.kind, action.unit.clone());
        if kind != PauseKind::EndTask {
            return Err(format!("{kind:?} is a Linux pause"));
        }
        blocking(move || Scheduler::connect()?.end(&name)).await?
    }

    async fn resume(&self, action: &PauseAction) -> Result<(), String> {
        let (kind, name) = (action.kind, action.unit.clone());
        if kind != PauseKind::EndTask {
            return Err(format!("{kind:?} is a Linux pause"));
        }
        blocking(move || Scheduler::connect()?.run(&name)).await?
    }
}
