// SPDX-License-Identifier: MIT
//! The shim's CDP transport (§7.1): target matching, injection values, and the message types
//! carried over `Runtime.bindingCalled` (shim → host) and `Runtime.callFunctionOn` (host → shim).
//!
//! Everything the shim sends is untrusted input (other code in SharedJSContext can call the
//! binding too): [`ShimMessage`] decodes strictly, and hostd accepts only what the §7.1 acceptance
//! rules allow (surface opens for the latest `l3.mounts`, events for instances and dialogs of the
//! current injection).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::api::{self, Bundler, InstructionView, L3Point};
use crate::manifest::PluginId;
use crate::rpc::broker::Empty;
use crate::rpc::{AppId, ErrorCode, Outcome, RpcError};

/// The only origin a SharedJSContext target may have.
pub const STEAM_ORIGIN: &str = "https://steamloopback.host";
/// The title of the target hostd injects into.
pub const TARGET_TITLE: &str = "SharedJSContext";
/// The target type.
pub const TARGET_TYPE: &str = "page";
/// The function hostd calls on the shim's handler object.
pub const RECEIVE_FUNCTION: &str = "function(m){this.receive(m)}";
/// The only CDP domain hostd uses.
pub const CDP_DOMAIN: &str = "Runtime";
/// The `Runtime` methods hostd uses.
pub const CDP_METHODS: &[&str] = &[
    "Runtime.addBinding",
    "Runtime.removeBinding",
    "Runtime.evaluate",
    "Runtime.callFunctionOn",
    "Runtime.getProperties",
    "Runtime.releaseObject",
];
/// A shim → host payload is at most 1 MiB.
pub const MAX_SHIM_PAYLOAD_BYTES: usize = 1024 * 1024;
/// A host → shim message is at most 1 MiB …
pub const MAX_HOST_MESSAGE_BYTES: usize = 1024 * 1024;
/// … except `surface.tree` and `modal.open` pushes …
pub const MAX_TREE_PUSH_BYTES: usize = 4 * 1024 * 1024;
/// … and `media.get` responses.
pub const MAX_MEDIA_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// After this many dropped payloads …
pub const DROP_LIMIT: u32 = 100;
/// … within this window, hostd stops reading the context until the next injection.
pub const DROP_WINDOW_MS: u64 = 10_000;
/// hostd polls `/json` this often while Steam runs.
pub const POLL_JSON_MS: u64 = 2000;
/// At most this many `hello.contract.arity` entries.
pub const MAX_ARITY_ENTRIES: usize = 1000;

/// One entry of the DevTools `/json` list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdpTarget {
    /// Target id.
    pub id: String,
    /// `page`, `iframe`, `worker` …
    #[serde(rename = "type")]
    pub kind: String,
    /// Title.
    pub title: String,
    /// URL.
    pub url: String,
    /// The debugger WebSocket URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_socket_debugger_url: Option<String>,
}

/// The origin (`scheme://host[:port]`) of a URL, if it has one.
pub fn origin_of(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme.is_empty() || !scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)) {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some(&url[..scheme.len() + 3 + end])
}

/// Is this the SharedJSContext target (§7.1): type `page`, title `SharedJSContext`, URL origin
/// exactly `https://steamloopback.host`?
pub fn is_shared_js_context(t: &CdpTarget) -> bool {
    t.kind == TARGET_TYPE && t.title == TARGET_TITLE && origin_of(&t.url) == Some(STEAM_ORIGIN)
}

/// Why no target was chosen.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TargetError {
    /// No target matches, or more than one does.
    #[error("no unique SharedJSContext target")]
    NotUnique {
        /// How many matched.
        matches: usize,
    },
}

/// The origin of Steam's store pages (§7.4).
pub const STORE_ORIGIN: &str = "https://store.steampowered.com";

/// The name of the isolated world hostd draws in on a store page (§7.4).
pub const STORE_WORLD: &str = "bathysphere";

/// The app of a store page URL (§7.4): origin exactly [`STORE_ORIGIN`], path `/app/<appid>` and then nothing, `/`, `?`
/// or `#`; `appid` 1 to 10 digits, not 0.
pub fn store_app_id(url: &str) -> Option<u32> {
    let rest = url.strip_prefix(STORE_ORIGIN)?.strip_prefix("/app/")?;
    let digits = &rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())];
    let tail = &rest[digits.len()..];
    if digits.is_empty() || digits.len() > 10 || !(tail.is_empty() || tail.starts_with(['/', '?', '#'])) {
        return None;
    }
    digits.parse().ok().filter(|a| *a != 0)
}

/// Is this a game's store page (§7.4): type `page` and a [`store_app_id`] URL?
pub fn is_store_app_page(t: &CdpTarget) -> bool {
    t.kind == TARGET_TYPE && store_app_id(&t.url).is_some()
}

/// The one target to inject into, or `NotUnique` (health: `cdp: no unique SharedJSContext target`).
pub fn select_target(targets: &[CdpTarget]) -> Result<&CdpTarget, TargetError> {
    select_target_by(targets, is_shared_js_context)
}

/// The one target that `matches`, or `NotUnique`.
pub fn select_target_by(targets: &[CdpTarget], matches: fn(&CdpTarget) -> bool) -> Result<&CdpTarget, TargetError> {
    let mut it = targets.iter().filter(|t| matches(t));
    match (it.next(), it.next()) {
        (Some(t), None) => Ok(t),
        (None, _) => Err(TargetError::NotUnique { matches: 0 }),
        (Some(_), Some(_)) => Err(TargetError::NotUnique { matches: 2 + it.count() }),
    }
}

