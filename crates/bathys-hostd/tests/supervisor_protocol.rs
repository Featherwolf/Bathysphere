// SPDX-License-Identifier: GPL-2.0-or-later
//! The §5.2 protocol driver against scripted runtimes: a `/bin/sh` script stands in for the
//! runtime so a test can send exactly the lines a real runtime never would (protocol
//! violations, 1,001 timers, over-long lines, lone surrogates, late replies, no `ready`), or
//! lines a real one may send at once (a `render` reply and the tree pushed after it).

mod harness;

use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bathys_hostd::launcher::{LaunchError, LaunchSpec, LauncherKind, RuntimeChild, RuntimeLauncher, RuntimeProcess};
use bathys_hostd::types::{ClientKind, ErrorCode, PluginId};
use bathys_hostd::HostConfig;
use bathys_proto::api::{KernelHealth, PluginState};
use bathys_sandbox::SandboxExit;
use harness::{assert_code, manifest, Harness, HarnessBuilder};
use serde_json::{json, Value};

#[derive(Debug)]
struct ShChild(Child);

impl RuntimeChild for ShChild {
    fn id(&self) -> u32 {
        self.0.id()
    }
    fn kill(&mut self) -> std::io::Result<()> {
        match self.0.kill() {
            Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => Ok(()),
            r => r,
        }
    }
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.0.try_wait()
    }
    fn wait(&mut self) -> std::io::Result<ExitStatus> {
        self.0.wait()
    }
    fn exit_kind(&self, status: ExitStatus) -> SandboxExit {
        SandboxExit::from_status(status, false)
    }
}

impl Drop for ShChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs `script` with `/bin/sh -c` as the "runtime" of every plugin.
#[derive(Debug)]
struct ScriptLauncher {
    script: String,
}

#[async_trait]
impl RuntimeLauncher for ScriptLauncher {
    async fn launch(&self, _spec: &LaunchSpec) -> Result<RuntimeProcess, LaunchError> {
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg(&self.script)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| LaunchError::Failed(e.to_string()))?;
        let (stdin, stdout, stderr) =
            (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
        Ok(RuntimeProcess { stdin, stdout, stderr, child: Box::new(ShChild(child)), isolation: None })
    }
    fn kernel(&self) -> KernelHealth {
        KernelHealth { landlock_abi: None, lsm: Vec::new(), userns: false }
    }
    fn kind(&self) -> LauncherKind {
        LauncherKind::Native
    }
}

/// `init` → `ready`, then answer `activate` (invoke id 1), then `body`.
fn script(body: &str) -> String {
    format!(
        "read init\necho '{{\"t\":\"ready\"}}'\nread act\necho '{{\"t\":\"reply\",\"id\":1,\"ok\":true,\"v\":{{}}}}'\n{body}\n"
    )
}

fn fast(cfg: &mut HostConfig, script: String) {
    cfg.supervisor.launcher = Arc::new(ScriptLauncher { script });
    let t = &mut cfg.supervisor.timing;
    t.backoff = [Duration::from_millis(20); 3];
    t.ready_timeout = Duration::from_millis(1500);
    t.activate_timeout = Duration::from_millis(1000);
    t.handler_timeout = Duration::from_millis(400);
    t.deactivate_timeout = Duration::from_millis(200);
    t.exit_grace = Duration::from_millis(300);
}

async fn host(body: &str) -> (Harness, PluginId) {
    let s = script(body);
    let h = HarnessBuilder::new().configure(move |c| fast(c, s)).start().await;
    let m = manifest("io.example.sup.script", json!({"contributes": {"commands": [{"id": "go", "title": "Go"}]}}));
    let dir = h.write_plugin("script", &m, "", &[]);
    let id = h.install_dir(&dir).await;
    (h, id)
}

async fn logs(h: &Harness, id: &PluginId) -> Vec<String> {
    let mut c = h.connect(ClientKind::Cli).await;
    let v = c.request("plugin.logs", json!({"id": id, "lines": 2000})).await.unwrap();
    v.as_array().unwrap().iter().map(|e| e["msg"].as_str().unwrap().to_owned()).collect()
}

