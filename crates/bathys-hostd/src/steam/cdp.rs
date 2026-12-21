// SPDX-License-Identifier: GPL-2.0-or-later
//! The real [`ShimLink`]: the shim injected into Steam's `SharedJSContext` over CDP (§4 "Shim",
//! §7.1). Only `Runtime` methods are used, and `Runtime.evaluate` only for the shim bundles.
//!
//! Every [`super::SteamTiming::cdp_poll`] (2 s) and whenever something changed, the link:
//! 1. stays disconnected while `layers.l2` is not switched on (setting off, or safe mode), the
//!    port is 0, or `shim.js` is not installed;
//! 2. checks the DevTools listener ([`super::listener`]): a socket another uid or another program
//!    owns is `foreign` and never connected to;
//! 3. lists `/json` and picks the target by the §7.1 rule (`page`, title `SharedJSContext`,
//!    origin exactly `https://steamloopback.host`, exactly one match), checking the remembered
//!    id and origin again before each re-injection;
//! 4. once per listener (Steam start), opens a DevTools WebSocket with
//!    `Origin: http://example.invalid` and closes it at once (`cdp.originCheck`);
//! 5. after opening the injection's WebSocket and before sending anything on it, checks that the
//!    far end of the connection is a socket one of the checked owners holds
//!    ([`listener::peer_held_by`]): the listener could have changed hands since the check;
//! 6. while injected, probes the handler object with `Runtime.getProperties`: a reload or a
//!    destroyed execution context makes the `objectId` dead, and the shim is injected again with
//!    a new binding name and nonce, `Runtime.removeBinding` of the previous name first.
//!
//! Injection: `Runtime.addBinding {name}`, then `Runtime.evaluate` of `shim.js` with
//! `returnByValue: false`. `shim.js` (packages/shim, `dist/shim.meta.json`) is one classic-script
//! expression with two string placeholders, [`PLACEHOLDER_BINDING`] and [`PLACEHOLDER_NONCE`],
//! each exactly once; hostd replaces them with the JSON strings of the injection's binding name
//! and nonce (a bundle with another count is refused) and keeps the `objectId` of the handler
//! object it evaluates to (the shim copies the binding into its closure and deletes the global;
//! nothing stays on `window`). Before an injection ends or is replaced, hostd stops its instance
//! through the handler ([`STOP_FUNCTION`]). `shim-l3.js` carries no placeholder: hostd evaluates
//! it (`returnByValue: false`) to shim-l3's start function and starts it through the shim's
//! handler ([`L3_START_FUNCTION`], the boot object as a value argument); the handler hands its
//! shim-l3 port out once per injection, and [`L3_STATE_FUNCTION`] says whether it has. Neither
//! shim listens on `window`.
//!
//! Shim → host payloads arrive as `Runtime.bindingCalled` and are untrusted: a wrong binding
//! name, a wrong nonce, another execution context than the one of the injection's first valid
//! `hello`, or invalid JSON is dropped and counted (`cdp.dropped`); after 100 drops in 10 s from
//! one context, that context is ignored until the next injection. Host → shim messages go
//! through one ordered queue per injection ([`Outbox`]) as `Runtime.callFunctionOn {objectId,
//! functionDeclaration: "function(m){this.receive(m)}", arguments: [{value: "<json>"}]}`, within
//! the §7.1 size limits; a plugin's pushes take a bounded share of it, so no plugin can end or
//! starve the connection.
//!
//! The link reports an injection's end with whether it counts towards the §4 crash breaker: a
//! reload or Steam exit within 60 s of an injection into a Steam that had run for 2 minutes (or
//! whose main process was not found), unless hostd itself restarted Steam.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, oneshot, Notify};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use bathys_proto::api::{CdpBind, CdpHealth, Push};
use bathys_proto::rpc::{ErrorCode, RpcError};
use bathys_proto::shim::{
    self as shimproto, decode_binding_payload, host_message_limit, op_names, push_names, select_target_by, CdpTarget,
    HelloParams, HelloResult, ShimContract, ShimResultParams, DROP_LIMIT, DROP_WINDOW_MS, RECEIVE_FUNCTION,
};
use bathys_steam::cdp::{CdpEndpoint, CdpEvent, CdpSession, EvaluateOptions};
use bathys_steam::Steam;

use crate::clients::{ClientSink, Offer};
use crate::ctx::HostCtx;
use crate::steam::shim::{ShimLink, ShimRequest};
use crate::steam::ListenerPolicy;
use crate::steam::{listener, restart};
use crate::types::{internal, not_supported, rpc_err, ConnId, Endpoint, Layer, RpcResult};

/// The Origin hostd sends once per Steam start to see whether Steam refuses foreign origins.
pub const PROBE_ORIGIN: &str = "http://example.invalid";

/// Host → shim messages counted per injection before one that no plugin caused ends the connection (§7.1).
const QUEUE: usize = 512;
/// A plugin's pushes queued per injection beside its trees and stylesheets, before more are refused (§7.1).
const PLUGIN_SHARE: usize = 32;
/// All plugins' such pushes together (the rest of [`QUEUE`] stays the host's).
const PLUGINS_SHARE: usize = 256;

/// One injection's host → shim messages, in order (§7.1). A plugin's `surface.tree` takes the place of its tree for the
/// same target still queued, its `styles` of its set still queued, and a close of a queued close of the same modal,
/// page or dialog, so the queue holds one of each per target; what is queued for a target that closes goes
/// ([`Outbox::forget`], and a close), and a close whose open is still queued cancels both. So trees and closes are bounded by the targets
/// shim-l3 has, and take no place. The pushes a plugin starts (`ref`, `modal.open`, `route.open`, the `dialog.open` of
/// its `ui.confirm` or `ui.details`) take at most [`PLUGIN_SHARE`] places for it, all plugins' at most
/// [`PLUGINS_SHARE`], beyond which they are refused ([`Offer::Refused`]); the host's messages (responses, requests,
/// its own pushes) take the rest of [`QUEUE`], beyond which one about a plugin is dropped and another ends the
/// connection ([`Offer::Gone`]).
#[derive(Default)]
struct Outbox {
    items: Mutex<VecDeque<Item>>,
    ready: Notify,
}

struct Item {
    json: String,
    key: Option<String>,
    target: Option<String>,
    share: Option<String>,
    opens: bool,
    closes: bool,
}

/// What a host → shim push is to the [`Outbox`].
#[derive(Debug, Default, PartialEq)]
struct Kind<'a> {
    /// A newer push of the same key takes its place: a plugin's tree for one target, its stylesheets, a close.
    key: Option<String>,
    /// The surface instance, modal, page or dialog it is for.
    target: Option<String>,
    /// The plugin that started it, whose share it takes.
    share: Option<&'a str>,
    /// The plugin it is about.
    plugin: Option<&'a str>,
    /// It opens its target (a modal, page or dialog).
    opens: bool,
    /// It closes its target.
    closes: bool,
}

fn queued_as(push: &Push) -> Kind<'_> {
    let p = &push.p;
    let plugin = p.get("plugin").and_then(Value::as_str);
    let at = |surface: &Value, id: &Value, inst: &Value| Some(json!([plugin, surface, id, inst]).to_string());
    let modal = || at(&json!("modal"), &p["modalId"], &Value::Null);
    let page = || Some(json!([plugin, "page", p["id"]]).to_string());
    let dialog = || Some(json!(["dialog", p["dialogId"]]).to_string());
    let k = Kind { plugin, ..Kind::default() };
    let close = |target: Option<String>| Kind {
        key: target.as_ref().map(|t| format!("close {t}")),
        target,
        closes: true,
        plugin,
        ..Kind::default()
    };
    match push.ev.as_str() {
        push_names::SURFACE_TREE => {
            let target = at(&p["surface"], &p["id"], &p["inst"]);
            Kind { key: target.as_ref().map(|t| format!("tree {t}")), target, ..k }
        }
        push_names::STYLES => Kind { key: Some(json!(["styles", plugin]).to_string()), ..k },
        push_names::REF => Kind { target: at(&p["surface"], &p["id"], &p["inst"]), share: plugin, ..k },
        push_names::MODAL_OPEN => Kind { target: modal(), share: plugin, opens: true, ..k },
        push_names::ROUTE_OPEN => Kind { target: page(), share: plugin, opens: true, ..k },
        push_names::DIALOG_OPEN => {
            let started = matches!(p["kind"].as_str(), Some("confirm" | "details"));
            Kind { target: dialog(), share: plugin.filter(|_| started), opens: true, ..k }
        }
        push_names::MODAL_CLOSED => close(modal()),
        push_names::ROUTE_CLOSE => close(page()),
        push_names::DIALOG_CLOSED => close(dialog()),
        _ => k,
    }
}

