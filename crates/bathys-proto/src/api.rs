// SPDX-License-Identifier: MIT
//! hostd API (§8): WebSocket messages, op names, typed params/results, pushes, access rules, TCP
//! request checks and the host settings object.
//!
//! Wire forms (§8.2):
//! * request `{"id":1,"op":"plugins.list","p":{}}` ([`Request`]);
//! * response `{"id":1,"ok":true,"v":…}` / `{"id":1,"ok":false,"e":{code,message}}` ([`Response`]);
//! * server push `{"ev":"<name>","p":{…}}` ([`Push`]).
//!
//! Every op has a marker type in [`ops`] implementing [`Op`], with its param and result types.
//! Error codes are the §5.2 set ([`ErrorCode`]): unknown op or bad params → `EINVAL`, an op (or
//! setting) the client may not use → `EPERM`. The shim does not use this API: it talks to hostd
//! over CDP only ([`crate::shim`]).

use std::collections::{BTreeMap, BTreeSet};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::consent::ConsentLine;
use crate::layers::{LayerState, Robustness, SurfaceStatus};
use crate::manifest::{
    CommandDef, ConsentChange, ConsentField, Contributes, GamePageSectionDef, Instruction, LookDef, Manifest, MediaGroups, MenuEntryDef,
    PanelDef, Permission, PluginId, QuickAccessTabDef, RouteDef, SettingDef, Surface, SurfaceKind,
};
use crate::rpc::broker::{Empty, Opened};
use crate::rpc::{AppId, ErrorCode, FocusCtx, LogLevel, Outcome, RpcError};
use crate::store::CatalogEntry;
use crate::strict::NullRule;
use crate::ui::HandlerId;

/// WebSocket endpoint path (unix socket and TCP).
pub const WS_PATH: &str = "/api/ws";
/// Query parameter carrying the token on the first page load (§8.1).
pub const TOKEN_QUERY_PARAM: &str = "token";
/// The WebSocket subprotocol of the hostd API (§8.1). A TCP client that offers
/// [`WS_TOKEN_PROTOCOL_PREFIX`]`<token>` must offer this one too: hostd selects it, so the token
/// is never echoed in the 101 response. There is no session cookie (browsers send a 127.0.0.1
/// cookie to every port), so the upgrade carries the token this way.
pub const WS_PROTOCOL: &str = "bathysphere.v1";
/// The WebSocket subprotocol that carries a TCP client's token: `bathysphere.token.<token>`,
/// offered next to [`WS_PROTOCOL`] (browsers cannot set headers on an upgrade, §8.1).
pub const WS_TOKEN_PROTOCOL_PREFIX: &str = "bathysphere.token.";
/// The `Origin` hostd's TCP listeners always reject (Steam's page, §7.1).
pub const STEAM_PAGE_ORIGIN: &str = "https://steamloopback.host";
/// Lifetime of a remote pairing code (§8.5: 2 minutes).
pub const PAIRING_CODE_TTL_MS: u64 = 2 * 60 * 1000;
/// Digits of a pairing code.
pub const PAIRING_CODE_DIGITS: usize = 6;
/// A pairing code is spent after this many wrong tries.
pub const PAIRING_MAX_WRONG: u32 = 5;
/// `remote.pair.complete` attempts per minute on the LAN port.
pub const PAIRING_ATTEMPTS_PER_MINUTE: u32 = 10;
/// Device tokens expire after 30 days unused.
pub const DEVICE_TOKEN_IDLE_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// `Referrer-Policy` of the web UI pages.
pub const REFERRER_POLICY: &str = "no-referrer";
/// `X-Frame-Options` of the web UI pages.
pub const X_FRAME_OPTIONS: &str = "DENY";
/// `Cross-Origin-Resource-Policy` of every TCP response.
pub const CORP: &str = "same-origin";
/// `Content-Security-Policy` of assets and media.
pub const ASSET_CSP: &str = "sandbox; default-src 'none'";
/// Paths the LAN port serves (prefixes ending in `/` cover everything below).
pub const LAN_PATHS: &[&str] = &["/", "/app/", "/plugin-assets/", "/media/", "/api/ws"];

/// The `Content-Security-Policy` of `/` and `/app/*` (§8.1). `media-src` and `connect-src` list
/// the https origin of each `@steam-media` member: the web UI's DASH player fetches manifests and
/// segments from them (`connect-src`) and plays them through Media Source Extensions (`blob:` in
/// `media-src`).
pub fn web_ui_csp(groups: &MediaGroups) -> String {
    let media: Vec<String> =
        groups.members(crate::manifest::STEAM_MEDIA).unwrap_or_default().iter().map(|h| format!("https://{h}")).collect();
    let origins = media.join(" ");
    format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; media-src blob: {origins}; \
         connect-src 'self' {origins}; font-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )
}

/// May the LAN port serve `path` (§8.1)?
pub fn lan_path_allowed(path: &str) -> bool {
    path == "/" || path == "/api/ws" || ["/app/", "/plugin-assets/", "/media/"].iter().any(|p| path.starts_with(p))
}

/// The TCP port a request arrived on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TcpPort {
    /// `127.0.0.1:33771`, http.
    Loopback,
    /// `0.0.0.0:33772`, https.
    Lan,
}

impl TcpPort {
    /// The port the listener binds in production ([`crate::paths::TCP_PORT`],
    /// [`crate::paths::REMOTE_PORT`]).
    pub const fn default_port(self) -> u16 {
        match self {
            TcpPort::Loopback => crate::paths::TCP_PORT,
            TcpPort::Lan => crate::paths::REMOTE_PORT,
        }
    }

    /// `http` on the loopback port, `https` on the LAN port.
    pub const fn scheme(self) -> &'static str {
        match self {
            TcpPort::Loopback => "http",
            TcpPort::Lan => "https",
        }
    }
}

/// Check `Host` and `Origin` of a TCP request (§8.1) that arrived on the listener `port` bound to
/// `bound_port` (33771 and 33772 in production, [`TcpPort::default_port`]; tests bind ephemeral
/// ports): `Host` must be `127.0.0.1:<bound_port>` on the loopback port, or one of `lan_ips` (the
/// device's interface addresses, IPv6 in brackets) with `:<bound_port>` on the LAN port; `Origin`
/// must be absent or equal the scheme and `Host` of the request, and is never Steam's page.
/// Failures are 403 (`EPERM`).
pub fn check_tcp_request(
    port: TcpPort,
    bound_port: u16,
    host: Option<&str>,
    origin: Option<&str>,
    lan_ips: &[&str],
) -> Result<(), RpcError> {
    let deny = |why: &str| Err(RpcError::new(ErrorCode::Eperm, why.to_owned()));
    let Some(host) = host else { return deny("missing Host") };
    let suffix = format!(":{bound_port}");
    let scheme = port.scheme();
    let ok_host = match port {
        TcpPort::Loopback => host.strip_suffix(suffix.as_str()) == Some("127.0.0.1"),
        TcpPort::Lan => host.strip_suffix(suffix.as_str()).is_some_and(|ip| lan_ips.contains(&ip)),
    };
    if !ok_host {
        return deny("Host does not name this listener");
    }
    if let Some(o) = origin {
        if o == STEAM_PAGE_ORIGIN || o != format!("{scheme}://{host}") {
            return deny("Origin does not match");
        }
    }
    Ok(())
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

// ---------------------------------------------------------------------------------------------
// Envelopes
// ---------------------------------------------------------------------------------------------

/// Client → hostd request. Strict: only `id` (0..2^53−1), `op` and `p` (absent → `{}`).
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// Request id, echoed in the response.
    pub id: u64,
    /// Op name ([`ops`]).
    pub op: String,
    /// Params (`{}` when absent; decoded per op, `EINVAL` if not an object).
    pub p: Value,
}

impl Request {
    /// Build a typed request.
    pub fn new<O: Op>(id: u64, params: &O::Params) -> Result<Request, RpcError> {
        let p = serde_json::to_value(params).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string()))?;
        Ok(Request { id, op: O::NAME.to_owned(), p })
    }

    /// Decode the params as those of op `O` (`EINVAL` on mismatch).
    pub fn params<O: Op>(&self) -> Result<O::Params, RpcError> {
        parse_params::<O>(&self.p)
    }
}

impl Serialize for Request {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = Map::new();
        m.insert("id".into(), self.id.into());
        m.insert("op".into(), Value::String(self.op.clone()));
        m.insert("p".into(), self.p.clone());
        m.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Request {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let m = Map::<String, Value>::deserialize(d)?;
        let e = crate::rpc::Env { m: &m, kind: "request" };
        (|| -> Result<Request, String> {
            e.only(&["id", "op", "p"])?;
            Ok(Request { id: e.id("id")?, op: e.string("op")?, p: e.params() })
        })()
        .map_err(serde::de::Error::custom)
    }
}

/// hostd → client response.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// The request id.
    pub id: u64,
    /// Value or error.
    pub outcome: Outcome,
}

impl Response {
    /// Successful response.
    pub fn ok(id: u64, v: Value) -> Response {
        Response { id, outcome: Outcome::Ok(v) }
    }

    /// Error response.
    pub fn err(id: u64, code: ErrorCode, message: impl Into<String>) -> Response {
        Response { id, outcome: Outcome::Err(RpcError::new(code, message)) }
    }

    /// Successful response for op `O` with a typed result.
    pub fn result<O: Op>(id: u64, r: &O::Result) -> Response {
        Response { id, outcome: Outcome::from_serialize(r) }
    }
}

impl Serialize for Response {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = Map::new();
        m.insert("id".into(), self.id.into());
        self.outcome.put(&mut m);
        m.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Response {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let m = Map::<String, Value>::deserialize(d)?;
        let e = crate::rpc::Env { m: &m, kind: "response" };
        (|| -> Result<Response, String> {
            e.only(&["id", "ok", "v", "e"])?;
            Ok(Response { id: e.id("id")?, outcome: Outcome::take(&m)? })
        })()
        .map_err(serde::de::Error::custom)
    }
}

/// hostd → client push. Strict: only `ev` and `p` (an object).
#[derive(Debug, Clone, PartialEq)]
pub struct Push {
    /// Event name ([`push_names`]).
    pub ev: String,
    /// Payload.
    pub p: Value,
}

impl Push {
    /// Build a push from a serializable payload.
    pub fn new<T: Serialize>(ev: &str, payload: &T) -> Push {
        Push { ev: ev.to_owned(), p: serde_json::to_value(payload).unwrap_or_else(|_| empty_object()) }
    }
}

impl Serialize for Push {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = Map::new();
        m.insert("ev".into(), Value::String(self.ev.clone()));
        m.insert("p".into(), self.p.clone());
        m.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Push {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let m = Map::<String, Value>::deserialize(d)?;
        let e = crate::rpc::Env { m: &m, kind: "push" };
        (|| -> Result<Push, String> {
            e.only(&["ev", "p"])?;
            let p = e.get("p")?.clone();
            if !p.is_object() {
                return Err("`p` must be an object".into());
            }
            Ok(Push { ev: e.string("ev")?, p })
        })()
        .map_err(serde::de::Error::custom)
    }
}

/// Anything hostd sends: a response (has `id`) or a push (has `ev`).
#[derive(Debug, Clone, PartialEq)]
pub enum ServerMessage {
    /// Response.
    Response(Response),
    /// Push.
    Push(Push),
}

impl Serialize for ServerMessage {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            ServerMessage::Response(r) => r.serialize(s),
            ServerMessage::Push(p) => p.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for ServerMessage {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        if v.get("ev").is_some() {
            serde_json::from_value(v).map(ServerMessage::Push).map_err(serde::de::Error::custom)
        } else {
            serde_json::from_value(v).map(ServerMessage::Response).map_err(serde::de::Error::custom)
        }
    }
}

/// Where `null` is allowed in op params.
pub fn param_null_rules(op: &str) -> &'static [NullRule] {
    match op {
        // `catalogUrl` and `overlay.chord` take `null`; the key decides (HostSettings::set).
        op_names::SETTINGS_SET | op_names::DIALOG_ANSWER => &[NullRule::Below("/value")],
        _ => &[],
    }
}

/// Decode `p` for op `O`: an object (absent `p` is `{}` at the envelope), `null` only where §8.2
/// allows it, no unknown or mistyped field, plus the op's static checks. Errors are `EINVAL`.
pub fn parse_params<O: Op>(p: &Value) -> Result<O::Params, RpcError> {
    let bad = |e: String| RpcError::new(ErrorCode::Einval, format!("invalid params for `{}`: {e}", O::NAME));
    crate::strict::params_object(p).map_err(|e| bad(e.into()))?;
    crate::strict::check_nulls(p, param_null_rules(O::NAME)).map_err(bad)?;
    let v: O::Params = serde_json::from_value(p.clone()).map_err(|e| bad(e.to_string()))?;
    v.check().map_err(|e| bad(e.message))?;
    Ok(v)
}

/// Static checks on decoded op params.
pub trait Check {
    /// `Ok` when the params obey every rule that needs no host state.
    fn check(&self) -> Result<(), RpcError> {
        Ok(())
    }
}

