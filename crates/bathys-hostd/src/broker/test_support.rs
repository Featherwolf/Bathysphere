// SPDX-License-Identifier: GPL-2.0-or-later
//! Unit-test support for the broker: a host context under a temp `BATHYS_HOME` whose broker
//! uses recording backends and whose supervisor is [`FakeSupervisor`], plus recording
//! connections in the [`crate::clients::ClientHub`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use bathys_proto::api::{
    CommandRunParams, IsolationReport, KernelHealth, LinkOpenParams, LogEntry, MenuRunParams, Push, SurfaceCloseParams,
    SurfaceOpenParams, SurfaceOpenResult, UiEventParams, UiSettingParams,
};
use bathys_proto::rpc::broker::Opened;
use bathys_proto::rpc::HostEvent;

use super::clipboard::RecordingClipboard;
use super::ui::RecordingSteamUrls;
use super::BrokerConfig;
use crate::clients::ClientSink;
use crate::ctx::HostCtx;
use crate::supervisor::{DialogTarget, Supervisor};
use crate::types::{
    not_supported, rpc_err, CallCtx, ClientClass, ClientKind, ConnId, DeactivateReason, Endpoint, ErrorCode, Manifest,
    PackageSource, Permission, PluginCtx, PluginId, RpcResult, RunId, RuntimeStatus, Surface, SurfaceRef,
};
use crate::{testing, Component};

/// A supervisor double: open instances and the dialog target are set by the test.
#[derive(Debug, Default)]
pub(crate) struct FakeSupervisor {
    target: Mutex<Option<ConnId>>,
    open: Mutex<HashSet<(PluginId, String, u64)>>,
    modals: Mutex<HashMap<String, bool>>,
    next_modal: AtomicU64,
    refreshes: AtomicUsize,
    delivered: Mutex<HashSet<String>>,
    data_urls: Mutex<HashMap<String, String>>,
    /// The routes `ui.navigate` opened, with their parameters.
    pub(crate) route_params: Mutex<Vec<(String, std::collections::BTreeMap<String, String>)>>,
    /// The plugin's open route pages: the connection showing each, and the route id.
    pub(crate) route_pages: Mutex<Vec<(ConnId, String)>>,
    /// Routes can't open where the plugin is shown (Steam with the route point paused, no Home): `EBUSY`.
    pub(crate) route_busy: std::sync::atomic::AtomicBool,
}

impl FakeSupervisor {
    pub(crate) fn set_target(&self, conn: Option<ConnId>) {
        *self.target.lock().unwrap() = conn;
    }

    pub(crate) fn open_instance(&self, plugin: &PluginId, id: &str, inst: u64) {
        self.open.lock().unwrap().insert((plugin.clone(), id.to_owned(), inst));
    }

    pub(crate) fn refreshes(&self) -> usize {
        self.refreshes.load(Ordering::Relaxed)
    }

    /// Pretend `reference` is in a delivered tree (or remove it).
    pub(crate) fn deliver(&self, reference: &str, on: bool) {
        let mut d = self.delivered.lock().unwrap();
        if on {
            d.insert(reference.to_owned());
        } else {
            d.remove(reference);
        }
    }

    /// Pretend the data URL is in a delivered tree; returns its `data-sha256` hex.
    pub(crate) fn deliver_data(&self, url: &str) -> String {
        use sha2::Digest;
        let hex = hex::encode(sha2::Sha256::digest(url.as_bytes()));
        self.data_urls.lock().unwrap().insert(hex.clone(), url.to_owned());
        hex
    }
}

#[async_trait]
impl Component for FakeSupervisor {}

#[async_trait]
impl Supervisor for FakeSupervisor {
    async fn open_surface(&self, _conn: ConnId, _p: &SurfaceOpenParams) -> RpcResult<SurfaceOpenResult> {
        Err(not_supported("surface.open"))
    }
    async fn close_surface(&self, _conn: ConnId, _p: &SurfaceCloseParams) -> RpcResult<()> {
        Err(not_supported("surface.close"))
    }
    async fn ui_event(&self, _conn: ConnId, _p: &UiEventParams) -> RpcResult<()> {
        Err(not_supported("ui.event"))
    }
    async fn ui_setting(&self, _conn: ConnId, _p: &UiSettingParams) -> RpcResult<()> {
        Err(not_supported("ui.setting"))
    }
    async fn link_open(&self, _conn: ConnId, _p: &LinkOpenParams) -> RpcResult<Opened> {
        Err(not_supported("link.open"))
    }
    async fn run_command(&self, _conn: ConnId, _p: &CommandRunParams) -> RpcResult<()> {
        Err(not_supported("command.run"))
    }
    async fn run_menu(&self, _conn: ConnId, _p: &MenuRunParams) -> RpcResult<()> {
        Err(not_supported("menu.run"))
    }
    async fn deliver_event(&self, _ev: &HostEvent) {}