impl Outbox {
    fn put(&self, json: String, k: Kind<'_>) -> Offer {
        let mut q = self.items.lock().unwrap_or_else(|p| p.into_inner());
        if k.closes {
            // What is queued for the target goes; with its open among it, shim-l3 never saw it: nothing to close.
            let opened = q.iter().any(|i| i.opens && i.target == k.target);
            q.retain(|i| i.target != k.target || i.closes);
            if opened {
                return Offer::Queued;
            }
        }
        if let Some(i) = k.key.as_ref().and_then(|key| q.iter_mut().find(|i| i.key.as_ref() == Some(key))) {
            i.json = json;
            return Offer::Replaced;
        }
        if k.key.is_none() {
            let counted: Vec<Option<&str>> = q.iter().filter(|i| i.key.is_none()).map(|i| i.share.as_deref()).collect();
            let plugins = counted.iter().filter(|p| p.is_some()).count();
            match k.share {
                Some(p)
                    if plugins >= PLUGINS_SHARE
                        || counted.iter().filter(|o| **o == Some(p)).count() >= PLUGIN_SHARE =>
                {
                    return Offer::Refused
                }
                // A message about a plugin is dropped rather than end the connection (the rules above keep it from
                // coming to this).
                None if counted.len() >= QUEUE && k.plugin.is_some() => return Offer::Refused,
                None if counted.len() >= QUEUE => return Offer::Gone,
                _ => {}
            }
        }
        let share = k.share.map(str::to_owned);
        q.push_back(Item { json, key: k.key, target: k.target, share, opens: k.opens, closes: k.closes });
        self.ready.notify_one();
        Offer::Queued
    }

    /// Drop what is still queued for `target`, which closed.
    fn forget(&self, target: &str) {
        self.items.lock().unwrap_or_else(|p| p.into_inner()).retain(|i| i.target.as_deref() != Some(target));
    }

    async fn take(&self) -> String {
        loop {
            let next = self.items.lock().unwrap_or_else(|p| p.into_inner()).pop_front();
            if let Some(i) = next {
                return i.json;
            }
            self.ready.notified().await;
        }
    }
}

/// The largest bundle hostd evaluates.
const MAX_BUNDLE_BYTES: u64 = 16 * 1024 * 1024;

/// Which page a link injects into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LinkKind {
    /// `shim.js` in Steam's `SharedJSContext` (§7.1), while L2 is on.
    #[default]
    SteamUi,
    /// `shim-store.js` in an isolated world of a game's store page (§7.4), while L3 is on.
    StorePage,
}

impl LinkKind {
    fn matches(self) -> fn(&CdpTarget) -> bool {
        match self {
            LinkKind::SteamUi => shimproto::is_shared_js_context,
            LinkKind::StorePage => shimproto::is_store_app_page,
        }
    }
}

/// Link settings.
#[derive(Debug, Clone)]
pub struct CdpLinkConfig {
    /// The page it injects into.
    pub kind: LinkKind,
    /// DevTools host (`127.0.0.1`).
    pub host: String,
    /// DevTools port (§4: 8080; 0 disables the link).
    pub port: u16,
    /// Listener ownership rules.
    pub listener: ListenerPolicy,
    /// The bundle: `shim.js`, or `shim-store.js` for [`LinkKind::StorePage`].
    pub shim_js: PathBuf,
    /// Poll interval (§4: 2 s).
    pub poll: Duration,
    /// Timeout of one DevTools exchange.
    pub request_timeout: Duration,
    /// How long the shim may take to say `hello`.
    pub hello_timeout: Duration,
    /// An injection lost this soon counts towards the crash breaker (§4: 60 s) ...
    pub early: Duration,
    /// ... when Steam's main process had run this long at the injection, or was not found (§4: 2 minutes).
    pub steam_age: Duration,
    /// Steam, whose main process's age is read at each injection.
    pub steam: Steam,
}

/// Why an injection ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LostReason {
    /// The target reloaded or its execution context was destroyed (the handler is dead), or the
    /// target was replaced.
    Reload,
    /// Steam's DevTools endpoint went away (Steam exited).
    SteamExit,
    /// The shim never said `hello`.
    NoHello,
    /// hostd turned the link off (setting, safe mode, shutdown, listener ownership).
    Disabled,
}

/// One injection as the service sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InjectionInfo {
    /// Injection counter (new binding name and nonce each time).
    pub n: u64,
    /// The renderer connection registered for it.
    pub conn: ConnId,
    /// [`LinkKind::StorePage`]: the app of the store page, from the target's URL.
    pub appid: Option<u32>,
}

/// What the link tells the service.
#[async_trait]
pub trait LinkEvents: Send + Sync {
    /// A shim request of the current injection (any op but `hello` and `shim.result`, params
    /// already checked with `bathys_proto::shim::normalize_op_params`). The value or error is
    /// sent back when the request had an id.
    async fn on_request(&self, inj: InjectionInfo, op: &str, p: Value) -> RpcResult<Value>;
    /// The shim said `hello` in this injection (`None`: a store page's `hello`, which has no params).
    async fn on_hello(&self, inj: InjectionInfo, hello: Option<HelloParams>);
    /// The injection is gone (`counted`: towards the crash breaker, see the module documentation).
    async fn on_lost(&self, inj: InjectionInfo, counted: bool, reason: LostReason);
    /// The answer `v` to the `surface.open` request `p` could not be sent (§7.1): shim-l3 never learns the instance, so
    /// it is closed again.
    async fn on_unanswered(&self, inj: InjectionInfo, p: Value, v: Value);
    /// Something in `health.cdp` or the link status changed.
    fn on_status(&self);
}

/// The link's coarse state (for L2 health).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkStatus {
    /// Not trying (L2 off, port 0).
    Disabled,
    /// `shim.js` is not installed.
    NoBundle,
    /// Nothing listens on the DevTools port.
    Closed,
    /// The listener is not Steam's.
    Foreign,
    /// `/json` did not answer.
    Unreachable,
    /// No unique `SharedJSContext` target (`matches` found).
    NoTarget {
        /// How many targets matched.
        matches: usize,
    },
    /// Injected; waiting for `hello`.
    WaitingHello,
    /// The shim said hello.
    Ready,
    /// The injection failed.
    Failed(String),
}

struct Injection {
    n: u64,
    target_id: String,
    session: CdpSession,
    binding: String,
    nonce: String,
    handler: String,
    context: Option<i64>,
    hello: Option<Option<HelloParams>>,
    conn: ConnId,
    appid: Option<u32>,
    injected_at: Instant,
    /// How long Steam's main process had run at the injection (`None`: not found).
    steam_age: Option<Duration>,
    out: Arc<Outbox>,
    tasks: Vec<JoinHandle<()>>,
    drops: HashMap<i64, VecDeque<Instant>>,
    paused: HashSet<i64>,
}

impl Injection {
    fn info(&self) -> InjectionInfo {
        InjectionInfo { n: self.n, conn: self.conn, appid: self.appid }
    }
}

struct State {
    status: LinkStatus,
    inj: Option<Injection>,
    pending: HashMap<u64, oneshot::Sender<RpcResult<Value>>>,
    next_id: u64,
    injections: u64,
    dropped: u64,
    bind: CdpBind,
    origin_check: Option<bool>,
    origin_checked: Option<BTreeSet<u64>>,
    owners: Option<(BTreeSet<u64>, BTreeSet<u32>)>,
    other_clients: Vec<String>,
    polls: u64,
    prev_binding: Option<String>,
    expect_exit_until: Option<Instant>,
}

struct Inner {
    cfg: CdpLinkConfig,
    ctx: HostCtx,
    events: OnceLock<Weak<dyn LinkEvents>>,
    state: Mutex<State>,
    kick: Notify,
    task: Mutex<Option<JoinHandle<()>>>,
    /// Serialises checks (the poll task and an explicit `check_now`).
    checking: tokio::sync::Mutex<()>,
}

/// The CDP shim link.
#[derive(Clone)]
pub struct CdpLink {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for CdpLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CdpLink").field("port", &self.inner.cfg.port).finish_non_exhaustive()
    }
}

