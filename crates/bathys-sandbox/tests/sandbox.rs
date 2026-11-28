// SPDX-License-Identifier: GPL-2.0-or-later
//! Real sandboxes, both isolation modes: protocol round trip, isolation report, cgroup scope
//! fallback through an injected runner, the precompiled-module checks, kill/drop, and the exec's
//! own argument and token checks.

mod common;

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use bathys_sandbox::{
    parse_stderr_line, Isolation, NoScope, Precompiled, SandboxExit, SpawnError, SpawnOptions, StderrLine, SystemdRun,
};
use common::*;
use serde_json::json;

fn round_trip(mode: Isolation) {
    let mut sb = Sandbox::start(mode);
    let r = &sb.report;
    assert_eq!(r.bwrap, mode == Isolation::Full, "{r:?}");
    assert!(r.seccomp, "{r:?}");
    assert!(r.landlock_abi.is_some(), "{r:?}");
    assert!(!r.cgroup, "NoScope: no cgroup");
    let reason = r.reason.as_deref().unwrap();
    assert!(reason.contains("no cgroup limits: cgroup scopes disabled"), "{reason}");
    assert_eq!(reason.contains("reduced isolation"), mode == Isolation::NoBwrap, "{reason}");
    assert!(reason.contains("landlock ABI"), "{reason}");

    sb.init(64);
    let tree = sb.invoke("render", json!({ "surface": "panel", "id": "main", "inst": 1, "ctx": {} })).unwrap();
    assert_eq!(tree["type"], "panel");
    assert_eq!(tree["children"][0]["text"], "clicks: 0");
    for i in 1..=3 {
        let v = sb.invoke(
            "ui.event",
            json!({ "surface": "panel", "id": "main", "inst": 1, "handler": "h:1", "value": null }),
        );
        assert_eq!(v.unwrap(), json!({}));
        let pushed = sb.pushes.last().expect("pushed tree").clone();
        assert_eq!(pushed["children"][0]["text"], format!("clicks: {i}"));
    }
    let err = sb.command("nope").unwrap_err();
    assert_eq!(err.0, "EINVAL");
    sb.shutdown();
}

#[test]
fn full_isolation_round_trip() {
    if bwrap_usable() {
        round_trip(Isolation::Full);
    }
}

#[test]
fn nobwrap_round_trip() {
    if landlock_usable() {
        round_trip(Isolation::NoBwrap);
    }
}

#[test]
fn compiled_without_cache_round_trip() {
    for mode in modes() {
        let dir = plugin_dir();
        let mut s = spec(mode, dir.path());
        s.precompiled = None;
        let mut sb = Sandbox::launch(&s, &options(), Some(dir));
        sb.init(64);
        let tree = sb.invoke("render", json!({ "surface": "panel", "id": "main", "inst": 1, "ctx": {} })).unwrap();
        assert_eq!(tree["type"], "panel");
        sb.shutdown();
    }
}

#[test]
fn end_of_input_exits_cleanly() {
    for mode in modes() {
        let mut sb = Sandbox::start(mode);
        sb.init(64);
        sb.close_stdin();
        let (exit, _, err) = sb.wait_exit(TIMEOUT);
        assert_eq!(exit, SandboxExit::Clean, "{err}");
    }
}

#[test]
fn scope_runner_success_sets_cgroup() {
    for mode in modes() {
        let fake = Arc::new(FakeScope::new(false));
        let dir = plugin_dir();
        let opts = SpawnOptions { scope: fake.clone(), ..SpawnOptions::default() };
        let mut sb = Sandbox::launch(&spec(mode, dir.path()), &opts, Some(dir));
        assert!(sb.report.cgroup, "{:?}", sb.report);
        assert!(!sb.report.reason.as_deref().unwrap().contains("no cgroup limits"));
        let calls = fake.calls();
        for want in [
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "MemoryMax=128M",
            "MemorySwapMax=0",
            "CPUQuota=50%",
            "CPUWeight=20",
            "IOWeight=20",
            "--",
        ] {
            assert!(calls.lines().any(|l| l == want), "{want} missing from {calls}");
        }
        assert!(calls.lines().any(|l| l.starts_with("--unit=bathys-sandbox-") && l.ends_with(".scope")), "{calls}");
        sb.init(64);
        sb.shutdown();
    }
}

#[test]
fn scope_runner_refusal_falls_back_without_cgroup() {
    for mode in modes() {
        let fake = Arc::new(FakeScope::new(true));
        let dir = plugin_dir();
        let opts = SpawnOptions { scope: fake.clone(), ..SpawnOptions::default() };
        let mut sb = Sandbox::launch(&spec(mode, dir.path()), &opts, Some(dir));
        assert!(!sb.report.cgroup);
        let reason = sb.report.reason.clone().unwrap();
        assert!(reason.contains("no cgroup limits: Failed to connect to bus: No medium found"), "{reason}");
        assert!(fake.calls().contains("MemoryMax=128M"));
        assert_eq!(*fake.refusals.lock().unwrap(), ["Failed to connect to bus: No medium found"]);
        sb.init(64);
        sb.shutdown();
    }
}