    fn is_open(&self, s: &SurfaceRef) -> bool {
        if s.surface == Surface::Modal {
            return self.modals.lock().unwrap().get(&s.id).copied().unwrap_or(false);
        }
        s.inst.is_some_and(|i| self.open.lock().unwrap().contains(&(s.plugin.clone(), s.id.clone(), i)))
    }
    fn has_open_surface(&self, _plugin: &PluginId) -> bool {
        self.target.lock().unwrap().is_some() || !self.open.lock().unwrap().is_empty()
    }
    fn has_home_or_overlay_surface(&self, _plugin: &PluginId) -> bool {
        self.target.lock().unwrap().is_some()
    }
    fn dialog_target(&self, _plugin: &PluginId, _which: DialogTarget) -> Option<ConnId> {
        *self.target.lock().unwrap()
    }
    fn route_targets(&self, _plugin: &PluginId, _id: &str) -> RpcResult<Vec<ConnId>> {
        let targets =
            self.target.lock().unwrap().map(|c| vec![c]).ok_or_else(|| rpc_err(ErrorCode::Einval, "nothing shown"))?;
        match self.route_busy.load(Ordering::Relaxed) {
            true => Err(rpc_err(ErrorCode::Ebusy, "open Bathysphere Home to see it")),
            false => Ok(targets),
        }
    }
    fn set_route_params(&self, _plugin: &PluginId, id: &str, params: std::collections::BTreeMap<String, String>) {
        self.route_params.lock().unwrap().push((id.to_owned(), params));
    }
    /// The dialog target shows the node; key `loud` is a video with sound.
    fn ref_target(&self, _plugin: &PluginId, p: &bathys_proto::rpc::broker::RefParams) -> RpcResult<(ConnId, bool)> {
        let target = *self.target.lock().unwrap();
        target.map(|c| (c, p.key == "loud")).ok_or_else(|| rpc_err(ErrorCode::Einval, "nothing shown"))
    }
    fn route_pages(&self, _plugin: &PluginId) -> Vec<(ConnId, String)> {
        self.route_pages.lock().unwrap().clone()
    }
    async fn refresh(&self, s: &SurfaceRef) -> RpcResult<()> {
        if !self.is_open(s) {
            return Err(rpc_err(ErrorCode::Einval, "the surface instance is not open"));
        }
        self.refreshes.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    async fn open_modal(&self, parent: &SurfaceRef, _tree: Value) -> RpcResult<String> {
        if !self.is_open(parent) {
            return Err(rpc_err(ErrorCode::Einval, "the parent surface is not open"));
        }
        let mut m = self.modals.lock().unwrap();
        if m.values().any(|o| *o) {
            return Err(rpc_err(ErrorCode::Ebusy, "a modal is open"));
        }
        let id = format!("m:{}", self.next_modal.fetch_add(1, Ordering::Relaxed) + 1);
        m.insert(id.clone(), true);
        Ok(id)
    }
    async fn close_modal(&self, _plugin: &PluginId, modal_id: &str) -> RpcResult<()> {
        match self.modals.lock().unwrap().get_mut(modal_id) {
            Some(o) => {
                *o = false;
                Ok(())
            }
            None => Err(rpc_err(ErrorCode::Einval, "no such modal")),
        }
    }
    fn set_subscriptions(&self, _plugin: &PluginId, _names: Vec<String>) -> RpcResult<()> {
        Ok(())
    }
    fn status(&self, _plugin: &PluginId) -> RuntimeStatus {
        RuntimeStatus::default()
    }
    fn logs(&self, _plugin: &PluginId, _lines: Option<u32>) -> RpcResult<Vec<LogEntry>> {
        Ok(Vec::new())
    }
    fn last_isolation(&self) -> Option<IsolationReport> {
        None
    }
    fn kernel(&self) -> KernelHealth {
        KernelHealth { landlock_abi: None, lsm: Vec::new(), userns: false }
    }
    fn delivered_media(&self, _plugin: &PluginId, reference: &str) -> bool {
        self.delivered.lock().unwrap().contains(reference)
    }
    fn delivered_data_url(&self, _plugin: &PluginId, sha256_hex: &str) -> Option<String> {
        self.data_urls.lock().unwrap().get(sha256_hex).cloned()
    }
    async fn stop_plugin(&self, _plugin: &PluginId, _reason: DeactivateReason) {}
    async fn clear_suspension(&self, _plugin: &PluginId) {}
}

/// A connection that records its pushes; while `refuse` is set, it refuses what it is offered, as shim-l3's queue
/// does over a plugin's share (§7.1).
#[derive(Default)]
pub(crate) struct RecSink {
    got: Mutex<Vec<Push>>,
    notify: tokio::sync::Notify,
    refuse: std::sync::atomic::AtomicBool,
    /// Run once at the start of the next offer, before it is recorded.
    before: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl std::fmt::Debug for RecSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecSink").finish_non_exhaustive()
    }
}

