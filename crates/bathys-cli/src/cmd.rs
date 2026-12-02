// SPDX-License-Identifier: GPL-2.0-or-later
//! Commands that talk to hostd (§8.2 ops), `home` and `version`. The command line is parsed
//! into a [`Cmd`] first, so usage errors never need hostd.

use std::io::Write as _;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bathys_proto::api::{
    op_names as n, CdpBind, ConsentRequest, Health, HostSettings, MaybeConsent, PluginEntry, UpdateInfo,
};
use bathys_proto::manifest::SettingDef;
use bathys_proto::store::CatalogEntry;
use bathys_proto::Paths;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::args::Args;
use crate::client::{CallError, Client};
use crate::consent::{self, Decision, Policy};
use crate::text::{esc, s};
use crate::{home, Done, Fail, EXIT_FAILED, EXIT_REFUSED, EXIT_UNREACHABLE, EXIT_USAGE};

/// A parsed hostd command.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    /// `status`
    Status,
    /// `health`
    Health,
    /// `plugins [list]`
    PluginsList,
    /// `plugins enable|disable <id>`
    Toggle(&'static str, String),
    /// `plugins uninstall <id> [--purge]`
    Uninstall(String, bool),
    /// `plugins rollback <id>`
    Rollback(String),
    /// `plugins logs <id> [--lines N]`
    Logs(String, Option<u32>),
    /// `install ...` (the `install.start` params)
    Install(Value),
    /// `update check`
    UpdateCheck,
    /// `update apply <id>`
    UpdateApply(String),
    /// `store search <q> [--category]`
    StoreSearch(String, Option<String>),
    /// `store list [--refresh]`
    StoreList(bool),
    /// `settings get [key]`
    SettingsGet(Option<String>),
    /// `settings set <key> <value>`
    SettingsSet(String, Value),
    /// `overlay toggle|show|hide`
    Overlay(&'static str),
    /// `remote pair`
    RemotePair,
    /// `remote devices`
    RemoteDevices,
    /// `remote revoke <id>`
    RemoteRevoke(String),
    /// `safe-mode on|off`
    SafeMode(bool),
    /// `steam restart`
    SteamRestart,
    /// `plugins settings <id> [key]`
    PluginSettingsGet(String, Option<String>),
    /// `plugins settings <id> <key> <value>` (the value as typed; its type comes from the
    /// plugin's setting definition)
    PluginSettingsSet(String, String, String),
    /// `consent [list]`
    ConsentList,
    /// `consent answer <consentId>` (the prompt, or the `--yes` pins)
    ConsentAnswer(String),
    /// `consent decline <consentId>`
    ConsentDecline(String),
}

const CONSENT_OPTS: &[&str] = &["accept-permissions", "accept-sha256", "accept-consent", "keep-data"];

fn plugin_id(s: &str) -> Result<String, Fail> {
    if bathys_proto::manifest::is_valid_plugin_id(s) {
        Ok(s.to_owned())
    } else {
        Err(Fail::new(EXIT_USAGE, format!("`{}` is not a plugin id", esc(s))))
    }
}

fn consent_id(s: &str) -> Result<String, Fail> {
    if (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        Ok(s.to_owned())
    } else {
        Err(Fail::new(EXIT_USAGE, format!("`{}` is not a consent id (see `bathys consent list`)", esc(s))))
    }
}

fn bool_word(raw: &str) -> Option<bool> {
    match raw.to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Some(true),
        "false" | "off" | "no" | "0" => Some(false),
        _ => None,
    }
}

/// The JSON value `settings set <key> <raw>` sends.
pub fn setting_value(key: &str, raw: &str) -> Result<Value, Fail> {
    if !HostSettings::KEYS.contains(&key) {
        return Err(Fail::new(
            EXIT_USAGE,
            format!("unknown setting `{}`; settings: {}", esc(key), HostSettings::KEYS.join(", ")),
        ));
    }
    match key {
        "catalogUrl" | "overlay.chord" => {
            Ok(if matches!(raw, "" | "null" | "none") { Value::Null } else { Value::String(raw.to_owned()) })
        }
        "rollout.installSeed" => Err(Fail::new(EXIT_USAGE, "rollout.installSeed is read-only")),
        _ => bool_word(raw).map(Value::Bool).ok_or_else(|| Fail::new(EXIT_USAGE, format!("{key} takes on or off"))),
    }
}