impl Check for Empty {}

// ---------------------------------------------------------------------------------------------
// Clients and access
// ---------------------------------------------------------------------------------------------

/// `hello.client`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClientKind {
    /// `bathys` CLI (unix socket).
    Cli,
    /// Overlay window (unix socket).
    Overlay,
    /// Home app (unix socket).
    Home,
    /// Web UI (TCP, local or remote).
    Web,
}

impl ClientKind {
    /// Kinds that may be trusted when connected over the unix socket with matching peer uid.
    pub const fn can_be_trusted(self) -> bool {
        matches!(self, ClientKind::Cli | ClientKind::Overlay | ClientKind::Home)
    }
}

/// How a client is connected (§8.1, §8.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClientClass {
    /// Unix socket, peer uid = hostd uid, kind cli/overlay/home.
    Trusted,
    /// TCP on 127.0.0.1 with the token (the web UI on the device; no cookie, §8.1).
    Local,
    /// A paired remote device on the LAN port (device token).
    Remote,
    /// An unpaired connection on the LAN port (may only complete pairing).
    Unpaired,
}

/// Who may use an op.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Access {
    /// Any authenticated client (`settings.set` additionally checks the key, `install.start` the
    /// source).
    Any,
    /// Trusted clients only.
    Trusted,
    /// Authenticated clients other than remote devices.
    NotRemote,
    /// Trusted clients only (and so never remote devices).
    TrustedNotRemote,
    /// Unpaired connections on the LAN port completing pairing.
    Pairing,
}

/// Op names (§8.2).
pub mod op_names {
    /// `hello`
    pub const HELLO: &str = "hello";
    /// `health`
    pub const HEALTH: &str = "health";
    /// `plugins.list`
    pub const PLUGINS_LIST: &str = "plugins.list";
    /// `plugin.enable`
    pub const PLUGIN_ENABLE: &str = "plugin.enable";
    /// `plugin.disable`
    pub const PLUGIN_DISABLE: &str = "plugin.disable";
    /// `plugin.uninstall`
    pub const PLUGIN_UNINSTALL: &str = "plugin.uninstall";
    /// `plugin.rollback`
    pub const PLUGIN_ROLLBACK: &str = "plugin.rollback";
    /// `plugin.settings.get`
    pub const PLUGIN_SETTINGS_GET: &str = "plugin.settings.get";
    /// `plugin.settings.set`
    pub const PLUGIN_SETTINGS_SET: &str = "plugin.settings.set";
    /// `plugin.logs`
    pub const PLUGIN_LOGS: &str = "plugin.logs";
    /// `install.start`
    pub const INSTALL_START: &str = "install.start";
    /// `consent.answer`
    pub const CONSENT_ANSWER: &str = "consent.answer";
    /// `consent.pending`
    pub const CONSENT_PENDING: &str = "consent.pending";
    /// `update.check`
    pub const UPDATE_CHECK: &str = "update.check";
    /// `update.apply`
    pub const UPDATE_APPLY: &str = "update.apply";
    /// `store.catalog`
    pub const STORE_CATALOG: &str = "store.catalog";
    /// `store.search`
    pub const STORE_SEARCH: &str = "store.search";
    /// `surface.open`
    pub const SURFACE_OPEN: &str = "surface.open";
    /// `surface.close`
    pub const SURFACE_CLOSE: &str = "surface.close";
    /// `ui.event`
    pub const UI_EVENT: &str = "ui.event";
    /// `ui.setting`
    pub const UI_SETTING: &str = "ui.setting";
    /// `link.open`
    pub const LINK_OPEN: &str = "link.open";
    /// `copy.done` (a renderer copied text of a host Copy button)
    pub const COPY_DONE: &str = "copy.done";
    /// `dialog.answer`
    pub const DIALOG_ANSWER: &str = "dialog.answer";
    /// `command.run`
    pub const COMMAND_RUN: &str = "command.run";
    /// `menu.run`
    pub const MENU_RUN: &str = "menu.run";
    /// `settings.get`
    pub const SETTINGS_GET: &str = "settings.get";
    /// `settings.set`
    pub const SETTINGS_SET: &str = "settings.set";
    /// `safemode.set`
    pub const SAFEMODE_SET: &str = "safemode.set";
    /// `overlay.toggle`
    pub const OVERLAY_TOGGLE: &str = "overlay.toggle";
    /// `overlay.show`
    pub const OVERLAY_SHOW: &str = "overlay.show";
    /// `overlay.hide`
    pub const OVERLAY_HIDE: &str = "overlay.hide";
    /// `steam.restart`
    pub const STEAM_RESTART: &str = "steam.restart";
    /// `remote.pair.start`
    pub const REMOTE_PAIR_START: &str = "remote.pair.start";
    /// `remote.pair.complete`
    pub const REMOTE_PAIR_COMPLETE: &str = "remote.pair.complete";
    /// `remote.devices`
    pub const REMOTE_DEVICES: &str = "remote.devices";
    /// `remote.revoke`
    pub const REMOTE_REVOKE: &str = "remote.revoke";
    /// `doctor.run`
    pub const DOCTOR_RUN: &str = "doctor.run";
    /// `doctor.status`
    pub const DOCTOR_STATUS: &str = "doctor.status";
    /// `doctor.answer`
    pub const DOCTOR_ANSWER: &str = "doctor.answer";
    /// `hardware.state` (Phase H)
    pub const HARDWARE_STATE: &str = "hardware.state";
    /// `hardware.release` (Phase H, trusted)
    pub const HARDWARE_RELEASE: &str = "hardware.release";
    /// `hardware.takeControl` (Phase H, trusted)
    pub const HARDWARE_TAKE_CONTROL: &str = "hardware.takeControl";
    /// `hardware.lease.move` (Phase H, trusted)
    pub const HARDWARE_LEASE_MOVE: &str = "hardware.lease.move";
    /// `hardware.confirm.reset` (Phase H, trusted)
    pub const HARDWARE_CONFIRM_RESET: &str = "hardware.confirm.reset";
    /// `actions.list` (Phase D, trusted)
    pub const ACTIONS_LIST: &str = "actions.list";
    /// `actions.forget` (Phase D, trusted)
    pub const ACTIONS_FORGET: &str = "actions.forget";

    /// The ops listed in §8.2, in order.
    pub const SPEC_OPS: &[&str] = &[
        HELLO,
        HEALTH,
        PLUGINS_LIST,
        PLUGIN_ENABLE,
        PLUGIN_DISABLE,
        PLUGIN_UNINSTALL,
        PLUGIN_ROLLBACK,
        PLUGIN_SETTINGS_GET,
        PLUGIN_SETTINGS_SET,
        PLUGIN_LOGS,
        INSTALL_START,
        CONSENT_ANSWER,
        CONSENT_PENDING,
        UPDATE_CHECK,
        UPDATE_APPLY,
        STORE_CATALOG,
        STORE_SEARCH,
        SURFACE_OPEN,
        SURFACE_CLOSE,
        UI_EVENT,
        UI_SETTING,
        LINK_OPEN,
        COPY_DONE,
        DIALOG_ANSWER,
        COMMAND_RUN,
        MENU_RUN,
        SETTINGS_GET,
        SETTINGS_SET,
        SAFEMODE_SET,
        OVERLAY_TOGGLE,
        OVERLAY_SHOW,
        OVERLAY_HIDE,
        STEAM_RESTART,
        REMOTE_PAIR_START,
        REMOTE_PAIR_COMPLETE,
        REMOTE_DEVICES,
        REMOTE_REVOKE,
        DOCTOR_RUN,
        DOCTOR_STATUS,
        DOCTOR_ANSWER,
        HARDWARE_STATE,
        HARDWARE_RELEASE,
        HARDWARE_TAKE_CONTROL,
        HARDWARE_LEASE_MOVE,
        HARDWARE_CONFIRM_RESET,
        ACTIONS_LIST,
        ACTIONS_FORGET,
    ];
}

/// Push event names (§8.2).
pub mod push_names {
    /// `surface.tree {plugin, surface, id, inst, tree}`
    pub const SURFACE_TREE: &str = "surface.tree";
    /// `toast {plugin, pluginName, title, body?}`
    pub const TOAST: &str = "toast";
    /// `plugins.changed {}`
    pub const PLUGINS_CHANGED: &str = "plugins.changed";
    /// `health.changed {}`
    pub const HEALTH_CHANGED: &str = "health.changed";
    /// `consent.request {ConsentRequest}` (trusted clients only)
    pub const CONSENT_REQUEST: &str = "consent.request";
    /// `overlay.visibility {shown}`
    pub const OVERLAY_VISIBILITY: &str = "overlay.visibility";
    /// `dialog.open {…}` (the target connection only)
    pub const DIALOG_OPEN: &str = "dialog.open";
    /// `dialog.closed {dialogId}`
    pub const DIALOG_CLOSED: &str = "dialog.closed";
    /// `modal.open {…}` (the target connection only)
    pub const MODAL_OPEN: &str = "modal.open";
    /// `modal.closed {plugin, modalId}`
    pub const MODAL_CLOSED: &str = "modal.closed";
    /// `doctor.progress {runId, id, status}` (trusted clients only)
    pub const DOCTOR_PROGRESS: &str = "doctor.progress";
    /// `hardware.changed {knob}` (Phase H)
    pub const HARDWARE_CHANGED: &str = "hardware.changed";
    /// `consent.resolved {consentId, accepted}` (the consent's outcome)
    pub const CONSENT_RESOLVED: &str = "consent.resolved";
    /// `route.open {plugin, id}` (Phase D: the target connection only, §5.6)
    pub const ROUTE_OPEN: &str = "route.open";
    /// `route.close {plugin, id}` (Phase D: the connections showing the page, §5.6)
    pub const ROUTE_CLOSE: &str = "route.close";

    /// The pushes listed in §8.2, in order.
    pub const ALL: &[&str] = &[
        SURFACE_TREE,
        TOAST,
        PLUGINS_CHANGED,
        HEALTH_CHANGED,
        CONSENT_REQUEST,
        OVERLAY_VISIBILITY,
        DIALOG_OPEN,
        DIALOG_CLOSED,
        MODAL_OPEN,
        MODAL_CLOSED,
        DOCTOR_PROGRESS,
        HARDWARE_CHANGED,
        CONSENT_RESOLVED,
        ROUTE_OPEN,
        ROUTE_CLOSE,
    ];

    /// May a client of this class receive push `ev` at all? (`dialog.*` and `modal.*` also go
    /// only to their target connection, which hostd tracks.)
    pub fn receivable(ev: &str, class: super::ClientClass) -> bool {
        match ev {
            CONSENT_REQUEST | DOCTOR_PROGRESS => class == super::ClientClass::Trusted,
            _ => class != super::ClientClass::Unpaired && ALL.contains(&ev),
        }
    }
}

/// Who may use `op`; `None` for unknown ops.
pub fn op_access(op: &str) -> Option<Access> {
    use op_names::*;
    Some(match op {
        CONSENT_ANSWER
        | CONSENT_PENDING
        | STEAM_RESTART
        | SAFEMODE_SET
        | REMOTE_PAIR_START
        | REMOTE_REVOKE
        | DOCTOR_RUN
        | DOCTOR_STATUS
        | DOCTOR_ANSWER
        | HARDWARE_RELEASE
        | HARDWARE_TAKE_CONTROL
        | HARDWARE_LEASE_MOVE
        | HARDWARE_CONFIRM_RESET
        | ACTIONS_LIST
        | ACTIONS_FORGET => Access::Trusted,
        PLUGIN_ROLLBACK => Access::TrustedNotRemote,
        REMOTE_DEVICES | INSTALL_START | PLUGIN_UNINSTALL | PLUGIN_ENABLE | UPDATE_APPLY | SETTINGS_SET => Access::NotRemote,
        REMOTE_PAIR_COMPLETE => Access::Pairing,
        _ if SPEC_OPS.contains(&op) => Access::Any,
        _ => return None,
    })
}

/// Ops accepted only from the connection that has the surface instance (or modal) open, or that
/// received the dialog (§8.2; hostd tracks the connections, else `EPERM`).
pub const CONNECTION_BOUND_OPS: &[&str] =
    &[op_names::UI_EVENT, op_names::UI_SETTING, op_names::LINK_OPEN, op_names::SURFACE_CLOSE, op_names::DIALOG_ANSWER];

