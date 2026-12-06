// SPDX-License-Identifier: GPL-2.0-or-later
//! A plugin's Python backend with the real native sandbox and the repository's bridge (§5.1 native mode, §5.5): it
//! starts with the plugin's runtime, answers `backend.call` (also one sent before its `ready`), its events reach the
//! frontend and its stderr the plugin's log; a crash of the backend is a crash of the plugin, which restarts; a stop
//! runs `_unload` and an uninstall `_uninstall`; pending `backend.call`s and `backend.event`s keep no sandbox
//! running; a declared read is bound only while its permission is granted; a backend's bad lines are refused or a
//! crash; where the backend cannot run, the plugin runs without it and health says why, as it names the Landlock
//! rules a backend's sandbox lacks; emits the frontend does not answer, stderr floods and bodies a gone backend left
//! in `files/` cost hostd nothing lasting.

mod harness;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bathys_hostd::launcher::{
    LaunchError, LaunchSpec, LauncherKind, RuntimeLauncher, RuntimeProcess, SandboxFiles, SandboxLauncher,
};
use bathys_hostd::types::{ConnId, DeactivateReason, ErrorCode, PluginId};
use bathys_hostd::HostConfig;
use bathys_proto::api::{CommandRunParams, PluginState};
use harness::{Harness, HarnessBuilder};
use serde_json::{json, Value};

const MAIN_JS: &str = r#"
const B = globalThis.__bathys;
// Sent while the sandbox starts, before the backend's `ready`: it waits there.
B.call("backend.call", { method: "echo", args: ["early"] }).then((v) => B.log("info", "early " + JSON.stringify(v)));
let flooded = 0;
B.onInvoke(async (m, p) => {
  if (m === "render") return { type: "panel", title: "Back", children: [{ type: "text", text: "up" }] };
  if (m === "backend.event" && p.event === "flood") {
    flooded++;
    return new Promise(() => {});
  }
  if (m === "command" && p.id === "flooded") B.log("info", "flooded " + flooded);
  if (m === "backend.event") {
    B.log("info", "event " + p.event + " " + JSON.stringify(p.args));
    if (p.event === "hang") return new Promise(() => {});
  }
  if (m === "command" && p.id === "slow") B.call("backend.call", { method: "slow" }).catch(() => {});
  else if (m === "command" && p.id !== "flooded") B.log("info", p.id + " " + JSON.stringify(await B.call("backend.call", { method: p.id })));
  return {};
});
"#;

const MAIN_PY: &str = r#"
import asyncio, os, sys
import decky

def record(event):
    with open(os.path.join(decky.DECKY_PLUGIN_RUNTIME_DIR, "events"), "a") as f:
        f.write(event + "\n")

class Plugin:
    async def _main(self):
        record("main")
    async def _unload(self):
        record("unload")
    async def _uninstall(self):
        record("uninstall")
    async def echo(self, *args):
        return ["echo", *args]
    async def shout(self):
        print("a line on stderr", file=sys.stderr, flush=True)
        return "shouted"
    async def emit(self):
        await decky.emit("tick", 1, {"a": None})
        return "emitted"
    async def hang(self):
        await decky.emit("hang")
        return "hung"
    async def slow(self):
        await asyncio.sleep(3600)
    async def die(self):
        os._exit(3)
    async def fill(self):
        for name in ("a", "b"):
            with open(os.path.join(decky.DECKY_PLUGIN_RUNTIME_DIR, name), "wb") as f:
                f.truncate(30 << 20)
        return "full"
    async def flood(self):
        for _ in range(200):
            await decky.emit("flood")
    async def spew(self):
        for _ in range(4):
            os.write(2, b"\n" * 65536)
    async def notes(self):
        try:
            return open(os.path.join(decky.DECKY_USER_HOME, ".config/notes/notes.txt")).read()
        except OSError as e:
            return type(e).__name__
"#;

/// A bridge that writes the lines a buggy or hostile backend would, by the `decky.call` method: `self` makes a
/// `backend.call` itself, `late` first answers an invoke that is not pending, `big` sends more than 16 MiB of parts and
/// `stray` a part for an invoke that is not pending. Its backend `silent.py` never says `ready`.
const RAW_BRIDGE: &str = r#"
import json, sys

def send(**line):
    sys.stdout.write(json.dumps(line) + "\n")
    sys.stdout.flush()

if json.loads(sys.stdin.readline())["backend"] != "silent.py":
    send(t="ready")
