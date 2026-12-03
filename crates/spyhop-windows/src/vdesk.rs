// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Virtual desktops (spec D5, §8, §15 risk 1).
//!
//! Windows has no documented way to move another process's window to a virtual desktop: the
//! documented `IVirtualDesktopManager::MoveWindowToDesktop` is reported to refuse other
//! processes' windows (spec §14), and `GetWindowDesktopId` gives a GUID with no index. So moves
//! use [winvd] (the undocumented `IVirtualDesktopManagerInternal`, whose interface IDs change
//! between Windows builds; winvd 0.0.49 declares 26100.2605+, tested on 26200).
//!
//! **Build 26300 risk (spec §15 risk 1)**: crowpc runs 26300, newer than winvd's tested builds;
//! one third-party report has it working there, none of a break, and an older Canary broke it.
//! A wrong vtable could crash the process rather than return an error, so the agent never calls
//! winvd before a probe (`spyhop desktops-probe`, [`probe`]) has run it in a *child process*.
//! If the probe fails or dies, the agent uses [`ReadOnly`]: no desktop moves, desktops unknown,
//! monitor placement still works, and health reports `virtual_desktops: degraded` with the
//! build number. The next step then is a VD.ahk-style table of interface IDs keyed by build
//! (spec §14). **UNVERIFIED** on 26300 until the CTO runs it on crowpc.

use std::ffi::c_void;

use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::PCWSTR;

use crate::com::{Com, from_wide, wide};

/// What the window engine needs from virtual desktops. Desktops are 1-based.
pub trait VirtualDesktops: Send + Sync {
    /// `winvd` or `read-only`.
    fn kind(&self) -> &'static str;
    fn count(&self) -> Option<u32>;
    fn window_desktop(&self, hwnd: isize) -> Option<u32>;
    fn move_window(&self, hwnd: isize, desktop: u32) -> Result<(), String>;
}

fn hwnd058(hwnd: isize) -> windows_058::Win32::Foundation::HWND {
    windows_058::Win32::Foundation::HWND(hwnd as *mut c_void)
}

/// Full support through winvd. Only built after a successful [`probe`] in a child process.
pub struct Winvd;

impl VirtualDesktops for Winvd {
    fn kind(&self) -> &'static str {
        "winvd"
    }

    fn count(&self) -> Option<u32> {
        let _com = Com::init();
        winvd::get_desktop_count().ok()
    }

    fn window_desktop(&self, hwnd: isize) -> Option<u32> {
        let _com = Com::init();
        winvd::get_desktop_by_window(hwnd058(hwnd))
            .ok()?
            .get_index()
            .ok()
            .map(|i| i + 1)
    }

    fn move_window(&self, hwnd: isize, desktop: u32) -> Result<(), String> {
        let _com = Com::init();
        let count = winvd::get_desktop_count().map_err(|e| format!("winvd: {e:?}"))?;
        if desktop == 0 || desktop > count {
            return Err(format!(
                "desktop {desktop} does not exist ({count} desktops)"
            ));
        }
        winvd::move_window_to_desktop(desktop - 1, &hwnd58_ref(hwnd))
            .map_err(|e| format!("winvd move: {e:?}"))
    }
}

fn hwnd58_ref(hwnd: isize) -> windows_058::Win32::Foundation::HWND {
    hwnd058(hwnd)
}

/// No virtual desktop support: moves refuse with the reason, desktops are unknown.
pub struct ReadOnly {
    pub reason: String,
}

impl VirtualDesktops for ReadOnly {
    fn kind(&self) -> &'static str {
        "read-only"
    }
    fn count(&self) -> Option<u32> {
        None
    }
    fn window_desktop(&self, _hwnd: isize) -> Option<u32> {
        None
    }
    fn move_window(&self, _hwnd: isize, _desktop: u32) -> Result<(), String> {
        Err(format!("virtual desktop moves are off: {}", self.reason))
    }
}

/// What a successful probe saw.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProbeResult {
    pub build: String,
    pub desktops: u32,
    pub current: u32,
}

/// Exercises winvd's read calls in this process. Run it in a child process
/// (`spyhop desktops-probe`): on an unsupported build it may crash instead of failing.
pub fn probe() -> Result<ProbeResult, String> {
    let _com = Com::init();
    let build = windows_build();
    let err = |what: &str, e: winvd::Error| format!("winvd {what} failed on build {build}: {e:?}");
    let desktops = winvd::get_desktop_count().map_err(|e| err("get_desktop_count", e))?;
    let current = winvd::get_current_desktop()
        .and_then(|d| d.get_index())
        .map_err(|e| err("get_current_desktop", e))?;
    // SAFETY: plain FFI call with no arguments.
    let fg = unsafe { GetForegroundWindow() };
    if !fg.is_invalid() {
        // A window of another desktop manager build would fail here first.
        let _ = winvd::get_desktop_by_window(hwnd058(fg.0 as isize));
    }
    Ok(ProbeResult {
        build,
        desktops,
        current: current + 1,
    })
}

/// `CurrentBuildNumber.UBR`, e.g. `26300.9974`, from the registry (what `winver` shows).
pub fn windows_build() -> String {
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let read_sz = |name: &str| -> Option<String> {
        let name = wide(name);
        let mut buf = [0u16; 64];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: the buffer and its size in bytes are valid for the call.
        unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
            .ok()
            .ok()?;
        }
        Some(from_wide(&buf))
    };
    let ubr = {
        let name = wide("UBR");
        let mut value = 0u32;
        let mut size = 4u32;
        // SAFETY: a u32 and its size are valid for a REG_DWORD read.
        let ok = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_DWORD,
                None,
                Some((&mut value as *mut u32).cast()),
                Some(&mut size),
            )
            .is_ok()
        };
        ok.then_some(value)
    };
    match (read_sz("CurrentBuildNumber"), ubr) {
        (Some(b), Some(u)) => format!("{b}.{u}"),
        (Some(b), None) => b,
        _ => "unknown".into(),
    }
}
