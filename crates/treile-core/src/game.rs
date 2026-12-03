// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! Game mode decisions, without OS code (spec §9): whether a sample looks like a game, and the
//! hysteresis that turns samples into on/off, with a manual setting that wins until `auto`.
//! Times are milliseconds on any monotonic or wall clock the caller picks.

use crate::api::{GameModeSetting, GameModeSource, GameSignal};
use crate::config::GameMode;

/// `games` entry that matches any foreground window covering its monitor.
pub const FULLSCREEN: &str = "*.exe:fullscreen";

/// Whether one sample counts as a game: the shell says full screen/busy, the foreground
/// executable is listed, or it covers its monitor and `games` has [`FULLSCREEN`].
pub fn is_game(config: &GameMode, signal: &GameSignal) -> bool {
    if signal.busy {
        return true;
    }
    config.games.iter().any(|g| {
        if g == FULLSCREEN {
            signal.foreground_fullscreen
        } else {
            signal
                .foreground_exe
                .as_deref()
                .is_some_and(|exe| exe.eq_ignore_ascii_case(g))
        }
    })
}

/// `off → pending_on (signal for on_after) → on → pending_off (none for off_after) → off`;
/// a manual `on`/`off` wins until set back to `auto`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detector {
    on_after_ms: u64,
    off_after_ms: u64,
    setting: GameModeSetting,
    /// What detection alone says.
    detected: bool,
    signal_since: Option<u64>,
    quiet_since: Option<u64>,
}

impl Detector {
    pub fn new(config: &GameMode) -> Detector {
        Detector {
            on_after_ms: config.on_after_seconds.saturating_mul(1000),
            off_after_ms: config.off_after_seconds.saturating_mul(1000),
            setting: GameModeSetting::Auto,
            detected: false,
            signal_since: None,
            quiet_since: None,
        }
    }

    /// Feeds one sample taken at `now`.
    pub fn observe(&mut self, now: u64, game: bool) {
        if game {
            self.quiet_since = None;
            if !self.detected {
                let since = *self.signal_since.get_or_insert(now);
                if now.saturating_sub(since) >= self.on_after_ms {
                    self.detected = true;
                    self.signal_since = None;
                }
            }
        } else {
            self.signal_since = None;
            if self.detected {
                let since = *self.quiet_since.get_or_insert(now);
                if now.saturating_sub(since) >= self.off_after_ms {
                    self.detected = false;
                    self.quiet_since = None;
                }
            }
        }
    }

    pub fn set(&mut self, setting: GameModeSetting) {
        self.setting = setting;
    }

    pub fn setting(&self) -> GameModeSetting {
        self.setting
    }

    pub fn is_on(&self) -> bool {
        match self.setting {
            GameModeSetting::On => true,
            GameModeSetting::Off => false,
            GameModeSetting::Auto => self.detected,
        }
    }

    pub fn source(&self) -> GameModeSource {
        match self.setting {
            GameModeSetting::Auto => GameModeSource::Auto,
            _ => GameModeSource::Manual,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(games: &[&str]) -> GameMode {
        GameMode {
            detect_on: "crowpc".into(),
            games: games.iter().map(|g| g.to_string()).collect(),
            on_after_seconds: 10,
            off_after_seconds: 60,
        }
    }

    fn exe(name: &str, fullscreen: bool) -> GameSignal {
        GameSignal {
            busy: false,
            foreground_exe: Some(name.into()),
            foreground_fullscreen: fullscreen,
        }
    }

    #[test]
    fn what_counts_as_a_game() {
        let c = config(&["eldenring.exe", "cs2.exe"]);
        assert!(is_game(&c, &exe("CS2.EXE", false)));
        assert!(
            !is_game(&c, &exe("chrome.exe", true)),
            "fullscreen needs the wildcard"
        );
        assert!(is_game(
            &c,
            &GameSignal {
                busy: true,
                ..Default::default()
            }
        ));
        assert!(!is_game(&c, &GameSignal::default()));
        let c = config(&[FULLSCREEN]);
        assert!(is_game(&c, &exe("chrome.exe", true)));
        assert!(!is_game(&c, &exe("chrome.exe", false)));
    }

    #[test]
    fn hysteresis_on_after_10_s_off_after_60_s() {
        let mut d = Detector::new(&config(&[]));
        d.observe(0, true);
        d.observe(9_999, true);
        assert!(!d.is_on(), "not yet 10 s");
        d.observe(10_000, true);
        assert!(d.is_on());
        // A gap shorter than 60 s keeps it on.
        d.observe(12_000, false);
        d.observe(71_999, false);
        assert!(d.is_on());
        d.observe(72_000, true);
        d.observe(80_000, false);
        d.observe(139_999, false);
        assert!(d.is_on(), "quiet restarted at 80 s");
        d.observe(140_000, false);
        assert!(!d.is_on());
        // A blip shorter than 10 s does not turn it on.
        d.observe(150_000, true);
        d.observe(155_000, false);
        d.observe(161_000, true);
        assert!(!d.is_on());
        assert_eq!(d.source(), GameModeSource::Auto);
    }

    #[test]
    fn manual_wins_until_auto() {
        let mut d = Detector::new(&config(&[]));
        d.set(GameModeSetting::On);
        assert!(d.is_on());
        assert_eq!(d.source(), GameModeSource::Manual);
        d.observe(0, false);
        d.observe(100_000, false);
        assert!(d.is_on(), "detection does not override manual on");
        // Detection keeps running underneath.
        d.observe(200_000, true);
        d.observe(210_000, true);
        d.set(GameModeSetting::Off);
        assert!(!d.is_on());
        d.set(GameModeSetting::Auto);
        assert!(d.is_on(), "back to what detection says");
        assert_eq!(d.source(), GameModeSource::Auto);
    }
}