/// Access check for one request (§8.2): unknown op → `EINVAL`; an op, a setting key, a file
/// install or a `homeAppid` this client may not use → `EPERM`. `p` is only inspected for
/// `settings.set`, `install.start` and `hello`; params whose deciding field cannot be read are
/// refused with `EINVAL` before any decoding could read them differently.
pub fn check_access(op: &str, class: ClientClass, p: &Value) -> Result<(), RpcError> {
    let Some(access) = op_access(op) else {
        return Err(RpcError::new(ErrorCode::Einval, format!("unknown op `{op}`")));
    };
    let deny = |why: &str| Err(RpcError::new(ErrorCode::Eperm, format!("`{op}` {why}")));
    if class == ClientClass::Unpaired && access != Access::Pairing {
        return deny("needs a paired device or a local client");
    }
    match access {
        Access::Any => {}
        Access::Pairing if class != ClientClass::Unpaired => return deny("is only for unpaired devices on the LAN port"),
        Access::Pairing => {}
        Access::Trusted | Access::TrustedNotRemote if class != ClientClass::Trusted => {
            return deny("needs a trusted client (Home, the overlay or the CLI on this device)")
        }
        Access::NotRemote if class == ClientClass::Remote => return deny("is not available to remote devices"),
        _ => {}
    }
    let field = |k: &str| p.as_object().and_then(|m| m.get(k));
    match op {
        op_names::SETTINGS_SET if class != ClientClass::Trusted => {
            let Some(key) = field("key").and_then(Value::as_str) else {
                return Err(RpcError::new(ErrorCode::Einval, "`settings.set` needs params {key, value}"));
            };
            if HostSettings::key_requires_trusted(key) {
                return Err(RpcError::new(ErrorCode::Eperm, format!("setting `{key}` needs a trusted client")));
            }
        }
        op_names::INSTALL_START if class != ClientClass::Trusted => match field("source").and_then(Value::as_str) {
            Some("catalog") => {}
            Some("file") => return deny("from a file needs a trusted client"),
            _ => return Err(RpcError::new(ErrorCode::Einval, "`install.start` needs a `source`")),
        },
        op_names::HELLO if field("homeAppid").is_some() => {
            let home = field("client").and_then(Value::as_str) == Some("home");
            if !home || class != ClientClass::Trusted {
                return deny("accepts `homeAppid` only from Home");
            }
        }
        _ => {}
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// hello, health
// ---------------------------------------------------------------------------------------------

/// `hello` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelloParams {
    /// Client kind.
    pub client: ClientKind,
    /// Client version.
    pub version: String,
    /// Home's own shortcut appid (Home only; Home's shortcut is never an app, §8.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_appid: Option<AppId>,
}

impl Check for HelloParams {
    fn check(&self) -> Result<(), RpcError> {
        if self.home_appid.is_some() && self.client != ClientKind::Home {
            return Err(RpcError::invalid("`homeAppid` is only for client `home`"));
        }
        Ok(())
    }
}

/// `hello` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelloResult {
    /// hostd version.
    pub host_version: String,
    /// Host API version (`1.1.0`).
    pub api: String,
    /// Is this connection trusted (may answer consent)?
    pub trusted: bool,
}

/// Health of one layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerHealth {
    /// State.
    pub state: LayerState,
    /// Why (for anything but `ok`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Health of all layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayersHealth {
    /// L0.
    pub l0: LayerHealth,
    /// L1.
    pub l1: LayerHealth,
    /// L2.
    pub l2: LayerHealth,
    /// L3.
    pub l3: LayerHealth,
}

/// Sandbox isolation (§5.1 `IsolationReport`; the `BATHYS-ISOLATION` line plus hostd's `cgroup`
/// and `reason`). Field names are snake_case, as in the stderr line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsolationReport {
    /// Started inside bubblewrap.
    pub bwrap: bool,
    /// Landlock ABI applied, if any.
    pub landlock_abi: Option<u32>,
    /// seccomp filter applied.
    pub seccomp: bool,
    /// The cgroup scope limits applied.
    pub cgroup: bool,
    /// The probes and why isolation is reduced, if it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Kernel probes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KernelHealth {
    /// Landlock ABI, `null` when Landlock is absent.
    pub landlock_abi: Option<u32>,
    /// `/sys/kernel/security/lsm`.
    pub lsm: Vec<String>,
    /// Unprivileged user namespaces usable.
    pub userns: bool,
}

/// Steam state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SteamHealth {
    /// Steam is running.
    pub running: bool,
    /// The CLSTAMP read from `steamui/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// Seconds since Steam's main process started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uptime_s: Option<u64>,
}

/// gamescope state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GamescopeHealth {
    /// In a gamescope session.
    pub present: bool,
    /// `gamescope_action_binding` available (chord trigger).
    pub action_binding: bool,
}

/// Is steamos-manager on the session bus?
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    /// Present.
    Present,
    /// Absent.
    Absent,
}

/// Where a steamos-manager interface is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// By steamos-manager itself.
    Local,
    /// Relayed from a remote.
    Remote,
}

/// One hardware interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareInterface {
    /// Interface name (`TdpLimit1` …).
    pub name: String,
    /// Backend.
    pub backend: Backend,
    /// The relaying remote's bus name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

/// Hardware interfaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HardwareHealth {
    /// steamos-manager present.
    pub steamos_manager: Presence,
    /// Its interfaces.
    pub interfaces: Vec<HardwareInterface>,
    /// power-profiles-daemon (or tuned-ppd).
    pub ppd: PpdPresence,
    /// The Hw1 provider (Phase H), if one is installed.
    pub provider: Option<ProviderHealth>,
    /// Other power daemons, and whether they authenticate writers.
    pub daemons: Vec<DaemonHealth>,
    /// Every knob (as `system.hardware.get`, with bus names and plugin ids).
    pub knobs: Vec<HostKnob>,
    /// Problems the hardware probes found (Home lists them), at most
    /// [`MAX_HARDWARE_WARNINGS`] of at most [`MAX_HARDWARE_WARNING_CHARS`] characters; absent
    /// when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "de_hardware_warnings")]
    pub warnings: Vec<String>,
}

/// At most this many `health.hardware.warnings` …
pub const MAX_HARDWARE_WARNINGS: usize = 8;
/// … of at most this many characters each.
pub const MAX_HARDWARE_WARNING_CHARS: usize = 300;

fn de_hardware_warnings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let w = Vec::<String>::deserialize(d)?;
    if w.len() > MAX_HARDWARE_WARNINGS {
        return Err(serde::de::Error::custom(format!("at most {MAX_HARDWARE_WARNINGS} hardware warnings")));
    }
    if w.iter().any(|x| x.is_empty() || x.chars().count() > MAX_HARDWARE_WARNING_CHARS) {
        return Err(serde::de::Error::custom(format!("a hardware warning is 1 to {MAX_HARDWARE_WARNING_CHARS} characters")));
    }
    Ok(w)
}

/// Trim probe warnings to what `health.hardware.warnings` carries: the first
/// [`MAX_HARDWARE_WARNINGS`] non-empty ones, each cut to [`MAX_HARDWARE_WARNING_CHARS`]
/// characters.
pub fn hardware_warnings<S: AsRef<str>>(all: &[S]) -> Vec<String> {
    all.iter()
        .map(AsRef::as_ref)
        .filter(|w| !w.trim().is_empty())
        .take(MAX_HARDWARE_WARNINGS)
        .map(|w| w.chars().take(MAX_HARDWARE_WARNING_CHARS).collect())
        .collect()
}

/// `health.hardware.ppd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PpdPresence {
    /// On the system bus and hostd may hold profiles.
    Present,
    /// Not running.
    Absent,
    /// Running, but polkit does not authorize hostd.
    Unauthorized,
}

/// `health.hardware.provider.grants`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Grants {
    /// Every sysfs grant of the package is in place.
    Ok,
    /// Some are missing.
    Partial,
    /// None are.
    Missing,
}

/// `health.hardware.provider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderHealth {
    /// Its bus name.
    pub bus_name: String,
    /// Name.
    pub name: String,
    /// Version.
    pub version: String,
    /// Hw1 API version.
    pub api: String,
    /// The device entry it serves.
    pub device: String,
    /// State (as `system.hardware.get`).
    pub state: crate::rpc::broker::ProviderState,
    /// Its package's sysfs grants.
    pub grants: Grants,
}

/// `health.hardware.daemons[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DaemonHealth {
    /// Daemon name (from the host table, e.g. `powerstation`, `hhd`).
    pub name: String,
    /// Running.
    pub present: bool,
    /// Authenticates its writers.
    pub authenticated: bool,
}

/// A knob as hostd's trusted clients see it (`health.hardware.knobs`, `hardware.state`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostKnob {
    /// Knob.
    pub knob: crate::hardware::Knob,
    /// Backend ([`crate::hardware::is_backend`]).
    pub backend: String,
    /// The owning bus name (`steam`, `none` or a bus name).
    pub owner: String,
    /// The lease holder's plugin id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<PluginId>,
    /// Co-writers from the conflict table.
    pub co_writers: Vec<String>,
    /// Someone else wrote it since the holder did.
    pub overridden: bool,
    /// The last read-back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read_back: Option<crate::rpc::broker::ReadBack>,
}

/// `hardware.state` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareStateResult {
    /// The Hw1 provider.
    pub provider: Option<ProviderHealth>,
    /// Every knob.
    pub knobs: Vec<HostKnob>,
}

/// `hardware.release`, `hardware.takeControl` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnobParams {
    /// A leased knob.
    pub knob: crate::hardware::Knob,
}

impl Check for KnobParams {
    fn check(&self) -> Result<(), RpcError> {
        if !self.knob.is_leased() {
            return Err(RpcError::invalid(format!("`{}` is not a leased knob", self.knob)));
        }
        Ok(())
    }
}

/// `hardware.lease.move` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseMoveParams {
    /// A leased knob.
    pub knob: crate::hardware::Knob,
    /// The plugin that gets the lease.
    pub plugin: PluginId,
}

impl Check for LeaseMoveParams {
    fn check(&self) -> Result<(), RpcError> {
        KnobParams { knob: self.knob }.check()
    }
}

/// `hardware.confirm.reset` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmResetParams {
    /// Plugin.
    pub plugin: PluginId,
    /// A knob with a host confirm (default: all of the plugin's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knob: Option<crate::hardware::Knob>,
}

impl Check for ConfirmResetParams {
    fn check(&self) -> Result<(), RpcError> {
        match self.knob {
            Some(k) if k.confirm().is_none() => Err(RpcError::invalid(format!("`{k}` has no host confirm"))),
            _ => Ok(()),
        }
    }
}

/// Who created Steam's debug flag file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlagOwner {
    /// hostd (recorded in the install manifest).
    Bathysphere,
    /// Decky.
    Decky,
    /// The user.
    User,
    /// No flag.
    None,
}

/// Steam's debug flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebugFlagHealth {
    /// The flag file exists.
    pub present: bool,
    /// Who made it.
    pub owner: FlagOwner,
}

/// The CDP listener on 8080.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CdpBind {
    /// Loopback only.
    Loopback,
    /// A non-loopback address.
    Any,
    /// Owned by something other than `steamwebhelper` of hostd's uid.
    Foreign,
    /// Not listening.
    Closed,
    /// Not checked.
    Unknown,
}

/// CDP state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CdpHealth {
    /// Listener.
    pub bind: CdpBind,
    /// Steam refused a WebSocket with a foreign `Origin` (`null`: not checked yet).
    pub origin_check: Option<bool>,
    /// Known CDP users detected (`decky` …).
    pub other_clients: Vec<String>,
    /// Dropped binding payloads.
    pub dropped: u64,
}

/// The short-session tracker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartTracker {
    /// Lines in `/tmp/steamos-short-session-tracker`.
    pub lines: u64,
}

/// Web UI state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebHealth {
    /// The TCP listener is bound.
    pub bound: bool,
}

/// Where an L3 data pack came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackSource {
    /// Shipped with hostd.
    Release,
    /// `data/l3/` in developer mode.
    Developer,
}

/// Steam's bundler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bundler {
    /// webpack.
    Webpack,
    /// Vite.
    Vite,
}

/// An L3 point that reports `l3.health` (§7.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum L3Point {
    /// The symbol resolver.
    Resolver,
    /// The game-page slot.
    GamePage,
    /// The Quick Access tab.
    QuickAccessTab,
    /// Library context-menu entries.
    ContextMenu,
    /// Media (video, galleries) in Steam.
    Media,
    /// Full pages in Steam's main window (Phase D, `contributes.routes`).
    Route,
    /// Element trees and plugin CSS (Phase D, §6.8, §6.9): its failure pauses nothing.
    Elements,
    /// The game first on Steam's home screen (`steam.home`).
    HomeSuggestion,
}

/// One point's status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointHealth {
    /// Point.
    pub point: L3Point,
    /// Self-test passed.
    pub ok: bool,
    /// Why not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// L3 state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct L3Health {
    /// CLSTAMP of the matching data pack (`null`: none).
    pub data_pack: Option<String>,
    /// Where the pack came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack_source: Option<PackSource>,
    /// Steam's bundler.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundler: Option<Bundler>,
    /// Point status.
    pub points: Vec<PointHealth>,
    /// Plugins whose element look the frame backstop turned off (§6.8 rule 15) until hostd restarts; absent when
    /// none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub look_off: Vec<LookOff>,
}

/// `health.l3.lookOff[]`: a plugin drawn with §6 trees in Steam because one of its mounts held up a frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LookOff {
    /// Plugin id.
    pub plugin: PluginId,
    /// The frame that tripped the backstop, in ms.
    pub frame_ms: u32,
}

