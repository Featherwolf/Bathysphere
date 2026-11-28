// SPDX-License-Identifier: GPL-2.0-or-later
//! Resource limits of real sandboxes: the linear-memory cap, the runaway watchdog (and that it
//! leaves idle or briefly busy plugins alone), stdout floods, and stack exhaustion.

mod common;

use std::time::{Duration, Instant};

use bathys_sandbox::{
    parse_stderr_line, run_selftest, SandboxExit, Selftest, SelftestParams, SelftestResult, StderrLine,
};
use common::*;

fn trap_line(stderr: &str) -> (String, String) {
    let line =
        stderr.lines().find(|l| l.starts_with("BATHYS-TRAP ")).unwrap_or_else(|| panic!("no trap line in {stderr}"));
    match parse_stderr_line(line) {
        StderrLine::Trap { kind, message } => (kind.to_owned(), message.to_owned()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn selftest_alloc_is_capped_by_store_limits() {
    for mode in modes() {
        let dir = plugin_dir();
        for (limit, want, expect) in [(64u32, 200u32, 64u32), (32, 16, 16), (16, 4096, 16)] {
            let mut s = spec(mode, dir.path());
            s.memory_limit_mb = limit;
            let out = run_selftest(&s, Selftest::Alloc { mb: want }, &SelftestParams::default(), &options(), TIMEOUT)
                .unwrap();
            assert_eq!(out.exit, SandboxExit::Clean, "{}", out.stderr);
            let Some(SelftestResult::Alloc(r)) = out.result else { panic!("{:?}", out.result) };
            assert_eq!((r.requested_mb, r.granted_mb, r.limit_mb), (want, expect, limit), "{mode:?}");
        }
    }
}

#[test]
fn plugin_out_of_memory_ends_with_the_runtime_oom_exit() {
    for mode in modes() {
        for limit in [32u32, 64] {
            let dir = plugin_dir();
            let mut s = spec(mode, dir.path());
            s.memory_limit_mb = limit;
            let mut sb = Sandbox::launch(&s, &options(), Some(dir));
            sb.init(limit);
            let inner = sandbox_pid(sb.process.id());
            let id = sb.invoke_async("command", serde_json::json!({ "id": "alloc", "ctx": {} }));
            let (exit, _, err) = sb.wait_exit(TIMEOUT);
            assert_eq!(exit, SandboxExit::Runtime(5), "{mode:?} {limit} MiB: {err}");
            assert!(err.contains("BATHYS-CRASH oom"), "{err}");
            let _ = (id, inner);
        }
    }
}

#[test]
fn holding_memory_below_the_cap_works() {
    let mode = modes()[0];
    let mut sb = Sandbox::start(mode);
    sb.init(64);
    let v = sb.command("hold:40").unwrap();
    assert_eq!(v["held"], 40);
    let pid = sandbox_pid(sb.process.id());
    let (rss, _) = memory_kib(pid);
    assert!(rss > 40 * 1024, "the 40 MiB are resident: {rss} KiB");
    sb.shutdown();
}

#[test]
fn runaway_loop_is_trapped_after_two_seconds() {
    for mode in modes() {
        let mut sb = Sandbox::start(mode);
        sb.init(64);
        let t = Instant::now();
        sb.invoke_async("command", serde_json::json!({ "id": "spin", "ctx": {} }));
        let (exit, _, err) = sb.wait_exit(TIMEOUT);
        let took = t.elapsed();
        assert_eq!(exit, SandboxExit::Trap, "{err}");
        let (kind, msg) = trap_line(&err);
        assert_eq!(kind, "runaway", "{msg}");
        assert!(msg.contains("without blocking on stdin"), "{msg}");
        assert!(
            took >= Duration::from_millis(1900) && took < Duration::from_secs(6),
            "{mode:?} trapped after {took:?}"
        );
        eprintln!("{mode:?}: runaway trapped after {took:?}");
    }
}

#[test]
fn idle_and_briefly_busy_plugins_are_not_trapped() {
    for mode in modes() {
        let mut sb = Sandbox::start(mode);
        sb.init(64);
        // Blocked on stdin for longer than the limit.
        std::thread::sleep(Duration::from_millis(3000));
        assert_eq!(
            sb.invoke("render", serde_json::json!({ "surface": "panel", "id": "main", "inst": 1, "ctx": {} })).unwrap()
                ["type"],
            "panel"
        );
        // Busy for 1.5 s, three times: every stdin read starts a new period.
        for _ in 0..3 {
            let v = sb.command("busy:1500").unwrap();
            assert!(v["spins"].as_u64().unwrap() > 0);
        }
        sb.shutdown();
    }
}

#[test]
fn selftest_spin_obeys_the_watchdog() {
    let mode = modes()[0];
    let dir = plugin_dir();
    let s = spec(mode, dir.path());
    let out = run_selftest(&s, Selftest::Spin { seconds: 1 }, &SelftestParams::default(), &options(), TIMEOUT).unwrap();
    assert_eq!(out.exit, SandboxExit::Clean, "{}", out.stderr);
    let Some(SelftestResult::Spin(r)) = out.result else { panic!() };
    assert!(r.elapsed_ms >= 1000 && r.elapsed_ms < 1900, "{r:?}");
    let t = Instant::now();
    let out = run_selftest(&s, Selftest::Spin { seconds: 5 }, &SelftestParams::default(), &options(), TIMEOUT).unwrap();
    assert_eq!(out.exit, SandboxExit::Trap, "{}", out.stderr);
    assert!(out.result.is_none());
    assert_eq!(trap_line(&out.stderr).0, "runaway");
    assert!(t.elapsed() < Duration::from_millis(4500), "{:?}", t.elapsed());
}

#[test]
fn stdout_flood_is_delivered_and_bounded() {
    for mode in modes() {
        let mut sb = Sandbox::start(mode);
        sb.init(64);
        let (lines0, _) = *sb.counters.lock().unwrap();
        // 1,000 lines of 16 KiB = 16 MiB through the pipe in one turn. (Producing much more in
        // a single turn takes QuickJS longer than the 2 s runaway limit.)
        let t = Instant::now();
        let id = sb.invoke_async("command", serde_json::json!({ "id": "flood:1000:16384", "ctx": {} }));
        let mut logs = 0;
        loop {
            let m = sb.next_msg(TIMEOUT);
            match m["t"].as_str() {
                Some("log") if m["msg"].as_str().unwrap().len() >= 16384 => logs += 1,
                Some("reply") if m["id"] == id => break,
                _ => {}
            }
        }
        let took = t.elapsed();
        let (lines, bytes) = *sb.counters.lock().unwrap();
        assert_eq!(logs, 1000);
        assert!(lines - lines0 > 1000);
        eprintln!("{mode:?}: flood of {:.1} MiB in {took:?}", bytes as f64 / 1048576.0);
        // Still responsive afterwards.
        assert!(sb.command("busy:1").unwrap()["spins"].as_u64().is_some());
        sb.shutdown();
    }
}

#[test]
fn endless_flood_is_trapped_and_a_stalled_host_does_not_count() {
    for mode in modes() {
        let mut sb = Sandbox::start(mode);
        sb.init(64);
        // The host stops reading: the plugin blocks in write(2) as soon as the pipe is full.
        sb.set_reading(false);
        let t = Instant::now();
        sb.invoke_async("command", serde_json::json!({ "id": "flood-forever", "ctx": {} }));
        std::thread::sleep(Duration::from_millis(3500));
        assert!(sb.process.try_wait().unwrap().is_none(), "{mode:?}: trapped while blocked on a full pipe");
        sb.set_reading(true);
        let mut seen = 0usize;
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            match sb.recv(Duration::from_secs(1)) {
                Some(Out::Msg(_)) => seen += 1,
                Some(Out::Bad(e)) => panic!("{e}"),
                Some(Out::Eof) => break,
                None => {}
            }
        }
        let (exit, _, err) = sb.wait_exit(TIMEOUT);
        let took = t.elapsed();
        assert_eq!(exit, SandboxExit::Trap, "{err}");
        assert_eq!(trap_line(&err).0, "runaway");
        assert!(seen > 100, "{seen}");
        assert!(took >= Duration::from_millis(5400), "{mode:?}: the 3.5 s stall must not count: {took:?}");
        eprintln!("{mode:?}: endless flood trapped after {took:?} (3.5 s of it stalled), {seen} lines read");
    }
}

/// Unbounded JavaScript recursion, and deep JSON such as a hostile server's body, are errors the
/// plugin can catch, in the real wasm runtime too: the sandbox keeps serving. (Before the runtime's
/// stack limit and JSON depth limit, both trapped the whole sandbox, so a server could crash-loop a
/// plugin into suspension.)
#[test]
fn unbounded_recursion_and_deep_json_are_catchable() {
    for mode in modes() {
        let mut sb = Sandbox::start(mode);
        sb.init(64);
        let (code, msg) = sb.command("recurse").unwrap_err();
        assert_eq!(code, "EPLUGIN");
        assert!(msg.contains("Maximum call stack size exceeded"), "{msg}");
        let (code, msg) = sb.command("deep-json:400000").unwrap_err();
        assert_eq!(code, "EPLUGIN");
        assert!(msg.contains("deeper than 1000 levels"), "{msg}");
        // Nesting the plugin may parse comes back intact (below serde_json's own 128-level limit,
        // which this test host, like bathys-proto, applies to every line).
        assert_eq!(sb.command("deep-json:100").unwrap(), nested(100));
        sb.shutdown();
    }
}

fn nested(depth: usize) -> serde_json::Value {
    let mut v = serde_json::json!([]);
    for _ in 1..depth {
        v = serde_json::json!([v]);
    }
    v
}

/// A catastrophic regex (exponential backtracking) is a runaway loop like any other: QuickJS's
/// regexp engine never yields, so the 2 s watchdog traps it.
#[test]
fn catastrophic_regex_is_stopped_by_the_watchdog() {
    for mode in modes() {
        let mut sb = Sandbox::start(mode);
        sb.init(64);
        let t = Instant::now();
        sb.invoke_async("command", serde_json::json!({ "id": "redos:40", "ctx": {} }));
        let (exit, _, err) = sb.wait_exit(TIMEOUT);
        let took = t.elapsed();
        assert_eq!(exit, SandboxExit::Trap, "{err}");
        assert_eq!(trap_line(&err).0, "runaway");
        assert!(took < Duration::from_secs(6), "{mode:?}: {took:?}");
        eprintln!("{mode:?}: catastrophic regex trapped after {took:?}");
    }
}
