// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Top-level windows: list them, number the monitors, and place a window without activating it
//! (spec §8).
//!
//! - Listed: visible, unowned, not tool windows, with a title; windows the shell cloaks because
//!   they are on another virtual desktop are kept, windows an app cloaks are not.
//! - `exe` is the process image name (`chrome.exe`), `classes` the Win32 class name, `aumid`
//!   the window's AppUserModelID from its shell property store (Chrome sets one per profile,
//!   `Chrome.UserData.Profile8`, before the window is shown).
//! - Monitors are numbered as Windows numbers displays (`\\.\DISPLAY2` is 2, Settings >
//!   Display); placement uses each monitor's work area (without the taskbar).
//! - Placement is `SetWindowPos(SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER)` sized so the
//!   visible frame fills the target (Windows 10+ windows have invisible resize borders). A
//!   maximized window is first restored with `SW_SHOWNOACTIVATE`. `rect = "maximized"` fills
//!   the work area rather than entering the maximized state, because `SW_MAXIMIZE` activates.
//! - Never `SetForegroundWindow`, never the foreground window (the rule engine skips it).

use std::ffi::c_void;

use treile_core::config::Rect;
use treile_core::windows::{Area, WindowInfo};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWM_CLOAKED_APP, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MONITORINFOEXW, MonitorFromWindow,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, SetWindowPos, ShowWindow, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use crate::com::{Com, from_wide};
use crate::model::display_number;

/// Geometry within this many pixels counts as already placed.
const TOLERANCE: i32 = 2;

/// One monitor: its display number and work area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Monitor {
    pub number: u32,
    pub handle: isize,
    pub work: Area,
    pub full: Area,
    pub primary: bool,
    /// Effective DPI / 96 (1.5 = 150 %), when known.
    pub scale: Option<f32>,
}

fn area(r: RECT) -> Area {
    Area {
        x: r.left,
        y: r.top,
        w: (r.right - r.left).max(0) as u32,
        h: (r.bottom - r.top).max(0) as u32,
    }
}

fn hwnd(id: isize) -> HWND {
    HWND(id as *mut c_void)
}

/// The window handle a [`WindowInfo::id`] names.
pub fn parse_id(id: &str) -> Option<isize> {
    id.parse().ok()
}

pub fn foreground() -> isize {
    // SAFETY: plain FFI call with no arguments.
    unsafe { GetForegroundWindow() }.0 as isize
}

/// Every monitor, ordered by display number.
pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn collect(m: HMONITOR, _dc: HDC, _r: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `&mut Vec<HMONITOR>` passed below, alive for the whole call.
        let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        list.push(m);
        true.into()
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only pushes into `handles`, which outlives EnumDisplayMonitors.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut handles as *mut _ as isize),
        )
    };
    let mut out: Vec<Monitor> = handles
        .into_iter()
        .enumerate()
        .filter_map(|(i, m)| {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            // SAFETY: `info` is a MONITORINFOEXW with cbSize set, as GetMonitorInfoW requires.
            let ok =
                unsafe { GetMonitorInfoW(m, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) }
                    .as_bool();
            let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
            // SAFETY: two u32 out-parameters, valid for the call.
            let scale = unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
                .ok()
                .map(|()| dpi_x as f32 / 96.0);
            ok.then(|| Monitor {
                number: display_number(&from_wide(&info.szDevice)).unwrap_or(100 + i as u32),
                handle: m.0 as isize,
                work: area(info.monitorInfo.rcWork),
                full: area(info.monitorInfo.rcMonitor),
                primary: info.monitorInfo.dwFlags
                    & windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY
                    != 0,
                scale,
            })
        })
        .collect();
    out.sort_by_key(|m| (m.number, m.full.x, m.full.y));
    out
}