/// Parse the command words and options.
pub fn parse(a: &Args) -> Result<Cmd, Fail> {
    let w: Vec<&str> = a.words.iter().map(String::as_str).collect();
    let cmd = match w.as_slice() {
        ["status"] => Cmd::Status,
        ["health"] => Cmd::Health,
        ["plugins" | "plugin"] | ["plugins" | "plugin", "list"] => Cmd::PluginsList,
        ["plugins" | "plugin", "enable", id] => Cmd::Toggle(n::PLUGIN_ENABLE, plugin_id(id)?),
        ["plugins" | "plugin", "disable", id] => Cmd::Toggle(n::PLUGIN_DISABLE, plugin_id(id)?),
        ["plugins" | "plugin", "uninstall", id] => {
            a.only(&["purge"])?;
            Cmd::Uninstall(plugin_id(id)?, a.flag("purge"))
        }
        ["plugins" | "plugin", "rollback", id] => {
            a.only(CONSENT_OPTS)?;
            Cmd::Rollback(plugin_id(id)?)
        }
        ["plugins" | "plugin", "logs", id] => {
            a.only(&["lines"])?;
            let lines = match a.opt("lines") {
                Some(l) => Some(
                    l.parse::<u32>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| Fail::new(EXIT_USAGE, "--lines takes a positive number"))?,
                ),
                None => None,
            };
            Cmd::Logs(plugin_id(id)?, lines)
        }
        ["install", rest @ ..] => {
            a.only(&["file", "version", "accept-permissions", "accept-sha256", "accept-consent", "keep-data"])?;
            match (a.opt("file"), rest) {
                (Some(f), []) => {
                    if a.opt("version").is_some() {
                        return Err(Fail::new(EXIT_USAGE, "--version is for catalog installs"));
                    }
                    let path =
                        std::fs::canonicalize(f).map_err(|e| Fail::new(EXIT_USAGE, format!("{}: {e}", esc(f))))?;
                    if !path.is_file() {
                        return Err(Fail::new(EXIT_USAGE, format!("{} is not a file", esc(&path.to_string_lossy()))));
                    }
                    let p = path.to_str().ok_or_else(|| Fail::new(EXIT_USAGE, "the package path is not UTF-8"))?;
                    Cmd::Install(json!({"source": "file", "path": p}))
                }
                (None, [id]) => {
                    let mut p = json!({"source": "catalog", "id": plugin_id(id)?});
                    if let Some(v) = a.opt("version") {
                        p["version"] = v.into();
                    }
                    bathys_proto::api::normalize_params(n::INSTALL_START, &p).map_err(|_| {
                        Fail::new(EXIT_USAGE, format!("`{}` is not a version", esc(a.opt("version").unwrap_or(""))))
                    })?;
                    Cmd::Install(p)
                }
                _ => {
                    return Err(Fail::new(
                        EXIT_USAGE,
                        "usage: bathys install --file <plugin.bpk> | bathys install <id> [--version V]",
                    ))
                }
            }
        }
        ["update", "check"] => Cmd::UpdateCheck,
        ["update", "apply", id] => {
            a.only(CONSENT_OPTS)?;
            Cmd::UpdateApply(plugin_id(id)?)
        }
        ["store", "search", q @ ..] if !q.is_empty() => {
            a.only(&["category"])?;
            Cmd::StoreSearch(q.join(" "), a.opt("category").map(str::to_owned))
        }
        ["store"] | ["store", "list"] => {
            a.only(&["refresh"])?;
            Cmd::StoreList(a.flag("refresh"))
        }
        ["settings"] | ["settings", "get"] => Cmd::SettingsGet(None),
        ["settings", "get", key] => {
            if !HostSettings::KEYS.contains(key) {
                return Err(Fail::new(
                    EXIT_USAGE,
                    format!("unknown setting `{}`; settings: {}", esc(key), HostSettings::KEYS.join(", ")),
                ));
            }
            Cmd::SettingsGet(Some((*key).to_owned()))
        }
        ["settings", "set", key, raw] => Cmd::SettingsSet((*key).to_owned(), setting_value(key, raw)?),
        ["overlay", "toggle"] => Cmd::Overlay(n::OVERLAY_TOGGLE),
        ["overlay", "show"] => Cmd::Overlay(n::OVERLAY_SHOW),
        ["overlay", "hide"] => Cmd::Overlay(n::OVERLAY_HIDE),
        ["remote", "pair"] => Cmd::RemotePair,
        ["remote", "devices"] => Cmd::RemoteDevices,
        ["remote", "revoke", id] => Cmd::RemoteRevoke((*id).to_owned()),
        ["safe-mode", v] => {
            Cmd::SafeMode(bool_word(v).ok_or_else(|| Fail::new(EXIT_USAGE, "usage: bathys safe-mode on|off"))?)
        }
        ["steam", "restart"] => Cmd::SteamRestart,
        ["plugins" | "plugin", "settings", id] => Cmd::PluginSettingsGet(plugin_id(id)?, None),
        ["plugins" | "plugin", "settings", id, key] => Cmd::PluginSettingsGet(plugin_id(id)?, Some((*key).to_owned())),
        ["plugins" | "plugin", "settings", id, key, raw] => {
            Cmd::PluginSettingsSet(plugin_id(id)?, (*key).to_owned(), (*raw).to_owned())
        }
        ["consent"] | ["consent", "list"] => Cmd::ConsentList,
        ["consent", "answer", cid] => {
            a.only(CONSENT_OPTS)?;
            Cmd::ConsentAnswer(consent_id(cid)?)
        }
        ["consent", "decline", cid] => Cmd::ConsentDecline(consent_id(cid)?),
        _ => {
            return Err(Fail::new(
                EXIT_USAGE,
                format!("unknown or incomplete command `{}`; see `bathys --help`", esc(&a.words.join(" "))),
            ))
        }
    };
    if !matches!(
        cmd,
        Cmd::Install(_)
            | Cmd::UpdateApply(_)
            | Cmd::Rollback(_)
            | Cmd::ConsentAnswer(_)
            | Cmd::Uninstall(..)
            | Cmd::Logs(..)
            | Cmd::StoreSearch(..)
            | Cmd::StoreList(_)
    ) {
        a.only(&[])?;
    }
    Ok(cmd)
}

/// Resolve the paths (§2).
pub fn paths() -> Result<Paths, Fail> {
    Paths::from_env().map_err(|e| Fail::new(EXIT_FAILED, format!("cannot find Bathysphere's folders: {e}")))
}

/// A single-threaded runtime for one command.
pub fn runtime() -> Result<tokio::runtime::Runtime, Fail> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Fail::new(EXIT_FAILED, format!("tokio: {e}")))
}

fn typed<T: DeserializeOwned>(op: &str, v: Value) -> Result<T, Fail> {
    serde_json::from_value(v)
        .map_err(|e| Fail::new(EXIT_FAILED, format!("hostd sent an unexpected `{op}` result: {}", esc(&e.to_string()))))
}

