// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Window rules on a Linux desktop (plan task 10): pick the backend and run one pass.
//!
//! The agent runs as root, outside the person's desktop session, so it learns the session from
//! the user manager's environment (what the session imported: `DISPLAY`, `XAUTHORITY`,
//! `XDG_CURRENT_DESKTOP`, `WAYLAND_DISPLAY`), falling back to its own. `backend = "auto"` picks
//! KWin when `XDG_CURRENT_DESKTOP` names KDE, else X11 when there is a `DISPLAY`.
//! Hyprland and Sway are later (spec §8); GNOME has no API (spec §11).

use std::collections::BTreeMap;

use treile_core::api::{ApplyReport, WindowEntry, WindowsReport};
use treile_core::config::{Backend as BackendKind, Windows};
use treile_core::windows::{Rules, plan};

use crate::passwd::Account;
use crate::x11::{Display, X11};

/// The session variables a pass needs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    pub vars: BTreeMap<String, String>,
}

impl Session {
    /// From `KEY=value` lines (the user manager's `Environment`).
    pub fn from_env_lines(lines: &[String]) -> Session {
        let vars = lines
            .iter()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        Session { vars }
    }

    /// The agent's own variables, for keys the session did not set.
    pub fn or_process_env(mut self) -> Session {
        for key in [
            "DISPLAY",
            "XAUTHORITY",
            "XDG_CURRENT_DESKTOP",
            "WAYLAND_DISPLAY",
        ] {
            if !self.vars.contains_key(key)
                && let Ok(v) = std::env::var(key)
            {
                self.vars.insert(key.to_owned(), v);
            }
        }
        self
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.vars
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }
}

/// Which backend a pass uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chosen {
    X11(Display),
    Kwin,
}

/// Picks the backend for `kind` in `session`, or says why there is none.
pub fn choose(kind: BackendKind, session: &Session) -> Result<Chosen, String> {
    let kde = session
        .get("XDG_CURRENT_DESKTOP")
        .is_some_and(|d| d.split(':').any(|p| p.eq_ignore_ascii_case("KDE")));
    let x11 = || {
        session
            .get("DISPLAY")
            .map(|d| {
                Chosen::X11(Display {
                    display: d.to_owned(),
                    xauthority: session.get("XAUTHORITY").map(str::to_owned),
                })
            })
            .ok_or_else(|| {
                "no DISPLAY in the desktop session (is anyone logged in to a graphical session?)"
                    .to_owned()
            })
    };
    match kind {
        BackendKind::Kwin => Ok(Chosen::Kwin),
        BackendKind::X11 => x11(),
        BackendKind::Auto if kde => Ok(Chosen::Kwin),
        BackendKind::Auto => {
            if session.get("DISPLAY").is_none() && session.get("WAYLAND_DISPLAY").is_some() {
                let desktop = session.get("XDG_CURRENT_DESKTOP").unwrap_or("unknown");
                return Err(format!(
                    "Wayland session ({desktop}) without a supported backend; KWin only so far"
                ));
            }
            x11()
        }
        BackendKind::Winvd => Err("winvd is a Windows backend".into()),
    }
}

/// What one pass did (the API's `ApplyReport`).
pub type PassReport = ApplyReport;

/// One pass of the rules over the session's windows.
pub async fn pass(
    config: &Windows,
    rules: &Rules,
    session: &Session,
    user: Option<(Account, &zbus::Connection)>,
) -> Result<PassReport, String> {
    match choose(config.backend, session)? {
        Chosen::X11(display) => {
            let rules = rules.clone();
            tokio::task::spawn_blocking(move || x11_pass(&display, &rules))
                .await
                .map_err(|e| format!("X11 pass panicked: {e}"))?
        }
        Chosen::Kwin => {
            let (account, bus) =
                user.ok_or("KWin is reached on the user's session bus: set [systemd].user")?;
            let text = crate::kwin::script(&config.rules);
            let path = crate::kwin::write_script(account.uid, account.gid, &text)?;
            let result = crate::kwin::run(bus, &path).await;
            let _ = std::fs::remove_file(&path);
            result.map(|()| PassReport {
                backend: "kwin".into(),
                changes: vec!["script run (see KWin's journal for what it moved)".into()],
                ..Default::default()
            })
        }
    }
}

