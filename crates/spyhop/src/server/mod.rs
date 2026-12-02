// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! The agent's HTTP API (spec §5) on its two listeners (spec §10).
//!
//! - Local: `127.0.0.1:<port>`, read-only routes, no identity; `Host` must be the loopback
//!   address and port and `Origin`, when present, loopback too (DNS rebinding, D7).
//! - Tailnet: what `tailscale serve` proxies to (a root-only Unix socket on Linux); `Host` must be
//!   this machine's serve host name and `Tailscale-User-Login` must be in `[auth].allow`.
//!
//! Both serve the same read routes; mutation routes (`POST /api/v1/units/{unit}/{action}`) are on
//! the tailnet router only, so the loopback listener cannot change anything.
//! `GET /api/v1/fleet` fans out to the peers' tailnet URLs on either listener (spec §5).

mod guard;

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router, middleware};
use serde::Deserialize;
use spyhop_core::allowlist::{Allowlist, UnitRef};
use spyhop_core::api::{ApiError, Fleet, FleetEntry, Health, Logs, MachineState, UnitAction};
use spyhop_core::backend::{Backend, ControlError, LogsError};
use spyhop_core::config::Os;

#[cfg(all(test, unix))]
pub use guard::LOGIN_HEADER;
pub use guard::{LocalGuard, TailnetGuard};

use crate::metrics::Collector;
use crate::peers::{Peer, PeerClient};

/// Default and maximum `lines` of a log request (spec §5).
const DEFAULT_LINES: u32 = 200;
const MAX_LINES: u32 = 2000;

/// What every handler needs.
pub struct App<B> {
    pub backend: B,
    pub name: String,
    pub os: Os,
    pub url: String,
    pub allow: Allowlist,
    pub metrics: Collector,
    /// `[machines.<me>].peers` with their URLs.
    pub peers: Vec<Peer>,
    pub peer_client: PeerClient,
}

pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

fn read_routes<B: Backend>() -> Router<Arc<App<B>>> {
    Router::new()
        .route("/api/v1/health", get(health::<B>))
        .route("/api/v1/machine", get(machine::<B>))
        .route("/api/v1/fleet", get(fleet::<B>))
        .route("/api/v1/units/{unit}/logs", get(logs::<B>))
        .fallback(not_found)
}

/// The loopback listener's router: read-only.
pub fn local_router<B: Backend>(app: Arc<App<B>>, guard: LocalGuard) -> Router {
    read_routes::<B>()
        .layer(middleware::from_fn_with_state(
            Arc::new(guard),
            guard::local,
        ))
        .with_state(app)
}

/// The tailnet listener's router.
pub fn tailnet_router<B: Backend>(app: Arc<App<B>>, guard: TailnetGuard) -> Router {
    read_routes::<B>()
        .route("/api/v1/units/{unit}/{action}", post(control::<B>))
        .layer(middleware::from_fn_with_state(
            Arc::new(guard),
            guard::tailnet,
        ))
        .with_state(app)
}

pub(crate) fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(ApiError {
            error: message.into(),
        }),
    )
        .into_response()
}

async fn not_found() -> Response {
    error(StatusCode::NOT_FOUND, "no such route")
}

async fn health<B: Backend>(State(app): State<Arc<App<B>>>) -> Json<Health> {
    Json(Health {
        version: version(),
        machine: app.name.clone(),
        backends: app.backend.health().await,
    })
}

async fn machine_state<B: Backend>(app: &App<B>) -> MachineState {
    let (report, metrics, containers) = tokio::join!(
        app.backend.units(),
        app.metrics.read(),
        app.backend.containers()
    );
    let mut errors = report.errors;
    let containers = match containers {
        None => None,
        Some(Ok(c)) => Some(c),
        Some(Err(e)) => {
            errors.push(e);
            None
        }
    };
    MachineState {
        name: app.name.clone(),
        os: app.os,
        version: version(),
        units: report.units,
        metrics,
        containers,
        errors,
    }
}

