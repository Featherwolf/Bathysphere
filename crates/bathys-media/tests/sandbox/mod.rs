// SPDX-License-Identifier: GPL-2.0-or-later
//! Real-sandbox helpers: the bathys-sandbox exec, media.wasm, isolation modes and workers.
//!
//! Environment:
//! - `BATHYS_SANDBOX_EXEC`: the exec (default `target/debug/bathys-sandbox`; build it with
//!   `cargo build -p bathys-sandbox`, or point this at the static musl release build).
//! - `BATHYS_MEDIA_WASM`: media.wasm (default `target/wasm32-wasip1/release/bathys-media.wasm`;
//!   build it with `cargo build -p bathys-media --target wasm32-wasip1 --release`).

#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bathys_media::client::{MediaConfig, MediaWorker};
use bathys_sandbox::{probe, Isolation, NoScope, SpawnOptions};
use tempfile::TempDir;

/// Repository root.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repo root")
}

/// The exec under test.
pub fn exec() -> PathBuf {
    let p = std::env::var_os("BATHYS_SANDBOX_EXEC")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root().join("target/debug/bathys-sandbox"));
    assert!(
        p.is_file(),
        "{} is missing: build it with `cargo build -p bathys-sandbox` (or set BATHYS_SANDBOX_EXEC)",
        p.display()
    );
    p
}

/// media.wasm under test.
pub fn media_wasm() -> PathBuf {
    let p = std::env::var_os("BATHYS_MEDIA_WASM")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root().join("target/wasm32-wasip1/release/bathys-media.wasm"));
    assert!(
        p.is_file(),
        "{} is missing: build it with `cargo build -p bathys-media --target wasm32-wasip1 --release` (or set BATHYS_MEDIA_WASM)",
        p.display()
    );
    p
}

/// A private precompile cache shared by the test binaries.
pub fn cache_dir() -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("bathys-media-cache");
    std::fs::create_dir_all(&d).expect("cache dir");
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).expect("chmod cache");
    d
}

/// `BATHYS_TEST_REQUIRE_SANDBOX=1` (CI sets it): an isolation mode this machine cannot run fails
/// the test instead of being skipped, so CI cannot pass without running both.
pub fn sandbox_required() -> bool {
    std::env::var_os("BATHYS_TEST_REQUIRE_SANDBOX").is_some_and(|v| v == "1")
}

/// The isolation modes this machine supports (Full needs bwrap and user namespaces; NoBwrap
/// needs Landlock).
pub fn modes() -> Vec<Isolation> {
    static M: OnceLock<Vec<Isolation>> = OnceLock::new();
    M.get_or_init(|| {
        let mut v = Vec::new();
        match probe::find_in_path("bwrap").map(|b| probe::check_bwrap(&b, &exec())) {
            Some(Ok(())) => v.push(Isolation::Full),
            other => {
                assert!(
                    !sandbox_required(),
                    "Full isolation cannot run here ({other:?}) and BATHYS_TEST_REQUIRE_SANDBOX=1"
                );
                eprintln!("skipping Full isolation: {other:?}");
            }
        }
        if probe::probe().landlock_abi.is_some() {
            v.push(Isolation::NoBwrap);
        } else {
            assert!(!sandbox_required(), "no Landlock (NoBwrap cannot run) and BATHYS_TEST_REQUIRE_SANDBOX=1");
            eprintln!("skipping NoBwrap: no Landlock");
        }
        assert!(!v.is_empty(), "neither bwrap nor Landlock works here");
        v
    })
    .clone()
}

/// Spawn options without a cgroup scope (no user systemd in CI containers).
pub fn options() -> SpawnOptions {
    SpawnOptions { scope: Arc::new(NoScope), ..SpawnOptions::default() }
}

/// A configuration for `mode` with the test exec, media.wasm and cache.
pub fn config(mode: Isolation, empty: &TempDir) -> MediaConfig {
    let mut c = MediaConfig::new(exec(), media_wasm(), empty.path(), mode);
    c.cache_dir = Some(cache_dir());
    c.spawn = options();
    c
}

/// A worker for `mode` (and the empty dir it binds at /plugin).
pub fn worker(mode: Isolation) -> (MediaWorker, TempDir) {
    worker_with(mode, |_| {})
}

/// A worker with a tweaked configuration.
pub fn worker_with(mode: Isolation, tweak: impl FnOnce(&mut MediaConfig)) -> (MediaWorker, TempDir) {
    let empty = tempfile::tempdir().expect("empty dir");
    let mut c = config(mode, &empty);
    tweak(&mut c);
    (MediaWorker::new(c).expect("worker"), empty)
}

/// bathys-sandbox's stand-in media.wasm (`crates/bathys-sandbox/tests/fixtures/fake_media.rs`),
/// built with rustc once per test binary: it misbehaves on request ("spin", "trap", "bad", …).
pub fn fake_media_wasm() -> PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| {
        let src = repo_root().join("crates/bathys-sandbox/tests/fixtures/fake_media.rs");
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("media-fake-{}.wasm", std::process::id()));
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let st = Command::new(rustc)
            .args(["--edition", "2021", "-O", "--target", "wasm32-wasip1", "--crate-name", "fake_media", "-o"])
            .arg(&out)
            .arg(&src)
            .status()
            .expect("run rustc");
        assert!(st.success(), "building the fake media.wasm needs the wasm32-wasip1 target");
        out
    })
    .clone()
}

/// The pid and memory of the `bathys-sandbox` process of a worker (under bwrap it is a
/// descendant of the pid the launcher returns): `(pid, VmRSS KiB, VmHWM KiB)`.
pub fn exec_memory(root_pid: u32) -> Option<(u32, u64, u64)> {
    let mut frontier = vec![root_pid];
    let mut all = Vec::new();
    while let Some(p) = frontier.pop() {
        all.push(p);
        for e in std::fs::read_dir("/proc").ok()?.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
            let after = stat.rsplit_once(')').map(|x| x.1).unwrap_or("");
            let ppid: u32 = after.split_whitespace().nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
            if ppid == p {
                frontier.push(pid);
            }
        }
    }
    for pid in all {
        let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) else { continue };
        let field = |k: &str| {
            status
                .lines()
                .find(|l| l.starts_with(k))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        };
        let name = status.lines().next().unwrap_or("");
        if name.contains("bathys-sandbox") || name.contains("bathys-sandbo") {
            if let (Some(rss), Some(hwm)) = (field("VmRSS:"), field("VmHWM:")) {
                return Some((pid, rss, hwm));
            }
        }
    }
    None
}

/// Wait until `f` holds (polling), at most `limit`.
pub fn eventually(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let t = std::time::Instant::now();
    while t.elapsed() < limit {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    f()
}
