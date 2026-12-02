// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! `spyhop agent`: serve this machine on the local and tailnet listeners.

#[cfg(target_os = "linux")]
use std::net::{Ipv4Addr, SocketAddr};
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::sync::Arc;

use spyhop_core::config::{Fleet, Selected};

#[cfg(target_os = "linux")]
use crate::server::{self, App, LocalGuard, TailnetGuard};

/// Where the tailnet socket goes: systemd's `$RUNTIME_DIRECTORY` (`RuntimeDirectory=spyhop`),
/// else `/run/spyhop`. Only the directory is configurable, never a TCP address (spec §10).
#[cfg(target_os = "linux")]
fn tailnet_socket_path() -> PathBuf {
    let dir = std::env::var("RUNTIME_DIRECTORY")
        .ok()
        .and_then(|d| d.split(':').next().map(str::to_owned))
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/run/spyhop".to_owned());
    PathBuf::from(dir).join("tailnet.sock")
}

#[cfg(target_os = "linux")]
pub async fn run(fleet: &Fleet, selected: Selected<'_>) -> Result<(), String> {
    use spyhop_core::allowlist::Allowlist;
    use spyhop_core::config::Os;

    let m = selected.machine;
    if m.os != Os::Linux {
        return Err(format!(
            "[machines.{}] is os {}, this agent runs on linux",
            selected.name, m.os
        ));
    }
    let backend = spyhop_linux::LinuxBackend::new(m.systemd.as_ref(), m.docker.as_ref());
    let allow = m
        .systemd
        .as_ref()
        .map(|s| Allowlist {
            watch: s.watch.clone(),
            control: s.control.clone(),
        })
        .unwrap_or_default();
    let app = Arc::new(App {
        backend,
        name: selected.name.to_owned(),
        os: m.os,
        url: m.url.clone(),
        allow,
        metrics: crate::metrics::Collector::new(),
    });

    let port = fleet.auth.port;
    let local = tokio::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        .await
        .map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
    let socket_path = tailnet_socket_path();
    let tailnet = bind_private_socket(&socket_path)?;
    tracing::info!(machine = selected.name, %port, socket = %socket_path.display(), "spyhop agent listening");

    let local_app = server::local_router(app.clone(), LocalGuard { port });
    let tailnet_app = server::tailnet_router(
        app,
        TailnetGuard::from_url(&m.url, fleet.auth.allow.clone()),
    );
    let result = tokio::select! {
        r = axum::serve(local, local_app) => r.map_err(|e| format!("local listener: {e}")),
        r = axum::serve(tailnet, tailnet_app) => r.map_err(|e| format!("tailnet listener: {e}")),
        () = shutdown() => Ok(()),
    };
    let _ = std::fs::remove_file(&socket_path);
    result
}

#[cfg(not(target_os = "linux"))]
pub async fn run(_fleet: &Fleet, _selected: Selected<'_>) -> Result<(), String> {
    Err(
        "the agent runs on Linux only so far (Windows: plan task 7; macOS metrics: plan task 4)"
            .into(),
    )
}

/// Binds a Unix socket that only our user (root, in production) can connect to: bound under a
/// temporary name, chmod 0600, then renamed into place, so it is never reachable with looser
/// permissions. A stale socket from a previous run is replaced.
#[cfg(target_os = "linux")]
fn bind_private_socket(path: &std::path::Path) -> Result<tokio::net::UnixListener, String> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    let tmp = path.with_extension(format!("sock.{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let listener = tokio::net::UnixListener::bind(&tmp)
        .map_err(|e| format!("cannot bind {}: {e}", tmp.display()))?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("cannot chmod {}: {e}", tmp.display()))?;
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && !meta.file_type().is_socket()
    {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{} exists and is not a socket", path.display()));
    }
    std::fs::rename(&tmp, path)
        .map_err(|e| format!("cannot move the socket to {}: {e}", path.display()))?;
    Ok(listener)
}

#[cfg(target_os = "linux")]
async fn shutdown() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    tracing::info!("shutting down");
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn private_socket_is_0600_and_replaces_a_stale_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("spyhop-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tailnet.sock");
        let first = super::bind_private_socket(&path).unwrap();
        drop(first);
        let _second = super::bind_private_socket(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        std::fs::write(dir.join("file"), "x").unwrap();
        assert!(super::bind_private_socket(&dir.join("file")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
