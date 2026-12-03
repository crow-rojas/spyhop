// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! systemd over D-Bus with the generated `zbus_systemd` proxies (spec D4, §6).
//!
//! The system manager is on the system bus. The user manager of `[systemd].user` is reached
//! through `systemd-stdio-bridge` running as that user, talking to the agent over a socketpair:
//! root cannot open another user's bus (dbus-broker refuses it, spec §6), but a child that is
//! that user can. As root the bridge is started under `setpriv` with the user's uid, gid and
//! groups; when the agent already runs as that user (development) it is started directly.

use std::os::fd::OwnedFd;
use std::process::Stdio;

use futures_util::StreamExt;
use treile_core::allowlist::Manager;
use treile_core::api::{PauseKind, UnitAction};
use treile_core::backend::ControlError;
use zbus::connection::Builder;
use zbus::proxy::CacheProperties;
use zbus_systemd::systemd1::{ManagerProxy, ServiceProxy, TimerProxy, UnitProxy};

use crate::passwd::Account;

/// One loaded unit as systemd reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct RawUnit {
    pub name: String,
    pub description: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub result: Option<String>,
    pub exec_main_status: Option<i32>,
    pub active_enter_usec: Option<u64>,
    pub next_elapse_usec: Option<u64>,
    pub last_trigger_usec: Option<u64>,
    /// `running`, `frozen`, `freezing`, `thawing` (cgroup freezer).
    pub freezer_state: String,
}

/// A connection to one systemd manager.
pub struct Systemd {
    conn: zbus::Connection,
    pub manager: Manager,
    /// The bridge process for the user manager; killed when this is dropped.
    _bridge: Option<tokio::process::Child>,
}

impl Systemd {
    /// The system manager.
    pub async fn system() -> Result<Systemd, String> {
        let conn = zbus::Connection::system()
            .await
            .map_err(|e| format!("system bus: {e}"))?;
        Ok(Systemd {
            conn,
            manager: Manager::System,
            _bridge: None,
        })
    }

    /// The user manager of `account`, through `systemd-stdio-bridge` (see the module docs).
    pub async fn user(account: Account, our_euid: u32) -> Result<Systemd, String> {
        let bus = format!("--bus-path=unix:path=/run/user/{}/bus", account.uid);
        let mut cmd = if our_euid == account.uid {
            let mut c = tokio::process::Command::new("systemd-stdio-bridge");
            c.arg(bus);
            c
        } else if our_euid == 0 {
            let mut c = tokio::process::Command::new("setpriv");
            c.arg(format!("--reuid={}", account.uid))
                .arg(format!("--regid={}", account.gid))
                .arg("--init-groups")
                .arg("--")
                .arg("systemd-stdio-bridge")
                .arg(bus);
            c
        } else {
            return Err(format!(
                "the user manager of uid {} needs the agent to run as root or as that user",
                account.uid
            ));
        };

        let (ours, theirs) =
            std::os::unix::net::UnixStream::pair().map_err(|e| format!("socketpair: {e}"))?;
        let theirs_out = theirs.try_clone().map_err(|e| format!("socketpair: {e}"))?;
        cmd.stdin(Stdio::from(OwnedFd::from(theirs)))
            .stdout(Stdio::from(OwnedFd::from(theirs_out)))
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let child = cmd
            .spawn()
            .map_err(|e| format!("cannot start systemd-stdio-bridge: {e}"))?;

        // The bridge serves the stream as an anonymous D-Bus server (sd-bus `set_anonymous`), so
        // ANONYMOUS works whoever we are; EXTERNAL would claim root's uid to a bridge running as
        // the user.
        let conn = Builder::unix_stream(ours)
            .auth_mechanism(zbus::connection::AuthMechanism::Anonymous)
            .build()
            .await
            .map_err(|e| format!("user bus through systemd-stdio-bridge: {e}"))?;
        Ok(Systemd {
            conn,
            manager: Manager::User,
            _bridge: Some(child),
        })
    }

    /// A handle to the bus connection, to make calls without holding the caller's lock.
    pub fn connection(&self) -> zbus::Connection {
        self.conn.clone()
    }

