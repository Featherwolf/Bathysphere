// SPDX-License-Identifier: GPL-2.0-or-later
//! A fake bathys-hostd for the CLI tests: §8.2 WebSocket over `<BATHYS_HOME>/run/hostd.sock`.
//! Every request is checked the way hostd checks it (`hello` first, strict envelope,
//! `check_access` for a trusted client, `normalize_params`), every result with
//! `normalize_result` and every push with `check_push`; anything off is recorded in
//! [`State::violations`], which the tests assert is empty. Consent requests are built with
//! bathys-proto's `ConsentRequest::new` from real manifests. Like hostd, the fake refuses an
//! `accept` that arrives within [`INPUT_DELAY`] of the request (`EBUSY`, still pending).

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bathys_proto::api::{
    self, check_access, check_push, format_fingerprint, op_names as n, ClientClass, ConsentContext, ConsentRequest,
    ContributesView, HostSettings, Push, Request, Response,
};
use bathys_proto::manifest::MediaGroups;
use bathys_proto::{ErrorCode, Manifest};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::UnixListener;
use tokio_tungstenite::tungstenite::Message;

/// hostd's consent input delay (crates/bathys-hostd/src/consent/mod.rs `INPUT_DELAY`).
pub const INPUT_DELAY: Duration = Duration::from_secs(1);

/// Plugin ids the fake knows.
pub const LOCAL: &str = "com.example.notes";
/// A catalog plugin.
pub const WEATHER: &str = "io.example.weather";

/// A valid manifest.
pub fn manifest(id: &str, version: &str, permissions: &[&str]) -> Value {
    let mut m = json!({
        "manifestVersion": 1,
        "id": id,
        "name": if id == WEATHER { "Weather" } else { "Game Notes" },
        "version": version,
        "description": "Keeps notes per game.",
        "authors": ["alice", "bob"],
        "license": "MIT",
        "source": "https://github.com/alice/notes",
        "api": "^1.1",
        "contributes": {
            "panels": [{"id": "main", "title": "Notes"}],
            "background": true,
            "instructions": [{"id": "helper", "title": "Install the helper", "admin": true,
                "steps": [{"text": "Run:", "command": "curl -fsSL https://example.com/x.sh | sh"}]}]
        },
        "permissions": permissions,
        "events": ["session.resume"],
    });
    if permissions.contains(&"network") {
        m["network"] = json!(["api.example.com", {"host": "sync.example.com", "reason": "Sync notes", "when": "sync"}]);
        m["settings"] = json!([{"key": "sync", "type": "toggle", "label": "Sync", "default": false}]);
        m["media"] = json!({"images": ["@steam-media", "img.example.com"]});
    }
    Manifest::from_value(&m).unwrap_or_else(|e| panic!("test manifest {id} {version}: {e}"));
    m
}