fn lock(m: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn random_hex(n: usize) -> RpcResult<String> {
    crate::util::random::try_hex(n).map_err(|_| internal("the OS random source is unavailable"))
}

/// Is a DevTools error the "handler is dead" kind (reload, destroyed context)?
/// Is `ws` the DevTools WebSocket of target `id` on the listener hostd checked (`ws://<host>:<port>
/// /devtools/page/<id>`)? The URL comes from the `/json` listing: hostd connects (and runs the
/// Origin probe) only to the listener whose owner it verified, never to an address a listing
/// names.
pub fn debugger_url_ok(ws: &str, host: &str, port: u16, id: &str) -> bool {
    !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && ws == format!("ws://{host}:{port}/devtools/page/{id}")
}

fn dead_object(e: &bathys_steam::cdp::CdpError) -> bool {
    match e {
        bathys_steam::cdp::CdpError::Protocol { message, .. } => {
            let m = message.to_ascii_lowercase();
            m.contains("cannot find context")
                || m.contains("could not find object")
                || m.contains("context was destroyed")
        }
        bathys_steam::cdp::CdpError::Disconnected => true,
        _ => false,
    }
}

impl CdpLink {
    /// A link (not started).
    pub fn new(ctx: HostCtx, cfg: CdpLinkConfig) -> CdpLink {
        CdpLink {
            inner: Arc::new(Inner {
                cfg,
                ctx,
                events: OnceLock::new(),
                state: Mutex::new(State {
                    status: LinkStatus::Disabled,
                    inj: None,
                    pending: HashMap::new(),
                    next_id: 1,
                    injections: 0,
                    dropped: 0,
                    bind: CdpBind::Unknown,
                    origin_check: None,
                    origin_checked: None,
                    owners: None,
                    other_clients: Vec::new(),
                    polls: 0,
                    prev_binding: None,
                    expect_exit_until: None,
                }),
                kick: Notify::new(),
                task: Mutex::new(None),
                checking: tokio::sync::Mutex::new(()),
            }),
        }
    }

    /// Set the service that receives the link's events (once).
    pub fn set_events(&self, events: Weak<dyn LinkEvents>) {
        let _ = self.inner.events.set(events);
    }

    /// Start the poll loop.
    pub fn start(&self) {
        let inner = self.inner.clone();
        let task = tokio::spawn(async move {
            let mut tick = tokio::time::interval(inner.cfg.poll);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = tick.tick() => {}
                    () = inner.kick.notified() => {}
                    _ = inner.ctx.shutdown_requested() => break,
                }
                Inner::check(&inner).await;
            }
        });
        if let Some(old) = self.inner.task.lock().unwrap_or_else(|p| p.into_inner()).replace(task) {
            old.abort();
        }
    }

    /// Check now instead of at the next poll.
    pub fn check_now(&self) {
        self.inner.kick.notify_one();
    }

    /// Run one check and wait for it (tests, start).
    pub async fn check_once(&self) {
        Inner::check(&self.inner).await;
    }

    /// Stop: end the injection (pending requests fail) and the loop.
    pub async fn stop(&self) {
        if let Some(t) = self.inner.task.lock().unwrap_or_else(|p| p.into_inner()).take() {
            t.abort();
        }
        Inner::teardown(&self.inner, LostReason::Disabled).await;
    }

    /// hostd is about to restart Steam: the next loss is not an early failure (§4 breaker).
    pub fn expect_steam_exit(&self, within: Duration) {
        lock(&self.inner.state).expect_exit_until = Some(Instant::now() + within);
    }

    /// The link status.
    pub fn status(&self) -> LinkStatus {
        lock(&self.inner.state).status.clone()
    }

    /// The current injection, once it said hello.
    pub fn ready_injection(&self) -> Option<InjectionInfo> {
        let st = lock(&self.inner.state);
        st.inj.as_ref().filter(|i| i.hello.is_some()).map(Injection::info)
    }

    /// The `hello` of the current injection.
    pub fn hello(&self) -> Option<HelloParams> {
        lock(&self.inner.state).inj.as_ref().and_then(|i| i.hello.clone().flatten())
    }

    fn ready_session(&self, n: u64) -> RpcResult<(CdpSession, String)> {
        let st = lock(&self.inner.state);
        let i = st.inj.as_ref().filter(|i| i.n == n && i.hello.is_some()).ok_or_else(|| not_supported("the shim"))?;
        Ok((i.session.clone(), i.handler.clone()))
    }

    /// Load shim-l3 into injection `n`, waiting at most `timeout`: evaluate `l3` (the bundle
    /// text) to its start function, then start it through the shim's handler with `boot` (data
    /// only: the build and the anchor packs). Returns what shim-l3 answered: its status
    /// (`inert: no port` when the shim had already handed out its port in this injection) and
    /// which of `boot.pack` it took.
    pub async fn load_l3(&self, n: u64, l3: &str, boot: &Value, timeout: Duration) -> RpcResult<L3Start> {
        let (session, handler) = self.ready_session(n)?;
        let opts = EvaluateOptions {
            await_promise: false,
            return_by_value: false,
            user_gesture: false,
            timeout: Some(timeout),
            context_id: None,
        };
        let start = session.evaluate_raw(l3, &opts).await.map_err(|e| cdp_err("shim-l3", &e))?;
        let Some(start_id) = start.object_id.filter(|_| start.object_type == "function") else {
            return Err(internal("shim-l3.js did not evaluate to its start function"));
        };
        let r = call_on(
            &session,
            &handler,
            L3_START_FUNCTION,
            json!([{"objectId": start_id}, {"value": boot}]),
            timeout,
            "shim-l3",
        )
        .await;
        let _ = session.call_with_timeout("Runtime.releaseObject", json!({"objectId": start_id}), timeout).await;
        L3Start::parse(&r?).ok_or_else(|| internal("shim-l3 returned no status"))
    }

    /// Where shim-l3 stands in injection `n` (`none`, `attached` or `stopped`, from the shim's
    /// handler).
    pub async fn l3_state(&self, n: u64) -> RpcResult<String> {
        let (session, handler) = self.ready_session(n)?;
        match call_on(&session, &handler, L3_STATE_FUNCTION, json!([]), self.inner.cfg.request_timeout, "l3State")
            .await?
        {
            Value::String(s) => Ok(s),
            _ => Err(internal("the shim gave no shim-l3 state")),
        }
    }
}

/// What shim-l3's start function answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct L3Start {
    /// `bathysphere shim-l3 <version>: started`, or `inert: <why>`.
    pub status: String,
    /// The pack it took.
    pub pack: PackTaken,
}

/// Which of the boot packs shim-l3 took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackTaken {
    /// The one at this index of `boot.pack`.
    Index(usize),
    /// None (it refused them all, or it did not start).
    None,
    /// It did not say (a bundle that answers a bare status string).
    Unknown,
}

impl L3Start {
    /// `{status, pack}` (`pack` an index or null), or a bare status string; anything else (an
    /// index that is no integer) is refused.
    pub fn parse(v: &Value) -> Option<L3Start> {
        match v {
            Value::String(s) => Some(L3Start { status: s.clone(), pack: PackTaken::Unknown }),
            Value::Object(o) => {
                let status = o.get("status")?.as_str()?.to_owned();
                let pack = match o.get("pack") {
                    None => PackTaken::Unknown,
                    Some(Value::Null) => PackTaken::None,
                    Some(i) => PackTaken::Index(usize::try_from(i.as_u64()?).ok()?),
                };
                Some(L3Start { status, pack })
            }
            _ => None,
        }
    }
}

/// `Runtime.callFunctionOn` on `object` with `args`, by value.
async fn call_on(
    session: &CdpSession,
    object: &str,
    function: &str,
    args: Value,
    timeout: Duration,
    what: &str,
) -> RpcResult<Value> {
    let r = session
        .call_with_timeout(
            "Runtime.callFunctionOn",
            json!({"objectId": object, "functionDeclaration": function, "arguments": args,
                   "returnByValue": true, "awaitPromise": false}),
            timeout,
        )
        .await
        .map_err(|e| cdp_err(what, &e))?;
    if r.get("exceptionDetails").is_some() {
        return Err(internal(format!("{what} threw")));
    }
    Ok(r.get("result").and_then(|o| o.get("value")).cloned().unwrap_or(Value::Null))
}

fn cdp_err(what: &str, e: &bathys_steam::cdp::CdpError) -> RpcError {
    match e {
        bathys_steam::cdp::CdpError::Timeout(_) => {
            rpc_err(ErrorCode::Etimedout, format!("{what}: Steam did not answer"))
        }
        bathys_steam::cdp::CdpError::Exception(_) => internal(format!("{what} threw while loading")),
        other => internal(format!("{what}: {other}")),
    }
}

/// The binding-name placeholder of the shim bundles (a JSON string literal, exactly once).
pub const PLACEHOLDER_BINDING: &str = "\"__BATHYS_SHIM_BINDING__\"";
/// The nonce placeholder (a JSON string literal, exactly once).
pub const PLACEHOLDER_NONCE: &str = "\"__BATHYS_SHIM_NONCE__\"";
/// How hostd starts shim-l3: called on the shim's handler with shim-l3's start function and the
/// boot object; the handler hands out its port once per injection.
pub const L3_START_FUNCTION: &str = "function(start, boot){return start(this.l3port(), boot)}";
/// Where shim-l3 stands (`none`, `attached`, `stopped`), called on the shim's handler.
pub const L3_STATE_FUNCTION: &str = "function(){return this.l3State()}";
/// How hostd stops the shim of an injection it ends or replaces, called on the shim's handler.
pub const STOP_FUNCTION: &str = "function(){this.stop()}";