async fn wait_log(h: &Harness, id: &PluginId, needle: &str) -> Vec<String> {
    for _ in 0..100 {
        let l = logs(h, id).await;
        if l.iter().any(|m| m.contains(needle)) {
            return l;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no log line containing {needle:?}: {:?}", logs(h, id).await);
}

fn state(h: &Harness, id: &PluginId) -> PluginState {
    h.ctx().svc().supervisor.status(id).state
}

/// Run the plugin's command and expect the sandbox to die of a protocol violation.
async fn expect_violation(body: &str, what: &str) {
    let (h, id) = host(body).await;
    let mut c = h.connect(ClientKind::Home).await;
    let e = c.request("command.run", json!({"plugin": id, "id": "go"})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Eplugin, "{what}: {e:?}");
    let l = wait_log(&h, &id, "protocol error").await;
    assert!(l.iter().any(|m| m.starts_with("crash 1 ")), "{what}: counted as a crash: {l:?}");
    assert_eq!(state(&h, &id), PluginState::Crashed, "{what}");
    h.shutdown().await;
}

#[tokio::test]
async fn garbage_line_is_a_violation() {
    expect_violation("read cmd\necho 'not json'\nsleep 5", "garbage").await;
}

#[tokio::test]
async fn unknown_message_type_is_a_violation() {
    expect_violation("read cmd\necho '{\"t\":\"nope\"}'\nsleep 5", "unknown t").await;
}

#[tokio::test]
async fn reply_with_value_and_error_is_a_violation() {
    expect_violation(
        "read cmd\necho '{\"t\":\"reply\",\"id\":2,\"ok\":true,\"v\":{},\"e\":{\"code\":\"EPERM\",\"message\":\"x\"}}'\nsleep 5",
        "v and e",
    )
    .await;
}

#[tokio::test]
async fn lone_surrogate_is_a_violation() {
    expect_violation("read cmd\necho '{\"t\":\"log\",\"level\":\"info\",\"msg\":\"\\ud800\"}'\nsleep 5", "surrogate")
        .await;
}

#[tokio::test]
async fn over_long_line_is_a_violation() {
    expect_violation("read cmd\nhead -c 1100000 /dev/zero | tr '\\000' 'a'\necho\nsleep 5", "long line").await;
}

#[tokio::test]
async fn more_than_1000_timers_is_a_violation() {
    expect_violation(
        "read cmd\ni=0\nwhile [ $i -le 1000 ]; do echo \"{\\\"t\\\":\\\"timer.set\\\",\\\"id\\\":$i,\\\"ms\\\":100000}\"; i=$((i+1)); done\nsleep 5",
        "1001 timers",
    )
    .await;
}

#[tokio::test]
async fn timers_fire_and_calls_are_answered() {
    // Set timer 7, call plugin.info, then report what arrived as log lines.
    let body = r#"echo '{"t":"timer.set","id":7,"ms":30}'
echo '{"t":"call","id":9,"m":"plugin.info","p":{}}'
echo '{"t":"call","id":10,"m":"no.such.method","p":{}}'
while read l; do
  case "$l" in
    *'"t":"timer","id":7'*) echo '{"t":"log","level":"info","msg":"timer 7 fired"}';;
    *'"id":9,"ok":true'*) echo '{"t":"log","level":"info","msg":"call 9 ok"}';;
    *'"id":10,"ok":false'*) echo '{"t":"log","level":"info","msg":"call 10 refused"}';;
  esac
done"#;
    let (h, id) = host(body).await;
    let mut c = h.connect(ClientKind::Home).await;
    // The command is never answered; its timeout is not a crash.
    let e = c.request("command.run", json!({"plugin": id, "id": "go"})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Etimedout);
    let l = wait_log(&h, &id, "timer 7 fired").await;
    let l = if l.iter().any(|m| m == "call 10 refused") { l } else { wait_log(&h, &id, "call 10 refused").await };
    assert!(l.iter().any(|m| m == "call 9 ok"), "{l:?}");
    assert!(l.iter().any(|m| m.contains("`command` timed out")), "timeouts are logged: {l:?}");
    assert_eq!(state(&h, &id), PluginState::Running, "a timed-out invoke is not a crash");
    h.shutdown().await;
}