    /// The manager's environment (`KEY=value`); for the user manager this holds what the desktop
    /// session imported (`DISPLAY`, `XAUTHORITY`, `XDG_CURRENT_DESKTOP`, ...).
    pub async fn environment(&self) -> zbus::Result<Vec<String>> {
        ManagerProxy::new(&self.conn).await?.environment().await
    }

    /// The manager's version; Beszel's "does systemd answer on this bus" probe.
    pub async fn version(&self) -> zbus::Result<String> {
        ManagerProxy::new(&self.conn).await?.version().await
    }

    /// Loaded units matching `patterns` (systemd's own matcher), with the properties the API
    /// reports. An empty pattern list returns nothing (systemd would return every unit).
    pub async fn list(&self, patterns: &[String]) -> zbus::Result<Vec<RawUnit>> {
        if patterns.is_empty() {
            return Ok(Vec::new());
        }
        let manager = ManagerProxy::new(&self.conn).await?;
        let listed = manager
            .list_units_by_patterns(Vec::new(), patterns.to_vec())
            .await?;
        let mut units = Vec::with_capacity(listed.len());
        for (name, description, load_state, active_state, sub_state, _following, path, ..) in listed
        {
            let mut unit = RawUnit {
                name,
                description,
                load_state,
                active_state,
                sub_state,
                result: None,
                exec_main_status: None,
                active_enter_usec: None,
                next_elapse_usec: None,
                last_trigger_usec: None,
                freezer_state: String::new(),
            };
            let u = UnitProxy::builder(&self.conn)
                .path(path.clone())
                .cache_properties(CacheProperties::No)
                .build()
                .await?;
            unit.active_enter_usec = nonzero(u.active_enter_timestamp().await?);
            // Older systemd has no FreezerState: treat as running.
            unit.freezer_state = u.freezer_state().await.unwrap_or_else(|_| "running".into());
            if unit.name.ends_with(".service") {
                let s = ServiceProxy::builder(&self.conn)
                    .path(path)
                    .cache_properties(CacheProperties::No)
                    .build()
                    .await?;
                unit.result = Some(s.result().await?);
                unit.exec_main_status = Some(s.exec_main_status().await?);
            } else if unit.name.ends_with(".timer") {
                let t = TimerProxy::builder(&self.conn)
                    .path(path)
                    .cache_properties(CacheProperties::No)
                    .build()
                    .await?;
                unit.result = Some(t.result().await?);
                unit.next_elapse_usec = nonzero(t.next_elapse_u_sec_realtime().await?).or(
                    monotonic_to_realtime(t.next_elapse_u_sec_monotonic().await?),
                );
                unit.last_trigger_usec = nonzero(t.last_trigger_u_sec().await?);
            }
            units.push(unit);
        }
        units.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(units)
    }
}

/// Queues `action` on `name` in `replace` mode (what `systemctl start|stop|restart` does) and
/// waits up to `wait` for the job's `JobRemoved` signal. systemd sends that signal to the client
/// that queued the job, so no `Subscribe` (and its stream of every unit change) is needed.
/// Returns the job path and its result, `None` if it was still running.
pub async fn control(
    conn: &zbus::Connection,
    name: &str,
    action: UnitAction,
    wait: std::time::Duration,
) -> Result<(String, Option<String>), ControlError> {
    let manager = ManagerProxy::new(conn).await.map_err(control_error)?;
    // Listen before queuing, so a job that finishes at once is not missed.
    let mut removed = manager.receive_job_removed().await.map_err(control_error)?;
    let (name, mode) = (name.to_owned(), "replace".to_owned());
    let job = match action {
        UnitAction::Start => manager.start_unit(name, mode).await,
        UnitAction::Stop => manager.stop_unit(name, mode).await,
        UnitAction::Restart => manager.restart_unit(name, mode).await,
    }
    .map_err(control_error)?;
    let result = tokio::time::timeout(wait, async {
        while let Some(signal) = removed.next().await {
            if let Ok(args) = signal.args()
                && args.job == job
            {
                return Some(args.result);
            }
        }
        None
    })
    .await
    .ok()
    .flatten();
    Ok((job.to_string(), result))
}

