// SPDX-License-Identifier: GPL-2.0-or-later
//! What a sandbox tells its parent: the `BATHYS-*` stderr lines, the isolation report and the exit
//! codes (SPEC §5.1).
//!
//! The exec's first stderr line is either
//! `BATHYS-ISOLATION {"bwrap":..,"landlock_abi":..,"seccomp":..}` (isolation applied, the module is
//! about to load) or `BATHYS-ISOLATION-FAILED <reason>` (exit [`EXIT_ISOLATION`]). Later lines the
//! exec itself writes are `BATHYS-TRAP <kind> <message>` (exit [`EXIT_TRAP`]) and
//! `BATHYS-ERROR <kind> <message>`. Everything else on stderr comes from the runtime
//! (`BATHYS-CRASH <kind> <message>` and free text).

use std::fmt;
use std::process::ExitStatus;

use serde::{Deserialize, Serialize};

/// Prefix of the first stderr line when isolation was applied.
pub const ISOLATION_PREFIX: &str = "BATHYS-ISOLATION ";
/// Prefix of the first stderr line when isolation could not be applied.
pub const ISOLATION_FAILED_PREFIX: &str = "BATHYS-ISOLATION-FAILED ";
/// Prefix of the line written when the module traps.
pub const TRAP_PREFIX: &str = "BATHYS-TRAP ";
/// Prefix of the line written for other sandbox-side failures.
pub const ERROR_PREFIX: &str = "BATHYS-ERROR ";
/// Prefix of the runtime's own crash line (bathys-runtime).
pub const CRASH_PREFIX: &str = "BATHYS-CRASH ";

/// Exit code: usage error, including `--selftest` without a valid token (§5.1: 64).
pub const EXIT_USAGE: i32 = 64;
/// Exit code: the module trapped (runaway loop, stack overflow, out-of-bounds access, …) (§5.1: 70).
pub const EXIT_TRAP: i32 = 70;
/// Exit code: isolation (no_new_privs, Landlock, seccomp, bwrap check) could not be applied.
pub const EXIT_ISOLATION: i32 = 71;
/// Exit code: the module could not be loaded (unreadable, hash mismatch, incompatible `.cwasm`).
pub const EXIT_LOAD: i32 = 72;
/// Exit code: any other sandbox-side failure.
pub const EXIT_INTERNAL: i32 = 73;

/// What the exec reports about itself on its first stderr line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsolationLine {
    /// Running in the bwrap namespaces `spawn` set up (checked by the exec: new user namespace).
    pub bwrap: bool,
    /// Landlock ABI of the ruleset in force, `None` when no ruleset is enforced.
    pub landlock_abi: Option<u32>,
    /// The seccomp allowlist is installed.
    pub seccomp: bool,
}

impl IsolationLine {
    /// The full stderr line (without `\n`).
    pub fn to_line(&self) -> String {
        format!("{ISOLATION_PREFIX}{}", serde_json::to_string(self).expect("plain struct serializes"))
    }
}

/// The isolation one sandbox runs with (§5.1). hostd shows it in health (§8.2 `isolation`).
///
/// `bwrap`, `landlock_abi` and `seccomp` come from the exec's `BATHYS-ISOLATION` line; `cgroup` and
/// `reason` are added by [`crate::spawn`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsolationReport {
    /// bwrap namespaces (Full isolation).
    pub bwrap: bool,
    /// Landlock ABI in force.
    pub landlock_abi: Option<u32>,
    /// seccomp allowlist installed.
    pub seccomp: bool,
    /// The sandbox runs in its own `systemd-run --user --scope` with memory and CPU limits.
    pub cgroup: bool,
    /// Kernel probes and degradations in plain words (`reduced isolation`, `no cgroup limits`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl IsolationReport {
    /// Combine the exec's line with what the launcher knows.
    pub fn from_line(line: IsolationLine, cgroup: bool, reason: Option<String>) -> Self {
        IsolationReport { bwrap: line.bwrap, landlock_abi: line.landlock_abi, seccomp: line.seccomp, cgroup, reason }
    }
}

