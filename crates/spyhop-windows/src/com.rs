// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! COM on the calling thread, and time conversion for Task Scheduler's local dates.

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};
use windows::Win32::System::Variant::VariantTimeToSystemTime;

/// COM initialized (multithreaded apartment) for as long as this lives on this thread.
pub struct Com(bool);

impl Com {
    pub fn init() -> Com {
        // SAFETY: plain FFI call; balanced by CoUninitialize in Drop when it succeeded
        // (S_FALSE, already initialized on this thread, also needs the balancing call).
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Com(hr.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx above, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// An OLE automation date in local time (what `IRegisteredTask` returns) to microseconds since
/// the Unix epoch, UTC. `None` for 0 ("never").
pub fn local_ole_date_to_usec(date: f64) -> Option<u64> {
    crate::model::ole_date_to_unix_secs(date)?;
    let mut local = SYSTEMTIME::default();
    // SAFETY: plain FFI calls writing into the stack values passed by reference.
    unsafe {
        if VariantTimeToSystemTime(date, &mut local) == 0 {
            return None;
        }
        let mut utc = SYSTEMTIME::default();
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        let mut ft = FILETIME::default();
        SystemTimeToFileTime(&utc, &mut ft).ok()?;
        let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
        // 100 ns ticks since 1601-01-01 to microseconds since 1970-01-01.
        (ticks / 10).checked_sub(11_644_473_600_000_000)
    }
}

/// UTF-16, NUL-terminated.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A UTF-16 buffer up to its first NUL.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}