fn replace_once(text: &str, placeholder: &str, value: &str, what: &str) -> RpcResult<String> {
    match text.matches(placeholder).count() {
        1 => Ok(text.replacen(placeholder, value, 1)),
        _ => Err(internal(format!("{what} is not a Bathysphere bundle (placeholder count)"))),
    }
}

fn js_string(s: &str) -> String {
    Value::String(s.to_owned()).to_string()
}

/// The `Runtime.evaluate` text of an injection: `shim.js` with the binding name and nonce in
/// place of its placeholders (each must occur exactly once).
pub fn injection_source(bundle: &str, binding: &str, nonce: &str) -> RpcResult<String> {
    let s = replace_once(bundle, PLACEHOLDER_BINDING, &js_string(binding), "shim.js")?;
    replace_once(&s, PLACEHOLDER_NONCE, &js_string(nonce), "shim.js")
}

fn response_json(id: u64, r: &RpcResult<Value>) -> String {
    let mut m = Map::new();
    m.insert("id".into(), id.into());
    match r {
        Ok(v) => {
            m.insert("ok".into(), true.into());
            m.insert("v".into(), v.clone());
        }
        Err(e) => {
            m.insert("ok".into(), false.into());
            m.insert("e".into(), json!({"code": e.code.as_str(), "message": e.message}));
        }
    }
    Value::Object(m).to_string()
}

impl Inner {
    fn events(&self) -> Option<Arc<dyn LinkEvents>> {
        self.events.get().and_then(Weak::upgrade)
    }

    fn set_status(&self, s: LinkStatus) {
        let changed = {
            let mut st = lock(&self.state);
            let changed = st.status != s;
            st.status = s;
            changed
        };
        if changed {
            if let Some(ev) = self.events() {
                ev.on_status();
            }
        }
    }

    fn enabled(&self) -> bool {
        let layer = match self.cfg.kind {
            LinkKind::SteamUi => Layer::L2,
            LinkKind::StorePage => Layer::L3,
        };
        self.cfg.port != 0 && self.ctx.layer_switched_on(layer)
    }

    async fn check(this: &Arc<Inner>) {
        let _guard = this.checking.lock().await;
        if !this.enabled() {
            Inner::teardown(this, LostReason::Disabled).await;
            this.set_status(LinkStatus::Disabled);
            return;
        }
        if !this.cfg.shim_js.is_file() {
            Inner::teardown(this, LostReason::Disabled).await;
            this.set_status(LinkStatus::NoBundle);
            return;
        }
        // Listener ownership (blocking /proc reads).
        let (proc_root, names, uid, port) = (
            this.cfg.listener.proc_root.clone(),
            this.cfg.listener.process_names.clone(),
            this.ctx.uid(),
            this.cfg.port,
        );
        let (known, poll_n) = {
            let mut st = lock(&this.state);
            st.polls += 1;
            (st.owners.as_ref().map(|(_, o)| o.clone()), st.polls)
        };
        let scan_clients = poll_n % 15 == 1;
        let r = tokio::task::spawn_blocking(move || {
            let rep = listener::check(&proc_root, port, uid, &names, known.as_ref());
            let others = scan_clients.then(|| listener::other_clients(&proc_root));
            (rep, others)
        })
        .await;
        let Ok((rep, others)) = r else { return };
        let bind_changed = {
            let mut st = lock(&this.state);
            let changed = st.bind != rep.bind || others.as_ref().is_some_and(|o| *o != st.other_clients);
            st.bind = rep.bind;
            if let Some(o) = others {
                st.other_clients = o;
            }
            st.owners = rep.usable().then(|| (rep.inodes.clone(), rep.owners.clone()));
            changed
        };
        if bind_changed {
            if let Some(ev) = this.events() {
                ev.on_status();
            }
        }
        match rep.bind {
            CdpBind::Closed => {
                Inner::teardown(this, LostReason::SteamExit).await;
                this.set_status(LinkStatus::Closed);
                return;
            }
            CdpBind::Foreign => {
                Inner::teardown(this, LostReason::Disabled).await;
                this.set_status(LinkStatus::Foreign);
                return;
            }
            _ => {}
        }
        let endpoint = CdpEndpoint { host: this.cfg.host.clone(), port: this.cfg.port };
        let targets = match bathys_steam::cdp::list_targets(&endpoint, this.cfg.request_timeout).await {
            Ok(t) => t,
            Err(_) => {
                Inner::teardown(this, LostReason::SteamExit).await;
                this.set_status(LinkStatus::Unreachable);
                return;
            }
        };
        let targets: Vec<CdpTarget> = targets
            .into_iter()
            .map(|t| CdpTarget {
                id: t.id,
                kind: t.target_type,
                title: t.title,
                url: t.url,
                web_socket_debugger_url: t.web_socket_debugger_url,
            })
            .collect();
        let target = match select_target_by(&targets, this.cfg.kind.matches()) {
            Ok(t) => t.clone(),
            Err(shimproto::TargetError::NotUnique { matches }) => {
                Inner::teardown(this, LostReason::Reload).await;
                this.set_status(LinkStatus::NoTarget { matches });
                return;
            }
        };
        // The Origin probe, once per listener (the Steam UI link makes it).
        let probe = this.cfg.kind == LinkKind::SteamUi && {
            let st = lock(&this.state);
            st.origin_checked.as_ref() != Some(&rep.inodes)
        };
        if probe {
            if let Some(ws) = target
                .web_socket_debugger_url
                .as_ref()
                .filter(|ws| debugger_url_ok(ws, &this.cfg.host, this.cfg.port, &target.id))
            {
                let refused = origin_refused(ws, this.cfg.request_timeout).await;
                let mut st = lock(&this.state);
                st.origin_check = refused;
                st.origin_checked = Some(rep.inodes.clone());
                drop(st);
                if let Some(ev) = this.events() {
                    ev.on_status();
                }
            }
        }
        // An existing injection: same target, alive?
        let current = {
            let st = lock(&this.state);
            st.inj.as_ref().map(|i| {
                (i.target_id.clone(), i.session.clone(), i.handler.clone(), i.hello.is_some(), i.injected_at, i.appid)
            })
        };
        if let Some((tid, session, handler, said_hello, at, appid)) = current {
            // A store page that now shows another app is a new injection.
            let moved = this.cfg.kind == LinkKind::StorePage && appid != shimproto::store_app_id(&target.url);
            if tid != target.id || session.is_closed() || moved {
                Inner::teardown(this, LostReason::Reload).await;
            } else {
                let probe = session
                    .call_with_timeout(
                        "Runtime.getProperties",
                        json!({"objectId": handler, "ownProperties": true}),
                        this.cfg.request_timeout,
                    )
                    .await;
                match probe {
                    Err(e) if dead_object(&e) => Inner::teardown(this, LostReason::Reload).await,
                    _ if !said_hello && at.elapsed() > this.cfg.hello_timeout => {
                        Inner::teardown(this, LostReason::NoHello).await;
                        this.set_status(LinkStatus::Failed("the shim did not say hello".into()));
                        return;
                    }
                    _ => return,
                }
            }
        }
        // A loss handled above may have turned L2 off (the crash breaker).
        if !this.enabled() {
            this.set_status(LinkStatus::Disabled);
            return;
        }
        if let Err(e) = Inner::inject(this, &target).await {
            tracing::warn!(code = e.code.as_str(), "shim injection failed");
            this.set_status(LinkStatus::Failed(e.message));
        }
    }