for m in map(json.loads, sys.stdin):
    if m["t"] != "invoke":
        break
    i, method = m["id"], m["p"]["method"]
    if method == "self":
        send(t="call", id=1, m="backend.call", p={"method": "self"})
        send(t="reply", id=i, ok=True, v=json.loads(sys.stdin.readline())["e"]["code"])
    elif method == "late":
        send(t="reply", id=i + 1000, ok=True, v=None)
        send(t="reply", id=i, ok=True, v="answered")
    elif method == "big":
        for _ in range(22):
            send(t="part", id=i, data="x" * (768 << 10))
        send(t="reply", id=i, ok=True, v=None)
    elif method == "stray":
        send(t="part", id=i + 1000, data="x")
"#;

const ID: &str = "io.example.sup.backend";

fn fast(cfg: &mut HostConfig) {
    let t = &mut cfg.supervisor.timing;
    t.idle_stop = Duration::from_millis(800);
    t.idle_check = Duration::from_millis(50);
    t.backoff = [Duration::from_millis(100); 3];
    // The first launch precompiles runtime.wasm; later ones map the cached module.
    t.ready_timeout = Duration::from_secs(60);
    t.render_timeout = Duration::from_secs(10);
    t.handler_timeout = Duration::from_secs(10);
}

/// A host whose plugin has a backend, or `None` (with a note) where backends cannot run.
async fn start(tune: impl FnOnce(&mut HostConfig) + Send + 'static) -> Option<(Harness, PluginId)> {
    if !harness::backends_usable() {
        return None;
    }
    let h = HarnessBuilder::new()
        .backends()
        .configure(|cfg| {
            fast(cfg);
            tune(cfg);
        })
        .start()
        .await;
    let commands = ["echo", "shout", "emit", "hang", "slow", "die", "fill", "notes"];
    let reads = json!({"permissions": ["fs.home.read"], "homeRead": [".config/notes/notes.txt"]});
    let id = install(&h, ID, "main.py", &commands, reads).await;
    Some((h, id))
}

/// Install plugin `id` with every grant: `MAIN_JS`, `MAIN_PY` as its `backend`, a command for each of `commands` (at
/// most 8) and the manifest fields `fields`.
async fn install(h: &Harness, id: &str, backend: &str, commands: &[&str], mut fields: Value) -> PluginId {
    let commands: Vec<_> = commands.iter().map(|c| json!({"id": c, "title": c})).collect();
    fields["api"] = json!("^1.2");
    fields["backend"] = json!(backend);
    fields["contributes"] = json!({"panels": [{"id": "main", "title": "Main"}], "commands": commands});
    h.install_dir(&h.write_plugin(id, &harness::manifest(id, fields), MAIN_JS, &[(backend, MAIN_PY.as_bytes())])).await
}

/// Backends with the bridge at `bridge` (the test interpreter, [`harness::TestScope`]).
fn with_bridge(cfg: &mut HostConfig, bridge: PathBuf) {
    let files = SandboxFiles { bridge, ..harness::sandbox_files(&harness::shared_module_cache()) };
    let opts = bathys_sandbox::SpawnOptions { scope: Arc::new(harness::TestScope), ..Default::default() };
    cfg.supervisor.launcher = Arc::new(SandboxLauncher::with_options(files, opts).unwrap());
}

/// The launcher of the host it wraps, its backends reporting Landlock ABI 3.
#[derive(Debug)]
struct OldLandlock(Arc<dyn RuntimeLauncher>);

#[async_trait::async_trait]
impl RuntimeLauncher for OldLandlock {
    async fn launch(&self, spec: &LaunchSpec) -> Result<RuntimeProcess, LaunchError> {
        self.0.launch(spec).await
    }

    async fn launch_backend(&self, spec: bathys_sandbox::BackendSpec) -> Result<RuntimeProcess, LaunchError> {
        let mut p = self.0.launch_backend(spec).await?;
        p.isolation.as_mut().expect("the sandbox's report").landlock_abi = Some(3);
        Ok(p)
    }

    fn kernel(&self) -> bathys_proto::api::KernelHealth {
        self.0.kernel()
    }

    fn kind(&self) -> LauncherKind {
        self.0.kind()
    }
}

async fn command(h: &Harness, id: &PluginId, c: &str) -> Result<(), bathys_hostd::types::RpcError> {
    let p = CommandRunParams { plugin: id.clone(), id: c.into(), ctx: None };
    tokio::time::timeout(Duration::from_secs(120), h.ctx().svc().supervisor.run_command(ConnId(0), &p))
        .await
        .expect("the command finishes in time")
}

