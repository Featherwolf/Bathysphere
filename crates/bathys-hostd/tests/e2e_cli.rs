// SPDX-License-Identifier: GPL-2.0-or-later
//! The real `bathys` CLI against the real `bathys-hostd` (CLI-TESTS-REAL-HOSTD): hostd started as
//! in `e2e_daemon.rs` (`--foreground`, `BATHYS_HOME` and `BATHYS_PREFIX` on a temporary install
//! with the real sandbox and `runtime.wasm`, production components, the real 1 s consent input
//! delay), and the `bathys` binary cargo builds from this workspace, run as the same unprivileged
//! uid (hostd trusts only its own user on the socket; under root both run as uid 65534 through
//! `setpriv`). A fake hostd cannot hide what the real one does: an unattended `--yes` answer must
//! wait out the input delay (CLI-YES-CONSENT-EBUSY), and the prompts run on a pseudo-terminal.
//!
//! `BATHYS_E2E_CLI` names another `bathys` binary; otherwise the first test runs
//! `cargo build -p bathys-cli` into this workspace's target directory (skipped with
//! `BATHYS_E2E_PREBUILT` when the binary is there). The other build outputs are
//! [`e2e_support::artifacts`]'s.

mod e2e_support;
mod harness;

use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use e2e_support::{artifacts, build_plugin, repo_root, target_dir};

const ID: &str = "io.github.featherwolf.e2e.hello";
const PERMS: &str = "storage,network,notifications";

fn chmod(p: &Path, mode: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// The `bathys` binary (see the module docs).
fn cli_binary() -> &'static PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| {
        if let Some(p) = std::env::var_os("BATHYS_E2E_CLI") {
            return PathBuf::from(p);
        }
        let profile = harness::profile_dir();
        let bin = profile.join("bathys");
        if std::env::var_os("BATHYS_E2E_PREBUILT").is_none() || !bin.is_file() {
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let mut c = Command::new(cargo);
            c.args(["build", "-p", "bathys-cli", "--bin", "bathys"])
                .arg("--manifest-path")
                .arg(repo_root().join("Cargo.toml"))
                .arg("--target-dir")
                .arg(target_dir());
            if profile.file_name().is_some_and(|n| n == "release") {
                c.arg("--release");
            }
            let o = c.stdin(Stdio::null()).output().expect("run cargo");
            assert!(o.status.success(), "cargo build -p bathys-cli failed:\n{}", String::from_utf8_lossy(&o.stderr));
        }
        assert!(bin.is_file(), "{} was not built", bin.display());
        bin
    })
}

/// `program` run as `uid` (through `setpriv` when we are root).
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

/// One `bathys` run.
#[derive(Debug)]
struct Run {
    code: i32,
    out: String,
    err: String,
}

impl Run {
    fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("not JSON ({e}): {self:?}"))
    }
}

/// A temporary install, its hostd, and the user's environment.
struct World {
    _base: tempfile::TempDir,
    root: PathBuf,
    uid: Option<u32>,
    home: PathBuf,
    prefix: PathBuf,
    user_home: PathBuf,
    notify: UnixDatagram,
    notify_path: PathBuf,
    stderr_path: PathBuf,
    hostd: Option<Child>,
}