/// `health.media.state`: the media worker (§5.1, §6.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaState {
    /// Not running; it starts on the next image.
    Idle,
    /// Running.
    Running,
    /// Cannot run (`reason` says why); every image draws the placeholder.
    Unavailable,
}

/// `health.media`: the media worker and its counters since hostd started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaHealth {
    /// Worker state.
    pub state: MediaState,
    /// Why it is unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Images re-encoded.
    pub images: u64,
    /// Images refused or failed (bad data, too large, worker errors).
    pub errors: u64,
    /// Images that hit the decode budget.
    pub timeouts: u64,
}

/// `health` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Health {
    /// Per-layer health.
    pub layers: LayersHealth,
    /// Isolation of the last sandbox started (`null` before the first).
    pub isolation: Option<IsolationReport>,
    /// Kernel probes.
    pub kernel: KernelHealth,
    /// Steam.
    pub steam: SteamHealth,
    /// gamescope.
    pub gamescope: GamescopeHealth,
    /// Hardware interfaces.
    pub hardware: HardwareHealth,
    /// Steam's debug flag.
    pub debug_flag: DebugFlagHealth,
    /// CDP.
    pub cdp: CdpHealth,
    /// The short-session tracker.
    pub restart_tracker: RestartTracker,
    /// Web UI.
    pub web: WebHealth,
    /// L3.
    pub l3: L3Health,
    /// Safe mode is on.
    pub safe_mode: bool,
    /// The app of the current focus context (§5.2): the game page Steam shows, else the running
    /// game. Absent when there is none (or an older hostd).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub focus_appid: Option<AppId>,
    /// The media worker (absent from hosts that do not report it).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub media: Option<MediaHealth>,
}

/// Where `null` is allowed in op results.
pub fn result_null_rules(op: &str) -> &'static [NullRule] {
    match op {
        op_names::HEALTH => &[
            NullRule::Field("isolation"),
            NullRule::Field("landlock_abi"),
            NullRule::Field("landlockAbi"),
            NullRule::Field("originCheck"),
            NullRule::Field("dataPack"),
            NullRule::Field("provider"),
        ],
        op_names::HARDWARE_STATE => &[NullRule::Field("provider")],
        op_names::STORE_CATALOG => &[NullRule::Field("fetchedAt")],
        op_names::SETTINGS_GET => &[NullRule::Field("catalogUrl"), NullRule::Field("overlay.chord")],
        op_names::INSTALL_START | op_names::CONSENT_PENDING | op_names::UPDATE_APPLY | op_names::PLUGIN_ROLLBACK => {
            &[NullRule::Field("launchOptions")]
        }
        // The delivered tree is checked by the UI validator (`progress.value` may be null).
        op_names::SURFACE_OPEN => &[NullRule::Tree("/tree")],
        _ => &[],
    }
}

// ---------------------------------------------------------------------------------------------
// Plugins
// ---------------------------------------------------------------------------------------------

/// Plugin lifecycle state in `plugins.list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginState {
    /// Sandbox running.
    Running,
    /// Not running (lazy start).
    Stopped,
    /// Crashed, restarting with backoff.
    Crashed,
    /// Suspended after 5 crashes in 10 minutes.
    Suspended,
    /// Version revoked by the catalog.
    Revoked,
}

/// Where a plugin was installed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageSource {
    /// The TUF catalog.
    Catalog,
    /// A local `.bpk` (developer mode).
    File,
}

/// One surface in `plugins.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceEntry {
    /// Kind.
    pub surface: SurfaceKind,
    /// Contribution id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Live status on this device.
    pub status: SurfaceStatus,
}

/// One instruction step with hostd's `runsCode` flag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepView {
    /// Text.
    pub text: String,
    /// Command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// SHA-256.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// "Downloads or runs code".
    pub runs_code: bool,
}

/// An instruction with hostd's flags (`plugins.list`, shim `plugin.instructions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstructionView {
    /// Id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Administrator command.
    pub admin: bool,
    /// Steps.
    pub steps: Vec<StepView>,
}

impl From<&Instruction> for InstructionView {
    fn from(i: &Instruction) -> Self {
        InstructionView {
            id: i.id.clone(),
            title: i.title.clone(),
            admin: i.admin,
            steps: i
                .steps
                .iter()
                .map(|s| StepView {
                    text: s.text.clone(),
                    command: s.command.clone(),
                    url: s.url.clone(),
                    sha256: s.sha256.clone(),
                    runs_code: s.runs_code(),
                })
                .collect(),
        }
    }
}

/// The manifest's `contributes` as `plugins.list` shows it (instructions with `runsCode`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContributesView {
    /// Panels.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panels: Vec<PanelDef>,
    /// Game-page sections.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub game_page_sections: Vec<GamePageSectionDef>,
    /// Quick Access tabs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quick_access_tabs: Vec<QuickAccessTabDef>,
    /// Library context menu.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub library_context_menu: Vec<MenuEntryDef>,
    /// Commands.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<CommandDef>,
    /// Runs in the background.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    /// Looks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub looks: Vec<LookDef>,
    /// Instructions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instructions: Vec<InstructionView>,
    /// Routes (Phase D).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<RouteDef>,
}

impl From<&Contributes> for ContributesView {
    fn from(c: &Contributes) -> Self {
        ContributesView {
            panels: c.panels.clone(),
            game_page_sections: c.game_page_sections.clone(),
            quick_access_tabs: c.quick_access_tabs.clone(),
            library_context_menu: c.library_context_menu.clone(),
            commands: c.commands.clone(),
            background: c.background,
            looks: c.looks.clone(),
            instructions: c.instructions.iter().map(InstructionView::from).collect(),
            routes: c.routes.clone(),
        }
    }
}

/// One `plugins.list` entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginEntry {
    /// Plugin id.
    pub id: PluginId,
    /// Name.
    pub name: String,
    /// Installed version.
    pub version: String,
    /// Enabled.
    pub enabled: bool,
    /// Lifecycle state.
    pub state: PluginState,
    /// Robustness label.
    pub robustness: Robustness,
    /// Where it came from.
    pub source: PackageSource,
    /// The manifest's `contributes`.
    pub contributes: ContributesView,
    /// Requested permissions.
    pub permissions: Vec<Permission>,
    /// Granted permissions.
    pub granted: Vec<Permission>,
    /// Surfaces with live status.
    pub surfaces: Vec<SurfaceEntry>,
    /// Dropped late replies (§5.2).
    pub late_replies: u64,
    /// The installed manifest's `settings` (the settings form is generated from them, §8.3);
    /// absent when it has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::manifest::deserialize_settings")]
    pub settings: Vec<SettingDef>,
    /// A hostd path that serves the re-encoded manifest `icon` (as [`PluginSummary::icon`]);
    /// absent when the manifest has none.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub icon: Option<String>,
    /// `steam.call` and `steam.store.get` are suspended by the crash breaker (§4);
    /// `plugin.enable` on the enabled plugin lifts it. Absent means false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shim_calls_suspended: bool,
}

/// `{id}` params (`plugin.enable/disable/rollback`, `plugin.settings.get`, `update.apply`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdParams {
    /// Plugin id.
    pub id: PluginId,
}

impl Check for IdParams {}

/// `plugin.uninstall` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UninstallParams {
    /// Plugin id.
    pub id: PluginId,
    /// Also delete the plugin's data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purge: Option<bool>,
}

impl Check for UninstallParams {}

/// `plugin.rollback` and `update.apply` result: the consent to answer first, if any.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaybeConsent {
    /// Set when the change needs new consent (also pushed as `consent.request`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent: Option<Box<ConsentRequest>>,
}

/// `plugin.settings.set` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginSettingsSetParams {
    /// Plugin id.
    pub id: PluginId,
    /// Setting key.
    pub key: String,
    /// New value ([`crate::manifest::SettingDef::check_value`]).
    pub value: Value,
}

impl Check for PluginSettingsSetParams {}

/// `plugin.logs` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginLogsParams {
    /// Plugin id.
    pub id: PluginId,
    /// Number of most recent lines (default: hostd's choice).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u32>,
}

impl Check for PluginLogsParams {}

/// One `plugin.logs` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogEntry {
    /// Unix milliseconds.
    pub ts: u64,
    /// Level.
    pub level: LogLevel,
    /// Message.
    pub msg: String,
}

/// `install.start` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "lowercase", deny_unknown_fields)]
pub enum InstallSource {
    /// From the catalog via TUF.
    Catalog {
        /// Plugin id.
        id: PluginId,
        /// Version (default: newest offered).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<semver::Version>,
    },
    /// A local `.bpk` (developer mode, trusted clients).
    File {
        /// Absolute path on the device.
        path: String,
    },
}

impl Check for InstallSource {
    fn check(&self) -> Result<(), RpcError> {
        if let InstallSource::File { path } = self {
            if !path.starts_with('/') || path.split('/').any(|s| s == "..") || path.contains('\0') {
                return Err(RpcError::invalid("`path` must be absolute without `..`"));
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Consent
// ---------------------------------------------------------------------------------------------

/// The plugin part of a consent request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginSummary {
    /// Plugin id.
    pub id: PluginId,
    /// Name.
    pub name: String,
    /// Version being installed.
    pub version: String,
    /// Description.
    pub description: String,
    /// Authors.
    pub authors: Vec<String>,
    /// A hostd path that serves the re-encoded icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// A `network` host as the prompt shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentHost {
    /// Host.
    pub host: String,
    /// Reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The toggle setting that gates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
}

/// `media` as the prompt shows it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentMedia {
    /// `media.images` entries.
    pub images: Vec<String>,
    /// `media.video` entries.
    pub video: Vec<String>,
    /// Every listed group with all members.
    pub groups: BTreeMap<String, Vec<String>>,
}

/// A launch-option variable as the prompt shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentVar {
    /// Name.
    pub name: String,
    /// Value pattern.
    pub values: String,
}

/// `launchOptions` as the prompt shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentLaunchOptions {
    /// Variables.
    pub vars: Vec<ConsentVar>,
    /// Arguments.
    pub args: Vec<String>,
}

/// An instruction as the prompt shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConsentInstruction {
    /// Id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Administrator command.
    pub admin: bool,
    /// A step downloads or runs code.
    pub runs_code: bool,
}

/// What an update or rollback changes (§4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConsentUpdate {
    /// Installed version.
    pub from: String,
    /// Permissions the new version adds.
    pub added_permissions: Vec<Permission>,
    /// Consent fields that changed.
    pub changed: Vec<ConsentField>,
}

/// A root action as the prompt shows it (Phase D, §12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentAction {
    /// Action id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Action type.
    pub r#type: String,
    /// The type's description with its values, host-written.
    pub description: String,
}

/// A plugin-callable write as the prompt shows it (Phase D, §7.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentSteamWrite {
    /// `Namespace.Method`.
    pub method: String,
    /// The reviewed `reason` of its plugin-callable entry.
    pub reason: String,
    /// It may run without a user action or open surface.
    pub background: bool,
}

/// A route as the prompt shows it (Phase D, §7.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentRoute {
    /// Contribution id.
    pub id: String,
    /// Title.
    pub title: String,
}

/// `upstream` as the prompt shows it (Phase D, §9.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentUpstream {
    /// Repository URL.
    pub repo: String,
    /// The forked commit.
    pub commit: String,
    /// True for a catalog package, which the catalog built from that fork.
    pub checked: bool,
}

/// A pending consent (§8.2): `install.start`, `update.apply` and `plugin.rollback` result,
/// `consent.pending` entry and `consent.request` push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConsentRequest {
    /// Id to answer with `consent.answer`.
    pub consent_id: String,
    /// The plugin.
    pub plugin: PluginSummary,
    /// Catalog or local package.
    pub source: PackageSource,
    /// SHA-256 of the `.bpk` (local packages).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Robustness label.
    pub robustness: Robustness,
    /// All permissions requested.
    pub permissions: Vec<Permission>,
    /// `network` hosts.
    pub network: Vec<ConsentHost>,
    /// Media.
    pub media: ConsentMedia,
    /// Events that start the plugin.
    pub events: Vec<String>,
    /// "Runs in the background whenever Game Mode starts".
    pub background: bool,
    /// Launch options (`null` when none are declared).
    pub launch_options: Option<ConsentLaunchOptions>,
    /// `homeRead` paths.
    pub home_read: Vec<String>,
    /// `envRead` names.
    pub env_read: Vec<String>,
    /// `userUnits`.
    pub user_units: Vec<String>,
    /// `systemRead` paths (Phase H).
    pub system_read: Vec<String>,
    /// One entry per requested hardware permission (Phase H), with this device's envelope.
    pub hardware: Vec<ConsentHardware>,
    /// Instructions.
    pub instructions: Vec<ConsentInstruction>,
    /// The plugin runs a Python backend (Phase D).
    pub backend: bool,
    /// The programs its backend may run (Phase D).
    pub programs: Vec<String>,
    /// Root actions (Phase D).
    pub actions: Vec<ConsentAction>,
    /// Plugin-callable writes (Phase D).
    pub steam_writes: Vec<ConsentSteamWrite>,
    /// Routes (Phase D).
    pub routes: Vec<ConsentRoute>,
    /// The Decky plugin it is a fork of (Phase D).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<ConsentUpstream>,
    /// The prompt's lines in order (§4.1).
    pub lines: Vec<ConsentLine>,
    /// Set for an update or rollback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<ConsentUpdate>,
    /// A local package replaces a catalog-installed plugin, or the reverse (then `keepData`
    /// decides about the plugin's data).
    pub replaces_source: bool,
}

