// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Game detection's raw signal (spec §9), sampled by the shared game-mode controller: the shell's
//! notification state, the foreground process, and whether the foreground window covers its
//! monitor (Chromium's full-screen check, which also catches borderless-windowed games).

use spyhop_core::api::GameSignal;
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;

use crate::wins;

/// Windows of the shell and desktop, which "cover the monitor" without being games.
const SHELL_CLASSES: [&str; 4] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Windows.UI.Core.CoreWindow",
];

pub fn signal() -> GameSignal {
    // SAFETY: plain FFI call.
    let busy = matches!(
        unsafe { SHQueryUserNotificationState() },
        Ok(s) if s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE
    );
    let fg = wins::foreground();
    // SAFETY: plain FFI call.
    let desktop = unsafe { GetDesktopWindow() }.0 as isize;
    let info = (fg != 0 && fg != desktop)
        .then(|| wins::list().into_iter().find(|w| w.id == fg.to_string()))
        .flatten();
    let fullscreen = info.as_ref().is_some_and(|w| {
        let shell = w.classes.iter().any(|c| SHELL_CLASSES.contains(&c.as_str()));
        let monitors = wins::monitors();
        let on = wins::window_monitor(fg, &monitors).and_then(|i| monitors.get(i as usize - 1));
        !shell
            && matches!((w.geometry, on), (Some(g), Some(m)) if g.x <= m.full.x && g.y <= m.full.y
                && g.x + g.w as i32 >= m.full.x + m.full.w as i32 && g.y + g.h as i32 >= m.full.y + m.full.h as i32)
    });
    GameSignal {
        busy,
        foreground_exe: info.and_then(|w| w.exe),
        foreground_fullscreen: fullscreen,
    }
}
