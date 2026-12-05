// SPDX-License-Identifier: GPL-2.0-or-later
//! Root actions (SPEC §12): each manifest action checked against the reviewed types hostd shares
//! with the root helper, the helper's client (one JSON line each way per connection), and
//! `actions.run` with its limits and Home's approval prompt.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use bathys_helper::types::{self, ActionType};
use bathys_proto::api::{ActionApproval, DialogKind, DialogValue};
use bathys_proto::consent::{ConsentLine, LineValue};
use bathys_proto::manifest::{ActionDecl, Manifest};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::time::Instant;

use super::Shared;
use crate::ctx::HostCtx;
use crate::types::{rpc_err, CallCtx, ErrorCode, PackageSource, PluginId, Renderer, RpcError, RpcResult};

static TYPES: LazyLock<Vec<ActionType>> =
    LazyLock::new(|| types::parse(types::SHIPPED).expect("the shipped action types follow their rules"));

/// The helper answers within 10 s (§12 Requests), and a run within 10 s of its end, which
/// `RuntimeMaxSec` puts at 300 s; a little more for socket activation.
const ANSWER_WITHIN: Duration = Duration::from_secs(15);
const RUN_ANSWER_WITHIN: Duration = Duration::from_secs(330);
/// Two outputs of 64 KiB, escaped.
const ANSWER_MAX: u64 = 1 << 20;
/// At most one run per action this often (`ERATE`).
const RUN_EVERY: Duration = Duration::from_secs(10);

fn params(a: &ActionDecl) -> BTreeMap<String, Value> {
    a.params.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// The action's reviewed type, its `params` checked against it (§12): `ENOTSUP` for a type this
/// hostd does not ship, `EINVAL` for a value its rules refuse.
pub(crate) fn checked_type(a: &ActionDecl) -> RpcResult<&'static ActionType> {
    let t = TYPES.iter().find(|t| t.id == a.r#type).ok_or_else(|| {
        rpc_err(ErrorCode::Enotsup, format!("`{}` is not an action type this Bathysphere knows", a.r#type))
    })?;
    t.check_params(&params(a)).map_err(|m| rpc_err(ErrorCode::Einval, format!("action `{}`: {m}", a.id)))?;
    Ok(t)
}

/// Each action as consent and the approval prompt show it, by action id: its title with its type's
/// description and values (§4.1).
pub(crate) fn descriptions(m: &Manifest) -> RpcResult<BTreeMap<String, String>> {
    m.actions
        .iter()
        .map(|a| Ok((a.id.clone(), format!("{} ({})", a.title, checked_type(a)?.describe(&params(a))))))
        .collect()
}

/// Each action's command line, by id, for a backend's `init` (§5.5).
pub(crate) fn commands(m: &Manifest) -> BTreeMap<String, Vec<String>> {
    m.actions.iter().filter_map(|a| Some((a.id.clone(), checked_type(a).ok()?.command(&params(a))))).collect()
}

/// One request to the root helper (§12 Requests). `ENOTSUP` when it is not installed.
pub(crate) async fn ask(socket: &Path, op: &str, p: Value) -> RpcResult<Value> {
    let talk = async {
        let mut s = UnixStream::connect(socket).await.map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                rpc_err(ErrorCode::Enotsup, "the root helper is not installed (see install-helper.sh)")
            }
            _ => rpc_err(ErrorCode::Ebusy, format!("the root helper is not reachable: {e}")),
        })?;
        let mut line = json!({ "op": op, "p": p }).to_string();
        line.push('\n');
        s.write_all(line.as_bytes()).await.map_err(helper_gone)?;
        let mut answer = String::new();
        BufReader::new(s).take(ANSWER_MAX).read_line(&mut answer).await.map_err(helper_gone)?;
        let v: Value = serde_json::from_str(&answer).map_err(helper_gone)?;
        match v.get("ok") {
            Some(Value::Bool(true)) => Ok(v["v"].clone()),
            _ => Err(serde_json::from_value::<RpcError>(v["e"].clone()).map_err(helper_gone)?),
        }
    };
    tokio::time::timeout(if op == "run" { RUN_ANSWER_WITHIN } else { ANSWER_WITHIN }, talk)
        .await
        .unwrap_or_else(|_| Err(rpc_err(ErrorCode::Etimedout, "the root helper did not answer")))
}