/// The session's windows and the rule each matches (X11 only: a KWin script cannot answer).
pub async fn list(
    config: &Windows,
    rules: &Rules,
    session: &Session,
) -> Result<WindowsReport, String> {
    match choose(config.backend, session)? {
        Chosen::Kwin => Err(
            "listing windows is X11-only; KWin logs what its script moved in the user's journal"
                .into(),
        ),
        Chosen::X11(display) => {
            let rules = rules.clone();
            tokio::task::spawn_blocking(move || {
                let x = X11::connect(&display)?;
                let monitors = x.monitors().unwrap_or_default();
                let windows = x
                    .windows()?
                    .into_iter()
                    .map(|w| {
                        let monitor = w.geometry.and_then(|g| {
                            let (cx, cy) = (g.x + g.w as i32 / 2, g.y + g.h as i32 / 2);
                            monitors
                                .iter()
                                .position(|m| {
                                    cx >= m.x
                                        && cy >= m.y
                                        && cx < m.x + m.w as i32
                                        && cy < m.y + m.h as i32
                                })
                                .map(|i| i as u32 + 1)
                        });
                        let rule = rules.find(&w).map(|r| r.name.clone());
                        WindowEntry {
                            window: w,
                            monitor,
                            rule,
                        }
                    })
                    .collect();
                Ok(WindowsReport {
                    backend: "x11".into(),
                    desktops: Some(x.desktop_count()),
                    windows,
                })
            })
            .await
            .map_err(|e| format!("X11 listing panicked: {e}"))?
        }
    }
}

fn x11_pass(display: &Display, rules: &Rules) -> Result<PassReport, String> {
    let x = X11::connect(display)?;
    let windows = x.windows()?;
    let p = plan(rules, &windows);
    let before = x.active();
    let mut report = PassReport {
        backend: "x11".into(),
        skipped_active: p.skipped.len(),
        ..Default::default()
    };
    for action in &p.actions {
        match x.apply(action, &windows) {
            Ok(done) => report
                .changes
                .extend(done.into_iter().map(|d| format!("{}: {d}", action.rule))),
            Err(e) => report.errors.push(format!("{}: {e}", action.rule)),
        }
    }
    let after = x.active();
    if before != after {
        // Should never happen (no request activates a window); logged so a focus steal is visible.
        report.errors.push(format!(
            "the active window changed during the pass ({before:?} -> {after:?})"
        ));
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(pairs: &[(&str, &str)]) -> Session {
        Session {
            vars: pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn auto_picks_kwin_on_kde_and_x11_elsewhere() {
        assert_eq!(
            choose(
                BackendKind::Auto,
                &session(&[("XDG_CURRENT_DESKTOP", "KDE"), ("DISPLAY", ":0")])
            ),
            Ok(Chosen::Kwin)
        );
        assert_eq!(
            choose(
                BackendKind::Auto,
                &session(&[
                    ("XDG_CURRENT_DESKTOP", "XFCE"),
                    ("DISPLAY", ":0"),
                    ("XAUTHORITY", "/run/user/1000/xauth")
                ])
            ),
            Ok(Chosen::X11(Display {
                display: ":0".into(),
                xauthority: Some("/run/user/1000/xauth".into())
            }))
        );
        let err = choose(
            BackendKind::Auto,
            &session(&[
                ("XDG_CURRENT_DESKTOP", "GNOME"),
                ("WAYLAND_DISPLAY", "wayland-0"),
            ]),
        )
        .unwrap_err();
        assert!(err.contains("Wayland session (GNOME)"), "{err}");
        assert!(
            choose(BackendKind::Auto, &session(&[]))
                .unwrap_err()
                .contains("no DISPLAY")
        );
        assert_eq!(choose(BackendKind::Kwin, &session(&[])), Ok(Chosen::Kwin));
    }

    #[test]
    fn session_from_the_user_manager_environment() {
        let s = Session::from_env_lines(&[
            "DISPLAY=:1".into(),
            "PATH=/usr/bin".into(),
            "broken".into(),
            "XAUTHORITY=".into(),
        ]);
        assert_eq!(s.get("DISPLAY"), Some(":1"));
        assert_eq!(s.get("XAUTHORITY"), None, "empty counts as unset");
    }
}