/// Is `s` a binding name (`b` + 32 lowercase hex)?
pub fn is_binding_name(s: &str) -> bool {
    s.strip_prefix('b').is_some_and(|h| crate::rules::is_lower_hex(h, 32))
}

/// Is `s` a nonce (64 lowercase hex)?
pub fn is_nonce(s: &str) -> bool {
    crate::rules::is_lower_hex(s, 64)
}

/// Shim op names (shim → host).
pub mod op_names {
    /// `hello {steamBuild, bundler, contract} -> {hostVersion, api}`
    pub const HELLO: &str = "hello";
    /// `shim.result {id, ok, v|e}`
    pub const SHIM_RESULT: &str = "shim.result";
    /// `shim.event {name, payload}`
    pub const SHIM_EVENT: &str = "shim.event";
    /// `l3.health {point, ok, reason?}`
    pub const L3_HEALTH: &str = "l3.health";
    /// `surface.open` (§8.2 shape)
    pub const SURFACE_OPEN: &str = "surface.open";
    /// `surface.close` (§8.2 shape)
    pub const SURFACE_CLOSE: &str = "surface.close";
    /// `ui.event` (§8.2 shape)
    pub const UI_EVENT: &str = "ui.event";
    /// `ui.setting` (§8.2 shape)
    pub const UI_SETTING: &str = "ui.setting";
    /// `link.open` (§8.2 shape)
    pub const LINK_OPEN: &str = "link.open";
    /// `menu.run` (§8.2 shape)
    pub const MENU_RUN: &str = "menu.run";
    /// `dialog.answer` (§8.2 shape)
    pub const DIALOG_ANSWER: &str = "dialog.answer";
    /// `media.get {plugin, url} -> {mime, data}`
    pub const MEDIA_GET: &str = "media.get";
    /// `plugin.instructions {plugin} -> [..]`
    pub const PLUGIN_INSTRUCTIONS: &str = "plugin.instructions";
    /// `copy.done {plugin} -> {}` (§8.2 shape: shim-l3 copied a host Copy button's text)
    pub const COPY_DONE: &str = "copy.done";
    /// `shim.callback {handles, args}` (Phase D, §7.2): a callback of a plugin registration.
    pub const SHIM_CALLBACK: &str = "shim.callback";
    /// `ui.layout {plugin, surface, id, inst?, view, boxes, layer}` (Phase D, §6.8): forwarded as `layout`.
    pub const UI_LAYOUT: &str = "ui.layout";
    /// `ui.paint {plugin, surface, id, inst?, drops, slowMs?}` (Phase D, §6.8 rule 15): the paint budget's drops and
    /// the frame backstop.
    pub const UI_PAINT: &str = "ui.paint";
    /// All shim ops in §7.1 order.
    pub const ALL: &[&str] = &[
        HELLO,
        SHIM_RESULT,
        SHIM_EVENT,
        SHIM_CALLBACK,
        L3_HEALTH,
        SURFACE_OPEN,
        SURFACE_CLOSE,
        UI_EVENT,
        UI_SETTING,
        LINK_OPEN,
        MENU_RUN,
        DIALOG_ANSWER,
        MEDIA_GET,
        PLUGIN_INSTRUCTIONS,
        COPY_DONE,
        UI_LAYOUT,
        UI_PAINT,
    ];
}

/// Host push names (host → shim).
pub mod push_names {
    /// `shim.call {id, method, args}`
    pub const SHIM_CALL: &str = "shim.call";
    /// `shim.store {id, store, path}`
    pub const SHIM_STORE: &str = "shim.store";
    /// `shim.internal {id, op, appid, text?}`
    pub const SHIM_INTERNAL: &str = "shim.internal";
    /// `shim.register {id, handle, method, args}` (Phase D, §7.2)
    pub const SHIM_REGISTER: &str = "shim.register";
    /// `shim.unregister {id, handle}` (Phase D, §7.2)
    pub const SHIM_UNREGISTER: &str = "shim.unregister";
    /// `surface.tree` (§8.2 shape)
    pub const SURFACE_TREE: &str = "surface.tree";
    /// `l3.mounts {points}`
    pub const L3_MOUNTS: &str = "l3.mounts";
    /// `store.sections {appid, sections}` (§7.4, to `shim-store.js`)
    pub const STORE_SECTIONS: &str = "store.sections";
    /// `dialog.open` (§8.2 shape)
    pub const DIALOG_OPEN: &str = "dialog.open";
    /// `dialog.closed` (§8.2 shape)
    pub const DIALOG_CLOSED: &str = "dialog.closed";
    /// `modal.open` (§8.2 shape)
    pub const MODAL_OPEN: &str = "modal.open";
    /// `modal.closed` (§8.2 shape)
    pub const MODAL_CLOSED: &str = "modal.closed";
    /// `route.open {plugin, id}` (§8.2 shape, Phase D)
    pub const ROUTE_OPEN: &str = "route.open";
    /// `route.close {plugin, id}` (§8.2 shape, Phase D)
    pub const ROUTE_CLOSE: &str = "route.close";
    /// `sideMenus.close {}` (Phase D, §7.3)
    pub const SIDE_MENUS_CLOSE: &str = "sideMenus.close";
    /// `styles {plugin, sheets}` (Phase D, §6.9)
    pub const STYLES: &str = "styles";
    /// `ref {plugin, surface, id, inst?, key, op, args?, noActivation?}` (Phase D, §5.3 `ui.ref`)
    pub const REF: &str = "ref";
    /// All host pushes in §7.1 order.
    pub const ALL: &[&str] = &[
        SHIM_CALL,
        SHIM_STORE,
        SHIM_INTERNAL,
        SHIM_REGISTER,
        SHIM_UNREGISTER,
        SURFACE_TREE,
        L3_MOUNTS,
        STORE_SECTIONS,
        DIALOG_OPEN,
        DIALOG_CLOSED,
        MODAL_OPEN,
        MODAL_CLOSED,
        ROUTE_OPEN,
        ROUTE_CLOSE,
        SIDE_MENUS_CLOSE,
        STYLES,
        REF,
    ];
}