fn ms_utc(ms: u64) -> String {
    bathys_doctor::utc(UNIX_EPOCH + Duration::from_millis(ms)).0
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Where prompts go: stderr with `--json` (stdout carries the JSON), else stdout.
pub fn prompt_fd(a: &Args) -> i32 {
    if a.json {
        2
    } else {
        1
    }
}

/// A writer for prompts.
pub fn prompt_out(a: &Args) -> Box<dyn std::io::Write> {
    if a.json {
        Box::new(std::io::stderr())
    } else {
        Box::new(std::io::stdout())
    }
}

fn policy(a: &Args) -> Policy {
    Policy {
        yes: a.yes,
        accept_permissions: a.list("accept-permissions"),
        accept_sha256: a.opt("accept-sha256").map(str::to_owned),
        accept_consent: a.opt("accept-consent").map(str::to_owned),
        keep_data: a.flag("keep-data"),
    }
}

/// Render a JSON value as indented `key: value` lines (strings escaped).
pub fn tree(v: &Value, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                match v {
                    Value::Object(o) if !o.is_empty() => {
                        out.push_str(&format!("{pad}{}:\n", esc(k)));
                        tree(v, indent + 2, out);
                    }
                    Value::Array(a) if a.iter().any(|x| x.is_object() || x.is_array()) => {
                        out.push_str(&format!("{pad}{}:\n", esc(k)));
                        tree(v, indent + 2, out);
                    }
                    _ => out.push_str(&format!("{pad}{}: {}\n", esc(k), scalar(v))),
                }
            }
        }
        Value::Array(a) => {
            for x in a {
                if x.is_object() {
                    let mut sub = String::new();
                    tree(x, indent + 2, &mut sub);
                    out.push_str(&format!("{pad}-{}\n", sub.get(indent + 1..).unwrap_or("").trim_end_matches('\n')));
                } else {
                    out.push_str(&format!("{pad}- {}\n", scalar(x)));
                }
            }
        }
        other => out.push_str(&format!("{pad}{}\n", scalar(other))),
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::Array(a) if a.is_empty() => "-".into(),
        Value::Array(a) => a.iter().map(scalar).collect::<Vec<_>>().join(", "),
        Value::Object(o) if o.is_empty() => "-".into(),
        Value::Bool(true) => "yes".into(),
        Value::Bool(false) => "no".into(),
        other => s(other),
    }
}

fn table(rows: &[Vec<String>]) -> String {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> =
        (0..cols).map(|c| rows.iter().filter_map(|r| r.get(c)).map(|s| s.chars().count()).max().unwrap_or(0)).collect();
    let mut t = String::new();
    for r in rows {
        let mut line = String::new();
        for (i, cell) in r.iter().enumerate() {
            if i + 1 == r.len() {
                line.push_str(cell);
            } else {
                line.push_str(&format!("{cell:<w$}  ", w = widths[i]));
            }
        }
        t.push_str(line.trim_end());
        t.push('\n');
    }
    t
}

fn ok(text: impl Into<String>, json: Value) -> Result<Done, Fail> {
    Ok(Done { text: text.into(), json })
}

/// Extra wait after hostd's input delay, for clock granularity.
const ANSWER_MARGIN: Duration = Duration::from_millis(100);

/// Send `consent.answer` with `accept: true`. hostd refuses an accept that arrives within its
/// input delay of the request (§4: the prompt ignores input for its first second; `EBUSY`, and
/// the request stays pending). The request reached us after hostd made it, so the answer waits
/// until that much time has passed since `received`, and is sent once more if hostd still says
/// `EBUSY`.
async fn accept_consent(c: &mut Client, p: Value, received: tokio::time::Instant) -> Result<Value, CallError> {
    tokio::time::sleep_until(received + consent::INPUT_DELAY + ANSWER_MARGIN).await;
    match c.call(n::CONSENT_ANSWER, p.clone()).await {
        Err(CallError::Op { code, .. }) if code == "EBUSY" => {
            tokio::time::sleep(consent::INPUT_DELAY).await;
            c.call(n::CONSENT_ANSWER, p).await
        }
        other => other,
    }
}

/// Answer a consent request on the terminal or from `--yes` with its pins. `owned`: this
/// command's op created the request (install, update, rollback), so any refusal declines it;
/// otherwise (`consent answer`) only "Don't allow" declines it, and a refused command line leaves
/// it pending.
async fn consent_flow(c: &mut Client, a: &Args, r: ConsentRequest, what: &str, owned: bool) -> Result<Done, Fail> {
    let received = tokio::time::Instant::now();
    let pol = policy(a);
    let mut out = prompt_out(a);
    let decision = if !a.yes && consent::interactive(prompt_fd(a)) {
        consent::ask(&r, &mut out)
    } else {
        let _ = out.write_all(consent::render(&r).as_bytes());
        let _ = out.flush();
        consent::decide_unattended(&r, &pol)
    };
    let mut request = serde_json::to_value(&r).unwrap_or(Value::Null);
    request["digest"] = consent::digest(&r).into();
    match decision {
        Decision::Accept { keep_data } => {
            let mut p = json!({"consentId": r.consent_id, "accept": true});
            if let Some(k) = keep_data {
                p["keepData"] = k.into();
            }
            accept_consent(c, p, received).await?;
            let text = format!(
                "Allowed. hostd is {what} {} {}; see `bathys plugins`.\n",
                esc(&r.plugin.name),
                esc(&r.plugin.version)
            );
            ok(text, json!({"consent": request, "accepted": true, "keepData": keep_data}))
        }
        Decision::Refuse(why) if !owned => {
            let mut f = Fail::new(
                EXIT_REFUSED,
                format!("not answered: {why}. The request stays pending (`bathys consent list`)."),
            );
            f.json = Some(json!({"consent": request, "accepted": null}));
            Err(f)
        }
        Decision::Refuse(why) | Decision::Decline(why) => {
            let answered = c.call(n::CONSENT_ANSWER, json!({"consentId": r.consent_id, "accept": false})).await;
            let mut f = Fail::new(EXIT_REFUSED, format!("not allowed: {why}"));
            if let Err(e) = answered {
                f.message.push_str(&format!(" (and hostd did not take the refusal: {e})"));
            }
            f.json = Some(json!({"consent": request, "accepted": false}));
            Err(f)
        }
    }
}

