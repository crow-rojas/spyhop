// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Processes of a scheduled task. Treile's tasks run `conhost.exe --headless <program>` (install
//! guide, step 3). Measured on crowpc (2026-12-04, Windows 11 26300): conhost starts the program
//! and exits at once with 0, so the task shows Ready while the program runs on as an orphan, and
//! Task Scheduler's Stop has nothing to stop. Ending a task therefore also ends the processes
//! running its program, found by image path, plus any still-attached descendants.

use std::collections::HashMap;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess,
};
use windows::core::PWSTR;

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

/// The full image path of `pid`, when it can be read.
fn image_path(pid: u32) -> Option<String> {
    // SAFETY: plain FFI on a handle closed before returning; the buffer outlives the call.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        ok.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Every process whose image is `path` (compared case-insensitively, as Windows does).
pub fn by_image(path: &str) -> Vec<u32> {
    let name = std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase());
    processes()
        .into_iter()
        .filter(|(_, (_, exe))| name.as_deref() == Some(exe.to_lowercase().as_str()))
        .filter(|(pid, _)| image_path(*pid).is_some_and(|p| p.eq_ignore_ascii_case(path)))
        .map(|(pid, _)| pid)
        .collect()
}