/// Shim events (`shim.event.name`): the first three become host events (§5.2), the rest are
/// host-internal ([`crate::caps::HOST_INTERNAL_EVENTS`]): `gamePage.closed {appid}` (the route
/// left `/library/app/<appid>`; hostd clears the game-page focus), `steam.suspend {}` and
/// `steam.resume {}`.
pub const SHIM_EVENT_NAMES: &[&str] =
    &["app.started", "app.stopped", "gamePage.opened", "gamePage.closed", "steam.suspend", "steam.resume"];

/// `gamePage.closed` payload (host-internal): the app whose page the route left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GamePageClosed {
    /// The app of the page that was left.
    pub appid: AppId,
}

/// One shim → host payload: `{nonce, id?, op, p}`.
#[derive(Debug, Clone, PartialEq)]
pub struct ShimMessage {
    /// The injection's nonce (hostd drops payloads with another).
    pub nonce: String,
    /// Request id (requests that expect a response).
    pub id: Option<u64>,
    /// Op ([`op_names`]).
    pub op: String,
    /// Params (`{}` when absent).
    pub p: Value,
}

impl Serialize for ShimMessage {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = Map::new();
        m.insert("nonce".into(), Value::String(self.nonce.clone()));
        if let Some(id) = self.id {
            m.insert("id".into(), id.into());
        }
        m.insert("op".into(), Value::String(self.op.clone()));
        m.insert("p".into(), self.p.clone());
        m.serialize(s)
    }
}

impl<'de> Deserialize<'de> for ShimMessage {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let m = Map::<String, Value>::deserialize(d)?;
        let e = crate::rpc::Env { m: &m, kind: "shim" };
        (|| -> Result<ShimMessage, String> {
            e.only(&["nonce", "id", "op", "p"])?;
            let nonce = e.string("nonce")?;
            if !is_nonce(&nonce) {
                return Err("`nonce` must be 64 lowercase hex".into());
            }
            let op = e.string("op")?;
            if !op_names::ALL.contains(&op.as_str()) {
                return Err(format!("unknown shim op `{op}`"));
            }
            Ok(ShimMessage { nonce, id: e.opt_id("id")?, op, p: e.params() })
        })()
        .map_err(serde::de::Error::custom)
    }
}

/// Decode a `Runtime.bindingCalled` payload (`≤ 1 MiB`, one JSON object). `None` means drop it
/// (and count it in health `cdp.dropped`).
pub fn decode_binding_payload(payload: &str, expected_nonce: &str) -> Option<ShimMessage> {
    if payload.len() > MAX_SHIM_PAYLOAD_BYTES {
        return None;
    }
    let m: ShimMessage = serde_json::from_str(payload).ok()?;
    (m.nonce == expected_nonce).then_some(m)
}

/// One contract arity mismatch the shim found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArityMismatch {
    /// `Namespace.Method`.
    pub method: String,
    /// The contract's arity (the smallest count Valve's UI passes).
    pub expected: u32,
    /// The function's `length` in this Steam.
    pub actual: u32,
}

/// The shim's view of the L2 contract (`hello.contract`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShimContract {
    /// Every contract method present with the expected arity.
    pub ok: bool,
    /// Contract methods missing on this Steam build.
    pub missing: Vec<String>,
    /// Arity mismatches (≤ 1,000).
    pub arity: Vec<ArityMismatch>,
}

/// `hello` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelloParams {
    /// The CLSTAMP the shim sees (a cross-check of hostd's own reading).
    pub steam_build: String,
    /// Steam's bundler.
    pub bundler: Bundler,
    /// The contract probe.
    pub contract: ShimContract,
}

/// `hello` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelloResult {
    /// hostd version.
    pub host_version: String,
    /// Host API version.
    pub api: String,
}

/// `shim.result` params: the answer to `shim.call`, `shim.store` or `shim.internal`.
#[derive(Debug, Clone, PartialEq)]
pub struct ShimResultParams {
    /// Id of the push being answered.
    pub id: u64,
    /// Value or error.
    pub outcome: Outcome,
}

impl Serialize for ShimResultParams {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = Map::new();
        m.insert("id".into(), self.id.into());
        self.outcome.put(&mut m);
        m.serialize(s)
    }
}

impl<'de> Deserialize<'de> for ShimResultParams {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let m = Map::<String, Value>::deserialize(d)?;
        let e = crate::rpc::Env { m: &m, kind: "shim.result" };
        (|| -> Result<ShimResultParams, String> {
            e.only(&["id", "ok", "v", "e"])?;
            Ok(ShimResultParams { id: e.id("id")?, outcome: Outcome::take(&m)? })
        })()
        .map_err(serde::de::Error::custom)
    }
}

/// `shim.event` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShimEventParams {
    /// Event name ([`SHIM_EVENT_NAMES`]).
    pub name: String,
    /// Payload (`{appid}` for the app events, `{}` otherwise).
    pub payload: Value,
}

