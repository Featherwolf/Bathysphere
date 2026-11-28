// SPDX-License-Identifier: GPL-2.0-or-later
//! `state/runs.json` and the safe-mode decision at start (§4 "Safe mode").
//!
//! hostd records each start and each clean exit. At start it enters safe mode when any of these
//! holds: `--safe` was passed, `state/safe-mode` exists (written by the trusted op
//! `safemode.set {on: true}`), or the last [`CRASH_LOOP_EXITS`] runs that started within
//! [`CRASH_LOOP_WINDOW_MS`] all ended without a clean exit. Entering safe mode for the flag or
//! the crash loop writes `state/safe-mode`, so safe mode lasts until a trusted client clears it
//! (`safemode.set {on: false}` removes the file). Holding the overlay chord for 5 s at start
//! (§4) is detected by M4 after the gamescope binding is up; it calls
//! [`write_safe_mode_file`] and requests a restart.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::util::fs as ufs;

/// Abnormal exits that trigger safe mode …
pub const CRASH_LOOP_EXITS: usize = 3;
/// … within this window (5 minutes).
pub const CRASH_LOOP_WINDOW_MS: u64 = 5 * 60 * 1000;
/// Runs kept in `runs.json`.
pub const MAX_RUNS: usize = 16;

/// One hostd run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Run {
    /// Start, Unix ms.
    pub started: u64,
    /// Clean exit, Unix ms (`None`: still running, or it crashed or was killed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean_exit: Option<u64>,
}

/// `runs.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runs {
    /// Oldest first.
    pub runs: Vec<Run>,
}

/// Why hostd is in safe mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SafeModeReason {
    /// `bathys-hostd --safe`.
    Flag,
    /// `state/safe-mode` exists.
    File,
    /// 3 abnormal exits within 5 minutes.
    CrashLoop,
}

impl SafeModeReason {
    /// Plain words for health and logs.
    pub const fn describe(self) -> &'static str {
        match self {
            SafeModeReason::Flag => "started with --safe",
            SafeModeReason::File => "turned on by the user",
            SafeModeReason::CrashLoop => "Bathysphere stopped unexpectedly 3 times within 5 minutes",
        }
    }
}

/// Safe-mode state for this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SafeMode {
    /// Reason, `None` when off.
    pub reason: Option<SafeModeReason>,
}

impl SafeMode {
    /// Is safe mode on?
    pub fn on(&self) -> bool {
        self.reason.is_some()
    }
}

fn load(path: &Path) -> Runs {
    match ufs::read_limited(path, 64 * 1024) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
            tracing::warn!(file = %path.display(), error = %e, "runs.json unreadable; starting a new history");
            Runs::default()
        }),
        Err(_) => Runs::default(),
    }
}

fn save(path: &Path, runs: &Runs) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(runs).map_err(std::io::Error::other)?;
    ufs::write_atomic(path, &bytes, 0o600)
}

/// Did the previous runs crash-loop? Counts runs (before this one) that started within the
/// window and have no clean exit; [`CRASH_LOOP_EXITS`] of them is a loop.
pub fn crash_loop(runs: &Runs, now_ms: u64) -> bool {
    runs.runs
        .iter()
        .filter(|r| r.clean_exit.is_none() && now_ms.saturating_sub(r.started) <= CRASH_LOOP_WINDOW_MS)
        .count()
        >= CRASH_LOOP_EXITS
}

/// Record this start and decide safe mode. `runs_file` and `safe_mode_file` come from
/// [`bathys_proto::paths::Paths`]. Writes `safe-mode` when entering it for the flag or a crash
/// loop.
pub fn record_start(runs_file: &Path, safe_mode_file: &Path, flag: bool, now_ms: u64) -> std::io::Result<SafeMode> {
    let mut runs = load(runs_file);
    let looped = crash_loop(&runs, now_ms);
    runs.runs.push(Run { started: now_ms, clean_exit: None });
    let excess = runs.runs.len().saturating_sub(MAX_RUNS);
    runs.runs.drain(..excess);
    save(runs_file, &runs)?;
    let reason = if flag {
        Some(SafeModeReason::Flag)
    } else if safe_mode_file.exists() {
        Some(SafeModeReason::File)
    } else if looped {
        Some(SafeModeReason::CrashLoop)
    } else {
        None
    };
    if matches!(reason, Some(SafeModeReason::Flag | SafeModeReason::CrashLoop)) {
        write_safe_mode_file(safe_mode_file, reason.map(SafeModeReason::describe).unwrap_or_default())?;
    }
    Ok(SafeMode { reason })
}