#[test]
fn scope_is_not_blamed_when_the_sandbox_itself_fails() {
    if !bwrap_usable() {
        return;
    }
    let fake = Arc::new(FakeScope::new(false));
    let dir = plugin_dir();
    let opts =
        SpawnOptions { scope: fake.clone(), bwrap: Some("/nonexistent/bwrap".into()), ..SpawnOptions::default() };
    match bathys_sandbox::spawn_with(&spec(Isolation::Full, dir.path()), &opts) {
        Err(SpawnError::Launch { stderr, .. }) => assert!(stderr.contains("/nonexistent/bwrap"), "{stderr}"),
        other => panic!("{other:?}"),
    }
    assert!(fake.calls().contains("MemoryMax=128M"), "the scope was tried first");
    assert!(fake.refusals.lock().unwrap().is_empty(), "a bwrap failure is not the scope's fault");
}

#[test]
fn real_systemd_run_degrades_when_no_user_manager() {
    // In this test environment there is no systemd user manager; in a desktop session there is.
    let mode = modes()[0];
    let dir = plugin_dir();
    let runner = Arc::new(SystemdRun::from_env());
    let opts = SpawnOptions { scope: runner.clone(), ..SpawnOptions::default() };
    let mut sb = Sandbox::launch(&spec(mode, dir.path()), &opts, Some(dir));
    eprintln!("systemd-run: cgroup={} reason={:?}", sb.report.cgroup, sb.report.reason);
    if !sb.report.cgroup {
        assert!(sb.report.reason.as_deref().unwrap().contains("no cgroup limits"));
    }
    sb.init(64);
    sb.shutdown();
}

#[test]
fn tampered_cwasm_is_refused() {
    let mode = modes()[0];
    let good = precompiled();
    let d = tempfile::tempdir().unwrap();
    let bad = d.path().join("bad.cwasm");
    let mut bytes = std::fs::read(&good.path).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xff;
    std::fs::write(&bad, &bytes).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o444)).unwrap();
    for (path, sha, why) in
        [(bad.clone(), good.sha256.clone(), "sha256 mismatch"), (good.path.clone(), "00".repeat(32), "sha256 mismatch")]
    {
        let dir = plugin_dir();
        let mut s = spec(mode, dir.path());
        s.precompiled = Some(Precompiled { path, sha256: sha });
        let mut sb = Sandbox::launch(&s, &options(), Some(dir));
        let (exit, _, err) = sb.wait_exit(TIMEOUT);
        assert_eq!(exit, SandboxExit::Load, "{err}");
        let line = err.lines().find(|l| l.starts_with("BATHYS-ERROR")).expect("error line");
        assert!(matches!(parse_stderr_line(line), StderrLine::Error { kind: "load", .. }), "{line}");
        assert!(line.contains(why), "{line}");
    }
}

#[test]
fn writable_cwasm_is_refused() {
    let mode = modes()[0];
    let good = precompiled();
    let d = tempfile::tempdir().unwrap();
    let copy = d.path().join("copy.cwasm");
    std::fs::copy(&good.path, &copy).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o666)).unwrap();
    let dir = plugin_dir();
    let mut s = spec(mode, dir.path());
    s.precompiled = Some(Precompiled { path: copy, sha256: good.sha256.clone() });
    let mut sb = Sandbox::launch(&s, &options(), Some(dir));
    let (exit, _, err) = sb.wait_exit(TIMEOUT);
    assert_eq!(exit, SandboxExit::Load, "{err}");
    assert!(err.contains("writable by group or others"), "{err}");
}

#[test]
fn precompile_reuses_and_rebuilds() {
    let d = tempfile::tempdir().unwrap();
    let cache = d.path().join("c");
    let a = bathys_sandbox::precompile(&exec(), &runtime_wasm(), &cache).unwrap();
    let mtime = std::fs::metadata(&a.path).unwrap().modified().unwrap();
    let b = bathys_sandbox::precompile(&exec(), &runtime_wasm(), &cache).unwrap();
    assert_eq!(a, b);
    assert_eq!(std::fs::metadata(&b.path).unwrap().modified().unwrap(), mtime, "reused, not rewritten");
    // Corrupt the sidecar: the next call rebuilds and verifies again.
    let mut side = a.path.clone().into_os_string();
    side.push(".sha256");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&side, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::write(&side, "0\n").unwrap();
    let c = bathys_sandbox::precompile(&exec(), &runtime_wasm(), &cache).unwrap();
    assert_eq!(c, a, "same bytes after a rebuild");
    let names: Vec<String> =
        std::fs::read_dir(&cache).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn kill_and_drop_reap_the_sandbox() {
    for mode in modes() {
        let mut sb = Sandbox::start(mode);
        sb.init(64);
        let inner = sandbox_pid(sb.process.id());
        sb.process.kill().unwrap();
        let (exit, _, _) = sb.wait_exit(TIMEOUT);
        assert_eq!(exit, SandboxExit::Signal(libc::SIGKILL));
        assert!(!std::path::Path::new(&format!("/proc/{inner}")).exists() || is_zombie_or_gone(inner));

        let sb = Sandbox::start(mode);
        let inner = sandbox_pid(sb.process.id());
        drop(sb);
        std::thread::sleep(Duration::from_millis(200));
        assert!(is_zombie_or_gone(inner), "dropped sandbox {inner} still runs");
    }
}

fn is_zombie_or_gone(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(s) => s.rsplit(')').next().is_some_and(|rest| rest.trim_start().starts_with('Z')),
    }
}