/// `l3.health` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct L3HealthParams {
    /// L3 point.
    pub point: L3Point,
    /// Self-test passed.
    pub ok: bool,
    /// Why not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `media.get` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaGetParams {
    /// Plugin id (one of the latest `l3.mounts`).
    pub plugin: PluginId,
    /// A remote URL in a tree delivered to the shim, `asset:<path>` or `data-sha256:<hex>`.
    pub url: String,
}

/// What a `media.get` URL names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaRef<'a> {
    /// A remote image (not `@steam-media`, which the shim loads itself).
    Remote(&'a str),
    /// A raster image under the plugin's `assets/`.
    Asset(&'a str),
    /// A data URL of a delivered tree.
    DataRef(&'a str),
}

/// Classify a `media.get` URL (§7.1). `EINVAL` for anything else.
pub fn media_ref(url: &str) -> Result<MediaRef<'_>, RpcError> {
    if let Some(p) = url.strip_prefix("asset:") {
        if crate::rules::is_image_path(p) && p.starts_with("assets/") && !p.ends_with(".jpeg")
            || p.ends_with(".jpeg") && p.starts_with("assets/")
        {
            return Ok(MediaRef::Asset(p));
        }
        return Err(RpcError::invalid("asset must be a png, jpg or webp under assets/"));
    }
    if let Some(h) = url.strip_prefix("data-sha256:") {
        if crate::rules::is_lower_hex(h, 64) {
            return Ok(MediaRef::DataRef(h));
        }
        return Err(RpcError::invalid("data-sha256 must be 64 lowercase hex"));
    }
    crate::rules::check_media_url(url).map_err(RpcError::invalid)?;
    Ok(MediaRef::Remote(url))
}

/// `media.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaGetResult {
    /// `image/png` or `image/webp` (the media worker's output).
    pub mime: String,
    /// Base64 of the re-encoded image.
    pub data: String,
}

/// `plugin.instructions` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginParams {
    /// Plugin id.
    pub plugin: PluginId,
}

/// Decode and check the params of shim op `op` (strict, as the §8.2 ops are). Returns the
/// canonical params.
pub fn normalize_op_params(op: &str, p: &Value) -> Result<Value, RpcError> {
    fn de<T: Serialize + serde::de::DeserializeOwned>(p: &Value) -> Result<Value, RpcError> {
        crate::strict::params_object(p).map_err(RpcError::invalid)?;
        crate::strict::check_nulls(p, &[]).map_err(RpcError::invalid)?;
        let v: T = serde_json::from_value(p.clone()).map_err(|e| RpcError::invalid(e.to_string()))?;
        serde_json::to_value(v).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string()))
    }
    match op {
        op_names::HELLO => {
            let v = de::<HelloParams>(p)?;
            if v["contract"]["arity"].as_array().is_some_and(|a| a.len() > MAX_ARITY_ENTRIES) {
                return Err(RpcError::invalid("at most 1000 arity entries"));
            }
            Ok(v)
        }
        op_names::SHIM_RESULT => {
            let m: ShimResultParams = serde_json::from_value(p.clone()).map_err(|e| RpcError::invalid(e.to_string()))?;
            serde_json::to_value(m).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string()))
        }
        op_names::SHIM_EVENT => {
            let v: ShimEventParams = serde_json::from_value(p.clone()).map_err(|e| RpcError::invalid(e.to_string()))?;
            if !SHIM_EVENT_NAMES.contains(&v.name.as_str()) {
                return Err(RpcError::invalid(format!("unknown shim event `{}`", v.name)));
            }
            if v.name.starts_with("steam.") {
                serde_json::from_value::<Empty>(v.payload.clone()).map_err(|e| RpcError::invalid(e.to_string()))?;
            } else if v.name == "gamePage.closed" {
                serde_json::from_value::<GamePageClosed>(v.payload.clone()).map_err(|e| RpcError::invalid(e.to_string()))?;
            } else {
                crate::rpc::HostEvent::from_parts(&v.name, v.payload.clone()).map_err(|e| RpcError::invalid(e.to_string()))?;
            }
            serde_json::to_value(v).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string()))
        }
        op_names::L3_HEALTH => de::<L3HealthParams>(p),
        op_names::SURFACE_OPEN => api::normalize_params(api::op_names::SURFACE_OPEN, p),
        op_names::SURFACE_CLOSE => api::normalize_params(api::op_names::SURFACE_CLOSE, p),
        op_names::UI_EVENT => api::normalize_params(api::op_names::UI_EVENT, p),
        op_names::UI_SETTING => api::normalize_params(api::op_names::UI_SETTING, p),
        op_names::LINK_OPEN => api::normalize_params(api::op_names::LINK_OPEN, p),
        op_names::MENU_RUN => api::normalize_params(api::op_names::MENU_RUN, p),
        op_names::DIALOG_ANSWER => api::normalize_params(api::op_names::DIALOG_ANSWER, p),
        op_names::MEDIA_GET => {
            let v = de::<MediaGetParams>(p)?;
            media_ref(v["url"].as_str().unwrap_or_default())?;
            Ok(v)
        }
        op_names::PLUGIN_INSTRUCTIONS => de::<PluginParams>(p),
        op_names::COPY_DONE => api::normalize_params(api::op_names::COPY_DONE, p),
        op_names::UI_LAYOUT => ui_layout(p).and_then(|(plugin, l)| {
            let mut v = serde_json::to_value(l).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string()))?;
            v["plugin"] = serde_json::to_value(plugin).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string()))?;
            Ok(v)
        }),
        op_names::UI_PAINT => {
            let v: UiPaint = serde_json::from_value(p.clone()).map_err(|e| RpcError::invalid(e.to_string()))?;
            crate::rpc::check_inst(v.surface, v.inst).map_err(RpcError::invalid)?;
            if v.drops.len() > PAINT_KINDS.len() || v.drops.iter().any(|d| !PAINT_KINDS.contains(&d.kind.as_str())) {
                return Err(RpcError::invalid(format!("each drop's kind is one of {}", PAINT_KINDS.join(", "))));
            }
            serde_json::to_value(v).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string()))
        }
        op_names::SHIM_CALLBACK => {
            crate::strict::params_object(p).map_err(RpcError::invalid)?;
            crate::strict::check_nulls(p, &[crate::strict::NullRule::Below("/args")]).map_err(RpcError::invalid)?;
            let v: ShimCallback = serde_json::from_value(p.clone()).map_err(|e| RpcError::invalid(e.to_string()))?;
            serde_json::to_value(v).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string()))
        }
        other => Err(RpcError::invalid(format!("unknown shim op `{other}`"))),
    }
}