async fn maybe_consent(c: &mut Client, a: &Args, op: &str, id: &str, what: &str) -> Result<Done, Fail> {
    let v = c.call(op, json!({"id": id})).await?;
    let m: MaybeConsent = typed(op, v.clone())?;
    match m.consent {
        Some(r) => consent_flow(c, a, *r, what, true).await,
        None => ok(format!("hostd is {what} {}; no new consent was needed.\n", esc(id)), v),
    }
}

/// The L2 debug-port notice (§4 Consent, Shim bullet). True to go on.
fn l2_notice(a: &Args, health: Option<&Health>) -> bool {
    let mut t = String::from(
        "Turning on L2 lets Bathysphere talk to Steam through Steam's debug port (CEF remote debugging, 127.0.0.1:8080).\n\
         - Bathysphere creates Steam's debug flag file if it is missing; it takes effect the next time Steam starts.\n\
         - Bathysphere restarts Steam only when you ask, and never while a game runs without asking first.\n\
         - While the port is open, programs running as your user can control Steam through it.\n",
    );
    if let Some(h) = health {
        if h.cdp.origin_check == Some(false) {
            t.push_str("WARNING: web pages you open could control Steam while this is on.\n");
        }
        if h.cdp.bind == CdpBind::Any {
            t.push_str("WARNING: Steam's debug port listens on a non-loopback address: other devices on your network could control Steam.\n");
        }
    }
    let mut out = prompt_out(a);
    let _ = out.write_all(t.as_bytes());
    if a.yes {
        let _ = out.flush();
        return true;
    }
    if !consent::interactive(prompt_fd(a)) {
        let _ = writeln!(out, "No terminal to confirm on; pass --yes to turn L2 on.");
        return false;
    }
    let _ = write!(out, "Type \"on\" and press Enter to turn L2 on, or just press Enter to cancel: ");
    let _ = out.flush();
    // SAFETY: drops queued terminal input on stdin.
    unsafe {
        libc::tcflush(0, libc::TCIFLUSH);
    }
    let mut l = String::new();
    let _ = std::io::stdin().read_line(&mut l);
    l.trim() == "on"
}

async fn status(c: &mut Client, paths: &Paths) -> Result<Done, Fail> {
    let hello = c.hello.clone();
    let health = c.call(n::HEALTH, json!({})).await.ok();
    let plugins = c.call(n::PLUGINS_LIST, json!({})).await.ok();
    let pending = c.call(n::CONSENT_PENDING, json!({})).await.ok();
    let mut t = format!("hostd:       running (version {}, API {})\n", s(&hello["hostVersion"]), s(&hello["api"]));
    t.push_str(&format!(
        "connection:  {}\n",
        if c.trusted() { "trusted" } else { "NOT trusted (hostd did not accept this connection as yours)" }
    ));
    if let Some(h) = &health {
        t.push_str(&format!("safe mode:   {}\n", scalar(&h["safeMode"])));
        let layers: Vec<String> = ["l0", "l1", "l2", "l3"]
            .iter()
            .map(|l| {
                let st = &h["layers"][l];
                match st.get("reason") {
                    Some(r) => format!("{} {} ({})", l.to_uppercase(), s(&st["state"]), s(r)),
                    None => format!("{} {}", l.to_uppercase(), s(&st["state"])),
                }
            })
            .collect();
        t.push_str(&format!("layers:      {}\n", layers.join(", ")));
    }
    if let Some(Value::Array(p)) = &plugins {
        let enabled = p.iter().filter(|e| e["enabled"] == true).count();
        t.push_str(&format!("plugins:     {} installed, {enabled} enabled\n", p.len()));
    }
    if let Some(Value::Array(p)) = &pending {
        if !p.is_empty() {
            t.push_str(&format!(
                "consent:     {} waiting (`bathys consent list`; answer here, in Home or in the overlay)\n",
                p.len()
            ));
        }
    }
    t.push_str(&format!("socket:      {}\n", paths.socket_path().display()));
    ok(
        t,
        json!({"running": true, "hello": hello, "safeMode": health.as_ref().map(|h| h["safeMode"].clone()),
               "layers": health.as_ref().map(|h| h["layers"].clone()), "plugins": plugins.as_ref().and_then(Value::as_array).map(Vec::len),
               "pendingConsent": pending.as_ref().and_then(Value::as_array).map(Vec::len), "socket": paths.socket_path()}),
    )
}

