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
use windows::Win32::System::TaskScheduler::{
    IExecAction, IRegisteredTask, ITaskService, TaskScheduler,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, Interface};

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

    /// Ends every running instance (`IRegisteredTask::Stop`) and the program it runs. With the
    /// `conhost --headless <program>` pattern conhost exits at once and the program runs on
    /// orphaned (see [`crate::procs`]), so Stop alone ends nothing: the processes running the
    /// task's program, and any still attached to a running instance, are ended too.
    pub fn end(&self, name: &str) -> Result<(), String> {
        let task = self.task(name)?;
        let mut pids = Vec::new();
        // SAFETY: see `connect`. A value that cannot be read is skipped.
        unsafe {
            if let Ok(running) = task.GetInstances(0) {
                let count = running.Count().unwrap_or(0);
                for i in 1..=count {
                    if let Ok(instance) = running.get_Item(&VARIANT::from(i))
                        && let Ok(pid) = instance.EnginePID()
                        && pid != 0
                    {
                        pids.extend(crate::procs::descendants(pid));
                    }
                }
            }
            if let Some(program) = exec_program(&task) {
                pids.extend(crate::procs::by_image(&program));
            }
        }
        pids.sort_unstable();
        pids.dedup();
        let leftover = crate::procs::terminate(&pids);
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

/// The program the task's first exec action runs (see [`crate::model::task_program`]).
///
/// # Safety
/// COM must be initialized on this thread (see `connect`).
unsafe fn exec_program(task: &IRegisteredTask) -> Option<String> {
    // SAFETY: COM calls on live interfaces, per the function's contract.
    unsafe {
        let action = task.Definition().ok()?.Actions().ok()?.get_Item(1).ok()?;
        let exec: IExecAction = action.cast().ok()?;
        let mut path = BSTR::new();
        exec.Path(&mut path).ok()?;
        let mut args = BSTR::new();
        let _ = exec.Arguments(&mut args);
        crate::model::task_program(
            &String::from_utf16_lossy(&path),
            &String::from_utf16_lossy(&args),
        )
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