/// One `ConsentRequest.hardware` entry (Phase H, §4 Consent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentHardware {
    /// A hardware permission ([`HARDWARE_CONSENT_PERMISSIONS`]).
    pub permission: Permission,
    /// Host-written lines from hostd's bounds table.
    pub lines: Vec<String>,
}

/// Permissions that get a `hardware` consent entry, in §8.2 order.
pub const HARDWARE_CONSENT_PERMISSIONS: [Permission; 5] = [
    Permission::SystemPerformance,
    Permission::SystemPowerAdvanced,
    Permission::SystemBattery,
    Permission::SystemFan,
    Permission::SystemProfiles,
];

/// The line hostd writes for a hardware permission this device cannot serve.
pub const HARDWARE_NOT_AVAILABLE: &str = "Not available on this device";

/// Inputs of [`ConsentRequest::new`] that come from hostd, not the manifest.
#[derive(Debug, Clone, Default)]
pub struct ConsentContext {
    /// Consent id.
    pub consent_id: String,
    /// Package source.
    pub local: bool,
    /// SHA-256 of a local `.bpk`.
    pub sha256: Option<String>,
    /// Icon path served by hostd.
    pub icon: Option<String>,
    /// The installed version and the change, for updates and rollbacks.
    pub update: Option<(String, ConsentChange)>,
    /// The source changes (catalog ↔ file).
    pub replaces_source: bool,
    /// This device's envelope lines per hardware permission (from hostd's bounds table); a
    /// requested permission without lines gets [`HARDWARE_NOT_AVAILABLE`].
    pub hardware_lines: BTreeMap<Permission, Vec<String>>,
    /// Each action's description with its values, by action id (§12).
    pub action_descriptions: BTreeMap<String, String>,
    /// Each write's reviewed `reason`, by method (§7.2).
    pub steam_write_reasons: BTreeMap<String, String>,
    /// The prompt's lines (§4.1).
    pub lines: Vec<ConsentLine>,
}

impl ConsentRequest {
    /// Build the request the prompt shows for `m` (§4). An action without its type's description,
    /// or a write without its reviewed `reason` (one the plugin-callable list does not hold, §7.2),
    /// refuses the package instead: the prompt never shows such a line empty.
    pub fn new(m: &Manifest, ctx: ConsentContext, groups: &MediaGroups) -> Result<ConsentRequest, String> {
        let media_groups =
            m.media.groups().into_iter().map(|g| (g.to_owned(), groups.members(g).map(<[String]>::to_vec).unwrap_or_default())).collect();
        let text = |map: &BTreeMap<String, String>, key: &str| map.get(key).filter(|t| !t.trim().is_empty()).cloned();
        let actions = m
            .actions
            .iter()
            .map(|a| {
                let description = text(&ctx.action_descriptions, &a.id).ok_or_else(|| format!("action `{}` has no description", a.id))?;
                Ok(ConsentAction { id: a.id.clone(), title: a.title.clone(), r#type: a.r#type.clone(), description })
            })
            .collect::<Result<_, String>>()?;
        let steam_writes = m
            .steam_writes
            .iter()
            .map(|w| {
                let reason = text(&ctx.steam_write_reasons, &w.method)
                    .ok_or_else(|| format!("`{}` is not a reviewed write on the plugin-callable list", w.method))?;
                Ok(ConsentSteamWrite { method: w.method.clone(), reason, background: w.background })
            })
            .collect::<Result<_, String>>()?;
        Ok(ConsentRequest {
            consent_id: ctx.consent_id,
            plugin: PluginSummary {
                id: m.id.clone(),
                name: m.name.clone(),
                version: m.version.to_string(),
                description: m.description.clone(),
                authors: m.authors.clone(),
                icon: ctx.icon,
            },
            source: if ctx.local { PackageSource::File } else { PackageSource::Catalog },
            sha256: ctx.sha256,
            robustness: m.robustness(),
            permissions: m.permissions.clone(),
            network: m
                .network
                .iter()
                .map(|n| ConsentHost { host: n.host.clone(), reason: n.reason.clone(), when: n.when.clone() })
                .collect(),
            media: ConsentMedia {
                images: m.media.images.iter().map(|s| s.as_str().to_owned()).collect(),
                video: m.media.video.iter().map(|s| s.as_str().to_owned()).collect(),
                groups: media_groups,
            },
            events: m.events.clone(),
            background: m.contributes.background,
            launch_options: m.launch_options.as_ref().map(|l| ConsentLaunchOptions {
                vars: l.vars.iter().map(|v| ConsentVar { name: v.name.clone(), values: v.values.clone() }).collect(),
                args: l.args.iter().map(|a| a.value.clone()).collect(),
            }),
            home_read: m.home_read.clone(),
            env_read: m.env_read.clone(),
            user_units: m.user_units.clone(),
            system_read: m.system_read.clone(),
            hardware: m
                .permissions
                .iter()
                .filter(|p| HARDWARE_CONSENT_PERMISSIONS.contains(p))
                .map(|p| ConsentHardware {
                    permission: *p,
                    lines: ctx.hardware_lines.get(p).cloned().unwrap_or_else(|| vec![HARDWARE_NOT_AVAILABLE.to_owned()]),
                })
                .collect(),
            instructions: m
                .contributes
                .instructions
                .iter()
                .map(|i| ConsentInstruction { id: i.id.clone(), title: i.title.clone(), admin: i.admin, runs_code: i.any_runs_code() })
                .collect(),
            backend: m.backend.is_some(),
            programs: m.programs.clone(),
            actions,
            steam_writes,
            routes: m.contributes.routes.iter().map(|r| ConsentRoute { id: r.id.clone(), title: r.title.clone() }).collect(),
            upstream: m.upstream.as_ref().map(|u| ConsentUpstream { repo: u.repo.clone(), commit: u.commit.clone(), checked: !ctx.local }),
            lines: ctx.lines,
            update: ctx.update.map(|(from, c)| ConsentUpdate { from, added_permissions: c.added_permissions, changed: c.changed }),
            replaces_source: ctx.replaces_source,
        })
    }
}

/// `install.start` result.
pub type InstallStartResult = ConsentRequest;

/// `consent.answer` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConsentAnswerParams {
    /// Consent id.
    pub consent_id: String,
    /// Grant or refuse.
    pub accept: bool,
    /// Keep the plugin's data on a catalog ↔ local swap (default false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_data: Option<bool>,
}

impl Check for ConsentAnswerParams {}

/// One `update.check` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateInfo {
    /// Plugin id.
    pub id: PluginId,
    /// Installed version.
    pub from: String,
    /// Offered version.
    pub to: String,
    /// Adds a permission or changes a consent field.
    pub needs_consent: bool,
}

/// `store.catalog` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreCatalogParams {
    /// Refresh TUF metadata first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<bool>,
}

impl Check for StoreCatalogParams {}

/// `store.catalog` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoreCatalogResult {
    /// Catalog entries.
    pub plugins: Vec<CatalogEntry>,
    /// Last successful refresh, Unix milliseconds (`null` if never).
    pub fetched_at: Option<u64>,
}

/// `store.search` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreSearchParams {
    /// Query.
    pub q: String,
    /// Category filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

impl Check for StoreSearchParams {}

// ---------------------------------------------------------------------------------------------
// Surfaces, dialogs, commands
// ---------------------------------------------------------------------------------------------

/// `surface.open` params. `ctx` from the renderer is `{appid}` for game-page sections and `{}`
/// otherwise; hostd builds the full §5.2 ctx.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceOpenParams {
    /// Plugin id.
    pub plugin: PluginId,
    /// Surface kind (not a modal).
    pub surface: SurfaceKind,
    /// Contribution id.
    pub id: String,
    /// Context.
    pub ctx: FocusCtx,
}

impl Check for SurfaceOpenParams {
    fn check(&self) -> Result<(), RpcError> {
        match (self.surface.has_app_ctx(), self.ctx.appid) {
            (true, None) => Err(RpcError::invalid("a game-page section needs `ctx.appid`")),
            (false, Some(_)) => Err(RpcError::invalid("`ctx` is `{}` for this surface")),
            _ => Ok(()),
        }
    }
}

/// `surface.open` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceOpenResult {
    /// The surface instance.
    #[serde(deserialize_with = "crate::strict::safe_int")]
    pub inst: u64,
    /// The first delivered tree (an error card if the plugin's was invalid).
    pub tree: Value,
    /// (Phase D) For an element-tree instance or its modal: the tree's revision, which `ui.event` names (§6.8 rule 6).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "de_bound")]
    pub rev: Option<u64>,
}

fn de_bound<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    crate::strict::opt_safe_int(d)
}

/// The `{plugin, surface, id, inst?}` head of surface-bound ops (`inst` absent exactly for
/// modals).
fn check_bound(surface: Surface, inst: Option<u64>) -> Result<(), RpcError> {
    crate::rpc::check_inst(surface, inst).map_err(RpcError::invalid)
}

/// `surface.close` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceCloseParams {
    /// Plugin id.
    pub plugin: PluginId,
    /// Surface (`modal` with the modal id).
    pub surface: Surface,
    /// Contribution id or modal id.
    pub id: String,
    /// Surface instance.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "de_bound")]
    pub inst: Option<u64>,
}

impl Check for SurfaceCloseParams {
    fn check(&self) -> Result<(), RpcError> {
        check_bound(self.surface, self.inst)
    }
}

/// `ui.event` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiEventParams {
    /// Plugin id.
    pub plugin: PluginId,
    /// Surface (`modal` with the modal id).
    pub surface: Surface,
    /// Contribution id or modal id.
    pub id: String,
    /// Surface instance.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "de_bound")]
    pub inst: Option<u64>,
    /// Handler id from the newest or previous delivered tree of the instance.
    pub handler: HandlerId,
    /// New value (`onChange`/`onSubmit`/`onToggle` bool/`onIndexChange` integer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// (Phase D) For an element-tree instance or its modal: the revision of the delivered tree the handler was drawn
    /// from; without it, or once hostd no longer holds that tree, the event is no user activation (§6.8 rule 6).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "de_bound")]
    pub rev: Option<u64>,
}

impl Check for UiEventParams {
    fn check(&self) -> Result<(), RpcError> {
        check_bound(self.surface, self.inst)?;
        self.value.as_ref().map_or(Ok(()), crate::ui::elements::check_event_value).map_err(RpcError::invalid)
    }
}

/// `ui.setting` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiSettingParams {
    /// Plugin id.
    pub plugin: PluginId,
    /// Surface (`modal` with the modal id).
    pub surface: Surface,
    /// Contribution id or modal id.
    pub id: String,
    /// Surface instance.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "de_bound")]
    pub inst: Option<u64>,
    /// The setting key (must be in a `setting` node of the delivered tree).
    pub key: String,
    /// New value of the setting's type.
    pub value: Value,
}

impl Check for UiSettingParams {
    fn check(&self) -> Result<(), RpcError> {
        check_bound(self.surface, self.inst)
    }
}

/// `link.open` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkOpenParams {
    /// Plugin id.
    pub plugin: PluginId,
    /// Surface (`modal` with the modal id).
    pub surface: Surface,
    /// Contribution id or modal id.
    pub id: String,
    /// Surface instance.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "de_bound")]
    pub inst: Option<u64>,
    /// A link of the sanitised `doc` delivered for the instance.
    pub href: String,
}

impl Check for LinkOpenParams {
    fn check(&self) -> Result<(), RpcError> {
        check_bound(self.surface, self.inst)
    }
}

/// The plugin id that host dialogs, toasts and leases that belong to no plugin are drawn under
/// (the Steam restart confirm, hostd's own hardware holds). The id and every id under it
/// (`io.github.featherwolf.bathysphere.*`) are reserved: no manifest may use them (§3.2).
pub const HOST_PLUGIN_ID: &str = "io.github.featherwolf.bathysphere";
/// The name drawn with [`HOST_PLUGIN_ID`].
pub const HOST_PLUGIN_NAME: &str = "Bathysphere";

/// Is `id` [`HOST_PLUGIN_ID`] or an id under it?
pub fn is_host_plugin_id(id: &str) -> bool {
    id.strip_prefix(HOST_PLUGIN_ID).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// At most this many `copy.done` per second per connection (§8.2).
pub const COPY_DONE_PER_SECOND: u32 = 4;

/// `copy.done` params: a renderer copied the text of a host-drawn Copy button (a `code` node or a
/// "Run this yourself" card) of an installed plugin, and hostd starts that plugin's 60 s
/// `clipboard.write` lockout (§5.3, §6.2). Any authenticated client may send it; the renderer
/// copies the text itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyDoneParams {
    /// The plugin whose text was copied (installed, else `EINVAL`).
    pub plugin: PluginId,
}