impl ClientSink for RecSink {
    fn send(&self, push: &Push) -> bool {
        self.offer(push) != crate::clients::Offer::Gone
    }

    fn offer(&self, push: &Push) -> crate::clients::Offer {
        let before = self.before.lock().unwrap().take();
        if let Some(f) = before {
            f();
        }
        if self.refuse.load(Ordering::Relaxed) {
            return crate::clients::Offer::Refused;
        }
        self.got.lock().unwrap().push(push.clone());
        self.notify.notify_waiters();
        crate::clients::Offer::Queued
    }
}

/// A registered test connection.
#[derive(Debug, Clone)]
pub(crate) struct TestConn {
    pub(crate) conn: ConnId,
    sink: Arc<RecSink>,
    seen: Arc<AtomicUsize>,
}

impl TestConn {
    /// Refuse what the connection is offered (or stop refusing).
    pub(crate) fn refuse(&self, on: bool) {
        self.sink.refuse.store(on, Ordering::Relaxed);
    }

    /// Run `f` at the start of the next offer to the connection, before it is recorded.
    pub(crate) fn before_offer(&self, f: impl FnOnce() + Send + 'static) {
        *self.sink.before.lock().unwrap() = Some(Box::new(f));
    }

    /// Every push so far as `(ev, p)`.
    pub(crate) fn pushes(&self) -> Vec<(String, Value)> {
        self.sink.got.lock().unwrap().iter().map(|p| (p.ev.clone(), p.p.clone())).collect()
    }

    /// The next push not returned yet (fails the test after 10 s).
    pub(crate) async fn next_push(&self) -> (String, Value) {
        let wait = async {
            loop {
                let notified = self.sink.notify.notified();
                {
                    let got = self.sink.got.lock().unwrap();
                    let i = self.seen.load(Ordering::Relaxed);
                    if let Some(p) = got.get(i) {
                        self.seen.store(i + 1, Ordering::Relaxed);
                        return (p.ev.clone(), p.p.clone());
                    }
                }
                notified.await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), wait).await.expect("a push within 10 s")
    }
}

/// A test host for broker unit tests.
pub(crate) struct Env {
    dir: tempfile::TempDir,
    pub(crate) ctx: HostCtx,
    pub(crate) sup: Arc<FakeSupervisor>,
    pub(crate) clipboard: Arc<RecordingClipboard>,
    pub(crate) urls: Arc<RecordingSteamUrls>,
}

impl Env {
    pub(crate) fn new() -> Env {
        Env::with_config(|_| {})
    }

    pub(crate) fn with_config(edit: impl FnOnce(&mut BrokerConfig)) -> Env {
        Env::build(tempfile::tempdir().unwrap(), edit)
    }

    /// [`Env::new`] with the broker started (its bus listener runs).
    pub(crate) async fn started() -> Env {
        let env = Env::new();
        env.ctx.svc().broker.start().await.unwrap();
        env
    }

    /// A new host on the same `BATHYS_HOME` (a restart).
    pub(crate) fn reuse(old: Env) -> Env {
        Env::build(old.dir, |_| {})
    }

