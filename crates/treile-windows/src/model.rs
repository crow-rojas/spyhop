// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! The OS-independent part of the Windows backend: what Task Scheduler's numbers mean, and how
//! monitors are numbered. Tested on every CI runner.

/// `IRegisteredTask::State` (`TASK_STATE`).
pub fn task_state(state: i32) -> &'static str {
    match state {
        1 => "disabled",
        2 => "queued",
        3 => "ready",
        4 => "running",
        _ => "unknown",
    }
}

/// `IRegisteredTask::LastTaskResult`: a readable result and whether it counts as a failure.
///
/// 0 and Task Scheduler's informational `SCHED_S_*` codes (`0x00041300`-`0x0004131F`: ready,
/// running, disabled, has not run, no more runs, terminated by a person or by game mode, ...)
/// are not failures; any other value is the task's exit code or an error HRESULT.
pub fn task_result(code: i32) -> (String, bool) {
    let u = code as u32;
    let known = match u {
        0 => Some("success"),
        0x0004_1300 => Some("ready"),
        0x0004_1301 => Some("running"),
        0x0004_1302 => Some("disabled"),
        0x0004_1303 => Some("has-not-run"),
        0x0004_1304 => Some("no-more-runs"),
        0x0004_1306 => Some("terminated"),
        0x0004_1325 => Some("queued"),
        _ => None,
    };
    if let Some(k) = known {
        return (k.to_owned(), false);
    }
    if (0x0004_1300..=0x0004_131F).contains(&u) {
        return (format!("0x{u:08X}"), false);
    }
    // Small values are a program's exit code; large ones an HRESULT.
    let text = if u < 0x1_0000 {
        format!("exit-code {u}")
    } else {
        format!("0x{u:08X}")
    };
    (text, true)
}

/// Windows' display number from a monitor device name (`\\.\DISPLAY2` -> 2): the number
/// Settings > Display shows, which is how `monitor = N` in `fleet.toml` counts (spec §4).
pub fn display_number(device: &str) -> Option<u32> {
    let digits: String = device
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.chars().rev().collect::<String>().parse().ok()
}

/// OLE automation date (days since 1899-12-30, fraction = time of day) to seconds since the
/// Unix epoch in the same time zone; `None` for 0 ("never"), as Task Scheduler reports it.
pub fn ole_date_to_unix_secs(date: f64) -> Option<i64> {
    if !date.is_finite() || date <= 0.0 {
        return None;
    }
    // 25569 days from 1899-12-30 to 1970-01-01.
    Some(((date - 25569.0) * 86_400.0).round() as i64)
}

/// The program a scheduled task's exec action runs: the action's own path, or, for the
/// `conhost.exe --headless <program> ...` pattern, that program (quoted or not). `None` when
/// conhost is asked to run nothing.
pub fn task_program(path: &str, args: &str) -> Option<String> {
    let is_conhost = path
        .rsplit(['\\', '/'])
        .next()
        .is_some_and(|n| n.eq_ignore_ascii_case("conhost.exe"));
    let Some(rest) = args
        .trim_start()
        .strip_prefix("--headless")
        .filter(|_| is_conhost)
    else {
        return Some(path.to_owned());
    };
    let rest = rest.trim_start();
    let program = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or(""),
        None => rest.split_whitespace().next().unwrap_or(""),
    };
    (!program.is_empty()).then(|| program.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_a_task_runs() {
        let conhost = r"C:\Windows\System32\conhost.exe";
        let treile = r"C:\Users\crist\AppData\Local\Programs\Treile\treile.exe";
        assert_eq!(
            task_program("conhost.exe", &format!("--headless \"{treile}\" agent")).as_deref(),
            Some(treile)
        );
        assert_eq!(
            task_program(conhost, r"--headless C:\tools\ping.exe -t 1").as_deref(),
            Some(r"C:\tools\ping.exe")
        );
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        assert_eq!(
            task_program(chrome, "--profile-directory=x").as_deref(),
            Some(chrome)
        );
        assert_eq!(task_program("conhost.exe", "--headless").as_deref(), None);
        assert_eq!(
            task_program("conhost.exe", "").as_deref(),
            Some("conhost.exe")
        );
    }

    #[test]
    fn task_results() {
        assert_eq!(task_result(0), ("success".to_owned(), false));
        assert_eq!(task_result(0x41303), ("has-not-run".to_owned(), false));
        assert_eq!(
            task_result(0x41306),
            ("terminated".to_owned(), false),
            "game mode ends tasks"
        );
        assert_eq!(task_result(0x4131A), ("0x0004131A".to_owned(), false));
        assert_eq!(task_result(3), ("exit-code 3".to_owned(), true));
        assert_eq!(
            task_result(0x8007_0002_u32 as i32),
            ("0x80070002".to_owned(), true)
        );
        assert_eq!(task_state(4), "running");
        assert_eq!(task_state(99), "unknown");
    }

    #[test]
    fn display_numbers() {
        assert_eq!(display_number(r"\\.\DISPLAY1"), Some(1));
        assert_eq!(display_number(r"\\.\DISPLAY12"), Some(12));
        assert_eq!(display_number("Generic"), None);
    }

    #[test]
    fn ole_dates() {
        assert_eq!(ole_date_to_unix_secs(0.0), None);
        assert_eq!(ole_date_to_unix_secs(25569.0), Some(0));
        // 2026-12-02 20:00 = day 46358 + 20/24.
        assert_eq!(
            ole_date_to_unix_secs(46358.0 + 20.0 / 24.0),
            Some(1_796_241_600)
        );
    }
}