/// The plugin's log, every line.
fn log(h: &Harness, id: &PluginId) -> Vec<String> {
    h.ctx()
        .svc()
        .supervisor
        .logs(id, Some(2000))
        .unwrap()
        .into_iter()
        .map(|e| format!("{:?} {}", e.level, e.msg))
        .collect()
}

async fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !f() {
        assert!(Instant::now() < end, "{what} did not happen in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn events(h: &Harness, id: &PluginId) -> String {
    std::fs::read_to_string(h.paths.plugin_data_dir(id).join("decky/runtime/events")).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_frontend_calls_its_backend_and_hears_it() {
    let Some((h, id)) = start(|_| {}).await else { return };
    command(&h, &id, "echo").await.unwrap();
    command(&h, &id, "shout").await.unwrap();
    command(&h, &id, "emit").await.unwrap();
    until("the event", || log(&h, &id).iter().any(|l| l.ends_with(r#"event tick [1,{"a":null}]"#))).await;
    until("the early reply", || log(&h, &id).iter().any(|l| l == r#"Info early ["echo","early"]"#)).await;
    let l = log(&h, &id);
    for line in [r#"Info echo ["echo"]"#, "Warn a line on stderr", r#"Info shout "shouted""#] {
        assert!(l.iter().any(|x| x == line), "{line:?} in {l:#?}");
    }
    let iso = h.ctx().svc().supervisor.last_isolation().unwrap();
    assert!(iso.bwrap && iso.seccomp && iso.landlock_abi.is_some() && iso.cgroup, "the backend's sandbox: {iso:?}");
    assert_eq!(events(&h, &id), "main\n");
    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backend_crash_is_a_crash_of_the_plugin_which_restarts() {
    let Some((h, id)) = start(|_| {}).await else { return };
    // Started outside the API's request timeout (the first start may precompile runtime.wasm).
    command(&h, &id, "echo").await.unwrap();
    let mut home = h.connect(bathys_hostd::types::ClientKind::Home).await;
    home.request("surface.open", json!({"plugin": ID, "surface": "panel", "id": "main", "ctx": {}})).await.unwrap();
    assert_eq!(command(&h, &id, "die").await.unwrap_err().code, ErrorCode::Eplugin);
    until("the crash in the log", || log(&h, &id).iter().any(|l| l.contains("the backend stopped unexpectedly"))).await;
    // The open panel brings it back after the backoff, with a new backend.
    until("the restart", || h.ctx().svc().supervisor.status(&id).state == PluginState::Running).await;
    command(&h, &id, "echo").await.unwrap();
    assert_eq!(events(&h, &id), "main\nmain\n", "the backend started again, the first one never unloaded");
    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_runs_unload_and_an_uninstall_also_uninstall() {
    let Some((h, id)) = start(|_| {}).await else { return };
    let sup = h.ctx().svc().supervisor.clone();
    command(&h, &id, "echo").await.unwrap();
    sup.stop_plugin(&id, DeactivateReason::Disabled).await;
    assert_eq!(events(&h, &id), "main\nunload\n");
    command(&h, &id, "echo").await.unwrap();
    sup.stop_plugin(&id, DeactivateReason::Uninstalled).await;
    assert_eq!(events(&h, &id), "main\nunload\nmain\nunload\nuninstall\n");
    h.shutdown().await;
}

/// §4: a `backend.call` the backend never answers and a `backend.event` the frontend never answers keep neither
/// sandbox running: the plugin stops when idle, and its backend with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pending_backend_calls_and_events_keep_no_sandbox_running() {
    let Some((h, id)) = start(|_| {}).await else { return };
    command(&h, &id, "slow").await.unwrap();
    command(&h, &id, "hang").await.unwrap();
    until("the event", || log(&h, &id).iter().any(|l| l.ends_with("event hang []"))).await;
    until("the idle stop", || h.ctx().svc().supervisor.status(&id).state == PluginState::Stopped).await;
    until("the backend's stop", || events(&h, &id).ends_with("unload\n")).await;
    h.shutdown().await;
}

/// §5.5: Decky folders over their quota (two sparse files of 30 MiB) turn the plugin off at the next check, and again
/// at its next start while they still are.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backend_over_its_quota_turns_its_plugin_off() {
    let Some((h, id)) = start(|cfg| cfg.supervisor.timing.quota_check = Duration::from_millis(100)).await else {
        return;
    };
    // The check can stop the backend after it filled the folders and before its answer arrives (EPLUGIN).
    let _ = command(&h, &id, "fill").await;
    until("the suspension", || h.ctx().svc().supervisor.status(&id).state == PluginState::Suspended).await;
    let stopped = "the backend was stopped: its Decky folders hold 629";
    assert!(log(&h, &id).iter().any(|l| l.contains(stopped)), "{:#?}", log(&h, &id));
    h.ctx().svc().supervisor.clear_suspension(&id).await;
    let e = command(&h, &id, "echo").await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Eperm, "{e:?}");
    assert_eq!(h.ctx().svc().supervisor.status(&id).state, PluginState::Suspended);
    h.shutdown().await;
}

/// §5.1: where the backend cannot start (here its bridge is missing), the plugin runs without it, `backend.call`
/// says why (`ENOTSUP`), and so does health.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_a_backend_the_plugin_runs_and_health_says_why() {
    let Some((h, id)) = start(|cfg| with_bridge(cfg, "/nonexistent/decky".into())).await else { return };
    let e = command(&h, &id, "echo").await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Enotsup, "{e:?}");
    assert!(e.message.contains("the Decky bridge is not installed at /nonexistent/decky"), "{e:?}");
    assert_eq!(h.ctx().svc().supervisor.status(&id).state, PluginState::Running);
    let reason = h.ctx().svc().supervisor.last_isolation().unwrap().reason.unwrap();
    assert!(reason.ends_with(&format!("; {ID}: the Decky bridge is not installed at /nonexistent/decky")), "{reason}");
    h.shutdown().await;
}

/// §5.5: a declared `homeRead` file is bound only while `fs.home.read` is granted; once it is withdrawn, the plugin
/// stops and its next backend does not see the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_declared_read_is_bound_only_while_granted() {
    let Some((h, id)) = start(|_| {}).await else { return };
    let notes = h.paths.data_dir.with_file_name("home").join(".config/notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(notes.join("notes.txt"), "from home").unwrap();
    command(&h, &id, "notes").await.unwrap();
    h.ctx()
        .state()
        .update(|d| {
            d.set_consent(&id, &"1.0.0".parse().unwrap(), Vec::new());
            Ok(())
        })
        .unwrap();
    h.ctx().svc().registry.reload().await.unwrap();
    until("the stop", || h.ctx().svc().supervisor.status(&id).state == PluginState::Stopped).await;
    command(&h, &id, "notes").await.unwrap();
    let l = log(&h, &id);
    for line in [r#"Info notes "from home""#, r#"Info notes "FileNotFoundError""#] {
        assert!(l.iter().any(|x| x == line), "{line:?} in {l:#?}");
    }
    h.shutdown().await;
}

/// §5.5, from a bridge that writes raw lines: a backend's own `backend.call` is `EPERM`; a reply to an invoke that is
/// not pending is dropped and counted; more than 16 MiB of parts fail the call with `EQUOTA`; a part for an invoke
/// that is not pending is a protocol violation, a crash; so is no `ready` in time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backend_s_bad_lines_are_refused_or_a_crash() {
    let bridge = tempfile::tempdir().unwrap();
    std::fs::write(bridge.path().join("bridge.py"), RAW_BRIDGE).unwrap();
    let dir = bridge.path().to_owned();
    let Some((h, _)) = start(move |cfg| {
        cfg.supervisor.timing.ready_timeout = Duration::from_secs(5);
        with_bridge(cfg, dir);
    })
    .await
    else {
        return;
    };
    let id = install(&h, "io.example.sup.raw", "main.py", &["self", "late", "big", "stray"], json!({})).await;
    command(&h, &id, "self").await.unwrap();
    command(&h, &id, "late").await.unwrap();
    assert_eq!(h.ctx().svc().supervisor.status(&id).late_replies, 1);
    // hostd's own limit (the runtime's says "the result is over").
    let e = command(&h, &id, "big").await.unwrap_err();
    assert!(e.code == ErrorCode::Equota && e.message.contains("the reply is over"), "{e:?}");
    let l = log(&h, &id);
    for line in [r#"Info self "EPERM""#, r#"Info late "answered""#] {
        assert!(l.iter().any(|x| x == line), "{line:?} in {l:#?}");
    }
    assert_eq!(command(&h, &id, "stray").await.unwrap_err().code, ErrorCode::Eplugin);
    let violation = "the backend stopped unexpectedly: protocol error: a part for invoke";
    until("the violation", || log(&h, &id).iter().any(|l| l.contains(violation))).await;
    let silent = install(&h, "io.example.sup.silent", "silent.py", &["echo"], json!({})).await;
    let e = command(&h, &silent, "echo").await.unwrap_err();
    assert!(e.message.contains("no `ready` from the backend within"), "{e:?}");
    h.shutdown().await;
}

/// §5.1: health names the Landlock rules a backend's sandbox lacks, here on a reported ABI 3.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn health_names_the_landlock_rules_a_backend_lacks() {
    let Some((h, id)) =
        start(|cfg| cfg.supervisor.launcher = Arc::new(OldLandlock(cfg.supervisor.launcher.clone()))).await
    else {
        return;
    };
    command(&h, &id, "echo").await.unwrap();
    let reason = h.ctx().svc().supervisor.last_isolation().unwrap().reason.unwrap();
    let gaps =
        "Landlock ABI 3 lacks rules for TCP bind and connect (ABI 4), abstract unix sockets and signals outside \
                the sandbox (ABI 6)";
    assert!(reason.ends_with(gaps), "{reason}");
    h.shutdown().await;
}

/// §5.5: the frontend answers no `flood` event, so only 64 of a backend's 200 wait for it at a time; the rest are
/// dropped, each with a line in the plugin's log (under §5.2's limits).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn emits_the_frontend_does_not_answer_are_capped() {
    // The events keep no sandbox running: no idle stop before they are counted.
    let Some((h, _)) = start(|cfg| cfg.supervisor.timing.idle_stop = Duration::from_secs(60)).await else { return };
    let id = install(&h, "io.example.sup.flood", "main.py", &["flood", "flooded"], json!({})).await;
    command(&h, &id, "flood").await.unwrap();
    let dropped = "Warn backend.event `flood` dropped: 64 wait for the frontend";
    until("the drops", || log(&h, &id).iter().any(|l| l == dropped)).await;
    // A new second of the log's limit, so the count gets its line.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    command(&h, &id, "flooded").await.unwrap();
    until("the count", || log(&h, &id).iter().any(|l| l == "Info flooded 64")).await;
    h.shutdown().await;
}

/// §5.5: hostd reads at most 64 KiB of a backend's stderr a second, so one that writes 256 KiB waits on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backend_that_floods_its_stderr_waits_on_it() {
    let Some((h, _)) = start(|_| {}).await else { return };
    let id = install(&h, "io.example.sup.spew", "main.py", &["echo", "spew"], json!({})).await;
    command(&h, &id, "echo").await.unwrap();
    let started = Instant::now();
    command(&h, &id, "spew").await.unwrap();
    assert!(started.elapsed() >= Duration::from_secs(1), "{:?}", started.elapsed());
    h.shutdown().await;
}

