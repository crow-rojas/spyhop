// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Host metrics with `sysinfo` (spec §6): CPU, memory, swap, disks, uptime and load average.
//! The same code on every OS; Windows has no load average (`sysinfo` reports `Unsupported`).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sysinfo::{Disks, System};
use treile_core::api::{Disk, Metrics};

/// Reads are cached this long, like unit state (plan task 2).
const CACHE: Duration = Duration::from_secs(2);

/// File systems that hold no data of their own: never reported as disks.
const PSEUDO_FS: &[&str] = &[
    "autofs", "devtmpfs", "efivarfs", "overlay", "proc", "ramfs", "squashfs", "sysfs", "tmpfs",
];

/// Keeps one `sysinfo::System` so CPU use is measured between two reads.
#[derive(Clone)]
pub struct Collector {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    system: Option<System>,
    disks: Option<Disks>,
    last: Option<(Instant, Option<Metrics>)>,
}

impl Collector {
    pub fn new() -> Collector {
        let mut system = System::new().ok();
        if let Some(s) = system.as_mut() {
            // A first CPU read, so the first request already measures from here.
            s.refresh_cpu_usage();
        }
        Collector {
            inner: Arc::new(Mutex::new(Inner {
                system,
                disks: Disks::new().ok(),
                last: None,
            })),
        }
    }

    /// Current metrics; `None` when this OS gives none. Reading `/proc` (or the platform's
    /// equivalent) blocks, so it runs off the async workers.
    pub async fn read(&self) -> Option<Metrics> {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || {
            let mut inner = inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.read()
        })
        .await
        .ok()
        .flatten()
    }
}

impl Inner {
    fn read(&mut self) -> Option<Metrics> {
        if let Some((at, m)) = &self.last
            && at.elapsed() < CACHE
        {
            return m.clone();
        }
        let m = self.measure();
        self.last = Some((Instant::now(), m.clone()));
        m
    }

    fn measure(&mut self) -> Option<Metrics> {
        let system = self.system.as_mut()?;
        system.refresh_cpu_usage();
        system.refresh_memory();
        let disks = match self.disks.as_mut() {
            Some(d) => {
                d.refresh(true);
                d.iter()
                    .map(|d| Disk {
                        mount_point: d.mount_point().to_string_lossy().into_owned(),
                        file_system: d.file_system().to_string_lossy().into_owned(),
                        total_bytes: d.total_space(),
                        available_bytes: d.available_space(),
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        let load_average = if cfg!(windows) {
            None
        } else {
            System::load_average()
                .ok()
                .map(|l| [l.one, l.five, l.fifteen])
        };
        Some(Metrics {
            cpu_percent: system.global_cpu_usage(),
            cpus: system.cpus().len(),
            memory_total_bytes: system.total_memory(),
            memory_used_bytes: system.used_memory(),
            swap_total_bytes: system.total_swap(),
            swap_used_bytes: system.used_swap(),
            uptime_secs: System::uptime().unwrap_or(0),
            load_average,
            disks: real_disks(disks),
        })
    }
}

/// Drops pseudo file systems and empty mounts, and keeps one mount per (file system, size,
/// free space), the shortest path: WSL bind-mounts the same disk in many places.
fn real_disks(mut disks: Vec<Disk>) -> Vec<Disk> {
    disks.retain(|d| d.total_bytes > 0 && !PSEUDO_FS.contains(&d.file_system.as_str()));
    disks.sort_by(|a, b| {
        a.mount_point
            .len()
            .cmp(&b.mount_point.len())
            .then_with(|| a.mount_point.cmp(&b.mount_point))
    });
    let mut seen = Vec::new();
    disks.retain(|d| {
        let key = (d.file_system.clone(), d.total_bytes, d.available_bytes);
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
    disks.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));
    disks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(mount: &str, fs: &str, total: u64, avail: u64) -> Disk {
        Disk {
            mount_point: mount.into(),
            file_system: fs.into(),
            total_bytes: total,
            available_bytes: avail,
        }
    }

    #[test]
    fn pseudo_and_duplicate_mounts_are_dropped() {
        let out = real_disks(vec![
            disk("/usr/lib/wsl/drivers", "9p", 1000, 400),
            disk("/", "ext4", 500, 200),
            disk("/mnt/wslg/distro", "ext4", 500, 200),
            disk("/mnt/c", "9p", 1000, 400),
            disk("/run", "tmpfs", 10, 10),
            disk("/snap/core", "squashfs", 0, 0),
        ]);
        let mounts: Vec<_> = out.iter().map(|d| d.mount_point.as_str()).collect();
        assert_eq!(mounts, ["/", "/mnt/c"]);
    }

    #[tokio::test]
    async fn reads_this_host() {
        let c = Collector::new();
        let m = c
            .read()
            .await
            .expect("sysinfo supports the CI runners' OSes");
        assert!(m.cpus > 0);
        assert!(m.memory_total_bytes > 0);
        assert!(m.memory_used_bytes <= m.memory_total_bytes);
        assert_eq!(m.load_average.is_some(), !cfg!(windows));
        // Cached: a second read within 2 s is the same value.
        assert_eq!(c.read().await, Some(m));
    }
}