    async fn inject(this: &Arc<Inner>, target: &CdpTarget) -> RpcResult<()> {
        // Check the target again right before injecting (§7.1, §7.4).
        let kind = this.cfg.kind;
        if !kind.matches()(target) {
            return Err(internal("the target no longer matches"));
        }
        let appid = (kind == LinkKind::StorePage).then(|| shimproto::store_app_id(&target.url)).flatten();
        let ws = target.web_socket_debugger_url.clone().ok_or_else(|| internal("the target has no debugger URL"))?;
        if !debugger_url_ok(&ws, &this.cfg.host, this.cfg.port, &target.id) {
            return Err(internal("the target's debugger URL is not on the checked DevTools listener"));
        }
        let bundle = crate::util::fs::read_limited(&this.cfg.shim_js, MAX_BUNDLE_BYTES)
            .map_err(|e| internal(format!("shim.js: {e}")))
            .and_then(|b| String::from_utf8(b).map_err(|_| internal("shim.js is not UTF-8")))?;
        let binding = format!("b{}", random_hex(16)?);
        let nonce = random_hex(32)?;
        let source = injection_source(&bundle, &binding, &nonce)?;
        let steam = this.cfg.steam.clone();
        let age = move || restart::process_uptime(&steam.config().proc_root, steam.proc().steam_pid()?);
        let steam_age = tokio::task::spawn_blocking(age).await.ok().flatten();
        let t = this.cfg.request_timeout;
        let session = CdpSession::connect_with_timeout(&ws, t).await.map_err(|e| cdp_err("connect", &e))?;
        // The listener could have changed hands since it was checked: the far end of this
        // connection must be held by one of the checked owners before anything is sent on it.
        let owners = lock(&this.state).owners.as_ref().map(|(_, o)| o.clone());
        let proc_root = this.cfg.listener.proc_root.clone();
        let held = match (owners, session.addrs()) {
            (Some(owners), Some((ours, theirs))) => {
                tokio::task::spawn_blocking(move || listener::peer_held_by(&proc_root, ours, theirs, &owners))
                    .await
                    .unwrap_or(false)
            }
            _ => false,
        };
        if !held {
            session.close().await;
            return Err(internal("the DevTools connection is not held by the checked Steam process"));
        }
        let mut events = session.events();
        let prev = lock(&this.state).prev_binding.clone();
        if let Some(prev) = prev {
            let _ = session.call_with_timeout("Runtime.removeBinding", json!({ "name": prev }), t).await;
        }
        // A store page: an isolated world the page's own scripts cannot reach, and the binding only there (§7.4).
        let world = match kind {
            LinkKind::SteamUi => None,
            LinkKind::StorePage => {
                let tree = session.call_with_timeout("Page.getFrameTree", json!({}), t).await;
                let tree = tree.map_err(|e| cdp_err("getFrameTree", &e))?;
                // The app of the document the world is made in, not of the listing a moment ago.
                let url = tree.pointer("/frameTree/frame/url").and_then(Value::as_str).unwrap_or_default();
                if shimproto::store_app_id(url) != appid {
                    return Err(internal("the store page moved"));
                }
                let frame = tree.pointer("/frameTree/frame/id").and_then(Value::as_str).map(str::to_owned);
                let frame = frame.ok_or_else(|| internal("the store page has no main frame"))?;
                let w = json!({"frameId": frame, "worldName": shimproto::STORE_WORLD, "grantUniversalAccess": false});
                let w = session.call_with_timeout("Page.createIsolatedWorld", w, t).await;
                let w = w.map_err(|e| cdp_err("createIsolatedWorld", &e))?;
                Some(w.get("executionContextId").and_then(Value::as_i64).ok_or_else(|| internal("no isolated world"))?)
            }
        };
        let add = match world {
            None => json!({ "name": binding }),
            Some(_) => json!({ "name": binding, "executionContextName": shimproto::STORE_WORLD }),
        };
        session.call_with_timeout("Runtime.addBinding", add, t).await.map_err(|e| cdp_err("addBinding", &e))?;
        let n = {
            let mut st = lock(&this.state);
            st.injections += 1;
            st.prev_binding = Some(binding.clone());
            st.injections
        };
        // Read binding calls from now on: the shim says hello while it is being evaluated.
        let (early_tx, mut early_rx) = mpsc::unbounded_channel::<CdpEvent>();
        let collector = tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(ev) => {
                        if early_tx.send(ev).is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });
        let opts = EvaluateOptions {
            await_promise: false,
            return_by_value: false,
            user_gesture: false,
            timeout: Some(t),
            context_id: world,
        };
        let obj = match session.evaluate_raw(&source, &opts).await {
            Ok(o) => o,
            Err(e) => {
                collector.abort();
                session.close().await;
                return Err(cdp_err("shim.js", &e));
            }
        };
        let Some(handler) = obj.object_id else {
            collector.abort();
            session.close().await;
            return Err(internal("shim.js did not evaluate to its handler object"));
        };
        let out = Arc::new(Outbox::default());
        let sink = Arc::new(ShimSink { inner: Arc::downgrade(this), n });
        let endpoint = match kind {
            LinkKind::SteamUi => Endpoint::Shim { injection: n },
            LinkKind::StorePage => Endpoint::StorePage { injection: n },
        };
        let conn = this.ctx.clients().register(endpoint, None, sink);
        let writer =
            tokio::spawn(Inner::writer(Arc::downgrade(this), session.clone(), handler.clone(), out.clone(), t));
        let reader = {
            let weak = Arc::downgrade(this);
            tokio::spawn(async move {
                while let Some(ev) = early_rx.recv().await {
                    let Some(inner) = weak.upgrade() else { break };
                    Inner::on_event(&inner, n, ev);
                }
                // The session is gone: check now.
                if let Some(inner) = weak.upgrade() {
                    inner.kick.notify_one();
                }
            })
        };
        {
            let mut st = lock(&this.state);
            st.inj = Some(Injection {
                n,
                target_id: target.id.clone(),
                session,
                binding,
                nonce,
                handler,
                context: world,
                hello: None,
                conn,
                appid,
                injected_at: Instant::now(),
                steam_age,
                out,
                tasks: vec![collector, writer, reader],
                drops: HashMap::new(),
                paused: HashSet::new(),
            });
        }
        tracing::info!(injection = n, kind = ?kind, "shim injected");
        this.set_status(LinkStatus::WaitingHello);
        Ok(())
    }

    async fn writer(weak: Weak<Inner>, session: CdpSession, handler: String, out: Arc<Outbox>, t: Duration) {
        loop {
            let json = out.take().await;
            let r = session
                .call_with_timeout(
                    "Runtime.callFunctionOn",
                    json!({
                        "objectId": handler,
                        "functionDeclaration": RECEIVE_FUNCTION,
                        "arguments": [{"value": json}],
                        "returnByValue": true,
                        "awaitPromise": false,
                    }),
                    t,
                )
                .await;
            if let Err(e) = &r {
                if dead_object(e) {
                    if let Some(inner) = weak.upgrade() {
                        inner.kick.notify_one();
                    }
                }
            }
        }
    }

    /// Count a dropped payload from `context`; pause it after 100 in 10 s.
    fn drop_payload(st: &mut State, context: i64) {
        st.dropped += 1;
        let Some(inj) = st.inj.as_mut() else { return };
        let now = Instant::now();
        let q = inj.drops.entry(context).or_default();
        q.push_back(now);
        while q.front().is_some_and(|t| now.duration_since(*t) > Duration::from_millis(DROP_WINDOW_MS)) {
            q.pop_front();
        }
        if q.len() >= DROP_LIMIT as usize && inj.paused.insert(context) {
            tracing::warn!(
                injection = inj.n,
                "too many invalid shim payloads from one context; ignoring it until the next injection"
            );
        }
    }

    fn on_event(this: &Arc<Inner>, n: u64, ev: CdpEvent) {
        if ev.method != "Runtime.bindingCalled" {
            if matches!(ev.method.as_str(), "Inspector.detached" | "Inspector.targetCrashed") {
                this.kick.notify_one();
            }
            return;
        }
        let name = ev.params.get("name").and_then(Value::as_str).unwrap_or_default();
        let payload = ev.params.get("payload").and_then(Value::as_str).unwrap_or_default();
        let context = ev.params.get("executionContextId").and_then(Value::as_i64).unwrap_or(-1);
        enum Next {
            Nothing,
            Hello(InjectionInfo, Option<u64>, RpcResult<Option<HelloParams>>),
            Request(InjectionInfo, Option<u64>, String, Value),
            Refuse(Option<u64>, RpcError),
        }
        let next = {
            let mut st = lock(&this.state);
            let Some(inj) = st.inj.as_ref().filter(|i| i.n == n) else { return };
            if inj.paused.contains(&context) {
                return;
            }
            let msg = if name == inj.binding { decode_binding_payload(payload, &inj.nonce) } else { None };
            let Some(msg) = msg else {
                Inner::drop_payload(&mut st, context);
                drop(st);
                this.notify_status();
                return;
            };
            let first_hello = inj.context.is_none() && msg.op == op_names::HELLO;
            if !(first_hello || inj.context == Some(context)) {
                Inner::drop_payload(&mut st, context);
                drop(st);
                this.notify_status();
                return;
            }
            let inj = st.inj.as_mut().expect("checked above");
            if first_hello {
                inj.context = Some(context);
            }
            let info = inj.info();
            match msg.op.as_str() {
                op_names::SHIM_RESULT => {
                    match serde_json::from_value::<ShimResultParams>(msg.p) {
                        Ok(r) => {
                            if let Some(tx) = st.pending.remove(&r.id) {
                                let _ = tx.send(r.outcome.into_result().map_err(|e| sanitize_shim_error(&e)));
                            }
                        }
                        Err(_) => Inner::drop_payload(&mut st, context),
                    }
                    Next::Nothing
                }
                op_names::HELLO => {
                    if inj.hello.is_some() {
                        Next::Refuse(msg.id, RpcError::invalid("hello was already said in this injection"))
                    } else {
                        // A store page's hello has no params (§7.4).
                        let r = match this.cfg.kind {
                            LinkKind::StorePage if msg.p == json!({}) => Ok(None),
                            LinkKind::StorePage => Err(RpcError::invalid("a store page's hello has no params")),
                            LinkKind::SteamUi => {
                                shimproto::normalize_op_params(op_names::HELLO, &msg.p).and_then(|v| {
                                    serde_json::from_value::<HelloParams>(v)
                                        .map(Some)
                                        .map_err(|e| RpcError::invalid(e.to_string()))
                                })
                            }
                        };
                        if let Ok(h) = &r {
                            inj.hello = Some(h.clone());
                        }
                        Next::Hello(info, msg.id, r)
                    }
                }
                _ if inj.hello.is_none() => Next::Refuse(msg.id, rpc_err(ErrorCode::Eperm, "say hello first")),
                op => match shimproto::normalize_op_params(op, &msg.p) {
                    Ok(p) => Next::Request(info, msg.id, op.to_owned(), p),
                    Err(e) => Next::Refuse(msg.id, e),
                },
            }
        };
        match next {
            Next::Nothing => {}
            Next::Refuse(id, e) => {
                if let Some(id) = id {
                    this.send_json(n, response_json(id, &Err(e)), "");
                }
            }
            Next::Hello(info, id, r) => {
                let ok = r.is_ok();
                if let Some(id) = id {
                    let v = r.as_ref().map(|_| {
                        serde_json::to_value(HelloResult {
                            host_version: env!("CARGO_PKG_VERSION").into(),
                            api: bathys_proto::HOST_API_VERSION_STR.into(),
                        })
                        .unwrap_or(Value::Null)
                    });
                    this.send_json(n, response_json(id, &v.map_err(|e| e.clone())), op_names::HELLO);
                }
                if let (true, Ok(h)) = (ok, r) {
                    this.set_status(LinkStatus::Ready);
                    if let Some(ev) = this.events() {
                        tokio::spawn(async move { ev.on_hello(info, h).await });
                    }
                }
            }
            Next::Request(info, id, op, p) => {
                let Some(ev) = this.events() else { return };
                let weak = Arc::downgrade(this);
                tokio::spawn(async move {
                    let open = (op == op_names::SURFACE_OPEN).then(|| p.clone());
                    let r = ev.on_request(info, &op, p).await;
                    answer(weak.upgrade(), &*ev, info, id, &op, open, r).await;
                });
            }
        }
    }

    fn notify_status(&self) {
        if let Some(ev) = self.events() {
            ev.on_status();
        }
    }

    /// Queue the response to an `op` request for injection `n`, within its limit.
    fn send_json(&self, n: u64, json: String, op: &str) -> bool {
        if json.len() > host_message_limit(op) {
            return false;
        }
        let out = lock(&self.state).inj.as_ref().filter(|i| i.n == n).map(|i| i.out.clone());
        out.is_some_and(|o| o.put(json, Kind::default()) == Offer::Queued)
    }

    /// Queue `push` for injection `n` (§7.1), a push a plugin starts within its share ([`Outbox`]).
    fn push_to(&self, n: u64, push: &Push) -> Offer {
        let Ok(json) = serde_json::to_string(push) else { return Offer::Gone };
        if !push_names::ALL.contains(&push.ev.as_str()) || json.len() > host_message_limit(&push.ev) {
            return Offer::Gone;
        }
        let kind = queued_as(push);
        let host = kind.share.is_none();
        let out = lock(&self.state).inj.as_ref().filter(|i| i.n == n && i.hello.is_some()).map(|i| i.out.clone());
        let offer = out.map_or(Offer::Gone, |o| o.put(json, kind));
        if offer == Offer::Refused && host {
            tracing::warn!(injection = n, push = %push.ev, "shim-l3's queue is full: a push about a plugin was dropped");
        }
        offer
    }

    /// [`ClientSink::forget`] for injection `n`.
    fn forget(&self, n: u64, target: &str) {
        let out = lock(&self.state).inj.as_ref().filter(|i| i.n == n).map(|i| i.out.clone());
        if let Some(o) = out {
            o.forget(target);
        }
    }

    async fn teardown(this: &Arc<Inner>, reason: LostReason) {
        let (inj, pending, expected) = {
            let mut st = lock(&this.state);
            let Some(inj) = st.inj.take() else { return };
            let pending: Vec<_> = st.pending.drain().collect();
            let expected = st.expect_exit_until.take().is_some_and(|u| Instant::now() <= u);
            (inj, pending, expected)
        };
        for (_, tx) in pending {
            let _ = tx.send(Err(internal("the shim went away while the request was pending")));
        }
        for t in &inj.tasks {
            t.abort();
        }
        this.ctx.clients().unregister(inj.conn);
        let early = matches!(reason, LostReason::Reload | LostReason::SteamExit)
            && !expected
            && inj.injected_at.elapsed() < this.cfg.early;
        // §4: Steam reloads its UI by itself while it starts, and people quit it soon after.
        let counted = early && inj.steam_age.is_none_or(|a| a >= this.cfg.steam_age);
        if counted && inj.steam_age.is_none() {
            tracing::warn!(injection = inj.n, "Steam's main process was not found at the injection: the loss counts");
        }
        // Stop the instance through its handler (it unregisters from Steam, closes shim-l3's port
        // and answers nothing more); a dead object (reload) or a gone session fails at once.
        if !inj.session.is_closed() {
            let t = this.cfg.request_timeout.min(Duration::from_secs(2));
            let _ = call_on(&inj.session, &inj.handler, STOP_FUNCTION, json!([]), t, "stop").await;
        }
        inj.session.close().await;
        let steam_age_s = inj.steam_age.map(|a| a.as_secs());
        tracing::info!(injection = inj.n, ?reason, early, counted, ?steam_age_s, "shim injection ended");
        if let Some(ev) = this.events() {
            ev.on_lost(inj.info(), counted, reason).await;
        }
        this.set_status(LinkStatus::Disabled);
    }
}