async fn machine<B: Backend>(State(app): State<Arc<App<B>>>) -> Json<MachineState> {
    Json(machine_state(&app).await)
}

/// This machine first, then each peer's `/api/v1/machine`, all read at once (spec §5).
async fn fleet<B: Backend>(State(app): State<Arc<App<B>>>) -> Json<Fleet> {
    let (me, peers) = tokio::join!(machine_state(&app), app.peer_client.fetch_all(&app.peers));
    let me = FleetEntry {
        name: app.name.clone(),
        url: app.url.clone(),
        reachable: true,
        machine: Some(me),
        error: None,
        latency_ms: None,
    };
    let mut machines = Vec::with_capacity(1 + peers.len());
    machines.push(me);
    machines.extend(peers);
    Json(Fleet { machines })
}

#[derive(Deserialize)]
struct LogsQuery {
    lines: Option<u32>,
}

async fn logs<B: Backend>(
    State(app): State<Arc<App<B>>>,
    Path(unit): Path<String>,
    Query(q): Query<LogsQuery>,
) -> Response {
    // A name outside `watch` is 404, and never reaches the backend (spec §5).
    let Some(unit_ref) = UnitRef::parse(&unit).filter(|u| app.allow.is_watched(u)) else {
        return error(StatusCode::NOT_FOUND, "no such unit");
    };
    let lines = q.lines.unwrap_or(DEFAULT_LINES).clamp(1, MAX_LINES);
    match app.backend.logs(&unit_ref, lines).await {
        Ok(lines) => Json(Logs {
            unit: unit_ref.to_string(),
            lines,
        })
        .into_response(),
        Err(LogsError::Unavailable(e)) => error(StatusCode::SERVICE_UNAVAILABLE, e),
        Err(LogsError::Failed(e)) => {
            tracing::warn!(unit = %unit_ref, "log read failed: {e}");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "reading the journal failed",
            )
        }
    }
}

/// `POST /api/v1/units/{unit}/{start,stop,restart}` (spec §5): units outside `watch` are 404
/// like everywhere else, watched units outside `control` 403; every call that passes the
/// allowlist is logged with the caller's Tailscale login.
async fn control<B: Backend>(
    State(app): State<Arc<App<B>>>,
    Path((unit, action)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let Some(unit_ref) = UnitRef::parse(&unit).filter(|u| app.allow.is_watched(u)) else {
        return error(StatusCode::NOT_FOUND, "no such unit");
    };
    let Some(action) = UnitAction::parse(&action) else {
        return error(StatusCode::NOT_FOUND, "no such route");
    };
    // The tailnet guard already required an allowed login.
    let login = headers
        .get(guard::LOGIN_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("?");
    if !app.allow.is_controlled(&unit_ref) {
        tracing::warn!(%login, unit = %unit_ref, action = action.as_str(), "refused: not in control");
        return error(StatusCode::FORBIDDEN, "unit is not in control");
    }
    tracing::info!(%login, unit = %unit_ref, action = action.as_str(), "unit action");
    match app.backend.control(&unit_ref, action).await {
        Ok(result) => {
            tracing::info!(%login, unit = %unit_ref, action = action.as_str(), job = result.job, result = ?result.result, "unit action queued");
            Json(result).into_response()
        }
        Err(ControlError::Unavailable(e)) => error(StatusCode::SERVICE_UNAVAILABLE, e),
        Err(ControlError::Denied(e)) => {
            tracing::warn!(%login, unit = %unit_ref, action = action.as_str(), "systemd refused: {e}");
            error(StatusCode::FORBIDDEN, format!("systemd refused: {e}"))
        }
        Err(ControlError::Failed(e)) => {
            tracing::warn!(%login, unit = %unit_ref, action = action.as_str(), "failed: {e}");
            error(StatusCode::BAD_GATEWAY, e)
        }
    }
}

#[cfg(test)]
mod tests;
