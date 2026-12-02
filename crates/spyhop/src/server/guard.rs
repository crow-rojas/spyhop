// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Request guards: `Host`/`Origin` on the local listener, `Host` and identity on the tailnet one.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;

use super::error;

/// Header `tailscale serve` sets to the sending device owner's login (and strips from callers).
pub const LOGIN_HEADER: &str = "tailscale-user-login";

#[derive(Debug, Clone)]
pub struct LocalGuard {
    pub port: u16,
}

impl LocalGuard {
    fn host_ok(&self, host: &str) -> bool {
        let p = self.port;
        host == format!("127.0.0.1:{p}") || host.eq_ignore_ascii_case(&format!("localhost:{p}"))
    }

    /// Absent, or a loopback origin of any port (a local tool's page), never a web site.
    fn origin_ok(origin: &str) -> bool {
        let Some(rest) = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"))
        else {
            return false;
        };
        let host = rest.rsplit_once(':').map_or(rest, |(h, port)| {
            if port.chars().all(|c| c.is_ascii_digit()) {
                h
            } else {
                rest
            }
        });
        host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") || host == "[::1]"
    }
}

#[derive(Debug, Clone)]
pub struct TailnetGuard {
    /// This machine's serve host name (from its `url`), e.g. `crowpc-dev.tailnet.ts.net`.
    pub host: String,
    /// `[auth].allow`.
    pub allow: Vec<String>,
}

impl TailnetGuard {
    /// Builds the guard from a machine's `url`.
    pub fn from_url(url: &str, allow: Vec<String>) -> TailnetGuard {
        TailnetGuard {
            host: url_host(url).to_ascii_lowercase(),
            allow,
        }
    }

    /// No `Origin`, or this machine's own HTTPS origin; and no `Sec-Fetch-Site` saying the
    /// request comes from another site.
    fn same_origin(&self, headers: &HeaderMap) -> bool {
        let origin_ok = header_str(headers, header::ORIGIN).is_none_or(|o| {
            let o = o.strip_suffix(":443").unwrap_or(o);
            o.strip_prefix("https://")
                .is_some_and(|h| h.eq_ignore_ascii_case(&self.host))
        });
        let site_ok =
            header_str(headers, "sec-fetch-site").is_none_or(|s| s == "same-origin" || s == "none");
        origin_ok
            && site_ok
            && headers
                .get(header::ORIGIN)
                .is_none_or(|v| v.to_str().is_ok())
    }

    fn host_ok(&self, host: &str) -> bool {
        // Port-less, or the HTTPS default port serve uses.
        let host = host.strip_suffix(":443").unwrap_or(host);
        host.eq_ignore_ascii_case(&self.host)
    }
}

/// `https://name.example:8443/x` -> `name.example`.
pub fn url_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    match authority.rsplit_once(':') {
        Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => authority,
    }
}

fn header_str(headers: &HeaderMap, name: impl header::AsHeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

pub async fn local(State(guard): State<Arc<LocalGuard>>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    if !header_str(headers, header::HOST).is_some_and(|h| guard.host_ok(h)) {
        return error(
            StatusCode::MISDIRECTED_REQUEST,
            "wrong Host for this listener",
        );
    }
    if let Some(origin) = headers.get(header::ORIGIN)
        && !origin.to_str().is_ok_and(LocalGuard::origin_ok)
    {
        return error(
            StatusCode::FORBIDDEN,
            "cross-origin requests are not allowed",
        );
    }
    next.run(req).await
}

pub async fn tailnet(State(guard): State<Arc<TailnetGuard>>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    if !header_str(headers, header::HOST).is_some_and(|h| guard.host_ok(h)) {
        return error(
            StatusCode::MISDIRECTED_REQUEST,
            "wrong Host for this listener",
        );
    }
    if !header_str(headers, LOGIN_HEADER).is_some_and(|l| guard.allow.iter().any(|a| a == l)) {
        return error(StatusCode::FORBIDDEN, "not an allowed Tailscale login");
    }
    // A web page on any site, opened in a browser on an allowed device, could send a simple
    // POST here and arrive with the owner's identity. Changes must come from no page at all (the
    // plugin worker, curl) or from this machine's own origin (the phone page, plan task 11).
    if !req.method().is_safe() && !guard.same_origin(headers) {
        return error(
            StatusCode::FORBIDDEN,
            "cross-origin requests may not change anything",
        );
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_hosts() {
        assert_eq!(
            url_host("https://crowpc-dev.tail1.ts.net"),
            "crowpc-dev.tail1.ts.net"
        );
        assert_eq!(
            url_host("https://crowpc-dev.tail1.ts.net:8443/x?y"),
            "crowpc-dev.tail1.ts.net"
        );
        assert_eq!(url_host("http://u@h:1"), "h");
    }

    #[test]
    fn origins() {
        for ok in [
            "http://127.0.0.1:7307",
            "http://localhost:3000",
            "http://[::1]:80",
            "http://localhost",
        ] {
            assert!(LocalGuard::origin_ok(ok), "{ok}");
        }
        for bad in [
            "null",
            "https://evil.example",
            "http://127.0.0.1.evil.example",
            "http://localhost.evil:80",
            "",
        ] {
            assert!(!LocalGuard::origin_ok(bad), "{bad}");
        }
    }
}