/// `ui.layout` params (Phase D, §6.8): the plugin and the params of the `layout` invoke hostd forwards.
pub fn ui_layout(p: &Value) -> Result<(PluginId, crate::rpc::LayoutParams), RpcError> {
    crate::strict::params_object(p).map_err(RpcError::invalid)?;
    crate::strict::check_nulls(p, &[crate::strict::NullRule::Below("/layer")]).map_err(RpcError::invalid)?;
    let mut rest = p.as_object().cloned().unwrap_or_default();
    let plugin = rest.remove("plugin").ok_or_else(|| RpcError::invalid("missing `plugin`"))?;
    let plugin: PluginId = serde_json::from_value(plugin).map_err(|e| RpcError::invalid(e.to_string()))?;
    let l: crate::rpc::LayoutParams = serde_json::from_value(Value::Object(rest)).map_err(|e| RpcError::invalid(e.to_string()))?;
    l.check().map_err(RpcError::invalid)?;
    Ok((plugin, l))
}

/// The paint budget's kinds of drop (§6.8 rule 15).
pub const PAINT_KINDS: &[&str] =
    &["blend", "blurFilter", "layer3d", "filter", "blurRadius", "shadows", "dashesStroke", "dashesMount", "textShadow", "area", "reused"];

/// `ui.paint` params (Phase D, §6.8 rule 15): what a mount's paint budget turned off, and a frame the backstop saw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiPaint {
    /// Plugin id.
    pub plugin: PluginId,
    /// Surface (`modal` with the modal id).
    pub surface: crate::manifest::Surface,
    /// Contribution id or modal id.
    pub id: String,
    /// Surface instance (`None` exactly for modals).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::opt_safe_int")]
    pub inst: Option<u64>,
    /// The kinds that went over, each with how many declarations were turned off.
    pub drops: Vec<PaintDrop>,
    /// The frame (ms) that tripped the backstop: the plugin's element look goes off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slow_ms: Option<u32>,
}

/// One kind of `ui.paint` drop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaintDrop {
    /// One of [`PAINT_KINDS`].
    pub kind: String,
    /// Declarations turned off.
    pub n: u32,
}

/// `styles` push (Phase D, §6.9): the plugin's checked `ui.styles` set, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StylesPush {
    /// Plugin id.
    pub plugin: PluginId,
    /// Each checked stylesheet's text.
    pub sheets: Vec<String>,
}

/// `ref` push (Phase D, §5.3 `ui.ref`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefPush {
    /// Plugin id.
    pub plugin: PluginId,
    /// The `ui.ref` params.
    #[serde(flatten)]
    pub r#ref: crate::rpc::broker::RefParams,
    /// A `focus` without a user activation: shim-l3 runs it only as the one focus after a move of Steam's focus that
    /// the user made, while that focus is inside the instance's mount.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_activation: bool,
}

/// `shim.call` push.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShimCall {
    /// Request id (answered by `shim.result`).
    pub id: u64,
    /// `Namespace.Method`.
    pub method: String,
    /// Arguments.
    pub args: Vec<Value>,
}

/// `shim.register` push (Phase D, §7.2): register `method` with `args` and the shim's callback for plugin
/// registration `handle`; the shim shares one Steam registration per method and arguments, its own included.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShimRegister {
    /// Request id (answered by `shim.result`).
    pub id: u64,
    /// The plugin registration's handle.
    pub handle: u64,
    /// The `Register*` method (`Namespace.Method`).
    pub method: String,
    /// Its arguments before the callback.
    pub args: Vec<Value>,
}

/// `shim.unregister` push (Phase D, §7.2): the registration `handle` ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShimUnregister {
    /// Request id (answered by `shim.result`).
    pub id: u64,
    /// The plugin registration's handle.
    pub handle: u64,
}

/// `shim.callback` params (Phase D, §7.2): Steam called back a registration that `handles` share, with `args`
/// serialised as `steam.store.get` results.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShimCallback {
    /// The plugin registrations the callback is for.
    pub handles: Vec<u64>,
    /// The callback's arguments.
    pub args: Vec<Value>,
}

/// `shim.store` push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShimStore {
    /// Request id (answered by `shim.result`).
    pub id: u64,
    /// Store name.
    pub store: String,
    /// Member path.
    pub path: String,
}