fn helper_gone(e: impl std::fmt::Display) -> RpcError {
    rpc_err(ErrorCode::Einternal, format!("the root helper's answer: {e}"))
}

/// `actions.list {plugin?}` (§12): the helper's approvals, each with the installed action's title
/// (else its id) and its type's description with the values.
pub(crate) async fn list(ctx: &HostCtx, plugin: Option<&PluginId>) -> RpcResult<Vec<ActionApproval>> {
    let v = ask(&ctx.paths().helper_socket(), "list", json!({ "plugin": plugin })).await?;
    let approvals: Vec<Value> = serde_json::from_value(v).map_err(helper_gone)?;
    let one = |mut a: Value| -> RpcResult<ActionApproval> {
        let (id, ty) = (a["action"].as_str().unwrap_or_default(), a["type"].as_str().unwrap_or_default());
        let installed = (a["plugin"].as_str().and_then(|p| p.parse::<PluginId>().ok()))
            .and_then(|p| ctx.svc().registry.get(&p))
            .and_then(|r| r.ctx.manifest.actions.iter().find(|x| x.id == id).map(|x| x.title.clone()));
        let params: BTreeMap<String, Value> = serde_json::from_value(a["params"].clone()).unwrap_or_default();
        let description = TYPES.iter().find(|t| t.id == ty).map_or_else(|| ty.to_owned(), |t| t.describe(&params));
        a["title"] = installed.unwrap_or_else(|| id.to_owned()).into();
        a["description"] = description.into();
        let o = a.as_object_mut().ok_or_else(|| helper_gone("an approval that is not an object"))?;
        o.remove("sha256");
        o.remove("params");
        serde_json::from_value(a).map_err(helper_gone)
    };
    approvals.into_iter().map(one).collect()
}

/// `forget {plugin, action?}` (§12 Re-asked). All of a plugin's approvals that the helper could
/// not forget stay in `state.json`'s `pendingForgets` until it can; without the helper there are
/// none to forget.
pub(crate) async fn forget(ctx: &HostCtx, plugin: &PluginId, action: Option<&str>) -> RpcResult<()> {
    let r = ask(&ctx.paths().helper_socket(), "forget", json!({ "plugin": plugin, "action": action })).await;
    let done = r.as_ref().map_or_else(|e| e.code == ErrorCode::Enotsup, |_| true);
    if action.is_none() {
        ctx.state().update(|d| {
            Ok(if done { d.file.pending_forgets.remove(plugin) } else { d.file.pending_forgets.insert(plugin.clone()) })
        })?;
    }
    r.map(drop)
}

/// The titles of the plugin's approved actions that ran, from its manifest, for a revocation
/// notice (§12 Logged); none without the helper.
pub(crate) async fn ran(socket: &Path, m: &Manifest) -> Vec<String> {
    let Ok(Value::Array(approvals)) = ask(socket, "list", json!({ "plugin": m.id })).await else { return Vec::new() };
    let ran = |a: &&Value| a["runs"].as_array().is_some_and(|r| r.iter().any(|r| r["outcome"] != "approved"));
    let title = |a: &Value| {
        let id = a["action"].as_str().unwrap_or_default();
        m.actions.iter().find(|x| x.id == id).map_or_else(|| id.to_owned(), |x| x.title.clone())
    };
    approvals.iter().filter(ran).map(title).collect()
}

/// Whether `/etc/passwd` lists more than one user account (uid 1000 to 59999), when the prompt
/// offers `approval.everyone`.
fn several_users(passwd: &str) -> bool {
    let uid = |l: &str| l.split(':').nth(2).and_then(|u| u.parse::<u32>().ok());
    passwd.lines().filter_map(uid).filter(|u| (1000..60000).contains(u)).nth(1).is_some()
}

/// What `actions.run` remembers per plugin: the last run of each action, the actions the user did
/// not allow, and whether one is running.
#[derive(Debug, Default)]
pub(crate) struct Runs {
    last: HashMap<(PluginId, String), Instant>,
    declined: HashSet<(PluginId, String)>,
    busy: HashSet<PluginId>,
}