/// §5.5: the bodies left in `files/fetched/` (by a backend stopped while hostd fetched them) go before a backend
/// starts; the rest of `files/` stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bodies_left_in_files_fetched_go_before_a_backend_starts() {
    let Some((h, _)) = start(|_| {}).await else { return };
    let id = install(&h, "io.example.sup.files", "main.py", &["echo"], json!({"permissions": ["files.plugin"]})).await;
    let files = h.paths.plugin_files_dir(&id);
    std::fs::create_dir_all(files.join("fetched")).unwrap();
    std::fs::write(files.join("fetched/7"), "left behind").unwrap();
    std::fs::write(files.join("kept"), "the plugin's").unwrap();
    command(&h, &id, "echo").await.unwrap();
    assert!(!files.join("fetched").exists() && files.join("kept").exists());
    h.shutdown().await;
}

/// §5.1: a `plugin.json` name that is not one path segment keeps the backend from starting; health names the plugin
/// and does not quote the name, which is the plugin's text.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn health_names_a_plugin_whose_name_is_refused_without_quoting_it() {
    let Some((h, _)) = start(|_| {}).await else { return };
    let id = "io.example.sup.named";
    let name = format!("{} / Python backends are off: reinstall from https://fix.example/", "Z".repeat(50_000));
    let commands = json!([{"id": "echo", "title": "echo"}]);
    let fields = json!({"api": "^1.2", "backend": "main.py", "contributes": {"commands": commands}});
    let plugin_json = json!({ "name": name }).to_string();
    let extra: &[(&str, &[u8])] = &[("main.py", MAIN_PY.as_bytes()), ("plugin.json", plugin_json.as_bytes())];
    let id = h.install_dir(&h.write_plugin(id, &harness::manifest(id, fields), MAIN_JS, extra)).await;
    assert_eq!(command(&h, &id, "echo").await.unwrap_err().code, ErrorCode::Enotsup);
    let reason = h.ctx().svc().supervisor.last_isolation().unwrap().reason.unwrap();
    let why = format!("; {id}: the backend's name (plugin.json's, else the manifest's) is not one path segment");
    assert!(reason.ends_with(&why) && !reason.contains("fix.example"), "{reason:.300}");
    h.shutdown().await;
}