/// Displays as Windows numbers them, for `treile displays`; refuses outside the owner's
/// interactive session, where Windows reports a single fake 1024x768 display.
pub fn displays() -> Result<Vec<treile_core::windows::DisplayInfo>, String> {
    interactive_session()?;
    init_process();
    Ok(monitors()
        .iter()
        .map(|m| treile_core::windows::DisplayInfo {
            number: m.number,
            name: format!(r"\\.\DISPLAY{}", m.number),
            primary: m.primary,
            bounds: m.full,
            work: m.work,
            scale: m.scale,
        })
        .collect())
}

/// `Ok` when this process runs in an interactive session on the visible window station: the
/// owner's desktop. Services, SSH logins and tasks set to run whether the user is logged on or
/// not run in session 0 or on an invisible window station, where Windows shows no real displays
/// or windows (spec §7: over SSH, crowpc reported one 1024x768 display and untitled windows).
pub fn interactive_session() -> Result<(), String> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows::Win32::System::StationsAndDesktops::{
        GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::WSF_VISIBLE;

    let not_here = "not in the owner's desktop session (session 0 or a hidden window station: \
        a service, an SSH login, or a scheduled task set to run whether the user is logged on \
        or not), so Windows shows no real displays or windows here. Run it in the owner's \
        session: a terminal on the PC, or a scheduled task with an Interactive logon \
        (docs/install-windows.md)";
    let mut session = 0u32;
    // SAFETY: plain FFI calls with valid out-parameters.
    unsafe {
        ProcessIdToSessionId(GetCurrentProcessId(), &mut session)
            .map_err(|e| format!("session id: {e}"))?;
        if session == 0 {
            return Err(not_here.into());
        }
        let station = GetProcessWindowStation().map_err(|e| format!("window station: {e}"))?;
        let mut flags = USEROBJECTFLAGS::default();
        GetUserObjectInformationW(
            HANDLE(station.0),
            UOI_FLAGS,
            Some((&mut flags as *mut USEROBJECTFLAGS).cast()),
            std::mem::size_of::<USEROBJECTFLAGS>() as u32,
            None,
        )
        .map_err(|e| format!("window station flags: {e}"))?;
        if flags.dwFlags & WSF_VISIBLE as u32 == 0 {
            return Err(not_here.into());
        }
    }
    Ok(())
}

/// 1-based position in [`monitors`] of the monitor a window is on.
pub fn window_monitor(id: isize, monitors: &[Monitor]) -> Option<u32> {
    // SAFETY: plain FFI call; an invalid handle yields the nearest monitor or null.
    let m = unsafe { MonitorFromWindow(hwnd(id), MONITOR_DEFAULTTONEAREST) };
    monitors
        .iter()
        .position(|x| x.handle == m.0 as isize)
        .map(|i| i as u32 + 1)
}

/// Top-level application windows. `desktop` is filled by the caller (virtual desktops).
pub fn list() -> Vec<WindowInfo> {
    unsafe extern "system" fn collect(h: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `&mut Vec<isize>` passed below, alive for the whole call.
        let list = unsafe { &mut *(data.0 as *mut Vec<isize>) };
        list.push(h.0 as isize);
        true.into()
    }
    let mut ids: Vec<isize> = Vec::new();
    // SAFETY: the callback only pushes into `ids`, which outlives EnumWindows.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&mut ids as *mut _ as isize)) };
    let fg = foreground();
    ids.into_iter().filter_map(|id| info(id, fg)).collect()
}