/// Record a clean exit of the run that started at `started`.
pub fn record_clean_exit(runs_file: &Path, started: u64, now_ms: u64) -> std::io::Result<()> {
    let mut runs = load(runs_file);
    if let Some(r) = runs.runs.iter_mut().rev().find(|r| r.started == started) {
        r.clean_exit = Some(now_ms);
    }
    save(runs_file, &runs)
}

/// Write `state/safe-mode` (one line of plain words; only its presence matters).
pub fn write_safe_mode_file(path: &Path, why: &str) -> std::io::Result<()> {
    ufs::write_atomic(path, format!("{why}\n").as_bytes(), 0o600)
}

/// Remove `state/safe-mode` (`safemode.set {on: false}`); a missing file is fine.
pub fn clear_safe_mode_file(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_unclean_exits_in_five_minutes_enter_safe_mode() {
        let d = tempfile::tempdir().unwrap();
        let runs = d.path().join("runs.json");
        let safe = d.path().join("safe-mode");
        let t0 = 10_000_000;
        for i in 0..3 {
            let m = record_start(&runs, &safe, false, t0 + i * 1000).unwrap();
            assert!(!m.on(), "run {i}");
        }
        let m = record_start(&runs, &safe, false, t0 + 4000).unwrap();
        assert_eq!(m.reason, Some(SafeModeReason::CrashLoop));
        assert!(safe.exists(), "sticky until a trusted client clears it");
        clear_safe_mode_file(&safe).unwrap();
        clear_safe_mode_file(&safe).unwrap();
    }

    #[test]
    fn clean_exits_and_old_crashes_do_not_count() {
        let d = tempfile::tempdir().unwrap();
        let runs = d.path().join("runs.json");
        let safe = d.path().join("safe-mode");
        let t0 = 10_000_000;
        for i in 0..5 {
            let start = t0 + i * 1000;
            record_start(&runs, &safe, false, start).unwrap();
            record_clean_exit(&runs, start, start + 500).unwrap();
        }
        assert!(!record_start(&runs, &safe, false, t0 + 10_000).unwrap().on());
        // Two crashes long ago plus one recent: not a loop.
        let later = t0 + 10_000 + CRASH_LOOP_WINDOW_MS + 1;
        assert!(!record_start(&runs, &safe, false, later).unwrap().on());
    }

    #[test]
    fn flag_and_file() {
        let d = tempfile::tempdir().unwrap();
        let runs = d.path().join("runs.json");
        let safe = d.path().join("safe-mode");
        assert_eq!(record_start(&runs, &safe, true, 1).unwrap().reason, Some(SafeModeReason::Flag));
        assert_eq!(record_start(&runs, &safe, false, 2).unwrap().reason, Some(SafeModeReason::File));
        let r: Runs = serde_json::from_slice(&std::fs::read(&runs).unwrap()).unwrap();
        assert_eq!(r.runs.len(), 2);
    }

    #[test]
    fn history_is_bounded() {
        let d = tempfile::tempdir().unwrap();
        let runs = d.path().join("runs.json");
        let safe = d.path().join("safe-mode");
        for i in 0..40u64 {
            record_start(&runs, &safe, false, i * CRASH_LOOP_WINDOW_MS * 2).unwrap();
            let _ = clear_safe_mode_file(&safe);
        }
        let r: Runs = serde_json::from_slice(&std::fs::read(&runs).unwrap()).unwrap();
        assert_eq!(r.runs.len(), MAX_RUNS);
    }
}