/// `shim.internal` ops (the §7.2 host-internal list).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InternalOp {
    /// Read launch options (`Apps.RegisterForAppDetails`, `strLaunchOptions`).
    #[serde(rename = "launchOptions.get")]
    LaunchOptionsGet,
    /// Write launch options (`Apps.SetAppLaunchOptions`).
    #[serde(rename = "launchOptions.set")]
    LaunchOptionsSet,
    /// Read an app's name (`appStore.GetAppOverviewByAppID`, `display_name`).
    #[serde(rename = "app.name")]
    AppName,
    /// Read the signed-in user's games from `appid` on (`steam.apps.library`: `appStore`, `collectionStore`).
    #[serde(rename = "library.read")]
    LibraryRead,
    /// Custom artwork of the app changed on disk: Steam looks at it again when the app's logo position is written as it
    /// is, `text` or none (`Apps.SetCustomLogoPositionForApp`, `Apps.ClearCustomLogoPositionForApp`).
    #[serde(rename = "app.artworkChanged")]
    AppArtworkChanged,
}

/// `shim.internal` push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShimInternal {
    /// Request id (answered by `shim.result`).
    pub id: u64,
    /// Op.
    pub op: InternalOp,
    /// App.
    pub appid: AppId,
    /// The new launch options (`launchOptions.set` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Where an L3 mount goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MountPoint {
    /// A game-page section.
    GamePage,
    /// A Quick Access tab.
    QuickAccessTab,
    /// A library context-menu entry.
    ContextMenu,
    /// A full page in Steam's main window (Phase D, `contributes.routes`).
    Route,
    /// The game first on Steam's home screen (`steam.home.suggest`: `id` its appid, `title` its line).
    HomeSuggestion,
}

/// One entry of an `l3.mounts` push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct L3Mount {
    /// Plugin id.
    pub plugin: PluginId,
    /// Plugin name (for dialogs, modals and tabs).
    pub plugin_name: String,
    /// Point.
    pub point: MountPoint,
    /// Contribution id.
    pub id: String,
    /// Title or label.
    pub title: String,
    /// An `asset:` path the shim fetches with `media.get`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// `l3.mounts` push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct L3Mounts {
    /// Everything to mount (replaces the previous set).
    pub points: Vec<L3Mount>,
}

/// `plugin.instructions` result.
pub type PluginInstructions = Vec<InstructionView>;

/// The size limit of a host → shim message (§7.1): a push by its name, a response by its request's op. A tree (the
/// `surface.open` answer, `surface.tree` and `modal.open`) and the plugin's checked CSS (`styles`) may be 4 MiB, which
/// holds the largest tree hostd delivers (2 MiB) and the largest CSS (512 KiB, each byte at most 6 in JSON).
pub fn host_message_limit(name: &str) -> usize {
    match name {
        push_names::SURFACE_TREE | push_names::MODAL_OPEN | push_names::STYLES | op_names::SURFACE_OPEN => MAX_TREE_PUSH_BYTES,
        op_names::MEDIA_GET => MAX_MEDIA_RESPONSE_BYTES,
        _ => MAX_HOST_MESSAGE_BYTES,
    }
}

/// One section `shim-store.js` draws (§7.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoreSection {
    /// Plugin id.
    pub plugin: PluginId,
    /// Its name, for the bar the host draws above the section.
    pub plugin_name: String,
    /// Contribution id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Where on the page.
    pub position: crate::manifest::StorePosition,
}

/// `store.sections` push: the sections to draw on the store page of `appid`, in place of any before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoreSections {
    /// The page's app (from the target's URL).
    pub appid: u32,
    /// The sections.
    pub sections: Vec<StoreSection>,
}