fn info(id: isize, fg: isize) -> Option<WindowInfo> {
    let h = hwnd(id);
    // SAFETY: plain FFI calls on a window handle; a window that disappears meanwhile makes them
    // fail or return empty values, never undefined behaviour.
    unsafe {
        if !IsWindowVisible(h).as_bool() {
            return None;
        }
        if GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
            return None;
        }
        if (GetWindowLongPtrW(h, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW.0 != 0 {
            return None;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4);
        if cloaked & DWM_CLOAKED_APP != 0 {
            return None;
        }
        let len = GetWindowTextLengthW(h);
        if len <= 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(h, &mut buf);
        let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        let mut class = [0u16; 256];
        let n = GetClassNameW(h, &mut class);
        let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
        Some(WindowInfo {
            id: id.to_string(),
            title,
            exe: exe_name(h),
            classes: if class.is_empty() {
                vec![]
            } else {
                vec![class]
            },
            aumid: aumid(h),
            desktop: None,
            geometry: frame(h),
            // Foreground but cloaked by the shell is a window left behind on another virtual
            // desktop: nobody is using it, so rules may place it.
            active: id == fg && cloaked == 0,
            minimized: IsIconic(h).as_bool(),
        })
    }
}

fn exe_name(h: HWND) -> Option<String> {
    let mut pid = 0u32;
    // SAFETY: plain FFI calls; the process handle is closed before returning.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        ok.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/']).next().map(str::to_owned)
    }
}

/// The window's own AppUserModelID, `None` when it has none (most windows: the shell then groups
/// them by process, and an app-wide ID set on the process is not read here).
fn aumid(h: HWND) -> Option<String> {
    let _com = Com::init();
    // SAFETY: plain COM calls on a window handle; the store and the PROPVARIANT release
    // themselves on drop.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(h).ok()?;
        let value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        if value.is_empty() {
            return None;
        }
        let id = String::from_utf16_lossy(&windows::core::BSTR::try_from(&value).ok()?);
        (!id.is_empty()).then_some(id)
    }
}

/// The visible frame (DWM extended frame bounds), else the window rect.
fn frame(h: HWND) -> Option<Area> {
    let mut r = RECT::default();
    // SAFETY: `r` is a RECT and its size is passed.
    let dwm = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut r as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if dwm.is_ok() {
        return Some(area(r));
    }
    // SAFETY: as above.
    unsafe { GetWindowRect(h, &mut r) }.ok()?;
    Some(area(r))
}

/// Puts the window's visible frame on `rect` of monitor `number` (1-based, in [`monitors`]
/// order). Returns whether it moved.
pub fn place(id: isize, monitor: u32, rect: Rect, monitors: &[Monitor]) -> Result<bool, String> {
    let m = monitors
        .get(
            treile_core::windows::monitor_or_fallback(monitor, monitors.len())
                .map_or(usize::MAX, |n| n as usize - 1),
        )
        .ok_or_else(|| "no monitor is connected".to_string())?;
    let target = m.work.place(rect);
    let h = hwnd(id);
    // SAFETY: plain FFI calls on a window handle (see `info`).
    unsafe {
        let zoomed = IsZoomed(h).as_bool();
        let current = frame(h);
        if !zoomed && current.is_some_and(|c| close(c, target)) {
            return Ok(false);
        }
        if zoomed {
            // Restores without activating.
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        // Grow by the invisible borders so the visible frame lands on the target.
        let (mut dl, mut dt, mut dr, mut db) = (0, 0, 0, 0);
        let mut win = RECT::default();
        if let (Some(f), Ok(())) = (frame(h), GetWindowRect(h, &mut win)) {
            dl = f.x - win.left;
            dt = f.y - win.top;
            dr = win.right - (f.x + f.w as i32);
            db = win.bottom - (f.y + f.h as i32);
        }
        SetWindowPos(
            h,
            None,
            target.x - dl,
            target.y - dt,
            target.w as i32 + dl + dr,
            target.h as i32 + dt + db,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        )
        .map_err(|e| format!("SetWindowPos: {e}"))?;
    }
    Ok(true)
}

fn close(a: Area, b: Area) -> bool {
    (a.x - b.x).abs() <= TOLERANCE
        && (a.y - b.y).abs() <= TOLERANCE
        && (a.w as i32 - b.w as i32).abs() <= TOLERANCE
        && (a.h as i32 - b.h as i32).abs() <= TOLERANCE
}

/// Per-monitor DPI awareness, so window and monitor coordinates are physical pixels. Call once
/// at agent start, before any window call.
pub fn init_process() {
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    // SAFETY: plain FFI call; failing (already set by a manifest) is harmless.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}