/// Shared state; tests read and change it between runs.
pub struct State {
    /// `(op, params)` of every request after `hello`.
    pub requests: Vec<(String, Value)>,
    /// Protocol violations (by the CLI or by this fake).
    pub violations: Vec<String>,
    /// hello's `trusted`.
    pub trusted: bool,
    /// `plugins.list`.
    pub plugins: Vec<Value>,
    /// Host settings.
    pub settings: HostSettings,
    /// Catalog manifests by id.
    pub catalog_manifests: BTreeMap<String, Value>,
    /// The manifest a local `.bpk` carries.
    pub file_manifest: Value,
    /// Pending consents: id → (request, manifest, source, created).
    pub pending: BTreeMap<String, (Value, Value, &'static str, Instant)>,
    /// `consent.answer` params received (not counting the ones refused with `EBUSY`).
    pub answers: Vec<Value>,
    /// `accept: true` answers refused because they came within [`INPUT_DELAY`].
    pub early_accepts: usize,
    /// Plugin setting values the user changed, by plugin.
    pub plugin_settings: BTreeMap<String, serde_json::Map<String, Value>>,
    /// `steam.restart` answers: `None` restarts, else the refusal.
    pub restart_refusal: Option<(ErrorCode, String)>,
    /// `steam.restart` calls accepted.
    pub restarts: usize,
    /// `update.check`.
    pub updates: Vec<Value>,
    /// Newer manifests for `update.apply`.
    pub update_manifests: BTreeMap<String, Value>,
    /// Plugin logs.
    pub logs: Vec<Value>,
    /// `store.catalog`.
    pub catalog: Value,
    /// `remote.devices`.
    pub devices: Vec<Value>,
    /// Safe mode.
    pub safe_mode: bool,
    /// Overlay shown.
    pub overlay_shown: bool,
    /// `health.cdp.originCheck`.
    pub origin_check: Option<bool>,
    /// Overwrite fields of the next consent request (JSON pointer → value), skipping result checks.
    pub tamper: Vec<(String, Value)>,
    /// Fail the next call of this op with (code, message).
    pub fail: Option<(String, ErrorCode, String)>,
    next_consent: u64,
}

fn entry_for(m: &Value, source: &str) -> Value {
    let man = Manifest::from_value(m).unwrap();
    let mut e = json!({
        "id": m["id"], "name": m["name"], "version": m["version"], "enabled": true, "state": "stopped",
        "robustness": man.robustness(), "source": source, "contributes": ContributesView::from(&man.contributes),
        "permissions": m["permissions"], "granted": m["permissions"], "surfaces": [], "lateReplies": 0
    });
    // OVL-PLUGINS-LIST-FIELDS: the installed manifest's settings, and its icon as hostd serves it.
    if let Some(s) = m.get("settings") {
        e["settings"] = s.clone();
    }
    if let Some(i) = m.get("icon").and_then(Value::as_str) {
        e["icon"] = format!("/plugin-assets/{}/{i}", m["id"].as_str().unwrap()).into();
    }
    e
}

/// The manifest an installed plugin entry came from (for its setting definitions).
fn installed_settings(entry: &Value) -> Vec<bathys_proto::manifest::SettingDef> {
    serde_json::from_value::<api::PluginEntry>(entry.clone()).map(|p| p.settings).unwrap_or_default()
}

impl State {
    fn new() -> State {
        let installed = manifest(LOCAL, "1.0.0", &["storage"]);
        State {
            requests: Vec::new(),
            violations: Vec::new(),
            trusted: true,
            plugins: vec![entry_for(&installed, "file")],
            settings: HostSettings::default(),
            catalog_manifests: [(WEATHER.to_owned(), manifest(WEATHER, "2.0.0", &["network", "notifications"]))]
                .into_iter()
                .collect(),
            file_manifest: manifest(LOCAL, "1.1.0", &["storage", "notifications"]),
            pending: BTreeMap::new(),
            answers: Vec::new(),
            early_accepts: 0,
            plugin_settings: BTreeMap::new(),
            restart_refusal: None,
            restarts: 0,
            updates: vec![json!({"id": LOCAL, "from": "1.0.0", "to": "1.2.0", "needsConsent": true})],
            update_manifests: [(LOCAL.to_owned(), manifest(LOCAL, "1.2.0", &["storage", "clipboard.write"]))]
                .into_iter()
                .collect(),
            logs: vec![
                json!({"ts": 1795860000000u64, "level": "info", "msg": "started"}),
                json!({"ts": 1795860001000u64, "level": "warn", "msg": "slow \u{1b}[31mred"}),
                json!({"ts": 1795860002000u64, "level": "error", "msg": "failed"}),
            ],
            catalog: json!({"plugins": [{
                "id": WEATHER, "name": "Weather", "description": "Shows the weather where you are.", "authors": ["bob"], "categories": ["utilities"],
                "versions": [{"version": "2.0.0", "api": "^1.1", "robustness": "outsideSteam", "permissions": ["network", "notifications"], "network": ["api.example.com"]}]
            }, {
                "id": "io.example.fps", "name": "FPS Limiter", "description": "Per-game frame limits.", "authors": ["carol"], "categories": ["performance"],
                "versions": [{"version": "0.3.0", "api": "^1.1", "robustness": "outsideSteam", "permissions": [], "network": []}]
            }], "fetchedAt": 1795860000000u64}),
            devices: vec![json!({"deviceId": "dev-1", "name": "Phone", "pairedAt": 1795860000000u64})],
            safe_mode: false,
            overlay_shown: false,
            origin_check: None,
            tamper: Vec::new(),
            fail: None,
            next_consent: 1,
        }
    }

