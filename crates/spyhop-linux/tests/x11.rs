// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! The X11 backend against a real X server and EWMH window manager (CI: Xvfb + openbox).
//! Runs only with `SPYHOP_X11_TEST_DISPLAY` set (e.g. `:99`), never against a person's display.
#![cfg(target_os = "linux")]

use std::time::{Duration, Instant};

use spyhop_core::config::{Rect, WindowRule};
use spyhop_core::windows::{Rules, WindowInfo, plan};
use spyhop_linux::x11::{Display, X11};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, Window,
    WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

fn display() -> Option<String> {
    std::env::var("SPYHOP_X11_TEST_DISPLAY")
        .ok()
        .filter(|d| !d.is_empty())
}

/// A test client that owns windows, like an application would.
struct App {
    conn: RustConnection,
    root: Window,
}

impl App {
    fn connect(display: &str) -> App {
        let (conn, screen) = spyhop_linux::x11::open(&Display {
            display: display.into(),
            xauthority: None,
        })
        .unwrap_or_else(|e| panic!("{e}"));
        let root = conn.setup().roots[screen].root;
        App { conn, root }
    }

    fn atom(&self, name: &str) -> u32 {
        self.conn
            .intern_atom(false, name.as_bytes())
            .unwrap()
            .reply()
            .unwrap()
            .atom
    }

    fn window(&self, title: &str, class: &str) -> Window {
        let w = self.conn.generate_id().unwrap();
        self.conn
            .create_window(
                0,
                w,
                self.root,
                10,
                10,
                400,
                300,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new(),
            )
            .unwrap();
        let utf8 = self.atom("UTF8_STRING");
        self.conn
            .change_property8(
                PropMode::REPLACE,
                w,
                self.atom("_NET_WM_NAME"),
                utf8,
                title.as_bytes(),
            )
            .unwrap();
        let wm_class = format!("{}\0{class}\0", class.to_lowercase());
        self.conn
            .change_property8(
                PropMode::REPLACE,
                w,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                wm_class.as_bytes(),
            )
            .unwrap();
        self.conn
            .change_property32(
                PropMode::REPLACE,
                w,
                self.atom("_NET_WM_PID"),
                AtomEnum::CARDINAL,
                &[std::process::id()],
            )
            .unwrap();
        self.conn.map_window(w).unwrap();
        self.conn.flush().unwrap();
        w
    }

    /// What the person would do: ask the WM for a desktop count and to activate a window.
    fn root_message(&self, kind: &str, window: Window, data: [u32; 5]) {
        let ev = ClientMessageEvent::new(32, window, self.atom(kind), data);
        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                ev,
            )
            .unwrap();
        self.conn.flush().unwrap();
    }
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn find(windows: &[WindowInfo], w: Window) -> Option<&WindowInfo> {
    windows.iter().find(|i| i.id == w.to_string())
}

