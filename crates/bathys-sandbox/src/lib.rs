// SPDX-License-Identifier: GPL-2.0-or-later
//! Bathysphere plugin sandbox (SPEC §5.1).
//!
//! The library is what hostd links: it probes the kernel ([`probe`]), launches one sandbox per
//! plugin ([`spawn`]) with bwrap, the exec's own Landlock and seccomp, and an optional
//! `systemd-run --user --scope` with memory and CPU limits, precompiles modules into a private
//! cache ([`precompile`]), runs the token-gated selftests ([`run_selftest`]) and classifies what a
//! sandbox reports ([`parse_stderr_line`], [`SandboxExit`]). It does not link wasmtime; build it
//! with `default-features = false`.
//!
//! The `bathys-sandbox` binary (feature `exec`, on by default) is the process inside the
//! sandbox: a wasmtime host that runs runtime.wasm with WASI preview1, the package preopened
//! read-only at `/plugin`, linear memory capped by `StoreLimits` and a runaway watchdog.
//!
//! ```no_run
//! use bathys_sandbox::{probe, spawn, SandboxSpec};
//! use std::path::Path;
//! let exec = Path::new("/home/deck/.local/lib/bathysphere/bin/bathys-sandbox");
//! let host = probe::probe();
//! let isolation = host.choose(&probe::check_bwrap(Path::new("/usr/bin/bwrap"), exec)).expect("a sandbox");
//! let spec = SandboxSpec {
//!     isolation,
//!     ..SandboxSpec::new(
//!         "/home/deck/.local/share/bathysphere/plugins/x/1.0.0",
//!         "/home/deck/.local/lib/bathysphere/share/bathysphere/runtime.wasm",
//!         exec,
//!     )
//! };
//! let child = spawn(&spec).expect("sandbox");
//! println!("{:?}", child.report);
//! ```

use std::time::Duration;

pub mod cache;
pub mod cpu;
pub mod elf;
pub mod launch;
pub mod native;
pub mod probe;
pub mod report;
pub mod selftest;
pub mod sys;

#[cfg(feature = "exec")]
#[doc(hidden)]
pub mod exec;

#[cfg(all(feature = "seccomp-audit", not(debug_assertions)))]
compile_error!("the seccomp-audit feature disables seccomp enforcement and is only allowed in debug builds");

pub use cache::{precompile, prune, CacheError};
pub use launch::{
    command_line, spawn, spawn_with, CgroupLimits, Isolation, LaunchPlan, NoScope, Precompiled, SandboxChild,
    SandboxKind, SandboxProcess, SandboxSpec, ScopeRunner, SpawnError, SpawnOptions, SystemdRun, CGROUP_HEADROOM_MB,
    DEFAULT_MEMORY_LIMIT_MB, MEDIA_MEMORY_LIMIT_MB, MEMORY_LIMIT_RANGE,
};
pub use native::{run_backend_selftest, spawn_backend, BackendSpec};
pub use probe::{check_bwrap, HostProbe};
pub use report::{
    parse_stderr_line, IsolationLine, IsolationReport, SandboxExit, StderrLine, TrapKind, EXIT_INTERNAL,
    EXIT_ISOLATION, EXIT_LOAD, EXIT_TRAP, EXIT_USAGE,
};
pub use selftest::{run_selftest, Selftest, SelftestOutcome, SelftestParams, SelftestResult};

/// Wasm may use this much CPU time (of the thread that runs it) without blocking on stdin
/// before the store traps (§5.1).
pub const RUNAWAY_LIMIT: Duration = Duration::from_secs(2);
/// Wall-clock backstop of the same period: wasm that has not blocked on stdin for this long traps
/// whatever CPU time it used (§5.1). Time blocked writing stdout/stderr does not count.
pub const RUNAWAY_WALL_LIMIT: Duration = Duration::from_secs(10);
/// The watchdog's epoch tick (§5.1).
pub const EPOCH_TICK: Duration = Duration::from_millis(10);