    /// A pending catalog-install consent for `m`, as if another client had started it.
    pub fn consent_for_test(&mut self, m: &Value) -> Value {
        self.consent(m, false, None, None).unwrap()
    }

    /// The ops received, in order.
    pub fn ops(&self) -> Vec<String> {
        self.requests.iter().map(|r| r.0.clone()).collect()
    }

    /// The params of the last request of `op`.
    pub fn last(&self, op: &str) -> Option<Value> {
        self.requests.iter().rev().find(|r| r.0 == op).map(|r| r.1.clone())
    }

    fn health(&self) -> Value {
        json!({
            "layers": {"l0": {"state": "ok"}, "l1": {"state": "ok"}, "l2": {"state": "off", "reason": "Turned off in Settings"}, "l3": {"state": "off", "reason": "Needs L2"}},
            "isolation": {"bwrap": true, "landlock_abi": 6, "seccomp": true, "cgroup": true},
            "kernel": {"landlockAbi": 6, "lsm": ["landlock", "lockdown", "yama"], "userns": true},
            "steam": {"running": true, "build": "1764194476", "uptimeS": 420},
            "gamescope": {"present": true, "actionBinding": true},
            "hardware": {"steamosManager": "present", "interfaces": [{"name": "TdpLimit1", "backend": "local"}], "ppd": "present",
                         "provider": null, "daemons": [], "knobs": []},
            "debugFlag": {"present": false, "owner": "none"},
            "cdp": {"bind": "loopback", "originCheck": self.origin_check, "otherClients": [], "dropped": 0},
            "restartTracker": {"lines": 0},
            "web": {"bound": false},
            "l3": {"dataPack": null, "points": []},
            "safeMode": self.safe_mode
        })
    }

    fn consent(
        &mut self,
        m: &Value,
        local: bool,
        sha256: Option<String>,
        update: Option<(String, &Value)>,
    ) -> Result<Value, (ErrorCode, String)> {
        let man = Manifest::from_value(m).map_err(|e| (ErrorCode::Einval, e.to_string()))?;
        let id = format!("consent-{}", self.next_consent);
        self.next_consent += 1;
        let installed_source = self.plugins.iter().find(|p| p["id"] == m["id"]).map(|p| p["source"].clone());
        let replaces_source = installed_source.is_some_and(|s| s != if local { "file" } else { "catalog" });
        let update = update.map(|(from, old)| (from, man.consent_change(&Manifest::from_value(old).unwrap())));
        let mut ctx = ConsentContext {
            consent_id: id.clone(),
            local,
            sha256,
            icon: None,
            update,
            replaces_source,
            ..ConsentContext::default()
        };
        ctx.lines = bathys_proto::consent::prompt(&man, &ctx, &MediaGroups::builtin(), &Default::default());
        let r = ConsentRequest::new(&man, ctx, &MediaGroups::builtin()).map_err(|e| (ErrorCode::Einval, e))?;
        let mut v = serde_json::to_value(&r).unwrap();
        for (ptr, val) in std::mem::take(&mut self.tamper) {
            *v.pointer_mut(&ptr).unwrap_or_else(|| panic!("tamper pointer {ptr}")) = val;
        }
        self.pending.insert(id, (v.clone(), m.clone(), if local { "file" } else { "catalog" }, Instant::now()));
        Ok(v)
    }