async fn exec(c: &mut Client, a: &Args, cmd: Cmd, paths: &Paths) -> Result<Done, Fail> {
    let empty = json!({});
    match cmd {
        Cmd::Status => status(c, paths).await,
        Cmd::Health => {
            let v = c.call(n::HEALTH, empty).await?;
            let _: Health = typed(n::HEALTH, v.clone())?;
            let mut t = String::new();
            tree(&v, 0, &mut t);
            ok(t, v)
        }
        Cmd::PluginsList => {
            let v = c.call(n::PLUGINS_LIST, empty).await?;
            let list: Vec<PluginEntry> = typed(n::PLUGINS_LIST, v.clone())?;
            if list.is_empty() {
                return ok("No plugins installed.\n", v);
            }
            let mut rows = vec![vec![
                "ID".into(),
                "VERSION".into(),
                "ENABLED".into(),
                "STATE".into(),
                "SOURCE".into(),
                "NAME".into(),
            ]];
            for p in &list {
                let mut state =
                    serde_json::to_value(p.state).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
                if p.shim_calls_suspended {
                    // The crash breaker (§4); `plugins enable` lifts it.
                    state.push_str(", Steam functions suspended");
                }
                let src =
                    serde_json::to_value(p.source).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
                rows.push(vec![
                    esc(p.id.as_str()),
                    esc_cut(&p.version, 24),
                    if p.enabled { "yes" } else { "no" }.into(),
                    state,
                    src,
                    format!("{} ({})", esc_cut(&p.name, 48), p.robustness.label()),
                ]);
            }
            ok(table(&rows), v)
        }
        Cmd::Toggle(op, id) => {
            let v = c.call(op, json!({"id": id})).await?;
            let word = if op == n::PLUGIN_ENABLE { "Enabled" } else { "Disabled" };
            ok(format!("{word} {}.\n", esc(&id)), v)
        }
        Cmd::Uninstall(id, purge) => {
            let mut p = json!({"id": id});
            if purge {
                p["purge"] = true.into();
            }
            let v = c.call(n::PLUGIN_UNINSTALL, p).await?;
            ok(
                format!(
                    "Uninstalled {}{}.\n",
                    esc(&id),
                    if purge { " and deleted its data" } else { " (its data is kept; --purge deletes it)" }
                ),
                v,
            )
        }
        Cmd::Rollback(id) => maybe_consent(c, a, n::PLUGIN_ROLLBACK, &id, "rolling back").await,
        Cmd::UpdateApply(id) => maybe_consent(c, a, n::UPDATE_APPLY, &id, "updating").await,
        Cmd::Logs(id, lines) => {
            let mut p = json!({"id": id});
            if let Some(l) = lines {
                p["lines"] = l.into();
            }
            let v = c.call(n::PLUGIN_LOGS, p).await?;
            let mut t = String::new();
            for e in v.as_array().into_iter().flatten() {
                t.push_str(&format!(
                    "{} {:<5} {}\n",
                    e["ts"].as_u64().map(ms_utc).unwrap_or_else(|| "?".into()),
                    s(&e["level"]),
                    s(&e["msg"])
                ));
            }
            if t.is_empty() {
                t = format!("No log lines for {}.\n", esc(&id));
            }
            ok(t, v)
        }
        Cmd::Install(p) => {
            let local = p["source"] == "file";
            let v = match c.call(n::INSTALL_START, p).await {
                Ok(v) => v,
                Err(CallError::Op { code, message }) if local && code == "EPERM" => {
                    return Err(Fail::new(
                        EXIT_FAILED,
                        format!(
                            "{code}: {} (local packages need developer mode: `bathys settings set developerMode on`)",
                            esc(&message)
                        ),
                    ))
                }
                Err(e) => return Err(e.into()),
            };
            let r: ConsentRequest = typed(n::INSTALL_START, v)?;
            consent_flow(c, a, r, "installing", true).await
        }
        Cmd::UpdateCheck => {
            let v = c.call(n::UPDATE_CHECK, empty).await?;
            let list: Vec<UpdateInfo> = typed(n::UPDATE_CHECK, v.clone())?;
            if list.is_empty() {
                return ok("Everything is up to date.\n", v);
            }
            let mut t = String::new();
            for u in &list {
                t.push_str(&format!(
                    "{}  {} -> {}{}\n",
                    esc(u.id.as_str()),
                    esc(&u.from),
                    esc(&u.to),
                    if u.needs_consent { "  (asks for new consent)" } else { "" }
                ));
            }
            t.push_str("Apply one with `bathys update apply <id>`.\n");
            ok(t, v)
        }
        Cmd::StoreSearch(q, category) => {
            let mut p = json!({"q": q});
            if let Some(cat) = category {
                p["category"] = cat.into();
            }
            let v = c.call(n::STORE_SEARCH, p).await?;
            let list: Vec<CatalogEntry> = typed(n::STORE_SEARCH, v.clone())?;
            ok(catalog_text(&list), v)
        }
        Cmd::StoreList(refresh) => {
            let p = if refresh { json!({"refresh": true}) } else { json!({}) };
            let v = c.call(n::STORE_CATALOG, p).await?;
            let list: Vec<CatalogEntry> = typed(n::STORE_CATALOG, v["plugins"].clone())?;
            let mut t = catalog_text(&list);
            t.push_str(&format!(
                "Catalog fetched: {}\n",
                v["fetchedAt"].as_u64().map(ms_utc).unwrap_or_else(|| "never".into())
            ));
            ok(t, v)
        }
        Cmd::SettingsGet(key) => {
            let v = c.call(n::SETTINGS_GET, empty).await?;
            match key {
                Some(k) => {
                    let val = v.get(&k).cloned().unwrap_or(Value::Null);
                    ok(format!("{}\n", scalar_setting(&val)), json!({ k: val }))
                }
                None => {
                    let mut t = String::new();
                    for (k, val) in v.as_object().into_iter().flatten() {
                        t.push_str(&format!("{:<16} {}\n", esc(k), scalar_setting(val)));
                    }
                    ok(t, v)
                }
            }
        }
        Cmd::SettingsSet(key, value) => {
            if key == "layers.l2" && value == true {
                let current = c.call(n::SETTINGS_GET, json!({})).await?;
                if current["layers.l2"] != true {
                    let health =
                        c.call(n::HEALTH, json!({})).await.ok().and_then(|v| serde_json::from_value::<Health>(v).ok());
                    if !l2_notice(a, health.as_ref()) {
                        return Err(Fail::new(EXIT_REFUSED, "L2 stays off"));
                    }
                }
            }
            let v = c.call(n::SETTINGS_SET, json!({"key": key, "value": value})).await?;
            ok(format!("{} = {}\n", esc(&key), scalar_setting(&value)), v)
        }
        Cmd::Overlay(op) => {
            let v = c.call(op, empty).await?;
            let word = match op {
                n::OVERLAY_SHOW => "Asked hostd to show the overlay.",
                n::OVERLAY_HIDE => "Asked hostd to hide the overlay.",
                _ => "Asked hostd to toggle the overlay.",
            };
            ok(format!("{word}\n"), v)
        }
        Cmd::RemotePair => {
            let v = c.call(n::REMOTE_PAIR_START, empty).await?;
            let r: bathys_proto::api::RemotePairStart = typed(n::REMOTE_PAIR_START, v.clone())?;
            let secs = r.expires_at.saturating_sub(now_ms()) / 1000;
            let t = format!(
                "Pairing code: {}\nValid for {secs} s (until {}).\nCertificate fingerprint (check it on the phone):\n  {}\n",
                esc(r.code.as_str()),
                ms_utc(r.expires_at),
                esc(&r.fingerprint)
            );
            ok(t, v)
        }
        Cmd::RemoteDevices => {
            let v = c.call(n::REMOTE_DEVICES, empty).await?;
            let list: Vec<bathys_proto::api::RemoteDevice> = typed(n::REMOTE_DEVICES, v.clone())?;
            if list.is_empty() {
                return ok("No paired devices.\n", v);
            }
            let mut rows = vec![vec!["DEVICE".into(), "PAIRED".into(), "LAST SEEN".into(), "NAME".into()]];
            for d in &list {
                rows.push(vec![
                    esc(&d.device_id),
                    ms_utc(d.paired_at),
                    d.last_seen.map(ms_utc).unwrap_or_else(|| "-".into()),
                    esc_cut(&d.name, 64),
                ]);
            }
            ok(table(&rows), v)
        }
        Cmd::RemoteRevoke(id) => {
            let v = c.call(n::REMOTE_REVOKE, json!({"deviceId": id})).await?;
            ok(format!("Revoked {}.\n", esc(&id)), v)
        }
        Cmd::SafeMode(on) => {
            let v = c.call(n::SAFEMODE_SET, json!({"on": on})).await?;
            ok(format!("Safe mode {}; hostd restarts.\n", if on { "on" } else { "off" }), v)
        }
        Cmd::SteamRestart => steam_restart(c).await,
        Cmd::PluginSettingsGet(id, key) => plugin_settings_get(c, &id, key.as_deref()).await,
        Cmd::PluginSettingsSet(id, key, raw) => plugin_settings_set(c, &id, &key, &raw).await,
        Cmd::ConsentList => {
            let v = c.call(n::CONSENT_PENDING, empty).await?;
            let list: Vec<ConsentRequest> = typed(n::CONSENT_PENDING, v)?;
            let json_list: Vec<Value> = list
                .iter()
                .map(|r| {
                    let mut j = serde_json::to_value(r).unwrap_or(Value::Null);
                    j["digest"] = consent::digest(r).into();
                    j
                })
                .collect();
            if list.is_empty() {
                return ok("No consent request is waiting.\n", Value::Array(json_list));
            }
            let mut t = String::new();
            for r in &list {
                let kind = match &r.update {
                    Some(u) => format!("update from {}", esc(&u.from)),
                    None => "install".into(),
                };
                let src = if r.source == bathys_proto::api::PackageSource::File { "local package" } else { "catalog" };
                t.push_str(&format!(
                    "{}  {} {} ({}, {kind})\n    plugin {}  digest {}\n",
                    esc(&r.consent_id),
                    esc_cut(&r.plugin.name, 48),
                    esc_cut(&r.plugin.version, 24),
                    src,
                    esc(r.plugin.id.as_str()),
                    consent::digest(r)
                ));
            }
            t.push_str(
                "Answer one with `bathys consent answer <id>` (or decline it with `bathys consent decline <id>`).\n",
            );
            ok(t, Value::Array(json_list))
        }
        Cmd::ConsentAnswer(cid) => {
            let v = c.call(n::CONSENT_PENDING, empty).await?;
            let list: Vec<ConsentRequest> = typed(n::CONSENT_PENDING, v)?;
            let r = list.into_iter().find(|r| r.consent_id == cid).ok_or_else(|| {
                Fail::new(
                    EXIT_FAILED,
                    format!("no consent request {} is waiting (see `bathys consent list`)", esc(&cid)),
                )
            })?;
            let what = if r.update.is_some() { "updating" } else { "installing" };
            consent_flow(c, a, r, what, false).await
        }
        Cmd::ConsentDecline(cid) => {
            let v = c.call(n::CONSENT_ANSWER, json!({"consentId": cid, "accept": false})).await?;
            ok(format!("Declined {}.\n", esc(&cid)), v)
        }
    }
}

