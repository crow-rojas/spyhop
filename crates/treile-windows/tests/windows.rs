// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! The Windows backend on a real Windows session (CI: the windows-latest runner). Uses only
//! throwaway windows this test creates; the scheduled-task test runs only on GitHub Actions
//! (`GITHUB_ACTIONS=true`), never on a person's PC.
#![cfg(windows)]
#![allow(unsafe_code)]

use std::time::{Duration, Instant};

use treile_core::config::{Rect, WindowRule};
use treile_core::windows::{Rules, plan};
use treile_windows::wins;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW,
    SW_SHOWNOACTIVATE, ShowWindow, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use windows::core::PCWSTR;

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: forwarding the arguments Windows gave us.
    unsafe { DefWindowProcW(h, msg, w, l) }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A visible top-level window owned by this test, shown without activation.
fn throwaway(title: &str) -> isize {
    let class = wide("TreileTestWindow");
    let title = wide(title);
    // SAFETY: plain FFI calls; the class name and title buffers outlive the calls.
    unsafe {
        let instance = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc); // a second registration fails harmlessly
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            400,
            300,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .unwrap();
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        h.0 as isize
    }
}

#[test]
fn lists_and_places_a_window_without_changing_the_foreground() {
    treile_windows::init_process();
    let monitors = wins::monitors();
    if monitors.is_empty() {
        eprintln!("no monitor on this session: skipped");
        return;
    }
    let tag = std::process::id();
    let id = throwaway(&format!("Agents {tag} - test"));
    let listed = wins::list();
    let me = listed
        .iter()
        .find(|w| w.id == id.to_string())
        .expect("the test window is listed");
    assert!(
        me.exe
            .as_deref()
            .is_some_and(|e| e.to_lowercase().ends_with(".exe")),
        "{me:?}"
    );
    assert_eq!(me.classes, ["TreileTestWindow"]);

    let rules = Rules::new(&[WindowRule {
        name: "agents".into(),
        exe: None,
        title: Some(format!("^Agents {tag}\\b")),
        class: Some("TreileTestWindow".into()),
        aumid: None,
        desktop: None,
        monitor: Some(1),
        rect: Some(Rect::LeftHalf),
    }])
    .unwrap();
    let p = plan(&rules, &listed);
    let before = wins::foreground();
    if before == id {
        assert_eq!(p.skipped.len(), 1, "the foreground window is never planned");
        eprintln!("the test window became the foreground: placement skipped by design");
    } else {
        assert_eq!(p.actions.len(), 1, "{p:?}");
        assert!(
            wins::place(id, 1, Rect::LeftHalf, &monitors).unwrap(),
            "it moved"
        );
        assert_eq!(
            wins::foreground(),
            before,
            "placement does not change the foreground"
        );
        let target = monitors[0].work.place(Rect::LeftHalf);
        let start = Instant::now();
        loop {
            let g = wins::list()
                .into_iter()
                .find(|w| w.id == id.to_string())
                .and_then(|w| w.geometry)
                .unwrap();
            if (g.x - target.x).abs() <= 2 && (g.w as i32 - target.w as i32).abs() <= 2 {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "frame {g:?}, wanted {target:?}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            !wins::place(id, 1, Rect::LeftHalf, &monitors).unwrap(),
            "second time: already there"
        );
    }
    // SAFETY: destroying the window this thread created.
    let _ = unsafe { DestroyWindow(HWND(id as *mut std::ffi::c_void)) };
}

#[test]
fn reads_runs_and_ends_a_throwaway_scheduled_task() {
    if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
        eprintln!("creates a scheduled task: runs on GitHub Actions only");
        return;
    }
    let name = format!("TreileTest-{}", std::process::id());
    let schtasks = |args: &[&str]| {
        let out = std::process::Command::new("schtasks")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "schtasks {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    schtasks(&[
        "/Create",
        "/TN",
        &name,
        "/TR",
        "cmd /c exit 3",
        "/SC",
        "ONCE",
        "/ST",
        "23:59",
        "/F",
    ]);
    let result = std::panic::catch_unwind(|| {
        let s = treile_windows::tasks::Scheduler::connect().unwrap();
        let u = s.state(&name, true).unwrap();
        assert_eq!(u.sub_state, "ready", "{u:?}");
        assert_eq!(u.result.as_deref(), Some("has-not-run"));
        assert!(!u.failed);
        assert!(u.next_elapse_usec.is_some(), "a ONCE task has a next run");

        s.run(&name).unwrap();
        let start = Instant::now();
        let u = loop {
            let u = s.state(&name, true).unwrap();
            if u.sub_state != "running" && u.result.as_deref() != Some("has-not-run") {
                break u;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "{u:?}");
            std::thread::sleep(Duration::from_millis(200));
        };
        assert_eq!(u.result.as_deref(), Some("exit-code 3"), "{u:?}");
        assert!(u.failed);
        assert!(u.last_trigger_usec.is_some());
        s.end(&name).unwrap();
        let (units, errors) =
            treile_windows::tasks::list(&[name.clone(), "No such task".into()], &[]);
        assert_eq!(units.len(), 1);
        assert_eq!(errors.len(), 1, "{errors:?}");
    });
    schtasks(&["/Delete", "/TN", &name, "/F"]);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

#[test]
fn displays_are_real_or_refused_with_the_reason() {
    match treile_windows::wins::displays() {
        Ok(list) => {
            eprintln!("{list:?}");
            assert!(!list.is_empty());
            let mut numbers: Vec<u32> = list.iter().map(|d| d.number).collect();
            numbers.dedup();
            assert_eq!(numbers.len(), list.len(), "display numbers are unique");
            assert_eq!(
                list.iter().filter(|d| d.primary).count(),
                1,
                "one primary display"
            );
            assert!(list.iter().all(|d| d.name.starts_with(r"\\.\DISPLAY")));
        }
        Err(e) => assert!(e.contains("session"), "{e}"),
    }
}

#[test]
fn a_child_process_is_found_and_ended() {
    // `ping -n 60` keeps running for about a minute unless ended.
    let mut child = std::process::Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let found = treile_windows::procs::descendants(std::process::id());
    assert!(
        found.contains(&child.id()),
        "{found:?} lacks {}",
        child.id()
    );
    assert!(treile_windows::procs::terminate(&[child.id()]).is_empty());
    let status = child.wait().unwrap();
    assert!(!status.success(), "ended, not finished: {status:?}");
}

#[test]
fn an_orphaned_program_is_found_by_its_image_path() {
    let mut child = std::process::Command::new(r"C:\Windows\System32\PING.EXE")
        .args(["-n", "60", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // Lower case on purpose: Windows paths compare case-insensitively.
    let found = treile_windows::procs::by_image(r"c:\windows\system32\ping.exe");
    assert!(
        found.contains(&child.id()),
        "{found:?} lacks {}",
        child.id()
    );
    assert!(treile_windows::procs::terminate(&[child.id()]).is_empty());
    let _ = child.wait();
}