/// One classified stderr line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StderrLine<'a> {
    /// `BATHYS-ISOLATION {...}`.
    Isolation(IsolationLine),
    /// `BATHYS-ISOLATION-FAILED <reason>`.
    IsolationFailed(&'a str),
    /// `BATHYS-TRAP <kind> <message>`.
    Trap {
        /// [`TrapKind`] name (`runaway`, `stack-overflow`, …).
        kind: &'a str,
        /// Human-readable detail.
        message: &'a str,
    },
    /// `BATHYS-ERROR <kind> <message>` (`usage`, `token`, `load`, `internal`).
    Error {
        /// Error kind.
        kind: &'a str,
        /// Human-readable detail.
        message: &'a str,
    },
    /// `BATHYS-CRASH <kind> <message>` from the runtime (`protocol`, `load`, `oom`, `internal`).
    Crash {
        /// Crash kind.
        kind: &'a str,
        /// Human-readable detail.
        message: &'a str,
    },
    /// A `BATHYS-ISOLATION` line whose JSON does not parse (treat as a failed launch).
    Malformed(&'a str),
    /// Anything else (runtime diagnostics).
    Other(&'a str),
}

fn split_kind(rest: &str) -> (&str, &str) {
    match rest.split_once(' ') {
        Some((k, m)) => (k, m),
        None => (rest, ""),
    }
}

/// Classify one stderr line (with or without its trailing newline).
pub fn parse_stderr_line(line: &str) -> StderrLine<'_> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if let Some(rest) = line.strip_prefix(ISOLATION_FAILED_PREFIX) {
        StderrLine::IsolationFailed(rest)
    } else if let Some(rest) = line.strip_prefix(ISOLATION_PREFIX) {
        match serde_json::from_str::<IsolationLine>(rest) {
            Ok(l) => StderrLine::Isolation(l),
            Err(_) => StderrLine::Malformed(line),
        }
    } else if let Some(rest) = line.strip_prefix(TRAP_PREFIX) {
        let (kind, message) = split_kind(rest);
        StderrLine::Trap { kind, message }
    } else if let Some(rest) = line.strip_prefix(ERROR_PREFIX) {
        let (kind, message) = split_kind(rest);
        StderrLine::Error { kind, message }
    } else if let Some(rest) = line.strip_prefix(CRASH_PREFIX) {
        let (kind, message) = split_kind(rest);
        StderrLine::Crash { kind, message }
    } else {
        StderrLine::Other(line)
    }
}

/// Why a module trapped (the `<kind>` of `BATHYS-TRAP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrapKind {
    /// Wasm ran longer than [`crate::RUNAWAY_LIMIT`] without blocking on stdin.
    Runaway,
    /// The wasm call stack (`max_wasm_stack`) is exhausted.
    StackOverflow,
    /// Out-of-bounds linear memory access (in runtime.wasm also a shadow-stack overflow).
    OutOfBounds,
    /// `unreachable` executed (a Rust panic or `abort()` inside the module).
    Unreachable,
    /// Integer overflow, division by zero or an invalid float conversion.
    Arithmetic,
    /// Indirect call failures and table bounds.
    BadCall,
    /// A host function failed in a way that cannot be reported to the module.
    Host,
    /// Any other trap.
    Other,
}

impl TrapKind {
    /// The wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            TrapKind::Runaway => "runaway",
            TrapKind::StackOverflow => "stack-overflow",
            TrapKind::OutOfBounds => "out-of-bounds",
            TrapKind::Unreachable => "unreachable",
            TrapKind::Arithmetic => "arithmetic",
            TrapKind::BadCall => "bad-call",
            TrapKind::Host => "host",
            TrapKind::Other => "other",
        }
    }

    /// Parse a wire name.
    pub fn from_name(s: &str) -> Option<TrapKind> {
        [
            TrapKind::Runaway,
            TrapKind::StackOverflow,
            TrapKind::OutOfBounds,
            TrapKind::Unreachable,
            TrapKind::Arithmetic,
            TrapKind::BadCall,
            TrapKind::Host,
            TrapKind::Other,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }
}

impl fmt::Display for TrapKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How a sandbox process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxExit {
    /// Exit 0: `shutdown`, end of input, or a selftest that completed.
    Clean,
    /// The module trapped (exit 70); the stderr `BATHYS-TRAP` line says why.
    Trap,
    /// Usage error or a selftest without a valid token (exit 64).
    Usage,
    /// Isolation could not be applied (exit 71).
    Isolation,
    /// The module could not be loaded (exit 72).
    Load,
    /// Other sandbox failure (exit 73).
    Internal,
    /// Any other exit code: the runtime's own (`bathys-runtime`: 2 usage, 3 bad init, 4 main.js
    /// failed to load, 5 out of memory, 6 internal error).
    Runtime(i32),
    /// Killed by a signal: `SIGSYS` (31) is a seccomp violation or an `abort()` in the exec (the
    /// allowlist refuses `tgkill`, so `SIGABRT` cannot be raised), `SIGKILL` (9) a kill or the
    /// cgroup OOM killer.
    Signal(i32),
}