impl Check for CopyDoneParams {}

/// Is `s` a dialog id (128 random bits as 32 lowercase hex)?
pub fn is_dialog_id(s: &str) -> bool {
    crate::rules::is_lower_hex(s, 32)
}

/// `dialog.answer` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DialogAnswerParams {
    /// Dialog id.
    pub dialog_id: String,
    /// `true` = OK, Open or Allow, `false` = cancel, an [`Approval`] to allow an `action` dialog,
    /// `null` for details and to decline an `action` dialog (required).
    #[serde(deserialize_with = "crate::strict::nullable")]
    pub value: Option<DialogValue>,
}

/// A `dialog.answer` value other than `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DialogValue {
    /// OK, Open or Allow (`true`), or cancel (`false`).
    Bool(bool),
    /// Allow of an `action` dialog (Phase D, §12).
    Approval(Approval),
}

/// Allow of an `action` dialog (§12): the administrator password, which hostd never logs or keeps,
/// and whether the approval covers everyone on this device.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Approval {
    /// The password.
    pub password: String,
    /// Approve for every user of this device.
    pub everyone: bool,
}

crate::strict::object_only!(Approval);

impl std::fmt::Debug for Approval {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Approval").field("everyone", &self.everyone).finish_non_exhaustive()
    }
}

impl Check for DialogAnswerParams {
    fn check(&self) -> Result<(), RpcError> {
        if !is_dialog_id(&self.dialog_id) {
            return Err(RpcError::invalid("`dialogId` must be 32 lowercase hex"));
        }
        Ok(())
    }
}

/// `command.run` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandRunParams {
    /// Plugin id.
    pub plugin: PluginId,
    /// Command id.
    pub id: String,
    /// Context (`{appid?}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx: Option<FocusCtx>,
}

impl Check for CommandRunParams {}

/// `menu.run` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuRunParams {
    /// Plugin id.
    pub plugin: PluginId,
    /// Menu entry id.
    pub id: String,
    /// Context (`{appid}`; hostd builds the full app ctx).
    pub ctx: FocusCtx,
}

impl Check for MenuRunParams {
    fn check(&self) -> Result<(), RpcError> {
        if self.ctx.appid.is_none() {
            return Err(RpcError::invalid("`menu.run` needs `ctx.appid`"));
        }
        Ok(())
    }
}

/// `settings.set` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsSetParams {
    /// Dotted key ([`HostSettings::KEYS`]).
    pub key: String,
    /// New value (`null` for `catalogUrl` and `overlay.chord`).
    pub value: Value,
}

impl Check for SettingsSetParams {
    fn check(&self) -> Result<(), RpcError> {
        if !HostSettings::KEYS.contains(&self.key.as_str()) {
            return Err(RpcError::invalid(format!("unknown setting `{}`", self.key)));
        }
        match &self.value {
            Value::Null if !matches!(self.key.as_str(), "catalogUrl" | "overlay.chord") => {
                Err(RpcError::invalid("`null` only for `catalogUrl` and `overlay.chord`"))
            }
            Value::Array(_) | Value::Object(_) => Err(RpcError::invalid("setting values are scalars")),
            _ => Ok(()),
        }
    }
}

/// `safemode.set` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SafemodeSetParams {
    /// On or off.
    pub on: bool,
}

impl Check for SafemodeSetParams {}

// ---------------------------------------------------------------------------------------------
// Remote pairing
// ---------------------------------------------------------------------------------------------

/// A remote pairing code: exactly [`PAIRING_CODE_DIGITS`] ASCII digits (leading zeros allowed).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PairingCode(String);

/// A string that is not a pairing code.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("pairing code must be {PAIRING_CODE_DIGITS} digits")]
pub struct InvalidPairingCode;

impl PairingCode {
    /// Validate a code.
    pub fn new(code: impl Into<String>) -> Result<PairingCode, InvalidPairingCode> {
        let code = code.into();
        if code.len() == PAIRING_CODE_DIGITS && code.bytes().all(|b| b.is_ascii_digit()) {
            Ok(PairingCode(code))
        } else {
            Err(InvalidPairingCode)
        }
    }

    /// Code from a number below 10^6, zero-padded (`42` → `000042`).
    pub fn from_number(n: u32) -> Result<PairingCode, InvalidPairingCode> {
        if n >= 1_000_000 {
            return Err(InvalidPairingCode);
        }
        PairingCode::new(format!("{n:06}"))
    }

    /// The digits.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PairingCode {
    type Error = InvalidPairingCode;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        PairingCode::new(s)
    }
}

impl From<PairingCode> for String {
    fn from(c: PairingCode) -> String {
        c.0
    }
}

/// The SHA-256 fingerprint of the LAN certificate (DER) as colon-separated uppercase hex (§8.5).
pub fn format_fingerprint(sha256: &[u8; 32]) -> String {
    sha256.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

fn de_fingerprint<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if is_fingerprint(&s) {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("`fingerprint` is 32 colon-separated uppercase hex bytes"))
    }
}

/// Is `s` a fingerprint as [`format_fingerprint`] writes it?
pub fn is_fingerprint(s: &str) -> bool {
    s.len() == 95
        && s.split(':').count() == 32
        && s.split(':').all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)))
}

/// `remote.pair.start` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemotePairStart {
    /// 6-digit code.
    pub code: PairingCode,
    /// Expiry, Unix milliseconds (2 minutes after start).
    pub expires_at: u64,
    /// The LAN certificate's SHA-256 fingerprint ([`format_fingerprint`]).
    #[serde(deserialize_with = "de_fingerprint")]
    pub fingerprint: String,
}

/// `remote.pair.complete` params (sent by the phone with the code it was shown).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemotePairCompleteParams {
    /// The 6-digit code.
    pub code: PairingCode,
    /// Device name to show in `remote.devices` (1–64 chars).
    pub device_name: String,
}

impl Check for RemotePairCompleteParams {
    fn check(&self) -> Result<(), RpcError> {
        crate::rules::check_text(&self.device_name, 1, 64).map_err(RpcError::invalid)
    }
}

/// `remote.pair.complete` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemotePairComplete {
    /// New device id.
    pub device_id: String,
    /// Per-device token (hostd stores only its hash).
    pub token: String,
}

/// One `remote.devices` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteDevice {
    /// Device id.
    pub device_id: String,
    /// Name given at pairing.
    pub name: String,
    /// Paired at, Unix milliseconds.
    pub paired_at: u64,
    /// Last request, Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<u64>,
}

/// `remote.revoke` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteRevokeParams {
    /// Device id.
    pub device_id: String,
}

impl Check for RemoteRevokeParams {}

// ---------------------------------------------------------------------------------------------
// Pushes
// ---------------------------------------------------------------------------------------------

/// `surface.tree` push (also the shim's).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceTreePush {
    /// Plugin id.
    pub plugin: PluginId,
    /// Surface (`modal` with the modal id).
    pub surface: Surface,
    /// Contribution id or modal id.
    pub id: String,
    /// Surface instance (absent for modals).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "de_bound")]
    pub inst: Option<u64>,
    /// The delivered tree.
    pub tree: Value,
    /// (Phase D) For an element-tree instance or its modal: the tree's revision, which `ui.event` names (§6.8 rule 6).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "de_bound")]
    pub rev: Option<u64>,
}

/// `toast` push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToastPush {
    /// Plugin id.
    pub plugin: PluginId,
    /// Plugin name (drawn with the toast).
    pub plugin_name: String,
    /// Title.
    pub title: String,
    /// Body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// How long renderers show it: the plugin's `toasts.show` `durationMs` (1000–10000), else
    /// [`crate::rpc::broker::limits::TOAST_DEFAULT_MS`]. hostd always sends it; a push without it
    /// (an older hostd) means the default.
    #[serde(default = "default_toast_ms", deserialize_with = "de_toast_ms")]
    pub duration_ms: u32,
}

fn default_toast_ms() -> u32 {
    crate::rpc::broker::limits::TOAST_DEFAULT_MS
}

fn de_toast_ms<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let ms = u32::deserialize(d)?;
    if !(1000..=10_000).contains(&ms) {
        return Err(serde::de::Error::custom("`durationMs` must be 1000 to 10000"));
    }
    Ok(ms)
}

/// `overlay.visibility` push.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverlayVisibility {
    /// Overlay is shown.
    pub shown: bool,
}

/// A host dialog's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DialogKind {
    /// `ui.confirm`.
    Confirm,
    /// `ui.details` and `details` props.
    Details,
    /// The `ui.openUrl` sheet.
    OpenUrl,
    /// A §4 hardware confirm (host-written text and `knob`; Home and overlay connections only).
    Hardware,
    /// A root-action approval (Phase D, §12; `prompt`; Home connections only).
    Action,
}

/// `dialog.open` push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DialogOpenPush {
    /// Dialog id (32 lowercase hex).
    pub dialog_id: String,
    /// Plugin id.
    pub plugin: PluginId,
    /// Plugin name.
    pub plugin_name: String,
    /// Kind.
    pub kind: DialogKind,
    /// The modal id it covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over: Option<String>,
    /// Title.
    pub title: String,
    /// Body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<String>>,
    /// OK label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<String>,
    /// Cancel label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel: Option<String>,
    /// OK drawn as danger, focus on Cancel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive: Option<bool>,
    /// `openUrl`: the full URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// `openUrl`: the registrable domain (drawn in bold).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// `hardware`: the knob the confirm is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knob: Option<crate::hardware::Knob>,
    /// `openUrl`: whether the sheet is a confirm; a host-written `confirm` (`steam.storage.clear`): true, for the 1 s input
    /// delay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<bool>,
    /// `action`: the approval's §4.1 lines in order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<Vec<ConsentLine>>,
}

/// `dialog.closed` push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DialogClosedPush {
    /// Dialog id.
    pub dialog_id: String,
}

/// `modal.open` push.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModalOpenPush {
    /// Plugin id.
    pub plugin: PluginId,
    /// Plugin name.
    pub plugin_name: String,
    /// Modal id.
    pub modal_id: String,
    /// The parent surface.
    pub surface: SurfaceKind,
    /// The parent contribution id.
    pub id: String,
    /// The parent instance.
    #[serde(deserialize_with = "crate::strict::safe_int")]
    pub inst: u64,
    /// The delivered tree.
    pub tree: Value,
    /// (Phase D) For an element-tree instance or its modal: the tree's revision, which `ui.event` names (§6.8 rule 6).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "de_bound")]
    pub rev: Option<u64>,
}

/// `modal.closed` push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModalClosedPush {
    /// Plugin id.
    pub plugin: PluginId,
    /// Modal id.
    pub modal_id: String,
}

/// `doctor.progress` push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DoctorProgressPush {
    /// Run id.
    pub run_id: String,
    /// Checklist item id.
    pub id: String,
    /// Status.
    pub status: crate::doctor::CheckStatus,
}

/// `consent.resolved` push: a consent request was answered, or withdrawn because the install it
/// belonged to ended. hostd sends it to every client that got the `consent.request` and to the
/// connection whose `install.start`, `update.apply` or `plugin.rollback` created it, so a web
/// client learns the outcome of a consent another client answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConsentResolvedPush {
    /// The consent id (32 lowercase hex).
    pub consent_id: String,
    /// `true` when the user accepted it (the change was applied).
    pub accepted: bool,
}

/// `route.open` push (Phase D, §5.6): open the plugin's route `id` full-screen (in Steam, on the shim); also the
/// `route.close` push, which closes that page where it is open, as B does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteOpenPush {
    /// Plugin id.
    pub plugin: PluginId,
    /// The `contributes.routes` id.
    pub id: String,
}

/// `hardware.changed` push (that knob's `hardware.state` entry changed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareChangedPush {
    /// Knob.
    pub knob: crate::hardware::Knob,
}