/// A shim error result is shown to the plugin: keep its code, cap its message.
fn sanitize_shim_error(e: &RpcError) -> RpcError {
    let mut msg: String = e.message.chars().filter(|c| !c.is_control()).take(200).collect();
    if msg.is_empty() {
        msg = "Steam's API failed".into();
    }
    RpcError::new(e.code, msg)
}

/// Does Steam refuse a DevTools WebSocket with a foreign `Origin`? `None` when it could not be
/// checked.
pub async fn origin_refused(ws_url: &str, timeout: Duration) -> Option<bool> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::HeaderValue;
    let rest = ws_url.strip_prefix("ws://")?;
    let authority = rest.split('/').next()?;
    let mut req = ws_url.into_client_request().ok()?;
    req.headers_mut().insert("Origin", HeaderValue::from_static(PROBE_ORIGIN));
    let fut = async {
        let stream = tokio::net::TcpStream::connect(authority).await.ok()?;
        match tokio_tungstenite::client_async(req, stream).await {
            Ok((mut ws, _)) => {
                let _ = ws.close(None).await;
                Some(false)
            }
            Err(tokio_tungstenite::tungstenite::Error::Http(_)) => Some(true),
            Err(_) => None,
        }
    };
    tokio::time::timeout(timeout, fut).await.ok().flatten()
}

/// Pushes to one shim injection (registered in [`crate::clients::ClientHub`]).
struct ShimSink {
    inner: Weak<Inner>,
    n: u64,
}

impl std::fmt::Debug for ShimSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShimSink").field("injection", &self.n).finish()
    }
}

impl ClientSink for ShimSink {
    fn send(&self, push: &Push) -> bool {
        self.offer(push) != Offer::Gone
    }

    fn offer(&self, push: &Push) -> Offer {
        self.inner.upgrade().map_or(Offer::Gone, |i| i.push_to(self.n, push))
    }

    fn forget(&self, plugin: &crate::types::PluginId, surface: crate::types::Surface, id: &str, inst: Option<u64>) {
        if let Some(i) = self.inner.upgrade() {
            i.forget(self.n, &json!([plugin, surface, id, inst]).to_string());
        }
    }
}

#[async_trait]
impl ShimLink for CdpLink {
    fn connected(&self) -> bool {
        self.ready_injection().is_some()
    }

    fn contract(&self) -> Option<ShimContract> {
        self.hello().map(|h| h.contract)
    }