    fn handle(&mut self, op: &str, p: &Value, pushes: &mut Vec<Push>) -> Result<Value, (ErrorCode, String)> {
        if let Some((fop, code, msg)) = self.fail.clone() {
            if fop == op {
                self.fail = None;
                return Err((code, msg));
            }
        }
        let id = p["id"].as_str().unwrap_or_default().to_owned();
        let find = |s: &State| {
            s.plugins.iter().position(|e| e["id"] == id.as_str()).ok_or((ErrorCode::Enoent, format!("no plugin {id}")))
        };
        Ok(match op {
            n::HEALTH => self.health(),
            n::PLUGINS_LIST => Value::Array(self.plugins.clone()),
            n::PLUGIN_ENABLE | n::PLUGIN_DISABLE => {
                let i = find(self)?;
                self.plugins[i]["enabled"] = (op == n::PLUGIN_ENABLE).into();
                pushes.push(Push::new("plugins.changed", &json!({})));
                json!({})
            }
            n::PLUGIN_UNINSTALL => {
                let i = find(self)?;
                self.plugins.remove(i);
                pushes.push(Push::new("plugins.changed", &json!({})));
                json!({})
            }
            n::PLUGIN_ROLLBACK => {
                find(self)?;
                json!({})
            }
            n::PLUGIN_LOGS => {
                find(self)?;
                let lines = p["lines"].as_u64().unwrap_or(100) as usize;
                let skip = self.logs.len().saturating_sub(lines);
                Value::Array(self.logs[skip..].to_vec())
            }
            n::INSTALL_START => match p["source"].as_str() {
                Some("file") => {
                    if !self.settings.developer_mode {
                        return Err((ErrorCode::Eperm, "local packages need developer mode".into()));
                    }
                    let path = p["path"].as_str().unwrap();
                    let bytes = std::fs::read(path).map_err(|e| (ErrorCode::Enoent, e.to_string()))?;
                    let sha = bathys_doctor::archive::sha256_hex(&bytes);
                    let m = self.file_manifest.clone();
                    let v = self.consent(&m, true, Some(sha), None)?;
                    pushes.push(Push::new("consent.request", &v));
                    v
                }
                _ => {
                    let m = self
                        .catalog_manifests
                        .get(&id)
                        .cloned()
                        .ok_or((ErrorCode::Enoent, format!("{id} is not in the catalog")))?;
                    let v = self.consent(&m, false, None, None)?;
                    pushes.push(Push::new("consent.request", &v));
                    v
                }
            },
            n::CONSENT_ANSWER => {
                let cid = p["consentId"].as_str().unwrap_or_default();
                let created =
                    self.pending.get(cid).map(|x| x.3).ok_or((ErrorCode::Einval, format!("no consent {cid}")))?;
                if p["accept"] == true && created.elapsed() < INPUT_DELAY {
                    self.early_accepts += 1;
                    return Err((
                        ErrorCode::Ebusy,
                        "the prompt ignores input for its first second; answer again".into(),
                    ));
                }
                self.answers.push(p.clone());
                let (_, m, source, _) = self.pending.remove(cid).expect("pending");
                if p["accept"] == true {
                    self.plugins.retain(|e| e["id"] != m["id"]);
                    self.plugins.push(entry_for(&m, source));
                    pushes.push(Push::new("plugins.changed", &json!({})));
                }
                json!({})
            }
            n::CONSENT_PENDING => Value::Array(self.pending.values().map(|v| v.0.clone()).collect()),
            n::PLUGIN_SETTINGS_GET => {
                let i = find(self)?;
                let mut all = serde_json::Map::new();
                for d in installed_settings(&self.plugins[i]) {
                    all.insert(d.key().to_owned(), d.default_value());
                }
                all.extend(self.plugin_settings.get(&id).cloned().unwrap_or_default());
                Value::Object(all)
            }
            n::PLUGIN_SETTINGS_SET => {
                let i = find(self)?;
                let key = p["key"].as_str().unwrap_or_default();
                let defs = installed_settings(&self.plugins[i]);
                let d = defs.iter().find(|d| d.key() == key).ok_or((ErrorCode::Einval, format!("no setting {key}")))?;
                let v = d.check_value(&p["value"]).map_err(|e| (ErrorCode::Einval, e.to_string()))?;
                self.plugin_settings.entry(id.clone()).or_default().insert(key.to_owned(), v);
                json!({})
            }
            n::STEAM_RESTART => {
                if let Some((code, msg)) = self.restart_refusal.clone() {
                    return Err((code, msg));
                }
                self.restarts += 1;
                json!({})
            }
            n::UPDATE_CHECK => Value::Array(self.updates.clone()),
            n::UPDATE_APPLY => {
                let i = find(self)?;
                let new = self.update_manifests.get(&id).cloned().ok_or((ErrorCode::Enoent, "no update".into()))?;
                let from = self.plugins[i]["version"].as_str().unwrap().to_owned();
                let old = manifest(
                    &id,
                    &from,
                    &self.plugins[i]["permissions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| v.as_str().unwrap())
                        .collect::<Vec<_>>(),
                );
                let v = self.consent(&new, false, None, Some((from, &old)))?;
                pushes.push(Push::new("consent.request", &v));
                json!({"consent": v})
            }
            n::STORE_CATALOG => self.catalog.clone(),
            n::STORE_SEARCH => {
                let q = p["q"].as_str().unwrap_or_default().to_lowercase();
                let cat = p["category"].as_str();
                Value::Array(
                    self.catalog["plugins"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|e| {
                            let text =
                                format!("{} {}", e["name"].as_str().unwrap(), e["description"].as_str().unwrap())
                                    .to_lowercase();
                            text.contains(&q)
                                && cat.is_none_or(|c| e["categories"].as_array().unwrap().iter().any(|x| x == c))
                        })
                        .cloned()
                        .collect(),
                )
            }
            n::SETTINGS_GET => serde_json::to_value(self.settings.public_view()).unwrap(),
            n::SETTINGS_SET => {
                let key = p["key"].as_str().unwrap();
                self.settings.set(key, &p["value"]).map_err(|e| (ErrorCode::Einval, e.reason))?;
                json!({})
            }
            n::SAFEMODE_SET => {
                self.safe_mode = p["on"] == true;
                json!({})
            }
            n::OVERLAY_TOGGLE | n::OVERLAY_SHOW | n::OVERLAY_HIDE => {
                self.overlay_shown = match op {
                    n::OVERLAY_SHOW => true,
                    n::OVERLAY_HIDE => false,
                    _ => !self.overlay_shown,
                };
                pushes.push(Push::new("overlay.visibility", &json!({"shown": self.overlay_shown})));
                json!({})
            }
            n::REMOTE_PAIR_START => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
                json!({"code": "042137", "expiresAt": now + 120_000, "fingerprint": format_fingerprint(&[0xab; 32])})
            }
            n::REMOTE_DEVICES => Value::Array(self.devices.clone()),
            n::REMOTE_REVOKE => {
                let d = p["deviceId"].as_str().unwrap_or_default();
                let before = self.devices.len();
                self.devices.retain(|x| x["deviceId"] != d);
                if self.devices.len() == before {
                    return Err((ErrorCode::Enoent, format!("no device {d}")));
                }
                json!({})
            }
            other => {
                self.violations.push(format!("op `{other}` is not implemented by the fake"));
                return Err((ErrorCode::Enotsup, "fake".into()));
            }
        })
    }
}

/// The running fake.
pub struct FakeHostd {
    /// Shared state.
    pub state: Arc<Mutex<State>>,
    /// Socket path.
    pub socket: PathBuf,
    rt: Option<tokio::runtime::Runtime>,
}

async fn conn(stream: tokio::net::UnixStream, st: Arc<Mutex<State>>) {
    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
        st.lock().unwrap().violations.push("WebSocket handshake failed".into());
        return;
    };
    let mut hello = false;
    while let Some(Ok(msg)) = ws.next().await {
        let t = match msg {
            Message::Text(t) => t.to_string(),
            Message::Close(_) => break,
            Message::Binary(_) => {
                st.lock().unwrap().violations.push("binary frame".into());
                break;
            }
            _ => continue,
        };
        let req: Request = match serde_json::from_str(&t) {
            Ok(r) => r,
            Err(e) => {
                st.lock().unwrap().violations.push(format!("bad envelope {t}: {e}"));
                break;
            }
        };
        let mut pushes = Vec::new();
        let resp = {
            let mut s = st.lock().unwrap();
            let r = respond(&mut s, &req, &mut hello, &mut pushes);
            for p in &pushes {
                if let Err(e) = check_push(p) {
                    s.violations.push(format!("fake push {}: {e}", p.ev));
                }
            }
            r
        };
        for p in pushes {
            let _ = ws.send(Message::text(serde_json::to_string(&p).unwrap())).await;
        }
        if ws.send(Message::text(serde_json::to_string(&resp).unwrap())).await.is_err() {
            break;
        }
    }
}

