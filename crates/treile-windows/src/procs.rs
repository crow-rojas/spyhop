// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Process trees. Treile starts programs as `conhost.exe --headless <program>` (install guide,
//! step 3), and Task Scheduler's Stop ends only conhost: the program it started keeps running.
//! Two consequences handled here: the agent exits when its own conhost ends (so stopping the
//! "Treile agent" task really stops it, and an upgrade can replace the binary), and ending a task
//! also ends the processes its conhost started.

use std::collections::HashMap;

use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    TerminateProcess, WaitForSingleObject,
};

/// pid -> (parent pid, exe name), for every process now.
fn processes() -> HashMap<u32, (u32, String)> {
    let mut out = HashMap::new();
    // SAFETY: a snapshot handle walked with a correctly sized entry, closed before returning.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(e.szExeFile.len());
            let exe = String::from_utf16_lossy(&e.szExeFile[..len]);
            out.insert(e.th32ProcessID, (e.th32ParentProcessID, exe));
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// Every descendant of `root`, children before grandchildren.
pub fn descendants(root: u32) -> Vec<u32> {
    let all = processes();
    let mut out = Vec::new();
    let mut frontier = vec![root];
    while let Some(p) = frontier.pop() {
        for (&pid, &(parent, _)) in &all {
            // A recycled pid can name an unrelated process whose "parent" is `p`; pid 0 and the
            // root itself are never children.
            if parent == p && pid != root && pid != 0 && !out.contains(&pid) {
                out.push(pid);
                frontier.push(pid);
            }
        }
    }
    out
}

/// Ends `pids`; returns the ones that could not be ended, with why.
pub fn terminate(pids: &[u32]) -> Vec<String> {
    let mut errors = Vec::new();
    for &pid in pids {
        // SAFETY: plain FFI on a handle closed right after use.
        unsafe {
            match OpenProcess(PROCESS_TERMINATE, false, pid) {
                Ok(h) => {
                    if let Err(e) = TerminateProcess(h, 1) {
                        errors.push(format!("pid {pid}: {e}"));
                    }
                    let _ = CloseHandle(h);
                }
                Err(e) => errors.push(format!("pid {pid}: {e}")),
            }
        }
    }
    errors
}

/// When this process was started by `conhost.exe` (the headless scheduled-task pattern), exits
/// as soon as that conhost ends. Does nothing otherwise (a person running it in a terminal).
pub fn exit_with_console_parent() {
    // SAFETY: GetCurrentProcessId has no preconditions.
    let me = unsafe { GetCurrentProcessId() };
    let all = processes();
    let Some(&(parent, _)) = all.get(&me) else {
        return;
    };
    let is_conhost = all
        .get(&parent)
        .is_some_and(|(_, exe)| exe.eq_ignore_ascii_case("conhost.exe"));
    if !is_conhost {
        return;
    }
    // SAFETY: the handle lives in the waiting thread until the process exits.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, parent) }) else {
        return;
    };
    let raw = handle.0 as isize;
    std::thread::Builder::new()
        .name("treile-parent-watch".into())
        .spawn(move || {
            let h = windows::Win32::Foundation::HANDLE(raw as *mut _);
            // SAFETY: `h` is the SYNCHRONIZE handle opened above, never closed elsewhere.
            if unsafe { WaitForSingleObject(h, INFINITE) } == WAIT_OBJECT_0 {
                eprintln!("treile: the conhost that started this agent ended; exiting");
                std::process::exit(0);
            }
        })
        .expect("spawn the parent watch thread");
}
