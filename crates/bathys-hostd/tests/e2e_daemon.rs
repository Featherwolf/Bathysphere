// SPDX-License-Identifier: GPL-2.0-or-later
//! End to end with the shipped binary: `bathys-hostd --foreground` started the way the user unit
//! starts it, but with `BATHYS_HOME` and `BATHYS_PREFIX` pointing at a temporary install
//! (`$prefix/bin/bathys-sandbox`, `$prefix/share/bathysphere/runtime.wasm` and `media.wasm` from
//! [`e2e_support::artifacts`]), as an unprivileged uid (hostd refuses root; under root the test
//! drops to uid 65534 with `setpriv`). Every component is the production one: no fake store,
//! launcher or backend (Steam, hardware and the network simply find nothing on this machine).
//!
//! It measures the cold start (spawn to `READY=1` on `NOTIFY_SOCKET`), hostd's memory idle and
//! with one plugin running, and the plugin sandbox's memory; an independent client
//! (`tests/fixtures/e2e/ws_client.py`, Python's standard library, run as the same uid since the
//! socket only accepts it) enables developer mode, installs the SDK-built `.bpk` through the
//! consent flow, opens the panel (the first launch precompiles runtime.wasm into a fresh cache)
//! and clicks. SIGTERM then stops it cleanly: `STOPPING=1`, exit 0, the sandbox gone, the socket
//! and token removed, the clean exit in `runs.json`.

mod e2e_support;
mod harness;

use std::io::Read as _;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use e2e_support::{artifacts, build_plugin, descendants, measure, ms};

const ID: &str = "io.github.featherwolf.e2e.hello";

fn chmod(p: &Path, mode: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn chown(p: &Path, uid: u32) {
    std::os::unix::fs::chown(p, Some(uid), Some(uid)).unwrap();
}

fn rss_kib(pid: u32) -> u64 {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    s.lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap_or(0)
}

/// The state letter of `pid` (`/proc/<pid>/stat`), `None` when it is gone.
fn proc_state(pid: u32) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat[stat.rfind(')')? + 1..].trim_start().chars().next()
}

/// Wait for a datagram containing `what` on the notify socket.
fn notified(sock: &UnixDatagram, what: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        sock.set_read_timeout(Some(deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(10))))
            .unwrap();
        if let Ok(n) = sock.recv(&mut buf) {
            if String::from_utf8_lossy(&buf[..n]).lines().any(|l| l == what) {
                return true;
            }
        }
    }
    false
}

/// `cmd` run as `uid` (through `setpriv` when we are root).
fn as_user(uid: Option<u32>, program: &Path) -> Command {
    match uid {
        Some(u) => {
            let mut c = Command::new("setpriv");
            c.arg(format!("--reuid={u}")).arg(format!("--regid={u}")).arg("--clear-groups").arg("--").arg(program);
            c
        }
        None => Command::new(program),
    }
}

