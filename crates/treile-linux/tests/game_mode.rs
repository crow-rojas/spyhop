// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Game mode against a real systemd user manager (plan task 8), on throwaway transient units
//! this test creates and removes: `treile-test-gm<pid>-*`. Nothing else is touched.
//!
//! Needs a user manager and `systemd-run`, so it is ignored by default:
//! `cargo test -p treile-linux --test game_mode -- --ignored`.
#![cfg(target_os = "linux")]

use std::process::Command;

use treile_core::api::{PauseAction, PauseKind};
use treile_core::backend::Backend;
use treile_core::config::{MachineGameMode, Systemd};
use treile_linux::LinuxBackend;

fn systemctl(args: &[&str]) -> String {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .expect("systemctl");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn run(args: &[&str]) {
    let ok = Command::new("systemd-run")
        .arg("--user")
        .args(args)
        .output()
        .expect("systemd-run")
        .status
        .success();
    assert!(ok, "systemd-run {args:?}");
}

/// Stops (and first thaws) every unit the test made, even when it fails.
struct Units(Vec<String>);

impl Drop for Units {
    fn drop(&mut self) {
        for u in &self.0 {
            let _ = Command::new("systemctl")
                .args(["--user", "thaw", u])
                .output();
        }
        let _ = Command::new("systemctl")
            .args(["--user", "stop"])
            .args(&self.0)
            .output();
        let _ = Command::new("systemctl")
            .args(["--user", "reset-failed"])
            .args(&self.0)
            .output();
    }
}

#[tokio::test]
#[ignore = "needs a systemd user manager; creates transient treile-test-* units"]
async fn stops_timers_freezes_services_and_restores_them() {
    let p = format!("treile-test-gm{}", std::process::id());
    let (timer, svc, idle, pin) = (
        format!("{p}-t.timer"),
        format!("{p}-s.service"),
        format!("{p}-t.service"),
        format!("{p}-pin.service"),
    );
    let _cleanup = Units(vec![svc.clone(), pin.clone(), timer.clone(), idle.clone()]);
    run(&[
        &format!("--unit={p}-t"),
        "--on-calendar=*-*-* 03:33:00",
        "true",
    ]);
    run(&[&format!("--unit={p}-s"), "sleep", "600"]);
    // A stopped transient timer is unloaded unless something references it; real timers have
    // unit files. `After=` references it without starting anything.
    run(&[
        &format!("--unit={p}-pin"),
        &format!("--property=After={timer}"),
        "sleep",
        "600",
    ]);

    let user = std::env::var("USER").expect("USER");
    let backend = LinuxBackend::new(
        Some(&Systemd {
            user: Some(user),
            watch: vec![format!("user:{p}-*")],
            control: vec![],
        }),
        None,
        None,
    )
    .with_game_mode(Some(&MachineGameMode {
        pause_timers: vec![format!("user:{p}-*.timer")],
        freeze_units: vec![
            format!("user:{p}-s*.service"),
            format!("user:{p}-t*.service"),
        ],
        ..Default::default()
    }));

    let mut targets = backend.pause_targets().await.unwrap();
    targets.sort_by(|a, b| a.unit.cmp(&b.unit));
    assert_eq!(
        targets,
        [
            PauseAction {
                kind: PauseKind::Freeze,
                unit: format!("user:{svc}")
            },
            PauseAction {
                kind: PauseKind::StopTimer,
                unit: format!("user:{timer}")
            },
        ],
        "the timer's idle service and the unlisted pin are not targets"
    );

    for t in &targets {
        backend.pause(t).await.unwrap();
    }
    assert_eq!(systemctl(&["is-active", &timer]), "inactive");
    assert_eq!(
        systemctl(&["show", "-p", "FreezerState", "--value", &svc]),
        "frozen"
    );
    // Nothing is left to pause while paused.
    assert!(backend.pause_targets().await.unwrap().is_empty());

    for t in targets.iter().rev() {
        backend.resume(t).await.unwrap();
    }
    assert_eq!(systemctl(&["is-active", &timer]), "active");
    assert_eq!(
        systemctl(&["show", "-p", "FreezerState", "--value", &svc]),
        "running"
    );
    assert_eq!(systemctl(&["is-active", &svc]), "active");
}
