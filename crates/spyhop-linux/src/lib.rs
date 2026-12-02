// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Spyhop Linux backends: systemd over D-Bus, the journal, X11 and KWin windows.
//!
//! Compiles to an empty crate on other targets, so a workspace build on any OS succeeds.
#![cfg(target_os = "linux")]