#[test]
fn the_installed_daemon_starts_runs_a_plugin_and_stops() {
    let a = artifacts();
    let root_user = rustix::process::geteuid().is_root();
    let uid = root_user.then_some(65534u32);
    if root_user && Command::new("setpriv").arg("--version").output().is_err() {
        eprintln!("SKIP: running as root without setpriv (hostd refuses root)");
        return;
    }
    let base = tempfile::Builder::new().prefix("bathys-e2e-daemon-").tempdir().unwrap();
    let root = base.path();
    chmod(root, 0o755);

    // A user-level install under $prefix.
    let prefix = root.join("prefix");
    std::fs::create_dir_all(prefix.join("bin")).unwrap();
    std::fs::create_dir_all(prefix.join("share/bathysphere")).unwrap();
    std::fs::copy(&a.sandbox, prefix.join("bin/bathys-sandbox")).unwrap();
    chmod(&prefix.join("bin/bathys-sandbox"), 0o755);
    std::fs::copy(&a.runtime_wasm, prefix.join("share/bathysphere/runtime.wasm")).unwrap();
    std::fs::copy(&a.media_wasm, prefix.join("share/bathysphere/media.wasm")).unwrap();
    for d in ["prefix", "prefix/bin", "prefix/share", "prefix/share/bathysphere"] {
        chmod(&root.join(d), 0o755);
    }
    // hostd itself from the install too, so the uid can run it even when the checkout lives
    // under a 0700 directory (a hard link where possible: the debug binary is large).
    let hostd = prefix.join("bin/bathys-hostd");
    if std::fs::hard_link(&a.hostd, &hostd).is_err() {
        std::fs::copy(&a.hostd, &hostd).unwrap();
        chmod(&hostd, 0o755);
    }
    // The package, readable by hostd's uid.
    let pkgs = root.join("pkgs");
    std::fs::create_dir_all(&pkgs).unwrap();
    chmod(&pkgs, 0o755);
    let plugin = build_plugin("hello", &pkgs);
    chmod(&plugin.bpk, 0o644);
    // hostd's home (BATHYS_HOME) and the user's $HOME (no Steam in it), owned by the uid.
    let home = root.join("bathys-home");
    let user_home = root.join("user-home");
    for d in [&home, &user_home] {
        std::fs::create_dir_all(d).unwrap();
        chmod(d, 0o700);
        if let Some(u) = uid {
            chown(d, u);
        }
    }
    // systemd's notify socket.
    let notify_path = root.join("notify.sock");
    let notify = UnixDatagram::bind(&notify_path).unwrap();
    chmod(&notify_path, 0o777);

    let stderr_path = root.join("hostd.stderr");
    let stderr = std::fs::File::create(&stderr_path).unwrap();
    let t0 = Instant::now();
    let mut child = as_user(uid, &hostd)
        .args(["--foreground", "--log-level", "info"])
        .env_clear()
        .env("BATHYS_HOME", &home)
        .env("BATHYS_PREFIX", &prefix)
        .env("HOME", &user_home)
        .env("NOTIFY_SOCKET", &notify_path)
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .expect("start bathys-hostd");
    let pid = child.id();
    let log = || std::fs::read_to_string(&stderr_path).unwrap_or_default();
    assert!(notified(&notify, "READY=1", Duration::from_secs(60)), "no READY=1; hostd said:\n{}", log());
    let cold_start = ms(t0);
    let sock = home.join("run/hostd.sock");
    let mode = std::fs::symlink_metadata(&sock).expect("the socket").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "hostd.sock is 0600");
    std::thread::sleep(Duration::from_millis(500));
    let rss_idle = rss_kib(pid);
    measure(&format!("daemon_cold_start_to_ready_ms={cold_start:.0} hostd_rss_idle_kib={rss_idle}"));

    // The independent client: install, open, click. Copied next to the install so the uid can
    // read it even when the checkout lives under a 0700 directory.
    let script = root.join("ws_client.py");
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/e2e/ws_client.py"), &script).unwrap();
    chmod(&script, 0o644);
    let out = as_user(uid, Path::new("python3"))
        .arg("-I")
        .arg(&script)
        .arg(&sock)
        .arg(&plugin.bpk)
        .arg(ID)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .output()
        .expect("run the Python client");
    assert!(out.status.success(), "client failed: {}\n--- hostd ---\n{}", String::from_utf8_lossy(&out.stderr), log());
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["hello"]["trusted"], true, "{r}");
    assert_eq!(r["consent"]["source"], "file");
    assert_eq!(r["consent"]["sha256"], plugin.sha256.as_str());
    assert_eq!((r["clicks_before"].as_str(), r["clicks_after"].as_str()), (Some("clicks 0"), Some("clicks 1")));
    assert_eq!(r["state"], "running");
    assert_eq!(r["isolation"]["seccomp"], true, "{}", r["isolation"]);
    measure(&format!(
        "daemon_client connect_hello_ms={} install_ms={} first_open_ms={} (fresh module cache: precompiles runtime.wasm) click_to_tree_ms={}",
        r["connect_hello_ms"], r["install_ms"], r["first_open_ms"], r["click_to_tree_ms"]
    ));
    measure(&format!("daemon_isolation={}", r["isolation"]));

    // Memory with one plugin running.
    let kids = descendants(pid);
    let sandboxes: Vec<_> = kids.iter().filter(|p| p.comm.starts_with("bathys-sandbox")).collect();
    assert_eq!(sandboxes.len(), 1, "one sandbox: {kids:?}");
    let other: u64 = kids.iter().filter(|p| !p.comm.starts_with("bathys-sandbox")).map(|p| p.rss_kib).sum();
    measure(&format!(
        "daemon_one_plugin hostd_rss_kib={} sandbox_rss_kib={} sandbox_anon_kib={} helpers_rss_kib={other} ({:?})",
        rss_kib(pid),
        sandboxes[0].rss_kib,
        sandboxes[0].anon_kib,
        kids.iter().map(|p| p.comm.as_str()).collect::<Vec<_>>()
    ));

    // SIGTERM: a clean stop.
    let t = Instant::now();
    rustix::process::kill_process(rustix::process::Pid::from_raw(pid as i32).unwrap(), rustix::process::Signal::TERM)
        .unwrap();
    assert!(notified(&notify, "STOPPING=1", Duration::from_secs(20)), "no STOPPING=1; hostd said:\n{}", log());
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(t.elapsed() < Duration::from_secs(20), "hostd did not exit within 20 s:\n{}", log());
        std::thread::sleep(Duration::from_millis(20));
    };
    measure(&format!("daemon_sigterm_to_exit_ms={:.0}", ms(t)));
    assert!(status.success(), "clean exit: {status}\n{}", log());
    // Every process hostd started ends with it (the sandbox is told to shut down; bwrap's
    // --die-with-parent covers the rest). A zombie waiting for its new parent to reap it is gone.
    for k in &kids {
        let deadline = Instant::now() + Duration::from_secs(3);
        let alive = loop {
            let state = proc_state(k.pid);
            if state.is_none() || state == Some('Z') || state == Some('X') {
                break None;
            }
            if Instant::now() > deadline {
                break state;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(alive.is_none(), "{} ({}) outlived hostd in state {alive:?}", k.comm, k.pid);
    }
    assert!(!sock.exists(), "the socket is removed");
    assert!(!home.join("run/token").exists(), "the token is removed");
    let runs: Value = serde_json::from_slice(&std::fs::read(home.join("state/runs.json")).unwrap()).unwrap();
    let last = runs["runs"].as_array().unwrap().last().unwrap().clone();
    assert!(last["cleanExit"].is_number(), "runs.json records the clean exit: {runs}");
    let mut stderr = String::new();
    std::fs::File::open(&stderr_path).unwrap().read_to_string(&mut stderr).unwrap();
    // §4: broker params and results, tree contents and storage values never reach hostd's log.
    for secret in ["\"clicks\"", "clicks 1", "storage.set"] {
        assert!(!stderr.contains(secret), "hostd's log holds {secret}:\n{stderr}");
    }
    drop(notify);
}