/// `steam restart`: hostd applies the restart rule (§4) and refuses with `EBUSY` naming the
/// condition that failed (a game running, Steam up for less than 90 s, a short session).
async fn steam_restart(c: &mut Client) -> Result<Done, Fail> {
    match c.call(n::STEAM_RESTART, json!({})).await {
        Ok(v) => ok("Steam is restarting.\n", v),
        Err(CallError::Op { code, message }) if code == "EBUSY" => Err(Fail {
            code: EXIT_REFUSED,
            message: format!("Steam was not restarted: {}", esc(&message)),
            json: Some(json!({"code": code, "hostdMessage": message})),
        }),
        Err(e) => Err(e.into()),
    }
}

/// The setting definitions of an installed plugin (`plugins.list` `settings`).
async fn setting_defs(c: &mut Client, id: &str) -> Result<Vec<SettingDef>, Fail> {
    let v = c.call(n::PLUGINS_LIST, json!({})).await?;
    let list: Vec<PluginEntry> = typed(n::PLUGINS_LIST, v)?;
    let p = list
        .into_iter()
        .find(|p| p.id.as_str() == id)
        .ok_or_else(|| Fail::new(EXIT_FAILED, format!("{} is not installed", esc(id))))?;
    Ok(p.settings)
}

async fn plugin_settings_get(c: &mut Client, id: &str, key: Option<&str>) -> Result<Done, Fail> {
    let defs = setting_defs(c, id).await?;
    let v = c.call(n::PLUGIN_SETTINGS_GET, json!({"id": id})).await?;
    let values = v.as_object().cloned().unwrap_or_default();
    let value_of =
        |k: &str| values.get(k).cloned().or_else(|| defs.iter().find(|d| d.key() == k).map(SettingDef::default_value));
    if let Some(k) = key {
        let val =
            value_of(k).ok_or_else(|| Fail::new(EXIT_USAGE, format!("{} has no setting `{}`", esc(id), esc(k))))?;
        return ok(format!("{}\n", scalar_setting(&val)), json!({ k: val }));
    }
    let mut keys: Vec<String> = defs.iter().map(|d| d.key().to_owned()).collect();
    keys.extend(values.keys().filter(|k| !defs.iter().any(|d| d.key() == k.as_str())).cloned());
    if keys.is_empty() {
        return ok(format!("{} has no settings.\n", esc(id)), Value::Object(values));
    }
    let mut rows = vec![vec!["KEY".into(), "VALUE".into(), "TYPE".into(), "LABEL".into()]];
    let mut all = serde_json::Map::new();
    for k in keys {
        let d = defs.iter().find(|d| d.key() == k);
        let val = value_of(&k).unwrap_or(Value::Null);
        rows.push(vec![
            esc(&k),
            esc_cut(&scalar_setting(&val), 48),
            d.map(|d| d.type_name().to_owned()).unwrap_or_else(|| "-".into()),
            d.map(|d| esc_cut(d.label(), 48)).unwrap_or_default(),
        ]);
        all.insert(k, val);
    }
    ok(table(&rows), Value::Object(all))
}