/// Decode a push payload by event name (`Err` for unknown events and mismatched payloads).
pub fn check_push(p: &Push) -> Result<(), String> {
    use push_names as n;
    fn de<T: DeserializeOwned>(v: &Value) -> Result<(), String> {
        serde_json::from_value::<T>(v.clone()).map(|_| ()).map_err(|e| e.to_string())
    }
    let nulls: &[NullRule] = match p.ev.as_str() {
        n::CONSENT_REQUEST => &[NullRule::Field("launchOptions")],
        // The delivered tree is checked by the UI validator (`progress.value` may be null).
        n::SURFACE_TREE | n::MODAL_OPEN => &[NullRule::Tree("/tree")],
        _ => &[],
    };
    crate::strict::check_nulls(&p.p, nulls)?;
    match p.ev.as_str() {
        n::SURFACE_TREE => {
            let t: SurfaceTreePush = serde_json::from_value(p.p.clone()).map_err(|e| e.to_string())?;
            crate::rpc::check_inst(t.surface, t.inst).map_err(str::to_owned)
        }
        n::TOAST => de::<ToastPush>(&p.p),
        n::PLUGINS_CHANGED | n::HEALTH_CHANGED => de::<Empty>(&p.p),
        n::CONSENT_REQUEST => de::<ConsentRequest>(&p.p),
        n::CONSENT_RESOLVED => {
            let r: ConsentResolvedPush = serde_json::from_value(p.p.clone()).map_err(|e| e.to_string())?;
            if !crate::rules::is_lower_hex(&r.consent_id, 32) {
                return Err("`consentId` must be 32 lowercase hex".into());
            }
            Ok(())
        }
        n::OVERLAY_VISIBILITY => de::<OverlayVisibility>(&p.p),
        n::DIALOG_OPEN => {
            let d: DialogOpenPush = serde_json::from_value(p.p.clone()).map_err(|e| e.to_string())?;
            if !is_dialog_id(&d.dialog_id) {
                return Err("`dialogId` must be 32 lowercase hex".into());
            }
            if d.over.as_deref().is_some_and(|m| !crate::rpc::broker::is_modal_id(m)) {
                return Err("`over` must be a modal id".into());
            }
            let open_url = d.url.is_some() || d.domain.is_some() || d.confirm.is_some();
            match d.kind {
                DialogKind::OpenUrl if d.url.is_none() || d.domain.is_none() || d.confirm.is_none() => {
                    Err("an `openUrl` dialog has `url`, `domain` and `confirm`".into())
                }
                DialogKind::Hardware if d.knob.is_none() => Err("a `hardware` dialog has `knob`".into()),
                DialogKind::Action if d.prompt.is_none() => Err("an `action` dialog has `prompt`".into()),
                k if k != DialogKind::Action && d.prompt.is_some() => Err("`prompt` is for `action` only".into()),
                k if k != DialogKind::OpenUrl && open_url => Err("`url`, `domain` and `confirm` are for `openUrl` only".into()),
                k if k != DialogKind::Hardware && d.knob.is_some() => Err("`knob` is for `hardware` only".into()),
                _ => Ok(()),
            }
        }
        n::DIALOG_CLOSED => {
            let d: DialogClosedPush = serde_json::from_value(p.p.clone()).map_err(|e| e.to_string())?;
            is_dialog_id(&d.dialog_id).then_some(()).ok_or_else(|| "`dialogId` must be 32 lowercase hex".into())
        }
        n::MODAL_OPEN => {
            let m: ModalOpenPush = serde_json::from_value(p.p.clone()).map_err(|e| e.to_string())?;
            crate::rpc::broker::is_modal_id(&m.modal_id).then_some(()).ok_or_else(|| "`modalId` must be `m:<n>`".into())
        }
        n::MODAL_CLOSED => {
            let m: ModalClosedPush = serde_json::from_value(p.p.clone()).map_err(|e| e.to_string())?;
            crate::rpc::broker::is_modal_id(&m.modal_id).then_some(()).ok_or_else(|| "`modalId` must be `m:<n>`".into())
        }
        n::DOCTOR_PROGRESS => de::<DoctorProgressPush>(&p.p),
        n::HARDWARE_CHANGED => de::<HardwareChangedPush>(&p.p),
        n::ROUTE_OPEN | n::ROUTE_CLOSE => de::<RouteOpenPush>(&p.p),
        other => Err(format!("unknown push `{other}`")),
    }
}

// ---------------------------------------------------------------------------------------------
// Host settings
// ---------------------------------------------------------------------------------------------

/// `layers` part of [`HostSettings`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LayerSettings {
    /// L2 shim on (default off).
    pub l2: bool,
    /// L3 points on (default off; needs `l2`).
    pub l3: bool,
}

/// `web` / `remote` part of [`HostSettings`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnabledSetting {
    /// On (default off).
    pub enabled: bool,
}

/// `overlay` part of [`HostSettings`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OverlaySettings {
    /// The bound chord (`null`: none, the default).
    pub chord: Option<String>,
}

/// `rollout` part of [`HostSettings`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RolloutSettings {
    /// Random per-install seed for staged rollout, 64 lowercase hex (local only; never sent out).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_seed: Option<String>,
}

/// Modifiers of an overlay chord (§8.4).
pub const CHORD_MODIFIERS: &[&str] = &["ctrl", "shift", "alt", "super"];
/// Keysyms a chord may not end in (§8.4), lowercase.
pub const CHORD_REFUSED_KEYSYMS: &[&str] = &["return", "space", "escape", "tab", "backspace", "left", "right", "up", "down"];

/// Check an `overlay.chord` (§8.4): lowercase modifiers ⊆ `ctrl`, `shift`, `alt`, `super`
/// (each at most once) joined by `+`, the last token an X keysym name, ≤ 64 chars, at least one
/// modifier unless the keysym starts with `xf86`, and not Return, space, Escape, Tab, BackSpace
/// or an arrow key.
pub fn check_chord(s: &str) -> Result<(), &'static str> {
    if s.is_empty() || s.len() > 64 {
        return Err("must be 1 to 64 characters");
    }
    let tokens: Vec<&str> = s.split('+').collect();
    let (keysym, mods) = tokens.split_last().ok_or("empty chord")?;
    let keysym_ok = !keysym.is_empty() && keysym.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !keysym_ok {
        return Err("the last token must be a lowercase X keysym name (letters, digits, `_`)");
    }
    let mut seen = Vec::new();
    for m in mods {
        if !CHORD_MODIFIERS.contains(m) {
            return Err("modifiers are ctrl, shift, alt and super");
        }
        if seen.contains(m) {
            return Err("a modifier appears twice");
        }
        seen.push(*m);
    }
    if mods.is_empty() && !keysym.starts_with("xf86") {
        return Err("a plain key needs at least one modifier (only xf86 keys may stand alone)");
    }
    if CHORD_REFUSED_KEYSYMS.contains(keysym) {
        return Err("Return, space, Escape, Tab, BackSpace and the arrow keys cannot be bound");
    }
    Ok(())
}

/// Host settings (§4), stored as the `settings` object of `state.json`. `settings.get` and
/// `settings.set` use the dotted keys of [`HostSettings::KEYS`] ([`HostSettings::public_view`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct HostSettings {
    /// TUF catalog base URL (`null`: none configured).
    pub catalog_url: Option<String>,
    /// Install updates automatically (default true).
    pub auto_update: bool,
    /// Layer switches.
    pub layers: LayerSettings,
    /// Web UI listener.
    pub web: EnabledSetting,
    /// Remote access.
    pub remote: EnabledSetting,
    /// Developer mode (default false).
    pub developer_mode: bool,
    /// Overlay chord.
    pub overlay: OverlaySettings,
    /// Rollout seed.
    pub rollout: RolloutSettings,
}

impl Default for HostSettings {
    fn default() -> Self {
        HostSettings {
            catalog_url: None,
            auto_update: true,
            layers: LayerSettings::default(),
            web: EnabledSetting::default(),
            remote: EnabledSetting::default(),
            developer_mode: false,
            overlay: OverlaySettings::default(),
            rollout: RolloutSettings::default(),
        }
    }
}

/// A rejected `settings.set`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("cannot set `{key}`: {reason}")]
pub struct SettingsError {
    /// Key.
    pub key: String,
    /// Why.
    pub reason: String,
}

impl SettingsError {
    /// As a protocol error (`EINVAL`).
    pub fn to_rpc(&self) -> RpcError {
        RpcError::new(ErrorCode::Einval, self.to_string())
    }
}

/// Is `s` an acceptable `catalogUrl`: `https://`, `file:///` absolute without `..`, or `http://`
/// on 127.0.0.1, localhost or `[::1]`?
pub fn is_catalog_url(s: &str) -> bool {
    if crate::rules::is_https_url(s) {
        return true;
    }
    if !s.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return false;
    }
    if let Some(path) = s.strip_prefix("file://") {
        return path.starts_with('/') && !path.split('/').any(|seg| seg == "..");
    }
    // Plain http only to this machine (local test catalogs).
    ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|p| s.strip_prefix(p).is_some_and(|rest| rest.is_empty() || rest.starts_with(':') || rest.starts_with('/')))
}

impl HostSettings {
    /// Dotted keys, in §4 order.
    pub const KEYS: [&'static str; 9] = [
        "catalogUrl",
        "autoUpdate",
        "layers.l2",
        "layers.l3",
        "web.enabled",
        "remote.enabled",
        "developerMode",
        "overlay.chord",
        "rollout.installSeed",
    ];

    /// Keys only trusted clients may change (§4): `catalogUrl`, `layers.*`, `web.*`, `remote.*`,
    /// `developerMode`, `overlay.chord`.
    pub fn key_requires_trusted(key: &str) -> bool {
        key == "catalogUrl"
            || key.starts_with("layers.")
            || key.starts_with("web.")
            || key.starts_with("remote.")
            || key == "developerMode"
            || key == "overlay.chord"
    }

    /// Value of a dotted key.
    pub fn get(&self, key: &str) -> Option<Value> {
        let opt = |v: &Option<String>| v.clone().map(Value::String).unwrap_or(Value::Null);
        Some(match key {
            "catalogUrl" => opt(&self.catalog_url),
            "autoUpdate" => self.auto_update.into(),
            "layers.l2" => self.layers.l2.into(),
            "layers.l3" => self.layers.l3.into(),
            "web.enabled" => self.web.enabled.into(),
            "remote.enabled" => self.remote.enabled.into(),
            "developerMode" => self.developer_mode.into(),
            "overlay.chord" => opt(&self.overlay.chord),
            "rollout.installSeed" => opt(&self.rollout.install_seed),
            _ => return None,
        })
    }

    /// Apply `settings.set {key, value}` (access is checked separately, [`check_access`]).
    /// `rollout.installSeed` is read-only; `layers.l3` needs `layers.l2` on, and turning
    /// `layers.l2` off turns `layers.l3` off (L3 is injected through the L2 shim, §4).
    pub fn set(&mut self, key: &str, value: &Value) -> Result<(), SettingsError> {
        let fail = |reason: &str| Err(SettingsError { key: key.to_owned(), reason: reason.to_owned() });
        match key {
            "catalogUrl" => match value {
                Value::Null => self.catalog_url = None,
                Value::String(s) if is_catalog_url(s) => self.catalog_url = Some(s.clone()),
                _ => return fail("expected null or an https://, file:/// or local http:// URL"),
            },
            "autoUpdate" | "layers.l2" | "layers.l3" | "web.enabled" | "remote.enabled" | "developerMode" => {
                let Some(b) = value.as_bool() else { return fail("expected a boolean") };
                match key {
                    "autoUpdate" => self.auto_update = b,
                    "layers.l2" => {
                        self.layers.l2 = b;
                        if !b {
                            self.layers.l3 = false;
                        }
                    }
                    "layers.l3" => {
                        if b && !self.layers.l2 {
                            return fail("turn on layers.l2 first");
                        }
                        self.layers.l3 = b;
                    }
                    "web.enabled" => self.web.enabled = b,
                    "remote.enabled" => self.remote.enabled = b,
                    _ => self.developer_mode = b,
                }
            }
            "overlay.chord" => match value {
                Value::Null => self.overlay.chord = None,
                Value::String(s) => match check_chord(s) {
                    Ok(()) => self.overlay.chord = Some(s.clone()),
                    Err(e) => return fail(e),
                },
                _ => return fail("expected null or a chord like `ctrl+shift+xf86launch9`"),
            },
            "rollout.installSeed" => return fail("read-only (generated locally)"),
            _ => return fail("unknown setting"),
        }
        Ok(())
    }

    /// `settings.get` view: every dotted key and its value, except the local-only rollout seed.
    pub fn public_view(&self) -> BTreeMap<String, Value> {
        HostSettings::KEYS
            .iter()
            .filter(|k| **k != "rollout.installSeed")
            .filter_map(|k| self.get(k).map(|v| ((*k).to_owned(), v)))
            .collect()
    }

    /// Is the TCP listener to be bound (`web.enabled` or `remote.enabled`)?
    pub fn tcp_bound(&self) -> bool {
        self.web.enabled || self.remote.enabled
    }
}

// ---------------------------------------------------------------------------------------------
// Typed ops
// ---------------------------------------------------------------------------------------------

/// A hostd API op: its name and param/result types. Implemented by the markers in [`ops`].
pub trait Op {
    /// Op name.
    const NAME: &'static str;
    /// Params (`p`).
    type Params: Serialize + DeserializeOwned + Check;
    /// Result (`v`).
    type Result: Serialize + DeserializeOwned;
}