    fn build(dir: tempfile::TempDir, edit: impl FnOnce(&mut BrokerConfig)) -> Env {
        let sup = Arc::new(FakeSupervisor::default());
        let clipboard = Arc::new(RecordingClipboard::default());
        let urls = Arc::new(RecordingSteamUrls::default());
        let (s2, c2, u2) = (sup.clone(), clipboard.clone(), urls.clone());
        let ctx = testing::ctx_with(dir.path(), move |ctx, svc| {
            let mut cfg = BrokerConfig::fake(ctx.paths());
            cfg.clipboard = c2;
            cfg.steam_urls = u2;
            edit(&mut cfg);
            let parts = super::build(ctx, cfg);
            svc.broker = parts.broker;
            svc.dialogs = parts.dialogs;
            svc.media = parts.media;
            svc.supervisor = s2;
        });
        Env { dir, ctx, sup, clipboard, urls }
    }

    pub(crate) fn root(&self) -> &Path {
        self.dir.path()
    }

    /// A call context whose package directory does not exist.
    pub(crate) fn call_ctx(&self, manifest: &str, granted: &[Permission]) -> CallCtx {
        self.call_ctx_in(manifest, granted, &self.root().join("no-package"))
    }

    /// A call context with package directory `dir`.
    pub(crate) fn call_ctx_in(&self, manifest: &str, granted: &[Permission], dir: &Path) -> CallCtx {
        let m = Manifest::parse(manifest).expect("test manifest");
        let plugin = Arc::new(PluginCtx::new(Arc::new(m), granted, PathBuf::from(dir), PackageSource::File));
        CallCtx { plugin, run: RunId(1), call_id: 1 }
    }

    /// Register a connection that said `hello` as `kind` (unix socket and trusted for the CLI,
    /// Home and the overlay; loopback TCP for the web UI).
    pub(crate) fn connect(&self, kind: ClientKind) -> TestConn {
        let (endpoint, class) = if kind.can_be_trusted() {
            (Endpoint::Unix { uid: self.ctx.uid(), pid: None }, ClientClass::Trusted)
        } else {
            (Endpoint::Loopback, ClientClass::Local)
        };
        self.connect_as(kind, endpoint, class)
    }

    /// Register the shim's connection (shim-l3's renderer).
    pub(crate) fn connect_shim(&self) -> TestConn {
        let sink = Arc::new(RecSink::default());
        let conn = self.ctx.clients().register(Endpoint::Shim { injection: 1 }, None, sink.clone());
        TestConn { conn, sink, seen: Arc::new(AtomicUsize::new(0)) }
    }

    /// Register a connection on `endpoint` that said `hello` as `kind` and got `class` (a web
    /// or LAN client may name any kind; only the unix socket makes it trusted).
    pub(crate) fn connect_as(&self, kind: ClientKind, endpoint: Endpoint, class: ClientClass) -> TestConn {
        let sink = Arc::new(RecSink::default());
        let conn = self.ctx.clients().register(endpoint, Some(class), sink.clone());
        self.ctx.clients().set_hello(conn, kind, class, None);
        TestConn { conn, sink, seen: Arc::new(AtomicUsize::new(0)) }
    }
}

/// `broker.call` on the env's host.
pub(crate) async fn call(env: &Env, c: &CallCtx, method: &str, p: Value) -> RpcResult<Value> {
    env.ctx.svc().broker.call(c, method, &p).await
}

/// A local TLS server for egress unit tests: one certificate (by a fresh test CA) for `names`,
/// each connection answered by `reply(request target)` with raw response bytes.
pub(crate) mod tls {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A running server.
    pub(crate) struct Server {
        pub(crate) port: u16,
        pub(crate) ca: rustls::pki_types::CertificateDer<'static>,
        pub(crate) targets: Arc<Mutex<Vec<String>>>,
    }

    pub(crate) const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    pub(crate) async fn serve(names: &[&str], reply: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> Server {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = p.self_signed(&ca_key).unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(names.iter().map(|s| s.to_string()).collect::<Vec<_>>())
            .unwrap()
            .signed_by(&key, &ca, &ca_key)
            .unwrap();
        let der = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
        let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], der)
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
        let listener = tokio::net::TcpListener::bind(SocketAddr::new(LOCAL, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let targets = Arc::new(Mutex::new(Vec::new()));
        let (t2, reply) = (targets.clone(), Arc::new(reply));
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (acceptor, reply, targets) = (acceptor.clone(), reply.clone(), t2.clone());
                tokio::spawn(async move {
                    let Ok(mut s) = acceptor.accept(tcp).await else { return };
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 2048];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match s.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&tmp[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buf).into_owned();
                    let target = head.split(' ').nth(1).unwrap_or("").to_owned();
                    targets.lock().unwrap().push(target.clone());
                    let _ = s.write_all(&reply(&target)).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        Server { port, ca: ca.der().clone(), targets }
    }
}