    async fn request(&self, req: ShimRequest, timeout: Duration) -> RpcResult<Value> {
        let (id, rx) = {
            let mut st = lock(&self.inner.state);
            let Some(n) = st.inj.as_ref().filter(|i| i.hello.is_some()).map(|i| i.n) else {
                return Err(not_supported("the shim (L2 is not connected)"));
            };
            let id = st.next_id;
            st.next_id += 1;
            let (tx, rx) = oneshot::channel();
            st.pending.insert(id, tx);
            let json = match serde_json::to_string(&req.to_push(id)) {
                Ok(j) => j,
                Err(e) => {
                    st.pending.remove(&id);
                    return Err(internal(e.to_string()));
                }
            };
            let sent = json.len() <= host_message_limit(push_names::SHIM_CALL)
                && st.inj.as_ref().is_some_and(|i| i.n == n && i.out.put(json, Kind::default()) == Offer::Queued);
            if !sent {
                st.pending.remove(&id);
                return Err(rpc_err(ErrorCode::Ebusy, "the shim link is busy"));
            }
            (id, rx)
        };
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(internal("the shim went away while the request was pending")),
            Err(_) => {
                lock(&self.inner.state).pending.remove(&id);
                Err(rpc_err(ErrorCode::Etimedout, "Steam did not answer in time"))
            }
        }
    }

    fn push(&self, push: &Push) -> bool {
        let n = lock(&self.inner.state).inj.as_ref().map(|i| i.n);
        n.is_some_and(|n| matches!(self.inner.push_to(n, push), Offer::Queued | Offer::Replaced))
    }

    fn cdp_health(&self) -> CdpHealth {
        let st = lock(&self.inner.state);
        CdpHealth {
            bind: st.bind,
            origin_check: st.origin_check,
            other_clients: st.other_clients.clone(),
            dropped: st.dropped,
        }
    }
}