/// Decode a host → shim push payload by name (strict).
pub fn check_host_push(ev: &str, p: &Value) -> Result<(), String> {
    fn de<T: serde::de::DeserializeOwned>(p: &Value) -> Result<(), String> {
        serde_json::from_value::<T>(p.clone()).map(|_| ()).map_err(|e| e.to_string())
    }
    match ev {
        push_names::SHIM_CALL => de::<ShimCall>(p),
        push_names::STORE_SECTIONS => de::<StoreSections>(p),
        push_names::SHIM_STORE => de::<ShimStore>(p),
        push_names::SHIM_REGISTER => de::<ShimRegister>(p),
        push_names::SHIM_UNREGISTER => de::<ShimUnregister>(p),
        push_names::SHIM_INTERNAL => {
            let i: ShimInternal = serde_json::from_value(p.clone()).map_err(|e| e.to_string())?;
            match (i.op, &i.text) {
                (InternalOp::LaunchOptionsSet, None) => Err("`launchOptions.set` needs `text`".into()),
                (InternalOp::LaunchOptionsGet | InternalOp::AppName | InternalOp::LibraryRead, Some(_)) => {
                    Err("only `launchOptions.set` and `app.artworkChanged` take `text`".into())
                }
                _ => Ok(()),
            }
        }
        push_names::L3_MOUNTS => de::<L3Mounts>(p),
        push_names::SIDE_MENUS_CLOSE => de::<Empty>(p),
        other if push_names::ALL.contains(&other) => api::check_push(&api::Push { ev: other.to_owned(), p: p.clone() }),
        other => Err(format!("unknown shim push `{other}`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target(kind: &str, title: &str, url: &str) -> CdpTarget {
        CdpTarget { id: "x".into(), kind: kind.into(), title: title.into(), url: url.into(), web_socket_debugger_url: None }
    }

    #[test]
    fn target_matching() {
        let good = target("page", "SharedJSContext", "https://steamloopback.host/index.html");
        assert!(is_shared_js_context(&good));
        for bad in [
            target("iframe", "SharedJSContext", "https://steamloopback.host/"),
            target("page", "SharedJSContext ", "https://steamloopback.host/"),
            target("page", "SharedJSContext", "https://steamloopback.host.evil.example/"),
            target("page", "SharedJSContext", "http://steamloopback.host/"),
            target("page", "SharedJSContext", "https://steamloopback.host:8443/"),
            target("page", "SharedJSContext", "file:///steamloopback.host"),
        ] {
            assert!(!is_shared_js_context(&bad), "{bad:?}");
        }
        assert_eq!(select_target(std::slice::from_ref(&good)).unwrap(), &good);
        assert_eq!(select_target(&[]), Err(TargetError::NotUnique { matches: 0 }));
        let decoy = target("page", "SharedJSContext", "https://evil.example/");
        assert_eq!(select_target(&[decoy.clone(), good.clone()]).unwrap(), &good);
        assert_eq!(select_target(&[good.clone(), good.clone(), decoy]), Err(TargetError::NotUnique { matches: 2 }));
    }

    #[test]
    fn store_app_pages_need_the_exact_origin_and_an_app_path() {
        for (url, id) in [
            ("https://store.steampowered.com/app/620/Portal_2/", Some(620)),
            ("https://store.steampowered.com/app/620", Some(620)),
            ("https://store.steampowered.com/app/620?snr=1", Some(620)),
            ("https://store.steampowered.com/app/620#x", Some(620)),
            ("https://store.steampowered.com/app/0/", None),
            ("https://store.steampowered.com/app/620x/", None),
            ("https://store.steampowered.com/app/12345678901/", None),
            ("https://store.steampowered.com/agecheck/app/620/", None),
            ("https://store.steampowered.com.evil.example/app/620/", None),
            ("https://store.steampowered.com:444/app/620/", None),
            ("http://store.steampowered.com/app/620/", None),
            ("https://store.steampowered.com/", None),
        ] {
            assert_eq!(store_app_id(url), id, "{url}");
        }
        let page = |url: &str| CdpTarget {
            id: "1".into(),
            kind: "page".into(),
            title: "t".into(),
            url: url.into(),
            web_socket_debugger_url: None,
        };
        assert!(is_store_app_page(&page("https://store.steampowered.com/app/620/Portal_2/")));
        let worker = CdpTarget { kind: "service_worker".into(), ..page("https://store.steampowered.com/app/620/") };
        assert!(!is_store_app_page(&worker));
        assert_eq!(origin_of("https://a.example:1/x?y"), Some("https://a.example:1"));
        assert_eq!(origin_of("nope"), None);
    }

    #[test]
    fn spec_lists() {
        let spec = include_str!("../../../docs/spec/SPEC.md");
        let s = &spec[spec.find("### 7.1 Shim transport").unwrap()..spec.find("### 7.2").unwrap()];
        let ops = &s[s.find("- Shim ops:").unwrap()..s.find("- Acceptance:").unwrap()];
        for op in op_names::ALL {
            assert!(ops.contains(&format!("`{op}")), "{op}");
        }
        let pushes = &s[s.find("- Host pushes:").unwrap()..s.find("- Steam build:").unwrap()];
        for p in push_names::ALL {
            assert!(pushes.contains(&format!("`{p}")), "{p}");
        }
        for m in CDP_METHODS {
            assert!(s.contains(&format!("`{}`", m.trim_start_matches("Runtime."))) || s.contains(m), "{m}");
        }
        for e in SHIM_EVENT_NAMES {
            assert!(s.contains(&format!("`{e}`")), "{e}");
        }
    }

    #[test]
    fn binding_payloads() {
        let nonce = "a".repeat(64);
        let msg = json!({"nonce": nonce, "op": "l3.health", "p": {"point": "quickAccessTab", "ok": true}}).to_string();
        let m = decode_binding_payload(&msg, &nonce).unwrap();
        assert_eq!(m.op, "l3.health");
        assert!(normalize_op_params(&m.op, &m.p).is_ok());
        assert!(decode_binding_payload(&msg, &"b".repeat(64)).is_none(), "wrong nonce");
        assert!(decode_binding_payload("not json", &nonce).is_none());
        assert!(decode_binding_payload(&json!({"nonce": nonce, "op": "x"}).to_string(), &nonce).is_none());
        assert!(decode_binding_payload(&json!({"nonce": nonce, "op": "hello", "extra": 1}).to_string(), &nonce).is_none());
        assert!(decode_binding_payload(&json!([nonce, "hello"]).to_string(), &nonce).is_none());
        assert!(decode_binding_payload(
            &format!("{{\"nonce\":\"{nonce}\",\"op\":\"hello\",\"p\":\"{}\"}}", "x".repeat(MAX_SHIM_PAYLOAD_BYTES)),
            &nonce
        )
        .is_none());
        assert!(is_binding_name(&format!("b{}", "0".repeat(32))));
        assert!(!is_binding_name(&"0".repeat(33)));
    }

    #[test]
    fn op_params() {
        let hello = json!({"steamBuild": "11272995", "bundler": "vite",
                           "contract": {"ok": false, "missing": ["Apps.X"], "arity": [{"method": "Apps.Y", "expected": 2, "actual": 1}]}});
        assert!(normalize_op_params("hello", &hello).is_ok());
        let mut bad = hello.clone();
        bad["contract"]["arity"][0]["expected"] = json!([1, 2]);
        assert!(normalize_op_params("hello", &bad).is_err());
        assert!(normalize_op_params("shim.result", &json!({"id": 4, "ok": true, "v": null})).is_ok());
        assert!(normalize_op_params("shim.result", &json!({"id": 4, "ok": false})).is_err());
        assert!(normalize_op_params("shim.event", &json!({"name": "app.started", "payload": {"appid": 570}})).is_ok());
        assert!(normalize_op_params("shim.event", &json!({"name": "steam.suspend", "payload": {}})).is_ok());
        assert!(normalize_op_params("shim.event", &json!({"name": "battery.changed", "payload": {}})).is_err());
        // gamePage.closed is host-internal and carries the app whose page was left.
        assert!(normalize_op_params("shim.event", &json!({"name": "gamePage.closed", "payload": {"appid": 570}})).is_ok());
        assert!(normalize_op_params("shim.event", &json!({"name": "gamePage.closed", "payload": {}})).is_err());
        assert!(normalize_op_params("shim.event", &json!({"name": "gamePage.closed", "payload": {"appid": 0}})).is_err());
        assert!(normalize_op_params("shim.event", &json!({"name": "gamePage.closed", "payload": {"appid": 570, "x": 1}})).is_err());
        assert!(crate::caps::HOST_INTERNAL_EVENTS.contains(&"gamePage.closed"));
        assert!(crate::caps::event_spec("gamePage.closed").is_err(), "never a plugin event");
        assert!(normalize_op_params("l3.health", &json!({"point": "theme", "ok": true})).is_err());
        // ui.paint (§6.8 rule 15): known kinds only, `inst` exactly when not a modal, nothing else
        let paint = |extra: Value| {
            let mut p = json!({"plugin": "io.github.alice.notes", "surface": "gamePageSection", "id": "s", "inst": 3, "drops": [{"kind": "blend", "n": 2}]});
            p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            normalize_op_params("ui.paint", &p)
        };
        assert_eq!(paint(json!({"slowMs": 340})).unwrap()["slowMs"], 340);
        assert!(paint(json!({})).unwrap().get("slowMs").is_none());
        assert!(paint(json!({"drops": [{"kind": "everything", "n": 1}]})).is_err());
        assert!(paint(json!({"drops": [{"kind": "blend", "n": -1}]})).is_err());
        assert!(paint(json!({"surface": "modal"})).is_err(), "a modal has no inst");
        assert!(paint(json!({"x": 1})).is_err());
        let id = "io.github.alice.notes";
        assert!(normalize_op_params("media.get", &json!({"plugin": id, "url": "asset:assets/icon.png"})).is_ok());
        assert!(normalize_op_params("media.get", &json!({"plugin": id, "url": "asset:main.js"})).is_err());
        assert!(normalize_op_params("media.get", &json!({"plugin": id, "url": format!("data-sha256:{}", "f".repeat(64))})).is_ok());
        assert!(normalize_op_params("media.get", &json!({"plugin": id, "url": "https://cdn.example.com/a.png"})).is_ok());
        assert!(normalize_op_params("media.get", &json!({"plugin": id, "url": "file:///etc/passwd"})).is_err());
        assert!(normalize_op_params("plugin.instructions", &json!({"plugin": id})).is_ok());
        assert!(normalize_op_params("copy.done", &json!({"plugin": id})).is_ok());
        assert!(normalize_op_params("copy.done", &json!({"plugin": id, "text": "x"})).is_err());
        assert!(normalize_op_params("copy.done", &json!({})).is_err());
        assert!(normalize_op_params("surface.open", &json!({"plugin": id, "surface": "quickAccessTab", "id": "qam", "ctx": {}})).is_ok());
    }

    #[test]
    fn host_pushes() {
        let id = "io.github.alice.notes";
        assert!(check_host_push("shim.call", &json!({"id": 1, "method": "Apps.GetX", "args": []})).is_ok());
        assert!(check_host_push("shim.internal", &json!({"id": 1, "op": "launchOptions.set", "appid": 570, "text": "%command%"})).is_ok());
        assert!(check_host_push("shim.internal", &json!({"id": 1, "op": "launchOptions.set", "appid": 570})).is_err());
        assert!(check_host_push("shim.internal", &json!({"id": 1, "op": "launchOptions.get", "appid": 570})).is_ok());
        assert!(check_host_push("shim.internal", &json!({"id": 1, "op": "app.name", "appid": 570})).is_ok());
        assert!(check_host_push("shim.internal", &json!({"id": 1, "op": "app.name", "appid": 570, "text": "x"})).is_err());
        assert!(check_host_push("l3.mounts", &json!({"points": [{"plugin": id, "pluginName": "Notes", "point": "quickAccessTab", "id": "qam", "title": "Notes", "icon": "asset:assets/qam.png"}]})).is_ok());
        assert!(check_host_push(
            "l3.mounts",
            &json!({"points": [{"plugin": id, "pluginName": "Notes", "point": "theme", "id": "x", "title": "X"}]})
        )
        .is_err());
        assert!(check_host_push("modal.closed", &json!({"plugin": id, "modalId": "m:1"})).is_ok());
        assert!(check_host_push("sideMenus.close", &json!({})).is_ok());
        assert!(check_host_push("sideMenus.close", &json!({"x": 1})).is_err());
        assert!(check_host_push("nope", &json!({})).is_err());
        for tree in ["surface.tree", "modal.open", "styles", "surface.open"] {
            assert_eq!(host_message_limit(tree), MAX_TREE_PUSH_BYTES, "{tree}");
        }
        assert_eq!(host_message_limit("media.get"), MAX_MEDIA_RESPONSE_BYTES);
        assert_eq!(host_message_limit("l3.mounts"), MAX_HOST_MESSAGE_BYTES);
        assert_eq!(host_message_limit("ui.event"), MAX_HOST_MESSAGE_BYTES);
    }
}