#[tokio::test]
async fn late_replies_are_counted_not_fatal() {
    let body = "read cmd\nsleep 1\necho '{\"t\":\"reply\",\"id\":2,\"ok\":true,\"v\":{}}'\necho '{\"t\":\"log\",\"level\":\"info\",\"msg\":\"replied late\"}'\nwhile read l; do :; done";
    let (h, id) = host(body).await;
    let mut c = h.connect(ClientKind::Home).await;
    assert_code(c.request("command.run", json!({"plugin": id, "id": "go"})).await, ErrorCode::Etimedout);
    wait_log(&h, &id, "replied late").await;
    let list: Value = c.request("plugins.list", json!({})).await.unwrap();
    assert_eq!(list[0]["lateReplies"], json!(1), "{list}");
    assert_eq!(list[0]["state"], json!("running"));
    h.shutdown().await;
}

#[tokio::test]
async fn no_ready_is_a_crash() {
    let s = "read init\nsleep 10".to_owned();
    let h = HarnessBuilder::new().configure(move |c| fast(c, s)).start().await;
    let m = manifest("io.example.sup.noready", json!({"contributes": {"commands": [{"id": "go", "title": "Go"}]}}));
    let id = h.install_dir(&h.write_plugin("noready", &m, "", &[])).await;
    let mut c = h.connect(ClientKind::Home).await;
    assert_code(c.request("command.run", json!({"plugin": id, "id": "go"})).await, ErrorCode::Eplugin);
    let l = wait_log(&h, &id, "no `ready` within").await;
    assert!(l.iter().any(|m| m.starts_with("crash 1 ")), "{l:?}");
    h.shutdown().await;
}

#[tokio::test]
async fn exit_before_ready_is_classified() {
    let s = "read init\necho 'BATHYS-CRASH load main.js: SyntaxError' >&2\nexit 4".to_owned();
    let h = HarnessBuilder::new().configure(move |c| fast(c, s)).start().await;
    let m = manifest("io.example.sup.exit4", json!({"contributes": {"commands": [{"id": "go", "title": "Go"}]}}));
    let id = h.install_dir(&h.write_plugin("exit4", &m, "", &[])).await;
    let mut c = h.connect(ClientKind::Home).await;
    assert_code(c.request("command.run", json!({"plugin": id, "id": "go"})).await, ErrorCode::Eplugin);
    let l = wait_log(&h, &id, "runtime exit 4: main.js failed to load").await;
    assert!(l.iter().any(|m| m.contains("runtime crash: load: main.js: SyntaxError")), "{l:?}");
    h.shutdown().await;
}

#[tokio::test]
async fn a_runtime_that_ignores_shutdown_is_killed() {
    // Answers activate, then ignores everything (deactivate, shutdown) and never exits.
    let s = script("trap '' TERM\nwhile read l; do :; done\nsleep 60");
    let h = HarnessBuilder::new().configure(move |c| fast(c, s)).start().await;
    let m = manifest("io.example.sup.stubborn", json!({"contributes": {"commands": [{"id": "go", "title": "Go"}]}}));
    let id = h.install_dir(&h.write_plugin("stubborn", &m, "", &[])).await;
    let mut c = h.connect(ClientKind::Home).await;
    assert_code(c.request("command.run", json!({"plugin": id, "id": "go"})).await, ErrorCode::Etimedout);
    let t0 = std::time::Instant::now();
    h.ctx().svc().supervisor.stop_plugin(&id, bathys_hostd::types::DeactivateReason::Disabled).await;
    assert!(t0.elapsed() < Duration::from_secs(5), "stop is bounded: {:?}", t0.elapsed());
    assert_eq!(state(&h, &id), PluginState::Stopped);
    let l = logs(&h, &id).await;
    assert!(l.iter().any(|m| m.contains("did not exit after shutdown")), "{l:?}");
    assert!(!l.iter().any(|m| m.starts_with("crash ")), "a requested stop is not a crash: {l:?}");
    h.shutdown().await;
}

