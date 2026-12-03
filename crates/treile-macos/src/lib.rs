// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Treile macOS backends: metrics only at first (spec § Non-goals).
//!
//! Compiles to an empty crate on other targets, so a workspace build on any OS succeeds.
#![cfg(target_os = "macos")]