impl World {
    /// `None` when the test cannot run here (root without `setpriv`).
    fn new() -> Option<World> {
        let a = artifacts();
        let root_user = rustix::process::geteuid().is_root();
        let uid = root_user.then_some(65534u32);
        if root_user && Command::new("setpriv").arg("--version").output().is_err() {
            eprintln!("SKIP: running as root without setpriv (hostd refuses root)");
            return None;
        }
        let base = tempfile::Builder::new().prefix("bathys-e2e-cli-").tempdir().unwrap();
        let root = base.path().to_owned();
        chmod(&root, 0o755);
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
        let home = root.join("bathys-home");
        let user_home = root.join("user-home");
        for d in [&home, &user_home] {
            std::fs::create_dir_all(d).unwrap();
            chmod(d, 0o700);
            if let Some(u) = uid {
                std::os::unix::fs::chown(d, Some(u), Some(u)).unwrap();
            }
        }
        let notify_path = root.join("notify.sock");
        let notify = UnixDatagram::bind(&notify_path).unwrap();
        chmod(&notify_path, 0o777);
        let stderr_path = root.join("hostd.stderr");
        let mut w = World {
            _base: base,
            root,
            uid,
            home,
            prefix,
            user_home,
            notify,
            notify_path,
            stderr_path,
            hostd: None,
        };
        w.start();
        Some(w)
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.stderr_path).unwrap_or_default()
    }

    /// Start hostd (as the user unit would) and wait for `READY=1`.
    fn start(&mut self) {
        assert!(self.hostd.is_none());
        let stderr = std::fs::OpenOptions::new().create(true).append(true).open(&self.stderr_path).unwrap();
        let child = as_user(self.uid, &artifacts().hostd)
            .args(["--foreground", "--log-level", "info"])
            .env_clear()
            .env("BATHYS_HOME", &self.home)
            .env("BATHYS_PREFIX", &self.prefix)
            .env("HOME", &self.user_home)
            .env("NOTIFY_SOCKET", &self.notify_path)
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
            .expect("start bathys-hostd");
        self.hostd = Some(child);
        assert!(notified(&self.notify, "READY=1", Duration::from_secs(60)), "no READY=1; hostd said:\n{}", self.log());
    }

    /// Wait until hostd exits by itself (a restart request); `None` on timeout.
    fn wait_exit(&mut self, timeout: Duration) -> Option<std::process::ExitStatus> {
        let deadline = Instant::now() + timeout;
        let child = self.hostd.as_mut()?;
        loop {
            if let Some(s) = child.try_wait().unwrap() {
                self.hostd = None;
                return Some(s);
            }
            if Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Wait until `bathys status` reports `want` (hostd back after restarting itself).
    fn wait_status(&self, want: &str) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let r = self.bathys(&["status"]);
            if r.code == 0 && r.out.contains(want) {
                return;
            }
            assert!(Instant::now() < deadline, "status never said {want:?}: {r:?}\n{}", self.log());
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// SIGTERM and wait.
    fn stop(&mut self) {
        let Some(child) = self.hostd.as_ref() else { return };
        let pid = rustix::process::Pid::from_raw(child.id() as i32).unwrap();
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        assert!(self.wait_exit(Duration::from_secs(20)).is_some(), "hostd did not stop:\n{}", self.log());
    }

    /// `bathys` as the user, with the user's environment.
    fn cmd(&self, program: &Path) -> Command {
        let mut c = as_user(self.uid, program);
        c.env_clear()
            .env("HOME", &self.user_home)
            .env("BATHYS_HOME", &self.home)
            .env("BATHYS_PREFIX", &self.prefix)
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .current_dir(&self.root);
        c
    }

    fn bathys(&self, args: &[&str]) -> Run {
        let o = self.cmd(cli_binary()).args(args).stdin(Stdio::null()).output().expect("run bathys");
        Run {
            code: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    /// `bathys` on a pseudo-terminal (`pty.fork` in Python, run as the user): `script` is a list
    /// of (wait for this text after the previous match, then send this) steps; the send `<KILL>`
    /// kills bathys instead. Returns (exit code, transcript).
    fn on_pty(&self, args: &[&str], script: &[(&str, &str)]) -> (i32, String) {
        let py = r#"
import json, os, pty, select, signal, sys, time
args, steps = json.loads(sys.argv[1]), json.loads(sys.argv[2])
pid, fd = pty.fork()
if pid == 0:
    os.execv(args[0], args)
buf, pos = b"", 0
def read_until(text, timeout=30):
    global buf, pos
    end = time.time() + timeout
    while buf.find(text.encode(), pos) < 0:
        r, _, _ = select.select([fd], [], [], max(0, end - time.time()))
        if not r:
            raise SystemExit("timeout waiting for %r; got %r" % (text, buf))
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            raise SystemExit("eof waiting for %r; got %r" % (text, buf))
        if not chunk:
            raise SystemExit("eof waiting for %r" % text)
        buf += chunk
    pos = buf.find(text.encode(), pos) + len(text)
for want, send in steps:
    read_until(want)
    if send == "<KILL>":
        os.kill(pid, signal.SIGKILL)
        break
    os.write(fd, send.encode())
while True:
    try:
        chunk = os.read(fd, 4096)
    except OSError:
        break
    if not chunk:
        break
    buf += chunk
_, status = os.waitpid(pid, 0)
sys.stdout.write(json.dumps({"code": os.waitstatus_to_exitcode(status), "out": buf.decode("utf-8", "replace")}))
"#;
        let mut argv = vec![cli_binary().to_string_lossy().into_owned()];
        argv.extend(args.iter().map(|s| s.to_string()));
        let o = self
            .cmd(Path::new("python3"))
            .arg("-I")
            .arg("-c")
            .arg(py)
            .arg(serde_json::to_string(&argv).unwrap())
            .arg(serde_json::to_string(script).unwrap())
            .stdin(Stdio::null())
            .output()
            .expect("run the pty driver");
        assert!(
            o.status.success(),
            "pty driver: {}\n{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        (v["code"].as_i64().unwrap() as i32, v["out"].as_str().unwrap().to_owned())
    }

    /// A built package readable by the user, of `version` with `permissions` (the `hello`
    /// fixture, its manifest changed and packed again).
    fn package(&self, version: &str, permissions: &[&str]) -> (PathBuf, String) {
        let out = self.root.join(format!("pkgs-{version}"));
        std::fs::create_dir_all(&out).unwrap();
        chmod(&out, 0o755);
        let p = build_plugin("hello", &out);
        let mf = p.dir.join("manifest.json");
        let mut m: Value = serde_json::from_slice(&std::fs::read(&mf).unwrap()).unwrap();
        m["version"] = version.into();
        m["permissions"] = json!(permissions);
        std::fs::write(&mf, serde_json::to_vec_pretty(&m).unwrap()).unwrap();
        let bytes = bathys_store::package::write::pack_dir(&p.dir).unwrap();
        let bpk = out.join(format!("{ID}-{version}.bpk"));
        std::fs::write(&bpk, &bytes).unwrap();
        chmod(&bpk, 0o644);
        let sha = bathys_doctor::archive::sha256_hex(&bytes);
        (bpk, sha)
    }

    fn plugins(&self) -> Vec<Value> {
        let r = self.bathys(&["--json", "plugins"]);
        assert_eq!(r.code, 0, "{r:?}");
        r.json().as_array().cloned().unwrap_or_default()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if let Some(mut c) = self.hostd.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// The consent digest a prompt printed.
fn digest_of(out: &str) -> String {
    let d = out
        .lines()
        .find_map(|l| l.strip_prefix("Consent digest: "))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or_else(|| panic!("no consent digest in\n{out}"));
    assert_eq!(d.len(), 64, "{d}");
    d.to_owned()
}

/// Status, health, developer mode, the unattended install with its pin (the goal-1 install
/// path: `bathys --yes install --file ... --accept-permissions ... --accept-sha256 ...`), list,
/// settings, an update and a rollback that asks for consent again, uninstall with `--purge`, and
/// safe mode across hostd restarts.
#[test]
fn the_cli_drives_the_real_hostd() {
    let Some(mut w) = World::new() else { return };
    let log = |w: &World| w.log();

    let r = w.bathys(&["status"]);
    assert_eq!(r.code, 0, "{r:?}\n{}", log(&w));
    assert!(r.out.contains("hostd:       running") && r.out.contains("connection:  trusted"), "{}", r.out);
    let h = w.bathys(&["--json", "health"]);
    assert_eq!(h.code, 0, "{h:?}");
    assert!(h.json()["layers"]["l0"].is_object(), "{}", h.out);

    let (bpk, sha) = w.package("1.0.0", &["storage", "network", "notifications"]);
    let pkg = bpk.to_str().unwrap();
    // Developer mode off: hostd refuses a local package.
    let r = w.bathys(&["install", "--file", pkg]);
    assert_eq!(r.code, 1, "{r:?}");
    assert!(r.err.contains("EPERM") && r.err.contains("developerMode on"), "{r:?}");
    let r = w.bathys(&["settings", "set", "developerMode", "on"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(w.bathys(&["settings", "get", "developerMode"]).out, "on\n");

    // Unattended without a pin: refused, and the refusal reaches hostd (nothing stays pending).
    let r = w.bathys(&["--yes", "install", "--file", pkg, "--accept-permissions", PERMS]);
    assert_eq!(r.code, 4, "{r:?}");
    assert!(r.err.contains("--accept-consent"), "{r:?}");
    assert_eq!(w.bathys(&["consent", "list"]).out, "No consent request is waiting.\n");
    assert!(w.plugins().is_empty());

    // The goal-1 install path: exit 0, no EBUSY from hostd's input delay.
    let t0 = Instant::now();
    let r = w.bathys(&["--yes", "install", "--file", pkg, "--accept-permissions", PERMS, "--accept-sha256", &sha]);
    assert_eq!(r.code, 0, "{r:?}\n--- hostd ---\n{}", log(&w));
    assert!(!r.err.contains("EBUSY"), "{r:?}");
    assert!(r.out.contains("Allowed. hostd is installing E2E Hello 1.0.0"), "{}", r.out);
    assert!(t0.elapsed() >= Duration::from_secs(1), "the answer waited for the input delay");
    let list = w.plugins();
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!((list[0]["id"].as_str(), list[0]["version"].as_str()), (Some(ID), Some("1.0.0")));
    assert_eq!(list[0]["source"], "file");
    let r = w.bathys(&["plugins"]);
    assert!(r.out.contains(ID) && r.out.contains("E2E Hello"), "{}", r.out);
    let r = w.bathys(&["plugins", "settings", ID]);
    assert_eq!((r.code, r.out.as_str()), (0, format!("{ID} has no settings.\n").as_str()), "{r:?}");
    assert_eq!(w.bathys(&["consent", "list"]).out, "No consent request is waiting.\n");

    // An update that drops a permission, installed the same way.
    let (bpk2, sha2) = w.package("1.0.1", &["storage", "network"]);
    let r = w.bathys(&[
        "--yes",
        "install",
        "--file",
        bpk2.to_str().unwrap(),
        "--accept-permissions",
        "storage,network",
        "--accept-sha256",
        &sha2,
    ]);
    assert_eq!(r.code, 0, "{r:?}\n--- hostd ---\n{}", log(&w));
    assert_eq!(w.plugins()[0]["version"], "1.0.1");
    // Rolling back to 1.0.0 asks for notifications again: maybe_consent's unattended answer,
    // pinned with the digest of the request a script reviewed.
    let r = w.bathys(&["plugins", "rollback", ID, "--yes", "--accept-permissions", PERMS]);
    assert_eq!(r.code, 4, "{r:?}\n--- hostd ---\n{}", log(&w));
    let d = digest_of(&r.out);
    let r = w.bathys(&["plugins", "rollback", ID, "--yes", "--accept-permissions", PERMS, "--accept-consent", &d]);
    assert_eq!(r.code, 0, "{r:?}\n--- hostd ---\n{}", log(&w));
    assert!(!r.err.contains("EBUSY"), "{r:?}");
    assert_eq!(w.plugins()[0]["version"], "1.0.0");

    // Steam is not on this machine: hostd refuses the restart, and the CLI says so.
    let r = w.bathys(&["steam", "restart"]);
    assert!(r.code == 1 || r.code == 4, "{r:?}");
    assert!(r.err.starts_with("bathys: "), "{r:?}");

    let r = w.bathys(&["plugins", "uninstall", ID, "--purge"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(w.plugins().is_empty());
    assert!(!w.home.join(format!("data/plugin-data/{ID}")).exists(), "--purge deleted the plugin's data");

    // Safe mode: hostd re-executes itself in place to apply it.
    let r = w.bathys(&["safe-mode", "on"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.contains("Safe mode on; hostd restarts."), "{}", r.out);
    w.wait_status("safe mode:   yes");
    assert_eq!(w.bathys(&["safe-mode", "off"]).code, 0);
    w.wait_status("safe mode:   no");
    // While hostd is stopped: the CLI says how to start the unit, and safe mode applies at the
    // next start.
    w.stop();
    let r = w.bathys(&["status"]);
    assert_eq!(r.code, 3, "{r:?}");
    assert!(r.err.contains("systemctl --user start bathysphere-hostd.service"), "{r:?}");
    let r = w.bathys(&["safe-mode", "on"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.contains("hostd is not running; safe mode is on at its next start"), "{}", r.out);
    w.start();
    assert!(w.bathys(&["status"]).out.contains("safe mode:   yes"));
    w.stop();
    assert_eq!(w.bathys(&["safe-mode", "off"]).code, 0);
    w.start();
    assert!(w.bathys(&["status"]).out.contains("safe mode:   no"));
    w.stop();
}

/// The consent prompt on a pseudo-terminal against hostd's own input delay: `allow` typed the
/// moment the prompt appears is thrown away; typed after the delay it allows. A request whose
/// prompt was killed stays pending in hostd, and `bathys consent answer` answers it.
#[test]
fn the_cli_consent_prompt_on_a_terminal() {
    let Some(mut w) = World::new() else { return };
    assert_eq!(w.bathys(&["settings", "set", "developerMode", "on"]).code, 0);
    let (bpk, sha) = w.package("1.0.0", &["storage", "network", "notifications"]);
    let pkg = bpk.to_str().unwrap();

    let (code, out) =
        w.on_pty(&["install", "--file", pkg], &[("Input is ignored for one second.", "allow\n"), ("Type \"allow\"", "\n")]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("not allowed: you chose \"Don't allow\""), "{out}");
    assert!(w.plugins().is_empty());

    let (code, out) = w.on_pty(&["install", "--file", pkg], &[("Type \"allow\"", "allow\n")]);
    assert_eq!(code, 0, "{out}\n--- hostd ---\n{}", w.log());
    assert!(out.contains("Allowed. hostd is installing E2E Hello 1.0.0"), "{out}");
    assert!(out.contains(&format!("SHA-256:     {sha}")), "{out}");
    assert_eq!(w.plugins().len(), 1);
    assert_eq!(w.bathys(&["plugins", "uninstall", ID]).code, 0);

    // The prompt dies before an answer: the request waits in hostd.
    let (code, _) = w.on_pty(&["install", "--file", pkg], &[("Input is ignored for one second.", "<KILL>")]);
    assert_eq!(code, -9);
    let v = w.bathys(&["--json", "consent", "list"]).json();
    let pending = v.as_array().unwrap();
    assert_eq!(pending.len(), 1, "{v}");
    let cid = pending[0]["consentId"].as_str().unwrap().to_owned();
    let r = w.bathys(&["consent", "answer", &cid, "--yes", "--accept-permissions", PERMS, "--accept-sha256", &sha]);
    assert_eq!(r.code, 0, "{r:?}\n--- hostd ---\n{}", w.log());
    assert_eq!(w.plugins().len(), 1);
    assert_eq!(w.bathys(&["consent", "list"]).out, "No consent request is waiting.\n");
    w.stop();
}