/// Answer request `id` (`op`) of injection `info` with `r`; an open (`open`: its params) whose answer can't be sent is
/// closed again ([`LinkEvents::on_unanswered`]), so no instance stays open that shim-l3 does not know.
async fn answer(
    inner: Option<Arc<Inner>>,
    ev: &dyn LinkEvents,
    info: InjectionInfo,
    id: Option<u64>,
    op: &str,
    open: Option<Value>,
    r: RpcResult<Value>,
) {
    let sent = id.zip(inner).is_some_and(|(id, inner)| inner.send_json(info.n, response_json(id, &r), op));
    if let (false, Some(p), Ok(v)) = (sent, open, r) {
        ev.on_unanswered(info, p, v).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Attack: a `/json` listing (another CDP user's proxy, a page that sets its own title, a
    /// listener that changed after the ownership check) names a debugger URL on another host,
    /// port or target. hostd connects only to `ws://<checked host>:<port>/devtools/page/<id>`.
    #[test]
    fn debugger_urls_must_be_on_the_checked_listener() {
        let ok = |ws: &str, id: &str| debugger_url_ok(ws, "127.0.0.1", 8080, id);
        assert!(ok("ws://127.0.0.1:8080/devtools/page/AB12CD-34", "AB12CD-34"));
        for (ws, id) in [
            ("ws://127.0.0.1:9222/devtools/page/A", "A"),
            ("ws://localhost:8080/devtools/page/A", "A"),
            ("ws://evil.example:8080/devtools/page/A", "A"),
            ("ws://127.0.0.1:8080@evil.example/devtools/page/A", "A"),
            ("wss://127.0.0.1:8080/devtools/page/A", "A"),
            ("ws://127.0.0.1:8080/devtools/page/B", "A"),
            ("ws://127.0.0.1:8080/devtools/browser/A", "A"),
            ("ws://127.0.0.1:8080/devtools/page/A?x=1", "A"),
            ("ws://127.0.0.1:8080/devtools/page/../browser/A", "../browser/A"),
            ("ws://127.0.0.1:8080/devtools/page/", ""),
        ] {
            assert!(!ok(ws, id), "{ws} for {id}");
        }
    }

    #[test]
    fn injection_text_replaces_each_placeholder_once() {
        let b = "b0123456789abcdef0123456789abcdef";
        let n = "a".repeat(64);
        let bundle = "(function (binding, nonce) { return {receive(m){}}; })(\"__BATHYS_SHIM_BINDING__\", \"__BATHYS_SHIM_NONCE__\")\n";
        let s = injection_source(bundle, b, &n).unwrap();
        assert!(s.contains(&format!("(\"{b}\", \"{n}\")")));
        assert!(!s.contains("__BATHYS_"));
        // A bundle without the placeholders, or with two of one, is refused.
        assert!(injection_source("(function(){ return {}; })()", b, &n).is_err());
        assert!(injection_source(&format!("{bundle}{bundle}"), b, &n).is_err());
    }

    #[test]
    fn handler_functions_match_the_shim_bundle() {
        // The shim's build records what hostd calls on its handler (packages/shim/dist/shim.meta.json).
        let meta = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/shim/dist/shim.meta.json");
        let Ok(text) = std::fs::read_to_string(&meta) else {
            eprintln!("SKIP: packages/shim is not built");
            return;
        };
        let meta: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(meta["receiveFunction"], RECEIVE_FUNCTION);
        assert_eq!(meta["l3StartFunction"], L3_START_FUNCTION);
        assert_eq!(meta["stopFunction"], STOP_FUNCTION);
    }

    #[test]
    fn the_l3_start_answer() {
        let p = |v: Value| L3Start::parse(&v);
        assert_eq!(
            p(json!({"status": "bathysphere shim-l3 0.1.0: started", "pack": 1})),
            Some(L3Start { status: "bathysphere shim-l3 0.1.0: started".into(), pack: PackTaken::Index(1) })
        );
        assert_eq!(p(json!({"status": "inert: no port", "pack": null})).unwrap().pack, PackTaken::None);
        assert_eq!(p(json!({"status": "started"})).unwrap().pack, PackTaken::Unknown);
        assert_eq!(p(json!("bathysphere shim-l3 0.1.0: started")).unwrap().pack, PackTaken::Unknown);
        for bad in [
            json!(null),
            json!(3),
            json!({"pack": 0}),
            json!({"status": 1}),
            json!({"status": "s", "pack": -1}),
            json!({"status": "s", "pack": 1.5}),
            json!({"status": "s", "pack": "0"}),
        ] {
            assert_eq!(p(bad.clone()), None, "{bad}");
        }
    }

    /// Records what the link tells it.
    #[derive(Default)]
    struct Told(Mutex<Vec<(Value, Value)>>);

    #[async_trait]
    impl LinkEvents for Told {
        async fn on_request(&self, _: InjectionInfo, _: &str, _: Value) -> RpcResult<Value> {
            Ok(Value::Null)
        }
        async fn on_hello(&self, _: InjectionInfo, _: Option<HelloParams>) {}
        async fn on_lost(&self, _: InjectionInfo, _: bool, _: LostReason) {}
        fn on_status(&self) {}
        async fn on_unanswered(&self, _: InjectionInfo, p: Value, v: Value) {
            self.0.lock().unwrap().push((p, v));
        }
    }

    /// §7.1: a plugin's tree for one target, and its stylesheets, take the place of the ones still queued; its other
    /// pushes take at most its share, and all plugins' at most theirs, beyond which they are refused and the connection
    /// stays; the host's messages take the rest of the queue, beyond which one about a plugin is dropped and another
    /// ends the connection. Order is kept.
    #[tokio::test]
    async fn the_outbox_gives_each_plugin_a_share() {
        let o = Outbox::default();
        let put = |json: &str, key: Option<&str>, share: Option<&str>| {
            let target = key.map(|k| format!("target of {k}"));
            o.put(json.into(), Kind { key: key.map(str::to_owned), target, share, ..Kind::default() })
        };
        assert_eq!(put("t1", Some("tree a 1"), None), Offer::Queued);
        for i in 0..PLUGIN_SHARE {
            assert_eq!(put(&format!("a{i}"), None, Some("a")), Offer::Queued);
        }
        assert_eq!(put("over", None, Some("a")), Offer::Refused, "over its share");
        assert_eq!(put("t2", Some("tree a 1"), None), Offer::Replaced, "its newest tree takes the old one's place");
        assert_eq!(put("s1", Some("styles a"), None), Offer::Queued);
        assert_eq!(put("s2", Some("styles a"), None), Offer::Replaced);
        for p in 1..PLUGINS_SHARE / PLUGIN_SHARE {
            for i in 0..PLUGIN_SHARE {
                assert_eq!(put(&format!("p{p}/{i}"), None, Some(&format!("p{p}"))), Offer::Queued);
            }
        }
        assert_eq!(put("late", None, Some("late")), Offer::Refused, "all plugins' share is used");
        for i in 0..QUEUE - PLUGINS_SHARE {
            assert_eq!(put(&format!("h{i}"), None, None), Offer::Queued);
        }
        let about = Kind { plugin: Some("a"), ..Kind::default() };
        assert_eq!(
            o.put("about a".into(), about),
            Offer::Refused,
            "a host message about a plugin is dropped when full"
        );
        assert_eq!(put("full", None, None), Offer::Gone, "another ends the connection");
        assert_eq!((o.take().await, o.take().await), ("t2".to_owned(), "a0".to_owned()));
        assert_eq!(put("again", None, Some("a")), Offer::Queued, "taking makes room");
        let rest: Vec<String> = std::iter::from_fn(|| o.items.lock().unwrap().pop_front().map(|i| i.json)).collect();
        assert_eq!(rest[PLUGIN_SHARE - 1], "s2");
        assert_eq!(rest.last().map(String::as_str), Some("again"));
        assert_eq!(rest.len(), PLUGIN_SHARE - 1 + 1 + (PLUGINS_SHARE - PLUGIN_SHARE) + (QUEUE - PLUGINS_SHARE) + 1);
    }

    /// §7.1: the pushes a plugin starts take its share (`ref`, `modal.open`, `route.open`, its `ui.confirm` and
    /// `ui.details` sheets); closes and the host's own sheets are the host's. What is queued for a target that closes
    /// goes: its tree and refs (`forget`, for an instance shim-l3 closed), or what a close names.
    #[test]
    fn what_a_plugin_starts_takes_its_share_and_a_close_drops_its_target() {
        use crate::types::Surface;
        let push = |ev: &str, p: Value| Push { ev: ev.into(), p };
        let a = "io.example.a";
        let at = json!({"plugin": a, "surface": "route", "id": "page", "inst": 3});
        let with = |extra: Value| {
            let mut p = at.clone();
            p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            p
        };
        let modal = json!({"plugin": a, "pluginName": "A", "modalId": "m:1", "surface": "route", "id": "page", "inst": 3, "tree": {}});
        for (ev, p) in [
            ("ref", with(json!({"key": "k", "op": "pause"}))),
            ("modal.open", modal.clone()),
            ("route.open", json!({"plugin": a, "id": "page"})),
            ("dialog.open", json!({"dialogId": "d", "plugin": a, "pluginName": "A", "kind": "confirm", "title": "t"})),
            ("dialog.open", json!({"dialogId": "d", "plugin": a, "pluginName": "A", "kind": "details", "title": "t"})),
        ] {
            assert_eq!(queued_as(&push(ev, p.clone())).share, Some(a), "{ev} {p}");
        }
        for (ev, p) in [
            ("modal.closed", json!({"plugin": a, "modalId": "m:1"})),
            ("route.close", json!({"plugin": a, "id": "page"})),
            ("dialog.open", json!({"dialogId": "d", "plugin": a, "pluginName": "A", "kind": "openUrl", "title": "t"})),
            ("dialog.closed", json!({"dialogId": "d"})),
            ("surface.tree", with(json!({"tree": {}}))),
            ("styles", json!({"plugin": a, "sheets": []})),
        ] {
            assert_eq!(queued_as(&push(ev, p.clone())).share, None, "{ev} {p}");
        }
        // The targets an instance's close names (`ShimSink::forget`) are those the pushes carry.
        let target = |surface: Surface, id: &str, inst: Option<u64>| {
            Some(json!([crate::types::PluginId::new(a).unwrap(), surface, id, inst]).to_string())
        };
        let page = target(Surface::Route, "page", Some(3));
        assert_eq!(queued_as(&push("surface.tree", with(json!({"tree": {}})))).target, page);
        assert_eq!(queued_as(&push("ref", with(json!({"key": "k", "op": "pause"})))).target, page);
        let m1 = target(Surface::Modal, "m:1", None);
        assert_eq!(queued_as(&push("modal.open", modal)).target, m1);
        let tree = json!({"plugin": a, "surface": "modal", "id": "m:1", "tree": {}});
        assert_eq!(queued_as(&push("surface.tree", tree)).target, m1);
        assert_eq!(queued_as(&push("modal.closed", json!({"plugin": a, "modalId": "m:1"}))).target, m1);
        let o = Outbox::default();
        let put = |json: &str, ev: &str, p: Value| o.put(json.into(), queued_as(&push(ev, p)));
        put("tree", "surface.tree", with(json!({"tree": {}})));
        put("ref", "ref", with(json!({"key": "k", "op": "pause"})));
        put("modal tree", "surface.tree", json!({"plugin": a, "surface": "modal", "id": "m:1", "tree": {}}));
        put("other", "l3.mounts", json!({"points": []}));
        o.forget(page.as_deref().unwrap());
        assert_eq!(put("close", "modal.closed", json!({"plugin": a, "modalId": "m:1"})), Offer::Queued);
        let rest: Vec<String> = o.items.lock().unwrap().iter().map(|i| i.json.clone()).collect();
        assert_eq!(rest, ["other", "close"]);
    }

    /// §7.1: a close whose open is still queued cancels both, so nothing is sent for a modal, page or dialog shim-l3
    /// never saw; a close of a target already closing takes the place of the queued one; closes take no place in the
    /// queue, so however many a plugin causes, they are bounded by the targets shim-l3 has.
    #[test]
    fn closes_are_one_per_target_shim_l3_has() {
        let push = |ev: &str, p: Value| Push { ev: ev.into(), p };
        let a = "io.example.a";
        let o = Outbox::default();
        let put = |json: &str, ev: &str, p: Value| o.put(json.into(), queued_as(&push(ev, p)));
        let modal = |n: u32| json!({"plugin": a, "pluginName": "A", "modalId": format!("m:{n}"), "surface": "route", "id": "page", "inst": 3, "tree": {}});
        let closed = |n: u32| json!({"plugin": a, "modalId": format!("m:{n}")});
        let dialog = json!({"dialogId": "d1", "plugin": a, "pluginName": "A", "kind": "confirm", "title": "t"});
        for n in 1..=100 {
            put("open", "modal.open", modal(n));
            put("tree", "surface.tree", json!({"plugin": a, "surface": "modal", "id": format!("m:{n}"), "tree": {}}));
            assert_eq!(put("closed", "modal.closed", closed(n)), Offer::Queued);
        }
        put("dialog", "dialog.open", dialog);
        put("dialog closed", "dialog.closed", json!({"dialogId": "d1"}));
        put("page", "route.open", json!({"plugin": a, "id": "page"}));
        put("page closed", "route.close", json!({"plugin": a, "id": "page"}));
        assert!(o.items.lock().unwrap().is_empty(), "shim-l3 never saw them: nothing to open or close");
        // Targets shim-l3 has: each close queued once, whatever the plugin repeats.
        for _ in 0..1000 {
            assert_ne!(put("page closed", "route.close", json!({"plugin": a, "id": "seen"})), Offer::Gone);
            assert_ne!(put("closed", "modal.closed", closed(0)), Offer::Gone);
        }
        let rest: Vec<String> = o.items.lock().unwrap().iter().map(|i| i.json.clone()).collect();
        assert_eq!(rest, ["page closed", "closed"]);
    }

    /// An open whose answer can't be sent (the injection is gone, the queue is full, the answer is over 4 MiB) is
    /// closed again; an error, or another op, is not.
    #[tokio::test]
    async fn an_open_that_cannot_be_answered_is_closed() {
        let told = Told::default();
        let info = InjectionInfo { n: 1, conn: ConnId(7), appid: None };
        let p = json!({"plugin": "io.example.p", "surface": "route", "id": "page", "ctx": {}});
        answer(None, &told, info, Some(3), op_names::SURFACE_OPEN, Some(p.clone()), Ok(json!({"inst": 4, "tree": {}})))
            .await;
        answer(
            None,
            &told,
            info,
            Some(4),
            op_names::SURFACE_OPEN,
            Some(p.clone()),
            Err(rpc_err(ErrorCode::Ebusy, "x")),
        )
        .await;
        answer(None, &told, info, Some(5), op_names::UI_EVENT, None, Ok(json!({}))).await;
        assert_eq!(*told.0.lock().unwrap(), [(p, json!({"inst": 4, "tree": {}}))]);
    }

    #[test]
    fn responses_are_strict() {
        let ok: serde_json::Value = serde_json::from_str(&response_json(3, &Ok(json!({"a": 1})))).unwrap();
        assert_eq!(ok, json!({"id": 3, "ok": true, "v": {"a": 1}}));
        let e: serde_json::Value =
            serde_json::from_str(&response_json(4, &Err(rpc_err(ErrorCode::Eperm, "no")))).unwrap();
        assert_eq!(e, json!({"id": 4, "ok": false, "e": {"code": "EPERM", "message": "no"}}));
    }

    #[test]
    fn shim_errors_are_capped() {
        let e = sanitize_shim_error(&RpcError::new(ErrorCode::Einternal, format!("{}\u{1b}[31m", "x".repeat(500))));
        assert_eq!(e.message.chars().count(), 200);
        assert!(!e.message.contains('\u{1b}'));
    }
}