/// The JSON value for a plugin setting typed on the command line: by the definition's type
/// (toggle on/off, slider a number, select and text the text itself), checked by the same rule
/// hostd applies (`SettingDef::check_value`).
pub fn plugin_setting_value(def: &SettingDef, raw: &str) -> Result<Value, Fail> {
    let v = match def {
        SettingDef::Toggle { .. } => Value::Bool(
            bool_word(raw).ok_or_else(|| Fail::new(EXIT_USAGE, format!("{} takes on or off", esc(def.key()))))?,
        ),
        SettingDef::Slider { .. } => {
            let n: f64 =
                raw.trim().parse().map_err(|_| Fail::new(EXIT_USAGE, format!("{} takes a number", esc(def.key()))))?;
            serde_json::Number::from_f64(n)
                .map(Value::Number)
                .ok_or_else(|| Fail::new(EXIT_USAGE, format!("{} takes a number", esc(def.key()))))?
        }
        SettingDef::Select { .. } | SettingDef::Text { .. } => Value::String(raw.to_owned()),
    };
    def.check_value(&v).map_err(|e| Fail::new(EXIT_USAGE, esc(&e.to_string())))
}

async fn plugin_settings_set(c: &mut Client, id: &str, key: &str, raw: &str) -> Result<Done, Fail> {
    let defs = setting_defs(c, id).await?;
    let def = defs.iter().find(|d| d.key() == key).ok_or_else(|| {
        let keys: Vec<&str> = defs.iter().map(SettingDef::key).collect();
        Fail::new(
            EXIT_USAGE,
            if keys.is_empty() {
                format!("{} has no settings", esc(id))
            } else {
                format!("{} has no setting `{}`; its settings: {}", esc(id), esc(key), esc(&keys.join(", ")))
            },
        )
    })?;
    let value = plugin_setting_value(def, raw)?;
    let v = c.call(n::PLUGIN_SETTINGS_SET, json!({"id": id, "key": key, "value": value})).await?;
    ok(format!("{} {} = {}\n", esc(id), esc(key), scalar_setting(&value)), v)
}

fn esc_cut(s: &str, n: usize) -> String {
    crate::text::esc_cut(s, n)
}

fn scalar_setting(v: &Value) -> String {
    match v {
        Value::Bool(true) => "on".into(),
        Value::Bool(false) => "off".into(),
        Value::Null => "(not set)".into(),
        other => s(other),
    }
}

fn catalog_text(list: &[CatalogEntry]) -> String {
    if list.is_empty() {
        return "Nothing found.\n".into();
    }
    let mut t = String::new();
    for e in list {
        let newest = e.versions.first();
        t.push_str(&format!(
            "{}  {}{}\n    {}\n",
            esc(e.id.as_str()),
            esc_cut(&e.name, 48),
            newest.map(|v| format!("  {} ({})", v.version, v.robustness.label())).unwrap_or_default(),
            esc_cut(&e.description, 160)
        ));
    }
    t
}

/// Safe mode while hostd is down: write or remove `state/safe-mode` so the next start obeys.
fn safe_mode_offline(paths: &Paths, on: bool) -> Result<Done, Fail> {
    let f = paths.safe_mode_file();
    let r = if on {
        std::fs::create_dir_all(&paths.state_dir).and_then(|_| {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&f)
                .map(|_| ())
        })
    } else {
        match std::fs::remove_file(&f) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    };
    r.map_err(|e| Fail::new(EXIT_FAILED, format!("{}: {e}", f.display())))?;
    ok(
        format!("hostd is not running; safe mode {} at its next start.\n", if on { "is on" } else { "is off" }),
        json!({"running": false, "safeMode": on, "file": f}),
    )
}

/// The "hostd is not running" message, with the command that starts its unit (§2).
pub fn not_running(why: &str) -> String {
    format!(
        "hostd is not running ({why}); start it with `systemctl --user start {}`",
        bathys_proto::paths::SYSTEMD_UNIT
    )
}

/// Run a hostd command.
pub fn hostd(a: &Args) -> Result<Done, Fail> {
    let cmd = parse(a)?;
    let paths = paths()?;
    let rt = runtime()?;
    rt.block_on(async {
        let mut c = match Client::connect(&paths.socket_path()).await {
            Ok(c) => c,
            Err(CallError::Unreachable(m)) => {
                return match cmd {
                    Cmd::SafeMode(on) => safe_mode_offline(&paths, on),
                    Cmd::Status => Err(Fail {
                        code: EXIT_UNREACHABLE,
                        message: not_running(&m),
                        json: Some(json!({"running": false, "socket": paths.socket_path()})),
                    }),
                    _ => Err(Fail::new(EXIT_UNREACHABLE, not_running(&m))),
                };
            }
            Err(e) => return Err(e.into()),
        };
        if !c.trusted() && cmd != Cmd::Status {
            c.close().await;
            return Err(Fail::new(
                EXIT_REFUSED,
                "hostd does not trust this connection (it must come from your own user over its socket)",
            ));
        }
        let r = exec(&mut c, a, cmd, &paths).await;
        c.close().await;
        r
    })
}

