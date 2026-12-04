// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Windows Task Scheduler over COM (`ITaskService`, `IRegisteredTask`), spec §7: state, last
//! run, last result and next run of the tasks in `watch`; `Run`/`Stop` for those in `control`
//! (the server checks the allowlist). Calls are blocking; callers run them on a blocking thread.
//!
//! Tasks are listed among the units as `Manager::Task`, so the panel, status bar and MCP tools
//! show them without a separate view.

use treile_core::allowlist::Manager;
use treile_core::api::UnitState;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::TaskScheduler::{IRegisteredTask, ITaskService, TaskScheduler};
use windows::Win32::System::Variant::VARIANT;
use windows::core::BSTR;

use crate::com::{Com, local_ole_date_to_usec};
use crate::model::{task_result, task_state};

/// A connection to the local Task Scheduler, for one thread.
pub struct Scheduler {
    _com: Com,
    service: ITaskService,
}

impl Scheduler {
    pub fn connect() -> Result<Scheduler, String> {
        let com = Com::init();
        // SAFETY: COM is initialized on this thread (`com`); the interface pointers are owned
        // by the windows-rs wrappers, which release them on drop.
        let service: ITaskService = unsafe {
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("Task Scheduler: {e}"))?;
            let empty = VARIANT::default();
            service
                .Connect(&empty, &empty, &empty, &empty)
                .map_err(|e| format!("Task Scheduler connect: {e}"))?;
            service
        };
        Ok(Scheduler { _com: com, service })
    }

    /// A task by name (`Name` in the root folder, or `\Folder\Name`).
    fn task(&self, name: &str) -> Result<IRegisteredTask, String> {
        // SAFETY: see `connect`.
        unsafe {
            let root = self
                .service
                .GetFolder(&BSTR::from("\\"))
                .map_err(|e| format!("Task Scheduler: {e}"))?;
            root.GetTask(&BSTR::from(name))
                .map_err(|e| format!("task {name:?}: {e}"))
        }
    }

    /// One task's state, as a unit.
    pub fn state(&self, name: &str, controllable: bool) -> Result<UnitState, String> {
        let task = self.task(name)?;
        // SAFETY: see `connect`.
        let (state, last_run, result, next_run) = unsafe {
            (
                task.State().map_err(|e| format!("{name}: {e}"))?.0,
                task.LastRunTime().unwrap_or(0.0),
                task.LastTaskResult().unwrap_or(0),
                task.NextRunTime().unwrap_or(0.0),
            )
        };
        let sub = task_state(state);
        let (result, failed) = task_result(result);
        Ok(UnitState {
            name: name.to_owned(),
            manager: Manager::Task,
            description: format!("Scheduled task {name}"),
            load_state: if sub == "disabled" {
                "disabled"
            } else {
                "loaded"
            }
            .to_owned(),
            active_state: if sub == "running" {
                "active"
            } else {
                "inactive"
            }
            .to_owned(),
            sub_state: sub.to_owned(),
            result: Some(result),
            exec_main_status: None,
            active_enter_usec: None,
            next_elapse_usec: local_ole_date_to_usec(next_run),
            last_trigger_usec: local_ole_date_to_usec(last_run),
            controllable,
            failed,
        })
    }

    pub fn is_running(&self, name: &str) -> Result<bool, String> {
        let task = self.task(name)?;
        // SAFETY: see `connect`.
        Ok(unsafe { task.State().map_err(|e| format!("{name}: {e}"))?.0 } == 4)
    }

    /// Starts the task now (`IRegisteredTask::Run`, no arguments).
    pub fn run(&self, name: &str) -> Result<(), String> {
        let task = self.task(name)?;
        // SAFETY: see `connect`.
        unsafe { task.Run(&VARIANT::default()) }
            .map(|_| ())
            .map_err(|e| format!("run {name}: {e}"))
    }

    /// Ends every running instance (`IRegisteredTask::Stop`) and what it started. Stop ends
    /// only the process the action ran, `conhost.exe --headless <program>`, so the program's
    /// tree is ended first.
    pub fn end(&self, name: &str) -> Result<(), String> {
        let task = self.task(name)?;
        let mut children = Vec::new();
        // SAFETY: see `connect`. Instances are 1-based; a failed read skips that instance.
        unsafe {
            if let Ok(running) = task.GetInstances(0) {
                let count = running.Count().unwrap_or(0);
                for i in 1..=count {
                    if let Ok(instance) = running.get_Item(&VARIANT::from(i))
                        && let Ok(pid) = instance.EnginePID()
                        && pid != 0
                    {
                        children.extend(crate::procs::descendants(pid));
                    }
                }
            }
        }
        let leftover = crate::procs::terminate(&children);
        // SAFETY: see `connect`.
        unsafe { task.Stop(0) }.map_err(|e| format!("end {name}: {e}"))?;
        if leftover.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "end {name}: some processes did not end: {}",
                leftover.join(", ")
            ))
        }
    }
}

/// Every watched task, in `watch` order, with the names that could not be read.
pub fn list(watch: &[String], control: &[String]) -> (Vec<UnitState>, Vec<String>) {
    let scheduler = match Scheduler::connect() {
        Ok(s) => s,
        Err(e) => return (Vec::new(), vec![e]),
    };
    let mut units = Vec::new();
    let mut errors = Vec::new();
    for name in watch {
        match scheduler.state(name, control.contains(name)) {
            Ok(u) => units.push(u),
            Err(e) => errors.push(e),
        }
    }
    (units, errors)
}
