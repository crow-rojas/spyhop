// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Treile Windows backends (plan task 7): scheduled tasks, virtual desktops, window placement,
//! and game detection.
//!
//! The pure parts ([`model`]) build and are tested everywhere; the Win32/COM parts build on
//! Windows only. Those need `unsafe` (every Win32 and COM call is an FFI call), so they allow it
//! module by module, each block with a SAFETY note; the workspace denies it elsewhere.

pub mod model;

#[cfg(windows)]
mod backend;
#[cfg(windows)]
#[allow(unsafe_code)]
mod com;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod game;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod hook;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod procs;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod tasks;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod vdesk;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod wins;

#[cfg(windows)]
pub use backend::WindowsBackend;
#[cfg(windows)]
pub use wins::init_process;