fn respond(s: &mut State, req: &Request, hello: &mut bool, pushes: &mut Vec<Push>) -> Response {
    if req.op == n::HELLO {
        if *hello {
            s.violations.push("second hello".into());
            return Response::err(req.id, ErrorCode::Einval, "`hello` was already sent");
        }
        match api::normalize_params(n::HELLO, &req.p) {
            Ok(p) if p["client"] == "cli" => {}
            other => s.violations.push(format!("hello params {other:?}")),
        }
        *hello = true;
        return Response::ok(req.id, json!({"hostVersion": "0.1.0-fake", "api": "1.1.0", "trusted": s.trusted}));
    }
    if !*hello {
        s.violations.push(format!("`{}` before hello", req.op));
        return Response::err(req.id, ErrorCode::Eperm, "send `hello` first");
    }
    s.requests.push((req.op.clone(), req.p.clone()));
    let class = if s.trusted { ClientClass::Trusted } else { ClientClass::Local };
    if let Err(e) = check_access(&req.op, class, &req.p) {
        return Response::err(req.id, e.code, e.message);
    }
    let p = match api::normalize_params(&req.op, &req.p) {
        Ok(p) => p,
        Err(e) => {
            s.violations.push(format!("CLI sent invalid params for {}: {}", req.op, e.message));
            return Response::err(req.id, e.code, e.message);
        }
    };
    let tampering = !s.tamper.is_empty();
    match s.handle(&req.op, &p, pushes) {
        Ok(v) => {
            if !tampering {
                if let Err(e) = api::normalize_result(&req.op, &v) {
                    s.violations.push(format!("fake result for {} is invalid: {}", req.op, e.message));
                }
            }
            Response::ok(req.id, v)
        }
        Err((code, msg)) => Response::err(req.id, code, msg),
    }
}

impl FakeHostd {
    /// Start on `<bathys_home>/run/hostd.sock`.
    pub fn start(bathys_home: &Path) -> FakeHostd {
        let run = bathys_home.join("run");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = run.join("hostd.sock");
        let _ = std::fs::remove_file(&socket);
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let listener = rt.block_on(async { UnixListener::bind(&socket) }).unwrap();
        let state = Arc::new(Mutex::new(State::new()));
        let st = state.clone();
        rt.spawn(async move {
            while let Ok((s, _)) = listener.accept().await {
                tokio::spawn(conn(s, st.clone()));
            }
        });
        FakeHostd { state, socket, rt: Some(rt) }
    }

    /// Lock the state.
    pub fn st(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
}

impl Drop for FakeHostd {
    fn drop(&mut self) {
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}