/// Test hook, inert unless set (only the tests set it): look for Steam in this proc tree instead
/// of `/proc`, so a test's fake `steam` process is not visible to other programs.
pub const TEST_PROC_ROOT_ENV: &str = "BATHYS_TEST_PROC_ROOT";

/// The process scanner for Steam detection: `/proc` (this user's processes), or the tests' tree.
fn proc_scanner() -> bathys_steam::running::ProcScanner {
    match std::env::var_os(TEST_PROC_ROOT_ENV) {
        Some(root) if !root.is_empty() => bathys_steam::running::ProcScanner::new(PathBuf::from(root)),
        _ => bathys_steam::running::ProcScanner::system(),
    }
}

/// `bathys home add|remove`.
pub fn home(a: &Args) -> Result<Done, Fail> {
    let w: Vec<&str> = a.words.iter().map(String::as_str).collect();
    let adding = match w.as_slice() {
        ["home", "add" | "install"] => true,
        ["home", "remove" | "uninstall"] => false,
        _ => return Err(Fail::new(EXIT_USAGE, "usage: bathys home add | bathys home remove")),
    };
    a.only(&["account"])?;
    let account = match a.opt("account") {
        Some(v) => Some(
            v.parse::<u32>().map_err(|_| Fail::new(EXIT_USAGE, "--account takes the number of a userdata folder"))?,
        ),
        None => None,
    };
    let paths = paths()?;
    let home_dir = paths.home.clone().ok_or_else(|| Fail::new(EXIT_FAILED, "HOME is not set"))?;
    let hostd_running = runtime()?.block_on(async {
        match tokio::time::timeout(Duration::from_secs(3), Client::connect(&paths.socket_path())).await {
            Ok(Ok(c)) => {
                c.close().await;
                true
            }
            _ => false,
        }
    });
    let cx = home::HomeCtx {
        paths: &paths,
        home: home_dir,
        steam_running: proc_scanner().steam_running(),
        hostd_running,
        account,
    };
    if adding {
        home::add(&cx)
    } else {
        home::remove(&cx)
    }
}

/// `bathys version`.
pub fn version(a: &Args) -> Result<Done, Fail> {
    a.only(&[])?;
    let paths = paths().ok();
    let hostd = paths.as_ref().and_then(|p| {
        runtime().ok()?.block_on(async {
            let c = tokio::time::timeout(Duration::from_secs(3), Client::connect(&p.socket_path())).await.ok()?.ok()?;
            let h = c.hello.clone();
            c.close().await;
            Some(h)
        })
    });
    let mut t = format!("bathys {}\n", env!("CARGO_PKG_VERSION"));
    match &hostd {
        Some(h) => t.push_str(&format!("hostd {} (API {})\n", s(&h["hostVersion"]), s(&h["api"]))),
        None => t.push_str("hostd not running\n"),
    }
    ok(
        t,
        json!({"cli": env!("CARGO_PKG_VERSION"), "hostd": hostd.map(|h| h["hostVersion"].clone()), "api": bathys_proto::HOST_API_VERSION_STR}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &[&str]) -> Result<Cmd, Fail> {
        parse(&Args::parse(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap())
    }

    #[test]
    fn parses_commands() {
        assert_eq!(p(&["plugins"]).unwrap(), Cmd::PluginsList);
        assert_eq!(
            p(&["plugins", "enable", "com.example.a"]).unwrap(),
            Cmd::Toggle(n::PLUGIN_ENABLE, "com.example.a".into())
        );
        assert_eq!(
            p(&["plugins", "uninstall", "com.example.a", "--purge"]).unwrap(),
            Cmd::Uninstall("com.example.a".into(), true)
        );
        assert_eq!(
            p(&["plugins", "logs", "com.example.a", "--lines", "5"]).unwrap(),
            Cmd::Logs("com.example.a".into(), Some(5))
        );
        assert_eq!(
            p(&["install", "com.example.a", "--version", "1.2.3"]).unwrap(),
            Cmd::Install(json!({"source": "catalog", "id": "com.example.a", "version": "1.2.3"}))
        );
        assert_eq!(p(&["store", "search", "tdp", "presets"]).unwrap(), Cmd::StoreSearch("tdp presets".into(), None));
        assert_eq!(
            p(&["settings", "set", "layers.l2", "on"]).unwrap(),
            Cmd::SettingsSet("layers.l2".into(), Value::Bool(true))
        );
        assert_eq!(
            p(&["settings", "set", "catalogUrl", "null"]).unwrap(),
            Cmd::SettingsSet("catalogUrl".into(), Value::Null)
        );
        assert_eq!(p(&["safe-mode", "off"]).unwrap(), Cmd::SafeMode(false));
        for bad in [
            &["plugins", "enable", "Not An Id"][..],
            &["plugins", "enable", "com.example.a", "--purge"],
            &["install"],
            &["install", "a.b", "--file", "/nonexistent.bpk"],
            &["install", "com.example.a", "--version", "x"],
            &["settings", "set", "bogus", "1"],
            &["settings", "set", "autoUpdate", "maybe"],
            &["settings", "set", "rollout.installSeed", "x"],
            &["status", "--purge"],
            &["store", "search"],
            &["safe-mode", "maybe"],
            &["plugins", "logs", "com.example.a", "--lines", "0"],
        ] {
            assert_eq!(p(bad).map_err(|f| f.code).unwrap_err(), EXIT_USAGE, "{bad:?}");
        }
    }

    #[test]
    fn tree_and_table() {
        let mut t = String::new();
        tree(&json!({"a": {"b": true, "c": [1, 2]}, "d": [{"e": "x\u{1b}"}], "f": null}), 0, &mut t);
        assert_eq!(t, "a:\n  b: yes\n  c: 1, 2\nd:\n  - e: x\\u{1b}\nf: -\n");
        assert_eq!(table(&[vec!["A".into(), "BB".into()], vec!["ccc".into(), "d".into()]]), "A    BB\nccc  d\n");
    }
}
