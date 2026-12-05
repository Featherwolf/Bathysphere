// SPDX-License-Identifier: GPL-2.0-or-later
//! The shim link: M3's seam between the Steam service and the CDP transport (§7.1). Owner: M3.
//!
//! The real link ([`crate::steam::cdp::CdpLink`]) keeps one injection of `shim.js` (and
//! `shim-l3.js`) in `SharedJSContext` over a DevTools session that uses only `Runtime` methods:
//! a per-injection binding name (`b` + 32 hex) and nonce (64 hex) from [`crate::util::random`],
//! `Runtime.addBinding`, `Runtime.evaluate` of the bundle (which evaluates to the shim's handler
//! object, whose `objectId` hostd keeps), `Runtime.callFunctionOn` with
//! `bathys_proto::shim::RECEIVE_FUNCTION` for every host message, `Runtime.getProperties` on the
//! handler as the liveness probe, `Runtime.removeBinding` of the previous name on re-injection.
//! Everything arriving on the binding is untrusted: `bathys_proto::shim::decode_binding_payload`
//! with the current nonce, the binding name and the execution context checked, drops counted
//! (`cdp.dropped`), reading paused for a context after `DROP_LIMIT` drops in `DROP_WINDOW_MS`.
//!
//! The service ([`super::SteamService`]) uses only this trait for requests, so its `steam.call`,
//! `steam.store.get` and launch-option paths are tested against [`FakeShimLink`].

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use bathys_proto::api::{CdpBind, CdpHealth, Push};
use bathys_proto::shim::{InternalOp, ShimContract};

use crate::types::{internal, not_supported, rpc_err, AppId, ErrorCode, RpcResult};

/// One request the host sends the shim and whose `shim.result` it awaits (§7.1 host pushes).
#[derive(Debug, Clone, PartialEq)]
pub enum ShimRequest {
    /// `shim.call {id, method, args}` (`steam.call`, after the allowlist and arity checks).
    Call {
        /// `Namespace.Method`.
        method: String,
        /// Arguments (≤ 16).
        args: Vec<Value>,
    },
    /// `shim.store {id, store, path}` (`steam.store.get`, after the path checks).
    Store {
        /// Store name.
        store: String,
        /// Member path.
        path: String,
    },
    /// `shim.internal {id, op, appid, text?}` (the §7.2 host-internal list).
    Internal {
        /// Op.
        op: InternalOp,
        /// App.
        appid: AppId,
        /// New launch options for `launchOptions.set`.
        text: Option<String>,
    },
    /// `shim.register {id, handle, method, args}` (Phase D, §7.2: a plugin registration).
    Register {
        /// The registration's handle.
        handle: u64,
        /// The `Register*` method.
        method: String,
        /// Its arguments before the callback.
        args: Vec<Value>,
    },
    /// `shim.unregister {id, handle}` (Phase D, §7.2).
    Unregister {
        /// The registration's handle.
        handle: u64,
    },
}

impl ShimRequest {
    /// The host push carrying this request with id `id`.
    pub fn to_push(&self, id: u64) -> Push {
        use bathys_proto::shim::{push_names, ShimCall, ShimInternal, ShimRegister, ShimStore, ShimUnregister};
        match self {
            ShimRequest::Call { method, args } => {
                Push::new(push_names::SHIM_CALL, &ShimCall { id, method: method.clone(), args: args.clone() })
            }
            ShimRequest::Store { store, path } => {
                Push::new(push_names::SHIM_STORE, &ShimStore { id, store: store.clone(), path: path.clone() })
            }
            ShimRequest::Internal { op, appid, text } => {
                Push::new(push_names::SHIM_INTERNAL, &ShimInternal { id, op: *op, appid: *appid, text: text.clone() })
            }
            ShimRequest::Register { handle, method, args } => Push::new(
                push_names::SHIM_REGISTER,
                &ShimRegister { id, handle: *handle, method: method.clone(), args: args.clone() },
            ),
            ShimRequest::Unregister { handle } => {
                Push::new(push_names::SHIM_UNREGISTER, &ShimUnregister { id, handle: *handle })
            }
        }
    }
}

/// The transport to the injected shim.
#[async_trait]
pub trait ShimLink: Send + Sync {
    /// Is a shim injected and has it said `hello` in the current injection?
    fn connected(&self) -> bool;

    /// The contract report of the current injection's `hello` (`None` when not connected).
    fn contract(&self) -> Option<ShimContract>;

    /// Send `req` with a fresh request id and wait for its `shim.result` at most `timeout`
    /// (5 s for `steam.call`/`steam.store.get`, §5.3). Errors: `ENOTSUP` (not connected),
    /// `ETIMEDOUT`, the shim's own error (`EINTERNAL` when Steam threw, `EQUOTA` for an
    /// oversized result), `EINTERNAL` when the injection went away while waiting.
    async fn request(&self, req: ShimRequest, timeout: Duration) -> RpcResult<Value>;

