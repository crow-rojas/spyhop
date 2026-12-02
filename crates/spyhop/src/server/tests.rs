// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Router tests with a fake backend: guards, the allowlist on log requests, and that the local
//! listener has no mutation route.

use std::collections::BTreeMap;
use std::sync::Mutex;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use spyhop_core::allowlist::{Allowlist, Manager, UnitRef};
use spyhop_core::api::{BackendStatus, Container, LogLine, UnitState};
use spyhop_core::backend::{Backend, LogsError, UnitsReport};
use tower::ServiceExt;

use super::*;

#[derive(Default)]
struct Fake {
    /// Units the backend was asked logs for.
    asked: Mutex<Vec<String>>,
}

impl Backend for Fake {
    async fn health(&self) -> BTreeMap<String, BackendStatus> {
        BTreeMap::from([("systemd".to_owned(), BackendStatus::ok())])
    }
    async fn units(&self) -> UnitsReport {
        UnitsReport {
            units: vec![UnitState {
                name: "mercado-merge.service".into(),
                manager: Manager::System,
                description: "Merge".into(),
                load_state: "loaded".into(),
                active_state: "failed".into(),
                sub_state: "failed".into(),
                result: Some("exit-code".into()),
                exec_main_status: Some(1),
                active_enter_usec: None,
                next_elapse_usec: None,
                last_trigger_usec: None,
                controllable: true,
                failed: true,
            }],
            errors: vec![],
        }
    }
    async fn logs(&self, unit: &UnitRef, lines: u32) -> Result<Vec<LogLine>, LogsError> {
        self.asked.lock().unwrap().push(format!("{unit} {lines}"));
        Ok(vec![LogLine {
            time_usec: 1,
            priority: Some(6),
            identifier: None,
            pid: None,
            message: "hello".into(),
            cursor: "s=1".into(),
        }])
    }
    async fn containers(&self) -> Option<Result<Vec<Container>, String>> {
        Some(Err("docker: cannot connect".into()))
    }
}

const PORT: u16 = 7307;
const HOST: &str = "crowpc-dev.tail1.ts.net";
const LOGIN: &str = "owner@example.com";

fn app() -> Arc<App<Fake>> {
    Arc::new(App {
        backend: Fake::default(),
        name: "crowpc-dev".into(),
        os: Os::Linux,
        url: format!("https://{HOST}"),
        allow: Allowlist {
            watch: vec!["mercado-*.service".into(), "user:ci-node.service".into()],
            control: vec!["mercado-*.service".into()],
        },
        metrics: Collector::new(),
    })
}

fn local(app: Arc<App<Fake>>) -> Router {
    local_router(app, LocalGuard { port: PORT })
}

fn tailnet(app: Arc<App<Fake>>) -> Router {
    tailnet_router(
        app,
        TailnetGuard::from_url(&format!("https://{HOST}"), vec![LOGIN.into()]),
    )
}

async fn send(router: Router, req: Request<Body>) -> (StatusCode, serde_json::Value) {
    let res = router.oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

fn get_local(path: &str) -> Request<Body> {
    Request::get(path)
        .header("host", format!("127.0.0.1:{PORT}"))
        .body(Body::empty())
        .unwrap()
}

fn get_tailnet(path: &str, login: Option<&str>) -> Request<Body> {
    let mut b = Request::get(path).header("host", HOST);
    if let Some(l) = login {
        b = b.header(guard::LOGIN_HEADER, l);
    }
    b.body(Body::empty()).unwrap()
}

#[tokio::test]
async fn local_serves_reads_on_loopback_host() {
    let (status, body) = send(local(app()), get_local("/api/v1/machine")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "crowpc-dev");
    assert_eq!(body["units"][0]["failed"], true);
    assert!(body["metrics"]["cpus"].as_u64().unwrap() > 0);
    // A Docker error is reported, not fatal.
    assert!(body.get("containers").is_none());
    assert_eq!(body["errors"][0], "docker: cannot connect");
    let req = Request::get("/api/v1/health")
        .header("host", format!("localhost:{PORT}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(local(app()), req).await.0, StatusCode::OK);
}

#[tokio::test]
async fn local_refuses_foreign_host_and_origin() {
    for host in ["evil.example", "127.0.0.1:9999", "127.0.0.1"] {
        let req = Request::get("/api/v1/health")
            .header("host", host)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            send(local(app()), req).await.0,
            StatusCode::MISDIRECTED_REQUEST,
            "{host}"
        );
    }
    let req = Request::get("/api/v1/health").body(Body::empty()).unwrap();
    assert_eq!(
        send(local(app()), req).await.0,
        StatusCode::MISDIRECTED_REQUEST,
        "no Host"
    );

    let req = Request::get("/api/v1/health")
        .header("host", format!("127.0.0.1:{PORT}"))
        .header("origin", "https://evil.example")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(local(app()), req).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn local_has_no_mutation_route() {
    for path in [
        "/api/v1/units/mercado-merge.service/restart",
        "/api/v1/units/mercado-merge.service/stop",
    ] {
        let req = Request::post(path)
            .header("host", format!("127.0.0.1:{PORT}"))
            .body(Body::empty())
            .unwrap();
        let status = send(local(app()), req).await.0;
        assert!(
            status == StatusCode::NOT_FOUND || status == StatusCode::METHOD_NOT_ALLOWED,
            "{path}: {status}"
        );
    }
}

#[tokio::test]
async fn tailnet_requires_an_allowed_login() {
    let (status, _) = send(tailnet(app()), get_tailnet("/api/v1/machine", None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(
        tailnet(app()),
        get_tailnet("/api/v1/machine", Some("someone@else.com")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = send(tailnet(app()), get_tailnet("/api/v1/fleet", Some(LOGIN))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["machines"][0]["reachable"], true);
}

#[tokio::test]
async fn tailnet_refuses_foreign_host() {
    let req = Request::get("/api/v1/health")
        .header("host", "evil.example")
        .header(guard::LOGIN_HEADER, LOGIN)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        send(tailnet(app()), req).await.0,
        StatusCode::MISDIRECTED_REQUEST
    );
    let req = Request::get("/api/v1/health")
        .header("host", format!("{HOST}:443"))
        .header(guard::LOGIN_HEADER, LOGIN)
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(tailnet(app()), req).await.0, StatusCode::OK);
}

#[tokio::test]
async fn logs_only_for_watched_units() {
    let app = app();
    let (status, body) = send(
        local(app.clone()),
        get_local("/api/v1/units/mercado-merge.service/logs?lines=5"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["lines"][0]["message"], "hello");
    let (status, _) = send(
        local(app.clone()),
        get_local("/api/v1/units/user:ci-node.service/logs"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(
        local(app.clone()),
        get_local("/api/v1/units/user:ci-node.service/logs?lines=999999"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    for refused in [
        "/api/v1/units/sshd.service/logs",
        "/api/v1/units/ci-node.service/logs", // the user: unit, asked as a system unit
        "/api/v1/units/mercado-*.service/logs", // a glob, not a unit
        "/api/v1/units/--since=yesterday/logs",
        "/api/v1/units/mercado-a.service%20-n/logs",
    ] {
        let (status, _) = send(local(app.clone()), get_local(refused)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");
    }
    assert_eq!(
        *app.backend.asked.lock().unwrap(),
        [
            "mercado-merge.service 5",
            "user:ci-node.service 200",
            "user:ci-node.service 2000"
        ]
    );
}