impl SandboxExit {
    /// Classify an exit status. `under_bwrap`: bwrap reports a child killed by signal `n` as exit
    /// code `128 + n`.
    pub fn from_status(status: ExitStatus, under_bwrap: bool) -> SandboxExit {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return SandboxExit::Signal(sig);
        }
        match status.code() {
            Some(0) => SandboxExit::Clean,
            Some(EXIT_USAGE) => SandboxExit::Usage,
            Some(EXIT_TRAP) => SandboxExit::Trap,
            Some(EXIT_ISOLATION) => SandboxExit::Isolation,
            Some(EXIT_LOAD) => SandboxExit::Load,
            Some(EXIT_INTERNAL) => SandboxExit::Internal,
            Some(c) if under_bwrap && (129..=192).contains(&c) => SandboxExit::Signal(c - 128),
            Some(c) => SandboxExit::Runtime(c),
            None => SandboxExit::Internal,
        }
    }

    /// Did it end with `SIGSYS`: a seccomp violation (or an `abort()` in the exec, which ends the
    /// same way)?
    pub fn is_seccomp_kill(self) -> bool {
        self == SandboxExit::Signal(libc::SIGSYS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn isolation_line_round_trip() {
        let l = IsolationLine { bwrap: true, landlock_abi: Some(7), seccomp: true };
        let s = l.to_line();
        assert_eq!(s, r#"BATHYS-ISOLATION {"bwrap":true,"landlock_abi":7,"seccomp":true}"#);
        assert_eq!(parse_stderr_line(&s), StderrLine::Isolation(l));
        let none = IsolationLine { bwrap: false, landlock_abi: None, seccomp: true };
        assert_eq!(none.to_line(), r#"BATHYS-ISOLATION {"bwrap":false,"landlock_abi":null,"seccomp":true}"#);
        assert_eq!(parse_stderr_line(&format!("{}\n", none.to_line())), StderrLine::Isolation(none));
    }

    #[test]
    fn stderr_lines_are_classified() {
        assert_eq!(
            parse_stderr_line("BATHYS-ISOLATION-FAILED landlock unavailable: ENOSYS"),
            StderrLine::IsolationFailed("landlock unavailable: ENOSYS")
        );
        assert_eq!(
            parse_stderr_line("BATHYS-TRAP runaway wasm ran 2000 ms without reading stdin\n"),
            StderrLine::Trap { kind: "runaway", message: "wasm ran 2000 ms without reading stdin" }
        );
        assert_eq!(parse_stderr_line("BATHYS-TRAP other"), StderrLine::Trap { kind: "other", message: "" });
        assert_eq!(
            parse_stderr_line("BATHYS-ERROR load sha256 mismatch"),
            StderrLine::Error { kind: "load", message: "sha256 mismatch" }
        );
        assert_eq!(
            parse_stderr_line("BATHYS-CRASH oom heap limit"),
            StderrLine::Crash { kind: "oom", message: "heap limit" }
        );
        assert!(matches!(parse_stderr_line("BATHYS-ISOLATION {\"bwrap\":1}"), StderrLine::Malformed(_)));
        assert!(matches!(
            parse_stderr_line(r#"BATHYS-ISOLATION {"bwrap":true,"landlock_abi":7,"seccomp":true,"x":1}"#),
            StderrLine::Malformed(_)
        ));
        assert_eq!(parse_stderr_line("hello"), StderrLine::Other("hello"));
    }

    #[test]
    fn trap_kinds_round_trip() {
        for k in [TrapKind::Runaway, TrapKind::StackOverflow, TrapKind::OutOfBounds, TrapKind::Other] {
            assert_eq!(TrapKind::from_name(k.as_str()), Some(k));
        }
        assert_eq!(TrapKind::from_name("nope"), None);
    }

    #[test]
    fn exits_are_classified() {
        let code = |c: i32| ExitStatus::from_raw(c << 8);
        assert_eq!(SandboxExit::from_status(code(0), false), SandboxExit::Clean);
        assert_eq!(SandboxExit::from_status(code(70), true), SandboxExit::Trap);
        assert_eq!(SandboxExit::from_status(code(64), false), SandboxExit::Usage);
        assert_eq!(SandboxExit::from_status(code(71), false), SandboxExit::Isolation);
        assert_eq!(SandboxExit::from_status(code(72), false), SandboxExit::Load);
        assert_eq!(SandboxExit::from_status(code(5), false), SandboxExit::Runtime(5));
        assert_eq!(SandboxExit::from_status(code(159), true), SandboxExit::Signal(31));
        assert!(SandboxExit::from_status(code(159), true).is_seccomp_kill());
        assert_eq!(SandboxExit::from_status(code(159), false), SandboxExit::Runtime(159));
        assert_eq!(SandboxExit::from_status(ExitStatus::from_raw(libc::SIGSYS), false), SandboxExit::Signal(31));
    }
}
