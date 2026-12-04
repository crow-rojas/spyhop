// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Window events (spec §8): `SetWinEventHook` for `EVENT_OBJECT_SHOW`,
//! `EVENT_OBJECT_NAMECHANGE` and `EVENT_SYSTEM_FOREGROUND` on top-level windows, so a window is
//! placed when it appears, when its title becomes the named one ("Agents"), or as soon as it
//! stops being the foreground window (rules skip the window in use). Out of context, so nothing is injected into other
//! processes. Each event wakes [`events`]; bursts coalesce (one pending wake-up at most).

use std::sync::{Arc, OnceLock};

use tokio::sync::Notify;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_SYSTEM_FOREGROUND, GA_ROOT, GetAncestor, GetMessageW, MSG, OBJID_WINDOW,
    TranslateMessage, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

static WAKE: OnceLock<Arc<Notify>> = OnceLock::new();

/// Woken on every top-level window show or title change. The hook thread starts on first call.
pub fn events() -> Arc<Notify> {
    WAKE.get_or_init(|| {
        let notify = Arc::new(Notify::new());
        std::thread::Builder::new()
            .name("treile-winevents".into())
            .spawn(run)
            .expect("spawn the window event thread");
        notify
    })
    .clone()
}

unsafe extern "system" fn on_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // Only top-level windows: a page or player retitling a child control would otherwise
    // trigger a pass every few hundred milliseconds.
    // SAFETY: GetAncestor only reads the window tree; a stale handle returns null.
    let top_level = unsafe { GetAncestor(hwnd, GA_ROOT) } == hwnd;
    if id_object == OBJID_WINDOW.0
        && id_child == CHILDID_SELF as i32
        && top_level
        && let Some(n) = WAKE.get()
    {
        n.notify_one();
    }
}

/// The hook thread: hooks need a message loop on the thread that set them.
fn run() {
    // SAFETY: hooks are set and messages pumped on this thread only; the callback touches only
    // the `Notify`, which is thread-safe.
    unsafe {
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let show = SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_SHOW,
            None,
            Some(on_event),
            0,
            0,
            flags,
        );
        let name = SetWinEventHook(
            EVENT_OBJECT_NAMECHANGE,
            EVENT_OBJECT_NAMECHANGE,
            None,
            Some(on_event),
            0,
            0,
            flags,
        );
        let foreground = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_event),
            0,
            0,
            flags,
        );
        if show.is_invalid() && name.is_invalid() && foreground.is_invalid() {
            return; // no interactive desktop (a service session): the 30 s reconcile still runs
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