macro_rules! ops {
    ($( $(#[$doc:meta])* $marker:ident = $name:path : $params:ty => $result:ty ;)*) => {
        $(
            $(#[$doc])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub struct $marker;
            impl Op for $marker {
                const NAME: &'static str = $name;
                type Params = $params;
                type Result = $result;
            }
        )*
        /// Names of all ops with a marker type.
        pub const OP_NAMES: &[&str] = &[$($name),*];

        /// Decode `p` as the params of op `name` ([`parse_params`]) and re-encode them in
        /// canonical form. Unknown ops and invalid params are `EINVAL`.
        pub fn normalize_params(name: &str, p: &Value) -> Result<Value, RpcError> {
            match name {
                $(n if n == $name => parse_params::<$marker>(p).and_then(|x| {
                    serde_json::to_value(x).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string()))
                }),)*
                other => Err(RpcError::new(ErrorCode::Einval, format!("unknown op `{other}`"))),
            }
        }

        /// Decode `v` as the result of op `name` and re-encode it canonically (`EINTERNAL` on
        /// mismatch, `EINVAL` for unknown ops).
        pub fn normalize_result(name: &str, v: &Value) -> Result<Value, RpcError> {
            let bad = |e: String| RpcError::new(ErrorCode::Einternal, format!("invalid result for `{name}`: {e}"));
            match name {
                $(n if n == $name => {
                    crate::strict::check_nulls(v, result_null_rules(name)).map_err(bad)?;
                    serde_json::from_value::<$result>(v.clone())
                        .map_err(|e| bad(e.to_string()))
                        .and_then(|r| serde_json::to_value(r).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string())))
                })*
                other => Err(RpcError::new(ErrorCode::Einval, format!("unknown op `{other}`"))),
            }
        }
    };
}

/// `actions.list` params (Phase D, §12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionsListParams {
    /// Only this plugin's approvals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginId>,
}

impl Check for ActionsListParams {}

/// `actions.forget` params (Phase D, §12): one action's approvals, or all of the plugin's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionsForgetParams {
    /// Plugin id.
    pub plugin: PluginId,
    /// Action id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

impl Check for ActionsForgetParams {
    fn check(&self) -> Result<(), RpcError> {
        if self.action.as_deref().is_some_and(|a| !crate::rules::is_contribution_id(a)) {
            return Err(RpcError::invalid("`action` must be an action id"));
        }
        Ok(())
    }
}

/// How a run of an approved action ended (§12 Logged).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionOutcome {
    /// Approved with its own request.
    Approved,
    /// Refused.
    Refused,
    /// Ran.
    Ran,
    /// Failed.
    Failed,
}

/// One run of an approved action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionRun {
    /// Unix ms.
    pub at: u64,
    /// Outcome.
    pub outcome: ActionOutcome,
    /// Exit code, when it ran.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub code: Option<i32>,
}

/// At most this many runs per `actions.list` entry.
pub const MAX_LISTED_RUNS: usize = 20;

/// One `actions.list` entry: an approval with its last runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionApproval {
    /// Plugin id.
    pub plugin: PluginId,
    /// Action id.
    pub action: String,
    /// The action's title.
    pub title: String,
    /// Action type.
    pub r#type: String,
    /// The type's description with its values.
    pub description: String,
    /// The approval covers everyone on this device.
    pub everyone: bool,
    /// Unix ms.
    pub approved_at: u64,
    /// The last runs, at most [`MAX_LISTED_RUNS`].
    #[serde(deserialize_with = "de_runs")]
    pub runs: Vec<ActionRun>,
}

fn de_runs<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ActionRun>, D::Error> {
    let runs = Vec::<ActionRun>::deserialize(d)?;
    if runs.len() > MAX_LISTED_RUNS {
        return Err(serde::de::Error::custom("at most 20 runs"));
    }
    Ok(runs)
}

/// Marker types for every op.
pub mod ops {
    use super::op_names as n;
    use super::*;
    use crate::doctor::{DoctorAnswerParams, DoctorRunParams, DoctorRunResult, DoctorStatus, RunIdParams};

    ops! {
        /// `hello {client, version, homeAppid?} -> {hostVersion, api, trusted}`
        Hello = n::HELLO: HelloParams => HelloResult;
        /// `health {} -> {...}`
        HealthOp = n::HEALTH: Empty => Health;
        /// `plugins.list {} -> [..]`
        PluginsList = n::PLUGINS_LIST: Empty => Vec<PluginEntry>;
        /// `plugin.enable {id}`
        PluginEnable = n::PLUGIN_ENABLE: IdParams => Empty;
        /// `plugin.disable {id}`
        PluginDisable = n::PLUGIN_DISABLE: IdParams => Empty;
        /// `plugin.uninstall {id, purge?}`
        PluginUninstall = n::PLUGIN_UNINSTALL: UninstallParams => Empty;
        /// `plugin.rollback {id} -> {consent?}`
        PluginRollback = n::PLUGIN_ROLLBACK: IdParams => MaybeConsent;
        /// `plugin.settings.get {id} -> {...}`
        PluginSettingsGet = n::PLUGIN_SETTINGS_GET: IdParams => Map<String, Value>;
        /// `plugin.settings.set {id, key, value}`
        PluginSettingsSet = n::PLUGIN_SETTINGS_SET: PluginSettingsSetParams => Empty;
        /// `plugin.logs {id, lines?} -> [..]`
        PluginLogs = n::PLUGIN_LOGS: PluginLogsParams => Vec<LogEntry>;
        /// `install.start {source, ...} -> ConsentRequest`
        InstallStart = n::INSTALL_START: InstallSource => InstallStartResult;
        /// `consent.answer {consentId, accept, keepData?} -> {}`
        ConsentAnswer = n::CONSENT_ANSWER: ConsentAnswerParams => Empty;
        /// `consent.pending {} -> [..]`
        ConsentPending = n::CONSENT_PENDING: Empty => Vec<ConsentRequest>;
        /// `update.check {} -> [{id, from, to, needsConsent}]`
        UpdateCheck = n::UPDATE_CHECK: Empty => Vec<UpdateInfo>;
        /// `update.apply {id} -> {consent?}`
        UpdateApply = n::UPDATE_APPLY: IdParams => MaybeConsent;
        /// `store.catalog {refresh?} -> {plugins, fetchedAt}`
        StoreCatalog = n::STORE_CATALOG: StoreCatalogParams => StoreCatalogResult;
        /// `store.search {q, category?} -> [..]`
        StoreSearch = n::STORE_SEARCH: StoreSearchParams => Vec<CatalogEntry>;
        /// `surface.open {plugin, surface, id, ctx} -> {inst, tree}`
        SurfaceOpen = n::SURFACE_OPEN: SurfaceOpenParams => SurfaceOpenResult;
        /// `surface.close {plugin, surface, id, inst}`
        SurfaceClose = n::SURFACE_CLOSE: SurfaceCloseParams => Empty;
        /// `ui.event {plugin, surface, id, inst, handler, value?} -> {}`
        UiEvent = n::UI_EVENT: UiEventParams => Empty;
        /// `ui.setting {plugin, surface, id, inst, key, value} -> {}`
        UiSetting = n::UI_SETTING: UiSettingParams => Empty;
        /// `link.open {plugin, surface, id, inst, href} -> {opened}`
        LinkOpen = n::LINK_OPEN: LinkOpenParams => Opened;
        /// `copy.done {plugin} -> {}`
        CopyDone = n::COPY_DONE: CopyDoneParams => Empty;
        /// `dialog.answer {dialogId, value} -> {}`
        DialogAnswer = n::DIALOG_ANSWER: DialogAnswerParams => Empty;
        /// `command.run {plugin, id, ctx?}`
        CommandRun = n::COMMAND_RUN: CommandRunParams => Empty;
        /// `menu.run {plugin, id, ctx}`
        MenuRun = n::MENU_RUN: MenuRunParams => Empty;
        /// `settings.get {} -> {<key>: value}`
        SettingsGet = n::SETTINGS_GET: Empty => BTreeMap<String, Value>;
        /// `settings.set {key, value}`
        SettingsSet = n::SETTINGS_SET: SettingsSetParams => Empty;
        /// `safemode.set {on}`
        SafemodeSet = n::SAFEMODE_SET: SafemodeSetParams => Empty;
        /// `overlay.toggle {}`
        OverlayToggle = n::OVERLAY_TOGGLE: Empty => Empty;
        /// `overlay.show {}`
        OverlayShow = n::OVERLAY_SHOW: Empty => Empty;
        /// `overlay.hide {}`
        OverlayHide = n::OVERLAY_HIDE: Empty => Empty;
        /// `steam.restart {}`
        SteamRestart = n::STEAM_RESTART: Empty => Empty;
        /// `remote.pair.start {} -> {code, expiresAt, fingerprint}`
        RemotePairStartOp = n::REMOTE_PAIR_START: Empty => RemotePairStart;
        /// `remote.pair.complete {code, deviceName} -> {deviceId, token}`
        RemotePairCompleteOp = n::REMOTE_PAIR_COMPLETE: RemotePairCompleteParams => RemotePairComplete;
        /// `remote.devices {} -> [..]`
        RemoteDevices = n::REMOTE_DEVICES: Empty => Vec<RemoteDevice>;
        /// `remote.revoke {deviceId}`
        RemoteRevoke = n::REMOTE_REVOKE: RemoteRevokeParams => Empty;
        /// `doctor.run {ids?, consent} -> {runId}`
        DoctorRun = n::DOCTOR_RUN: DoctorRunParams => DoctorRunResult;
        /// `doctor.status {runId} -> {state, results, step?}`
        DoctorStatusOp = n::DOCTOR_STATUS: RunIdParams => DoctorStatus;
        /// `doctor.answer {runId, step, answer, note?}`
        DoctorAnswer = n::DOCTOR_ANSWER: DoctorAnswerParams => Empty;
        /// `hardware.state {} -> {provider, knobs}`
        HardwareState = n::HARDWARE_STATE: Empty => HardwareStateResult;
        /// `hardware.release {knob}`
        HardwareRelease = n::HARDWARE_RELEASE: KnobParams => Empty;
        /// `hardware.takeControl {knob}`
        HardwareTakeControl = n::HARDWARE_TAKE_CONTROL: KnobParams => Empty;
        /// `hardware.lease.move {knob, plugin}`
        HardwareLeaseMove = n::HARDWARE_LEASE_MOVE: LeaseMoveParams => Empty;
        /// `hardware.confirm.reset {plugin, knob?}`
        HardwareConfirmReset = n::HARDWARE_CONFIRM_RESET: ConfirmResetParams => Empty;
        /// `actions.list {plugin?} -> [..]`
        ActionsList = n::ACTIONS_LIST: ActionsListParams => Vec<ActionApproval>;
        /// `actions.forget {plugin, action?}`
        ActionsForget = n::ACTIONS_FORGET: ActionsForgetParams => Empty;
    }
}

pub use ops::{normalize_params, normalize_result, OP_NAMES};

/// The plugin-facing parts of `state.json` besides settings (kept here so CLI and hostd agree on
/// the shape).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct StateFile {
    /// Enabled plugin ids.
    pub enabled: Vec<PluginId>,
    /// Granted permissions per plugin.
    pub granted: BTreeMap<PluginId, Vec<Permission>>,
    /// The version whose consent fields each plugin's consent covers (§4).
    pub consented: BTreeMap<PluginId, String>,
    /// The host API version that asked each plugin's last consent (Phase D; absent for a consent before 1.2.0,
    /// which gets no Steam writes or registrations, §7.2).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub consented_api: BTreeMap<PluginId, String>,
    /// The revision of the consent words that asked each plugin's last consent ([`crate::CONSENT_WORDS`]; absent for
    /// one before revision 1, §4.1).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub consent_words: BTreeMap<PluginId, u32>,
    /// Remembered `ui.openUrl` approvals: plugin → hosts (§5.3).
    pub open_url_approvals: BTreeMap<PluginId, Vec<String>>,
    /// Home's shortcut appid (§8.3).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home_appid: Option<AppId>,
    /// Host settings.
    pub settings: HostSettings,
    /// Plugin setting values the user changed (§3.2 `settings`; defaults are not stored).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_settings: BTreeMap<PluginId, Map<String, Value>>,
    /// Remembered hardware confirms (§4), per plugin.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub hardware_confirms: BTreeMap<PluginId, HardwareConfirms>,
    /// Plugins suspended after 5 crashes in 10 minutes (§4), until the user enables them again.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub suspended: BTreeSet<PluginId>,
    /// Plugins whose `steam.call`/`steam.store.get` the crash breaker suspended (§4), until
    /// `plugin.enable` on the enabled plugin lifts it.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub shim_calls_suspended: BTreeSet<PluginId>,
    /// Plugins whose root-action approvals the helper has not forgotten yet (§12 Re-asked).
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub pending_forgets: BTreeSet<PluginId>,
}

/// Hardware confirms a plugin has accepted (§4 "Hardware confirms"), as `state.json` keeps them:
/// needed once per plugin version; a new version starts empty.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareConfirms {
    /// The plugin version the confirms were given for.
    pub version: String,
    /// Knobs confirmed (`fan`, `chargeBehaviour`, `chargeLimit`).
    pub knobs: BTreeSet<crate::hardware::Knob>,
}

#[cfg(test)]
mod tests;