/// Frees the plugin's one run slot.
struct Busy<'a>(&'a Mutex<Runs>, PluginId);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).busy.remove(&self.1);
    }
}

impl Runs {
    /// `actions.forget`, and a deactivated plugin (`action` `None`): the actions the user did not
    /// allow may ask again.
    pub(crate) fn forget(&mut self, plugin: &PluginId, action: Option<&str>) {
        self.declined.retain(|(p, a)| p != plugin || action.is_some_and(|x| x != a));
    }
}

/// `actions.run {id}` (§12 Running): a declared action, at most once per 10 s (`ERATE`) and one per
/// plugin at a time (`EBUSY`); one the user did not allow is `EPERM` until its approvals are
/// forgotten or the plugin is deactivated. Without an approval the helper answers `EPERM` "approval
/// needed", and Home shows the prompt; its answer goes back to the helper with the SHA-256 hostd
/// sent first. A prompt that closes unanswered refuses only this run.
pub(super) async fn run(sh: &Shared, call: &CallCtx, p: Value) -> RpcResult<Value> {
    let m = &call.plugin.manifest;
    let id = p["id"].as_str().unwrap_or_default();
    let a = m
        .actions
        .iter()
        .find(|a| a.id == id)
        .ok_or_else(|| rpc_err(ErrorCode::Eperm, "`actions.run` needs a declared action"))?;
    tracing::info!(plugin = %call.plugin.id, action = %a.id, "actions.run");
    let key = (call.plugin.id.clone(), a.id.clone());
    let _busy = {
        let mut r = sh.actions.lock().unwrap_or_else(|p| p.into_inner());
        if r.declined.contains(&key) {
            return Err(rpc_err(ErrorCode::Eperm, "you did not allow this action"));
        }
        if r.last.get(&key).is_some_and(|t| t.elapsed() < RUN_EVERY) {
            return Err(rpc_err(ErrorCode::Erate, "an action runs at most once every 10 s"));
        }
        if !r.busy.insert(key.0.clone()) {
            return Err(rpc_err(ErrorCode::Ebusy, "another action of this plugin is running"));
        }
        r.last.insert(key.clone(), Instant::now());
        Busy(&sh.actions, key.0.clone())
    };
    if sh.ctx.state().read(|d| d.file.pending_forgets.contains(&call.plugin.id)) {
        forget(&sh.ctx, &call.plugin.id, None).await?;
    }
    let ty = checked_type(a)?;
    let sha256 = ty.sha256(&params(a));
    let local = call.plugin.source == PackageSource::File;
    let mut req = json!({
        "plugin": call.plugin.id, "pluginName": m.name, "local": local, "sha256": sha256, "action": a.id,
        "title": a.title, "type": a.r#type, "params": params(a),
    });
    let socket = sh.ctx.paths().helper_socket();
    match ask(&socket, "run", req.clone()).await {
        Err(e) if e.code == ErrorCode::Eperm && e.message == "approval needed" => {}
        r => return r,
    }
    let home = (sh.ctx.clients().list().into_iter())
        .find(|c| c.renderer() == Some(Renderer::Home))
        .ok_or_else(|| rpc_err(ErrorCode::Ebusy, "approve in Bathysphere Home"))?;
    let mut prompt = Vec::new();
    if local {
        let fingerprint = sh.ctx.svc().registry.get(&call.plugin.id).map(|r| r.installed.current.sha256);
        prompt.push(ConsentLine::new("source.local", [("sha256", LineValue::Text(fingerprint.unwrap_or_default()))]));
    }
    let described = format!("{} ({})", a.title, ty.describe(&params(a)));
    prompt.push(ConsentLine::new("approval.admin", [("action", LineValue::Text(described))]));
    prompt.push(ConsentLine::new("approval.password", []));
    if several_users(&std::fs::read_to_string("/etc/passwd").unwrap_or_default()) {
        prompt.push(ConsentLine::new("approval.everyone", []));
    }
    prompt.push(ConsentLine::new("approval.no-password", []));
    let mut dialog = super::ui::dialog(&call.plugin, DialogKind::Action, a.title.clone());
    dialog.prompt = Some(prompt);
    let approval = match sh.dialogs.open(home.conn, dialog).await? {
        Some(DialogValue::Approval(a)) => a,
        Some(_) => {
            sh.actions.lock().unwrap_or_else(|p| p.into_inner()).declined.insert(key);
            return Err(rpc_err(ErrorCode::Eperm, "you did not allow this action"));
        }
        None => return Err(rpc_err(ErrorCode::Eperm, "the approval prompt closed")),
    };
    req["password"] = approval.password.into();
    req["everyone"] = approval.everyone.into();
    ask(&socket, "run", req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::test_support::{call, Env};
    use crate::types::ClientKind;
    use bathys_proto::api::{Approval, DialogAnswerParams, DialogValue};
    use std::sync::Arc;
    use tokio::net::UnixListener;

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.actions.test","name":"Clocker","version":"1.0.0",
        "description":"d","api":"^1.2","contributes":{"panels":[{"id":"main","title":"Main"}]},
        "actions":[{"id":"ntp-on","title":"Clock on","type":"time.ntp-on","params":{}},
                   {"id":"ntp-off","title":"Clock off","type":"time.ntp-off","params":{}}]}"#;

    /// A fake root helper on hostd's helper socket: answers each request with the next of
    /// `answers` and records the requests.
    fn helper(env: &Env, answers: Vec<Value>) -> Arc<Mutex<Vec<Value>>> {
        let socket = env.ctx.paths().helper_socket();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(&socket).unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let seen = got.clone();
        tokio::spawn(async move {
            for answer in answers {
                let (s, _) = listener.accept().await.unwrap();
                let (r, mut w) = s.into_split();
                let mut line = String::new();
                BufReader::new(r).read_line(&mut line).await.unwrap();
                seen.lock().unwrap().push(serde_json::from_str::<Value>(&line).unwrap());
                w.write_all(format!("{answer}\n").as_bytes()).await.unwrap();
            }
        });
        got
    }

    fn needed() -> Value {
        json!({"ok": false, "e": {"code": "EPERM", "message": "approval needed"}})
    }

    fn answer(env: &Env, conn: crate::types::ConnId, p: &Value, value: Option<DialogValue>) -> RpcResult<()> {
        let dialog_id = p["dialogId"].as_str().unwrap().to_owned();
        crate::broker::Dialogs::answer(env.ctx.svc().dialogs.as_ref(), conn, &DialogAnswerParams { dialog_id, value })
    }

    /// Without an approval the helper says so, Home asks after its 1 s delay, and the password goes
    /// back with the SHA-256 hostd sent first; the run's result is the plugin's. An action runs at
    /// most once per 10 s, and only a declared one.
    #[tokio::test]
    async fn an_unapproved_run_asks_in_home_and_sends_the_approval_to_the_helper() {
        let env = Env::started().await;
        let c = env.call_ctx(M, &[]);
        let e = call(&env, &c, "actions.run", json!({"id": "ntp-on"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Enotsup, "no helper: {e:?}");
        let ran = json!({"code": 0, "stdout": "", "stderr": "", "truncated": false});
        let got = helper(&env, vec![needed(), json!({"ok": true, "v": ran})]);
        let home = env.connect(ClientKind::Home);
        let (env, c) = (Arc::new(env), Arc::new(c));
        let t = tokio::spawn({
            let (env, c) = (env.clone(), c.clone());
            async move { call(&env, &c, "actions.run", json!({"id": "ntp-off"})).await }
        });
        let (ev, p) = home.next_push().await;
        assert_eq!((ev.as_str(), &p["kind"], &p["title"]), ("dialog.open", &json!("action"), &json!("Clock off")));
        let lines = p["prompt"].as_array().unwrap();
        assert_eq!(lines[0]["id"], "source.local", "the test's plugin is a local package");
        assert_eq!(
            lines[1],
            json!({"id": "approval.admin", "values": {"action": "Clock off (Stop setting the clock automatically)"}})
        );
        assert_eq!(
            (&lines[2]["id"], &lines.last().unwrap()["id"]),
            (&json!("approval.password"), &json!("approval.no-password"))
        );
        let approval = || Some(DialogValue::Approval(Approval { password: "pw".into(), everyone: true }));
        assert_eq!(answer(&env, home.conn, &p, approval()).unwrap_err().code, ErrorCode::Einval, "within 1 s");
        tokio::time::sleep(Duration::from_millis(1100)).await;
        answer(&env, home.conn, &p, approval()).unwrap();
        assert_eq!(t.await.unwrap().unwrap(), ran);
        let got = got.lock().unwrap().clone();
        let sha256 = TYPES.iter().find(|t| t.id == "time.ntp-off").unwrap().sha256(&BTreeMap::new());
        assert_eq!(
            got[0],
            json!({"op": "run", "p": {"plugin": "io.example.actions.test", "pluginName": "Clocker", "local": true,
                   "sha256": sha256, "action": "ntp-off", "title": "Clock off", "type": "time.ntp-off", "params": {}}})
        );
        assert_eq!(
            (&got[1]["p"]["password"], &got[1]["p"]["everyone"], &got[1]["p"]["sha256"]),
            (&json!("pw"), &json!(true), &json!(sha256))
        );
        let e = call(&env, &c, "actions.run", json!({"id": "ntp-off"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Erate);
        let e = call(&env, &c, "actions.run", json!({"id": "ntp-x"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
    }

    /// Home must be open to approve; "Don't allow" refuses later runs without asking the helper,
    /// until the plugin's approvals are forgotten (then the 10 s limit is what refuses).
    #[tokio::test]
    async fn a_declined_action_is_refused_until_its_approvals_are_forgotten() {
        let env = Env::started().await;
        let c = env.call_ctx(M, &[]);
        let got = helper(&env, vec![needed(), needed(), json!({"ok": true, "v": {}})]);
        let e = call(&env, &c, "actions.run", json!({"id": "ntp-on"})).await.unwrap_err();
        assert_eq!((e.code, e.message.as_str()), (ErrorCode::Ebusy, "approve in Bathysphere Home"));
        let home = env.connect(ClientKind::Home);
        let (env, c) = (Arc::new(env), Arc::new(c));
        let t = tokio::spawn({
            let (env, c) = (env.clone(), c.clone());
            async move { call(&env, &c, "actions.run", json!({"id": "ntp-off"})).await }
        });
        let (_, p) = home.next_push().await;
        answer(&env, home.conn, &p, None).unwrap();
        assert_eq!(t.await.unwrap().unwrap_err().message, "you did not allow this action");
        let e = call(&env, &c, "actions.run", json!({"id": "ntp-off"})).await.unwrap_err();
        assert_eq!((e.code, e.message.as_str()), (ErrorCode::Eperm, "you did not allow this action"));
        assert_eq!(got.lock().unwrap().len(), 2, "refused without asking the helper");
        env.ctx.svc().broker.forget_actions(&c.plugin.id, Some("ntp-off")).await.unwrap();
        assert_eq!(
            got.lock().unwrap()[2],
            json!({"op": "forget", "p": {"plugin": "io.example.actions.test", "action": "ntp-off"}})
        );
        let e = call(&env, &c, "actions.run", json!({"id": "ntp-off"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Erate);
    }

    /// A prompt that closes unanswered refuses only that run; a deactivated plugin may ask again.
    #[tokio::test]
    async fn a_closed_prompt_is_no_refusal_and_deactivation_lifts_one() {
        let env = Env::started().await;
        let c = env.call_ctx(M, &[]);
        helper(&env, vec![needed(), needed()]);
        let home = env.connect(ClientKind::Home);
        let (env, c) = (Arc::new(env), Arc::new(c));
        let run = |id: &'static str| {
            let (env, c) = (env.clone(), c.clone());
            tokio::spawn(async move { call(&env, &c, "actions.run", json!({"id": id})).await })
        };
        let t = run("ntp-on");
        home.next_push().await;
        crate::broker::Dialogs::close_for_plugin(env.ctx.svc().dialogs.as_ref(), &c.plugin.id);
        assert_eq!(t.await.unwrap().unwrap_err().message, "the approval prompt closed");
        assert_eq!(home.next_push().await.0, "dialog.closed");
        let t = run("ntp-off");
        let (_, p) = home.next_push().await;
        answer(&env, home.conn, &p, None).unwrap();
        assert_eq!(t.await.unwrap().unwrap_err().message, "you did not allow this action");
        let reason = crate::types::DeactivateReason::Disabled;
        env.ctx.emit(crate::events::Event::PluginDeactivated { plugin: c.plugin.id.clone(), reason });
        tokio::time::sleep(Duration::from_millis(100)).await;
        let e = call(&env, &c, "actions.run", json!({"id": "ntp-off"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Erate, "no longer refused as declined: {e:?}");
    }

    /// `list` names an approval by the installed action's title, else its id, describes it from its
    /// type, and leaves out the key and params; `ran` names the approved actions that ran, for a
    /// revocation notice; a backend gets each action's command line.
    #[tokio::test]
    async fn approvals_are_listed_and_described_from_the_types() {
        let env = Env::started().await;
        let m = Manifest::parse(M).unwrap();
        let runs = |outcome: &str| json!([{"at": 1, "outcome": outcome}]);
        let approval = |action: &str, ty: &str, outcome: &str| {
            json!({"plugin": "io.example.actions.test", "action": action, "everyone": false, "sha256": "ab",
                   "type": ty, "params": {}, "approvedAt": 1, "runs": runs(outcome)})
        };
        let both = json!({"ok": true, "v": [approval("ntp-on", "time.ntp-on", "ran"), approval("gone", "time.ntp-off", "approved")]});
        helper(&env, vec![both.clone(), both]);
        let listed = list(&env.ctx, None).await.unwrap();
        let v = serde_json::to_value(&listed[1]).unwrap();
        assert_eq!(
            v,
            json!({"plugin": "io.example.actions.test", "action": "gone", "title": "gone", "type": "time.ntp-off",
                             "description": "Stop setting the clock automatically", "everyone": false, "approvedAt": 1,
                             "runs": runs("approved")})
        );
        assert_eq!(ran(&env.ctx.paths().helper_socket(), &m).await, ["Clock on"]);
        assert_eq!(commands(&m)["ntp-on"], ["/usr/bin/timedatectl", "set-ntp", "true"]);
    }

    /// A plugin's approvals the helper could not forget stay pending in `state.json`, and its next
    /// run forgets them first or is refused; without the helper there is nothing to forget.
    #[tokio::test]
    async fn approvals_not_forgotten_are_forgotten_before_the_next_run() {
        let env = Env::started().await;
        let c = env.call_ctx(M, &[]);
        let pending = || env.ctx.state().read(|d| d.file.pending_forgets.contains(&c.plugin.id));
        assert_eq!(forget(&env.ctx, &c.plugin.id, None).await.unwrap_err().code, ErrorCode::Enotsup);
        assert!(!pending(), "no helper, nothing to forget");
        let socket = env.ctx.paths().helper_socket();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        assert_eq!(
            forget(&env.ctx, &c.plugin.id, None).await.unwrap_err().code,
            ErrorCode::Ebusy,
            "installed, stopped"
        );
        assert!(pending());
        let e = call(&env, &c, "actions.run", json!({"id": "ntp-on"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Ebusy);
        std::fs::remove_file(&socket).unwrap();
        let got = helper(
            &env,
            vec![
                json!({"ok": true, "v": {}}),
                json!({"ok": true, "v": {"code": 0, "stdout": "", "stderr": "", "truncated": false}}),
            ],
        );
        let e = call(&env, &c, "actions.run", json!({"id": "ntp-off"})).await.unwrap();
        assert_eq!(e["code"], 0);
        assert!(!pending());
        assert_eq!(
            got.lock().unwrap()[0],
            json!({"op": "forget", "p": {"plugin": "io.example.actions.test", "action": null}})
        );
    }

    #[test]
    fn several_users_counts_accounts_from_uid_1000() {
        let one =
            "root:x:0:0::/root:/bin/bash\ndeck:x:1000:1000::/home/deck:/bin/bash\nnobody:x:65534:65534::/:/bin/false\n";
        assert!(!several_users(one));
        assert!(several_users(&format!("{one}kid:x:1001:1001::/home/kid:/bin/bash\n")));
        assert!(!several_users(""));
    }
}
