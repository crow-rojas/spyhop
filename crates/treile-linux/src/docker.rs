// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Docker containers through the Engine API on its Unix socket, with `bollard` (spec §6).
//! Read-only: the agent lists containers and never starts, stops or removes one.

use bollard::models::ContainerSummary;
use bollard::query_parameters::ListContainersOptionsBuilder;
use treile_core::api::Container;

/// Seconds bollard waits for the daemon.
const TIMEOUT_SECS: u64 = 2;

/// A client for one Docker socket. Connecting is lazy: nothing is opened until a list.
pub struct Docker {
    socket: String,
    client: Result<bollard::Docker, String>,
}

impl Docker {
    /// `socket` is `[docker].socket`, a path or `unix://` URL.
    pub fn new(socket: &str) -> Docker {
        let client =
            bollard::Docker::connect_with_unix(socket, TIMEOUT_SECS, bollard::API_DEFAULT_VERSION)
                .map_err(|e| format!("docker socket {socket}: {e}"));
        Docker {
            socket: socket.to_owned(),
            client,
        }
    }

    /// Every container, running or not, sorted by name.
    pub async fn containers(&self) -> Result<Vec<Container>, String> {
        let client = self.client.as_ref().map_err(Clone::clone)?;
        let options = ListContainersOptionsBuilder::default().all(true).build();
        let list = client
            .list_containers(Some(options))
            .await
            .map_err(|e| format!("docker ({}): {e}", self.socket))?;
        let mut out: Vec<Container> = list.into_iter().map(to_container).collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }
}

fn to_container(c: ContainerSummary) -> Container {
    let name = c
        .names
        .as_deref()
        .and_then(|n| n.first())
        .map(|n| n.trim_start_matches('/').to_owned())
        .or_else(|| c.id.as_ref().map(|id| id.chars().take(12).collect()))
        .unwrap_or_default();
    let health = c
        .health
        .and_then(|h| h.status)
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty() && s != "none");
    Container {
        name,
        image: c.image.unwrap_or_default(),
        state: c.state.map(|s| s.to_string()).unwrap_or_default(),
        status: c.status.unwrap_or_default(),
        health,
        created_secs: c.created,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_from_engine_json() {
        // Trimmed from `curl --unix-socket /var/run/docker.sock .../containers/json?all=1`.
        let json = r#"[{"Id":"4f1c2b3a5d6e7f8091a2b3c4","Names":["/pg-worktree-a"],
            "Image":"postgres:16","Created":1764633600,"State":"running",
            "Status":"Up 3 hours (healthy)","Health":{"Status":"healthy","FailingStreak":0}},
            {"Id":"9a8b7c6d5e4f3a2b1c0d9e8f","Names":[],"Image":"busybox","State":"exited",
            "Status":"Exited (0) 2 days ago","Health":{"Status":"none"}}]"#;
        let list: Vec<ContainerSummary> = serde_json::from_str(json).unwrap();
        let out: Vec<Container> = list.into_iter().map(to_container).collect();
        assert_eq!(out[0].name, "pg-worktree-a");
        assert_eq!(out[0].state, "running");
        assert_eq!(out[0].health.as_deref(), Some("healthy"));
        assert_eq!(out[0].created_secs, Some(1764633600));
        assert_eq!(out[1].name, "9a8b7c6d5e4f");
        assert_eq!(out[1].state, "exited");
        assert_eq!(out[1].health, None);
    }

    #[tokio::test]
    async fn missing_socket_is_an_error() {
        let d = Docker::new("/nonexistent/treile-test/docker.sock");
        assert!(d.containers().await.is_err());
    }
}