    /// Push a host message (`surface.tree`, `l3.mounts`, `dialog.open`, …) to the current
    /// injection, within the §7.1 size limits. `false` when not connected or too large.
    fn push(&self, push: &Push) -> bool;

    /// `health.cdp`.
    fn cdp_health(&self) -> CdpHealth;
}

type Responder = Box<dyn Fn(&ShimRequest) -> RpcResult<Value> + Send + Sync>;

/// An in-memory link (tests): connected or not, a contract report, launch options per app, and
/// an optional responder for `steam.call` / `steam.store.get`. It registers every registration (the
/// test delivers callbacks with [`super::SteamService::steam_callback`]). It records every request and
/// push.
pub struct FakeShimLink {
    /// Connected (said `hello`).
    pub connected: Mutex<bool>,
    /// The `hello` contract report.
    pub contract: Mutex<Option<ShimContract>>,
    /// Launch options per app (`launchOptions.get` reads, `launchOptions.set` writes).
    pub launch_options: Mutex<BTreeMap<u32, String>>,
    /// `launchOptions.set` does not take (read-back tests).
    pub ignore_sets: Mutex<bool>,
    /// Requests so far.
    pub requests: Mutex<Vec<ShimRequest>>,
    /// Pushes so far.
    pub pushes: Mutex<Vec<Push>>,
    responder: Mutex<Option<Responder>>,
}

impl std::fmt::Debug for FakeShimLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeShimLink")
            .field("connected", &*self.connected.lock().unwrap_or_else(|p| p.into_inner()))
            .finish_non_exhaustive()
    }
}

impl Default for FakeShimLink {
    fn default() -> Self {
        FakeShimLink {
            connected: Mutex::new(false),
            contract: Mutex::new(None),
            launch_options: Mutex::new(BTreeMap::new()),
            ignore_sets: Mutex::new(false),
            requests: Mutex::new(Vec::new()),
            pushes: Mutex::new(Vec::new()),
            responder: Mutex::new(None),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl FakeShimLink {
    /// A connected link whose shim reports a complete contract.
    pub fn connected() -> Arc<FakeShimLink> {
        let l = FakeShimLink::default();
        *lock(&l.connected) = true;
        *lock(&l.contract) = Some(ShimContract { ok: true, missing: Vec::new(), arity: Vec::new() });
        Arc::new(l)
    }

    /// Answer `steam.call`, `steam.store.get` and `shim.register` with `f` (without one, a registration succeeds).
    pub fn respond(&self, f: impl Fn(&ShimRequest) -> RpcResult<Value> + Send + Sync + 'static) {
        *lock(&self.responder) = Some(Box::new(f));
    }

    /// The requests so far.
    pub fn requests(&self) -> Vec<ShimRequest> {
        lock(&self.requests).clone()
    }
}

#[async_trait]
impl ShimLink for FakeShimLink {
    fn connected(&self) -> bool {
        *lock(&self.connected)
    }

    fn contract(&self) -> Option<ShimContract> {
        self.connected().then(|| lock(&self.contract).clone()).flatten()
    }

    async fn request(&self, req: ShimRequest, _timeout: Duration) -> RpcResult<Value> {
        if !self.connected() {
            return Err(not_supported("the shim"));
        }
        lock(&self.requests).push(req.clone());
        match &req {
            ShimRequest::Internal { op: InternalOp::LaunchOptionsGet, appid, .. } => {
                let text = lock(&self.launch_options).get(&appid.0).cloned().unwrap_or_default();
                Ok(serde_json::json!({ "text": text }))
            }
            ShimRequest::Internal { op: InternalOp::LaunchOptionsSet, appid, text } => {
                let text = text.clone().ok_or_else(|| internal("launchOptions.set without text"))?;
                if !*lock(&self.ignore_sets) {
                    lock(&self.launch_options).insert(appid.0, text);
                }
                Ok(Value::Object(Default::default()))
            }
            ShimRequest::Unregister { .. } => Ok(Value::Object(Default::default())),
            other => match (&*lock(&self.responder), other) {
                (Some(f), _) => f(other),
                (None, ShimRequest::Register { .. }) => Ok(Value::Object(Default::default())),
                (None, _) => Err(rpc_err(ErrorCode::Etimedout, "the fake shim does not answer")),
            },
        }
    }

    fn push(&self, push: &Push) -> bool {
        if !self.connected() {
            return false;
        }
        lock(&self.pushes).push(push.clone());
        true
    }

    fn cdp_health(&self) -> CdpHealth {
        CdpHealth {
            bind: if self.connected() { CdpBind::Loopback } else { CdpBind::Closed },
            origin_check: Some(true),
            other_clients: Vec::new(),
            dropped: 0,
        }
    }
}