#[test]
fn places_matching_windows_without_touching_focus() {
    let Some(display) = display() else {
        eprintln!("SPYHOP_X11_TEST_DISPLAY not set: skipped");
        return;
    };
    let app = App::connect(&display);
    // The window manager may still be starting: wait for its EWMH support.
    let start = Instant::now();
    let x = loop {
        let target = Display {
            display: display.clone(),
            xauthority: None,
        };
        match X11::connect(&target) {
            Ok(x) => break x,
            Err(e) if start.elapsed() > Duration::from_secs(10) => {
                panic!("no EWMH window manager: {e}")
            }
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    };

    app.root_message("_NET_NUMBER_OF_DESKTOPS", app.root, [3, 0, 0, 0, 0]);
    wait_for("3 desktops", || x.desktop_count() >= 3);

    let tag = std::process::id();
    let agents = app.window(&format!("Agents {tag} - Chromium"), "Chromium");
    let extraction = app.window(&format!("Extraction {tag} - Chromium"), "Chromium");
    let human = app.window(&format!("Human {tag} - Chromium"), "Chromium");
    wait_for("the WM to manage the windows", || {
        let ws = x.windows().unwrap();
        [agents, extraction, human]
            .iter()
            .all(|w| find(&ws, *w).is_some())
    });
    // The person is working in the third window.
    app.root_message("_NET_ACTIVE_WINDOW", human, [2, 0, 0, 0, 0]);
    wait_for("the human window to be active", || {
        x.active() == Some(human)
    });

    let windows = x.windows().unwrap();
    let a = find(&windows, agents).unwrap();
    assert_eq!(a.classes, ["chromium", "Chromium"]);
    assert!(a.exe.is_some(), "process name from _NET_WM_PID");
    assert_eq!(a.desktop, Some(1));

    let rule = |name: &str, title: String, rect| WindowRule {
        name: name.into(),
        exe: None,
        title: Some(title),
        class: Some("chromium".into()),
        aumid: None,
        desktop: Some(2),
        monitor: Some(1),
        rect: Some(rect),
    };
    let rules = Rules::new(&[
        rule("agents", format!("^Agents {tag}\\b"), Rect::LeftHalf),
        rule(
            "extraction",
            format!("^Extraction {tag}\\b"),
            Rect::RightHalf,
        ),
        rule("human", format!("^Human {tag}\\b"), Rect::Maximized),
    ])
    .unwrap();
    let p = plan(&rules, &windows);
    assert_eq!(
        p.skipped.len(),
        1,
        "the active window is never moved: {p:?}"
    );
    assert_eq!(p.actions.len(), 2, "{p:?}");

    let before = x.active();
    for action in &p.actions {
        x.apply(action, &windows).unwrap();
    }
    wait_for("both windows on desktop 2", || {
        let ws = x.windows().unwrap();
        find(&ws, agents).unwrap().desktop == Some(2)
            && find(&ws, extraction).unwrap().desktop == Some(2)
    });
    assert_eq!(x.active(), before, "focus did not move");
    assert_eq!(x.active(), Some(human));

    let monitor = x.monitors().unwrap()[0];
    wait_for("left and right halves", || {
        let ws = x.windows().unwrap();
        let (Some(l), Some(r)) = (
            find(&ws, agents).unwrap().geometry,
            find(&ws, extraction).unwrap().geometry,
        ) else {
            return false;
        };
        l.x == monitor.x
            && l.x + l.w as i32 <= r.x + 2
            && r.x + r.w as i32 >= monitor.x + monitor.w as i32 - 2
    });
    let ws = x.windows().unwrap();
    assert_eq!(
        find(&ws, human).unwrap().desktop,
        Some(1),
        "the human window stayed"
    );

    // A second pass is a no-op: everything is in place.
    let again = plan(&rules, &ws);
    for action in &again.actions {
        assert_eq!(action.desktop, None, "{action:?}");
        assert!(
            x.apply(action, &ws).unwrap().is_empty(),
            "{action:?} changed something"
        );
    }
}

#[test]
fn lists_displays_numbered_from_one() {
    let Some(display) = display() else {
        eprintln!("SPYHOP_X11_TEST_DISPLAY not set: skipped");
        return;
    };
    let start = Instant::now();
    let x = loop {
        match X11::connect(&Display {
            display: display.clone(),
            xauthority: None,
        }) {
            Ok(x) => break x,
            Err(e) if start.elapsed() > Duration::from_secs(10) => panic!("{e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    };
    let displays = x.displays().unwrap();
    eprintln!("{displays:?}");
    assert!(!displays.is_empty());
    assert_eq!(displays[0].number, 1);
    // CI's Xvfb has one 1920x1080 screen.
    assert_eq!((displays[0].bounds.w, displays[0].bounds.h), (1920, 1080));
    assert!(displays[0].work.w <= displays[0].bounds.w);
    assert_eq!(displays[0].scale, None);
}