/// The texts of the text nodes under the root of a delivered tree.
fn texts(tree: &Value) -> Vec<String> {
    tree["children"]
        .as_array()
        .map(|c| c.iter().filter_map(|n| n["text"].as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

/// The texts of the newest tree pushed to `c`: waits up to `first` for one, then until none
/// comes for 300 ms.
async fn newest_pushed(c: &mut harness::Client, first: Duration) -> Option<Vec<String>> {
    let (mut newest, mut wait) = (None, first);
    while let Some(p) = c.push_named("surface.tree", wait).await {
        newest = Some(texts(&p.p["tree"]));
        wait = Duration::from_millis(300);
    }
    newest
}

#[tokio::test]
async fn a_tree_read_with_a_render_reply_keeps_its_line_order() {
    // Every render is answered in one write, so hostd reads both lines at once: odd renders with
    // the reply and then a pushed tree (the pushed one is newer), even ones the other way round
    // (the reply's is newer). Render 1 opens `main`, 2 and 3 are the `ui.refresh` a click asks
    // for, 4 opens `other`.
    let body = r#"tree() { printf '{"type":"panel","children":[{"type":"button","label":"Go","onClick":"h:1"},{"type":"text","text":"%s"}]}' "$1"; }
n=0
while read l; do
  id=${l#*'"id":'}; id=${id%%,*}
  case "$l" in
    *'"m":"render"'*)
      n=$((n+1)); inst=${l#*'"inst":'}; inst=${inst%%[,\}]*}; sid=main
      case "$l" in *'"id":"other"'*) sid=other;; esac
      reply="{\"t\":\"reply\",\"id\":$id,\"ok\":true,\"v\":$(tree "reply $n")}"
      push="{\"t\":\"tree\",\"surface\":\"panel\",\"id\":\"$sid\",\"inst\":$inst,\"tree\":$(tree "pushed $n")}"
      if [ $((n % 2)) = 1 ]; then printf '%s\n%s\n' "$reply" "$push"; else printf '%s\n%s\n' "$push" "$reply"; fi;;
    *'"m":"ui.event"'*)
      echo "{\"t\":\"call\",\"id\":$n,\"m\":\"ui.refresh\",\"p\":{\"surface\":\"panel\",\"id\":\"main\",\"inst\":1}}"
      echo "{\"t\":\"reply\",\"id\":$id,\"ok\":true,\"v\":{}}";;
  esac
done"#;
    let s = script(body);
    let h = HarnessBuilder::new().configure(move |c| fast(c, s)).start().await;
    let panels = json!([{"id": "main", "title": "Main"}, {"id": "other", "title": "Other"}]);
    let m = manifest("io.example.sup.order", json!({"contributes": {"panels": panels}}));
    let id = h.install_dir(&h.write_plugin("order", &m, "", &[])).await;
    let mut c = h.connect(ClientKind::Home).await;
    let text = |s: &str| Some(vec![s.to_owned()]);
    let r = c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "main", "ctx": {}})).await;
    let r = r.unwrap();
    assert_eq!(Some(texts(&r["tree"])), text("pushed 1"), "first render, tree pushed after the reply: {r}");
    assert_eq!(newest_pushed(&mut c, Duration::from_millis(300)).await, None, "no older tree follows");
    let click = json!({"plugin": id, "surface": "panel", "id": "main", "inst": 1, "handler": "h:1"});
    c.request("ui.event", click.clone()).await.unwrap();
    assert_eq!(newest_pushed(&mut c, Duration::from_secs(5)).await, text("reply 2"), "ui.refresh, tree pushed before");
    c.request("ui.event", click).await.unwrap();
    assert_eq!(newest_pushed(&mut c, Duration::from_secs(5)).await, text("pushed 3"), "ui.refresh, tree pushed after");
    let r = c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "other", "ctx": {}})).await;
    let r = r.unwrap();
    assert_eq!(Some(texts(&r["tree"])), text("reply 4"), "first render, tree pushed before the reply: {r}");
    assert_eq!(newest_pushed(&mut c, Duration::from_millis(300)).await, None, "the older tree is dropped");
    h.shutdown().await;
}