#[test]
fn nobwrap_without_landlock_and_bad_specs_fail_closed() {
    let dir = plugin_dir();
    let mut s = spec(Isolation::NoBwrap, dir.path());
    let p = bathys_sandbox::probe::probe_with(&bathys_sandbox::probe::ProbePaths::under(dir.path()), None);
    let opts = SpawnOptions { probe: Some(p), scope: Arc::new(NoScope), ..SpawnOptions::default() };
    assert!(matches!(bathys_sandbox::spawn_with(&s, &opts), Err(SpawnError::FailClosed(_))));
    s.memory_limit_mb = 1;
    assert!(matches!(bathys_sandbox::spawn_with(&s, &options()), Err(SpawnError::InvalidSpec(_))));
    let mut s = spec(Isolation::Full, dir.path());
    let opts =
        SpawnOptions { bwrap: Some("/nonexistent/bwrap".into()), scope: Arc::new(NoScope), ..SpawnOptions::default() };
    assert!(matches!(bathys_sandbox::spawn_with(&s, &opts), Err(SpawnError::Launch { .. })));
    s.plugin_dir = dir.path().join("missing");
    assert!(matches!(bathys_sandbox::spawn_with(&s, &options()), Err(SpawnError::InvalidSpec(_))));
}

#[test]
fn exec_refuses_selftest_without_token_and_unknown_args() {
    let run = |args: &[&str]| {
        let out = Command::new(exec()).args(args).stdin(Stdio::null()).output().unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    let (code, err, _) = run(&["--selftest", "escape"]);
    assert_eq!(code, Some(64), "{err}");
    assert!(err.starts_with("BATHYS-ERROR usage --selftest is accepted only with a token"), "{err}");
    // A token fd that is not a pipe, or carries garbage.
    let (code, err, _) = run(&["--selftest", "escape", "--token-fd", "3"]);
    assert_eq!(code, Some(64), "{err}");
    assert!(err.starts_with("BATHYS-ERROR token"), "{err}");
    let (code, _, _) = run(&["--frobnicate"]);
    assert_eq!(code, Some(64));
    let (code, _, out) = run(&["--version"]);
    assert_eq!(code, Some(0));
    assert!(out.starts_with("bathys-sandbox ") && out.contains("wasmtime "), "{out}");
    let (code, _, out) = run(&["--help"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("--selftest"));
}

#[test]
fn exec_token_payload_is_checked() {
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    let dir = plugin_dir();
    for payload in [&b"not json"[..], br#"{"token":"short"}"#, br#"{"token":"x","outside":[],"extra":1}"#] {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
        let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        let mut wf = std::fs::File::from(w);
        wf.write_all(payload).unwrap();
        drop(wf);
        let raw = r.as_raw_fd();
        let mut cmd = Command::new(exec());
        cmd.args(["--require-landlock", "--wasm"]).arg(runtime_wasm()).arg("--plugin-dir").arg(dir.path());
        cmd.args(["--selftest", "alloc=1", "--token-fd", "3"]);
        unsafe {
            cmd.pre_exec(move || if libc::dup2(raw, 3) < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
        }
        let out = cmd.stdin(Stdio::null()).output().unwrap();
        assert_eq!(out.status.code(), Some(64), "{:?}", String::from_utf8_lossy(&out.stderr));
        assert!(String::from_utf8_lossy(&out.stderr).starts_with("BATHYS-ERROR token"));
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn isolation_line_comes_first_and_runtime_logs_follow() {
    let mut sb = Sandbox::start(modes()[0]);
    sb.init(64);
    // The runtime's own debug line after ready.
    let msg = sb.next_msg(TIMEOUT);
    assert_eq!(msg["t"], "log", "{msg:?}");
    assert!(!sb.stderr().contains("BATHYS-ISOLATION"), "the launcher consumed the isolation line");
    sb.shutdown();
}
