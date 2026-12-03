// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! `spyhop desktops-probe` answers (JSON, or an error) and never hangs, whatever winvd does on
//! this Windows build (a GitHub Windows Server runner usually has no virtual desktop service,
//! which exercises the degraded path).
#![cfg(windows)]

use std::time::{Duration, Instant};

#[test]
fn probe_answers_or_fails_cleanly() {
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_spyhop"))
        .arg("desktops-probe")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(20), "the probe hung");
        std::thread::sleep(Duration::from_millis(100));
    }
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    eprintln!("probe: {} {stdout} {stderr}", out.status);
    if out.status.success() {
        let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert!(v["desktops"].as_u64().unwrap() >= 1);
    } else if !stderr.trim().is_empty() {
        assert!(
            stderr.contains("winvd") || stderr.contains("build"),
            "{stderr}"
        );
    }
    // A failure with an empty stderr is winvd crashing the probe: exactly what the child
    // process is for; the agent then reports `virtual_desktops: degraded`.
}