/// Game mode on one unit (spec §9): `StopUnit`/`StartUnit` for timers, `FreezeUnit`/`ThawUnit`
/// (the cgroup freezer, so a scrape mid-session resumes) for services. Start and stop are
/// queued in `replace` mode; the timer's job is quick, so its result is not awaited.
pub async fn game_step(
    conn: &zbus::Connection,
    name: &str,
    kind: PauseKind,
    pause: bool,
) -> Result<(), String> {
    let manager = ManagerProxy::new(conn).await.map_err(|e| e.to_string())?;
    let (name, mode) = (name.to_owned(), "replace".to_owned());
    let result = match (kind, pause) {
        (PauseKind::StopTimer, true) => manager.stop_unit(name, mode).await.map(drop),
        (PauseKind::StopTimer, false) => manager.start_unit(name, mode).await.map(drop),
        (PauseKind::Freeze, true) => manager.freeze_unit(name).await,
        (PauseKind::Freeze, false) => manager.thaw_unit(name).await,
        (PauseKind::EndTask, _) => return Err("scheduled tasks exist on Windows only".into()),
    };
    result.map_err(|e| match control_error(e) {
        ControlError::Denied(m) => format!("systemd refused: {m}"),
        ControlError::Failed(m) | ControlError::Unavailable(m) => m,
    })
}

/// A refusal for lack of privilege is `Denied`; anything else (no such unit, ...) `Failed`.
fn control_error(e: zbus::Error) -> ControlError {
    use zbus::fdo::Error as Fdo;
    match &e {
        // zbus turns the standard D-Bus errors into `fdo::Error` variants.
        zbus::Error::FDO(fdo) => match fdo.as_ref() {
            Fdo::AccessDenied(m) | Fdo::InteractiveAuthorizationRequired(m) => {
                ControlError::Denied(m.clone())
            }
            other => ControlError::Failed(other.to_string()),
        },
        zbus::Error::MethodError(name, detail, _)
            if matches!(
                name.as_str(),
                "org.freedesktop.DBus.Error.AccessDenied"
                    | "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired"
            ) =>
        {
            ControlError::Denied(detail.clone().unwrap_or_else(|| name.to_string()))
        }
        zbus::Error::MethodError(name, detail, _) => ControlError::Failed(match detail {
            Some(d) => format!("{name}: {d}"),
            None => name.to_string(),
        }),
        _ => ControlError::Failed(e.to_string()),
    }
}

/// Timers with only monotonic triggers (`OnUnitActiveSec=`, ...) report their next elapse on
/// `CLOCK_MONOTONIC`; shifted to wall-clock time the way `systemctl list-timers` shows it.
fn monotonic_to_realtime(mono_usec: u64) -> Option<u64> {
    use rustix::time::{ClockId, clock_gettime};
    let mono = nonzero(mono_usec)?;
    let usec =
        |t: rustix::time::Timespec| (t.tv_sec as u64) * 1_000_000 + (t.tv_nsec as u64) / 1_000;
    let now_mono = usec(clock_gettime(ClockId::Monotonic));
    let now_real = usec(clock_gettime(ClockId::Realtime));
    Some(now_real.saturating_add(mono.saturating_sub(now_mono)))
}

/// systemd reports "never" as 0 and "infinity" as `u64::MAX`.
fn nonzero(usec: u64) -> Option<u64> {
    (usec != 0 && usec != u64::MAX).then_some(usec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polkit_refusals_are_denied() {
        let polkit = zbus::Error::FDO(Box::new(
            zbus::fdo::Error::InteractiveAuthorizationRequired(
                "Interactive authentication required.".into(),
            ),
        ));
        assert_eq!(
            control_error(polkit),
            ControlError::Denied("Interactive authentication required.".into())
        );
        let denied = zbus::Error::FDO(Box::new(zbus::fdo::Error::AccessDenied("no".into())));
        assert!(matches!(control_error(denied), ControlError::Denied(_)));
        let other = zbus::Error::FDO(Box::new(zbus::fdo::Error::Failed("boom".into())));
        assert!(matches!(control_error(other), ControlError::Failed(_)));
    }
}
