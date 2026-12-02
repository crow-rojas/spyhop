// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! The backend of agents with no OS backend yet (macOS, and Windows until plan task 7): no
//! units, no logs, no Docker. The agent still serves metrics and the fleet fan-out.

use std::collections::BTreeMap;

use spyhop_core::allowlist::UnitRef;
use spyhop_core::api::{BackendStatus, Container, LogLine, UnitAction, UnitActionResult};
use spyhop_core::backend::{Backend, ControlError, LogsError, UnitsReport};

pub struct MetricsOnly;

impl Backend for MetricsOnly {
    async fn health(&self) -> BTreeMap<String, BackendStatus> {
        BTreeMap::new()
    }

    async fn units(&self) -> UnitsReport {
        UnitsReport::default()
    }

    async fn logs(&self, _unit: &UnitRef, _lines: u32) -> Result<Vec<LogLine>, LogsError> {
        Err(LogsError::Unavailable(
            "this agent has no log backend on this OS".into(),
        ))
    }

    async fn containers(&self) -> Option<Result<Vec<Container>, String>> {
        None
    }

    async fn control(
        &self,
        _unit: &UnitRef,
        _action: UnitAction,
    ) -> Result<UnitActionResult, ControlError> {
        Err(ControlError::Unavailable(
            "this agent has no unit backend on this OS".into(),
        ))
    }
}
