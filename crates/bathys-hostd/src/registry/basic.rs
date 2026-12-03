// SPDX-License-Identifier: GPL-2.0-or-later
//! M4's implementation of [`Registry`]: state, the read side and background work. The flows
//! are in [`super::lifecycle`] and [`super::catalog`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use semver::Version;

use bathys_proto::api::{
    ConsentAnswerParams, ConsentRequest, InstallSource, MaybeConsent, StoreCatalogResult, UpdateInfo,
};
use bathys_proto::manifest::MediaGroups;
use bathys_proto::store::CatalogEntry;

use super::store::{InstalledPlugin, InstalledVersion, StoreBackend};
use super::{PluginRecord, Registry, RegistryConfig};
use crate::consent::{ConsentStore, PendingConsent};
use crate::ctx::{HostCtx, StateDoc};
use crate::events::{Event, HostUiSource};
use crate::types::{internal, rpc_err, ErrorCode, IntoRpc, Manifest, PluginCtx, PluginId, RpcResult};
use crate::{Component, StartError};

/// Largest manifest read back from an installed version (§3.2: 256 KiB).
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;

/// Read and validate the manifest of an installed version directory.
pub fn installed_manifest(dir: &Path) -> Result<Manifest, String> {
    crate::util::fs::read_limited(&dir.join("manifest.json"), MAX_MANIFEST_BYTES)
        .map_err(|e| e.to_string())
        .and_then(|b| String::from_utf8(b).map_err(|e| e.to_string()))
        .and_then(|t| Manifest::parse(&t).map_err(|e| e.to_string()))
}

/// Everything the registry's flows share.
pub struct RegistryCore {
    pub(super) ctx: HostCtx,
    pub(super) cfg: RegistryConfig,
    pub(super) store: Arc<dyn StoreBackend>,
    view: RwLock<BTreeMap<PluginId, PluginRecord>>,
    /// Pending consent requests.
    pub(super) consents: ConsentStore,
    /// hostd's media groups (consent prompts list every member).
    pub(super) groups: MediaGroups,
    /// Serializes every change to the installed set, grants and the enabled set.
    pub(super) lifecycle: tokio::sync::Mutex<()>,
    /// Revoked `(id, version)` pairs already acted on (the user is told once).
    pub(super) revoked_seen: Mutex<BTreeSet<(PluginId, Version)>>,
    /// Set once [`Component::start`] finished: before that no other service runs yet, so
    /// deactivating a plugin is only a state change.
    pub(super) started: std::sync::atomic::AtomicBool,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl std::fmt::Debug for RegistryCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegistryCore").field("store", &self.store).finish_non_exhaustive()
    }
}

/// The registry (a cheap handle on [`RegistryCore`]).
#[derive(Debug)]
pub struct BasicRegistry {
    core: Arc<RegistryCore>,
}

impl BasicRegistry {
    /// A registry over `config.store`.
    pub fn new(ctx: HostCtx, config: RegistryConfig) -> BasicRegistry {
        let groups = crate::consent::load_media_groups(ctx.paths());
        BasicRegistry {
            core: Arc::new(RegistryCore {
                store: config.store.clone(),
                cfg: config,
                ctx,
                view: RwLock::new(BTreeMap::new()),
                consents: ConsentStore::new(),
                groups,
                lifecycle: tokio::sync::Mutex::new(()),
                revoked_seen: Mutex::new(BTreeSet::new()),
                started: std::sync::atomic::AtomicBool::new(false),
                tasks: Mutex::new(Vec::new()),
            }),
        }
    }

    /// The store backend.
    pub fn store(&self) -> &Arc<dyn StoreBackend> {
        &self.core.store
    }

    /// The shared core (tests).
    pub fn core(&self) -> &Arc<RegistryCore> {
        &self.core
    }
}

impl RegistryCore {
    fn record(&self, p: InstalledPlugin, doc: &StateDoc) -> Option<PluginRecord> {
        let manifest = match installed_manifest(&p.current.dir) {
            Ok(m) if m.id == p.id && m.version == p.current.version => Arc::new(m),
            Ok(_) => {
                tracing::error!(plugin = %p.id, "installed manifest does not match its directory; plugin skipped");
                return None;
            }
            Err(e) => {
                tracing::error!(plugin = %p.id, error = %e, "installed manifest is unreadable; plugin skipped");
                return None;
            }
        };
        let revoked = self
            .store
            .cached()
            .and_then(|s| s.revocations.find(p.id.as_str(), &p.current.version).map(|r| r.reason.clone()));
        let ctx = Arc::new(PluginCtx::new(manifest, &doc.granted(&p.id), p.current.dir.clone(), p.current.source));
        Some(PluginRecord {
            enabled: doc.is_enabled(&p.id),
            shim_calls_suspended: doc.file.shim_calls_suspended.contains(&p.id),
            revoked,
            ctx,
            installed: p,
        })
    }

    fn read_view(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<PluginId, PluginRecord>> {
        self.view.read().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn list(&self) -> Vec<PluginRecord> {
        self.read_view().values().cloned().collect()
    }

    pub(super) fn get(&self, id: &PluginId) -> Option<PluginRecord> {
        self.read_view().get(id).cloned()
    }

    /// Like [`RegistryCore::get`], `ENOENT` when not installed.
    pub(super) fn installed(&self, id: &PluginId) -> RpcResult<PluginRecord> {
        self.get(id).ok_or_else(|| not_installed(id))
    }

    pub(super) fn runnable(&self, id: &PluginId) -> RpcResult<Arc<PluginCtx>> {
        let rec = self.installed(id)?;
        crate::consent::refuse_phase_d(&rec.ctx.manifest)?;
        if self.ctx.safe_mode().on() {
            return Err(rpc_err(
                ErrorCode::Eperm,
                "Bathysphere is in safe mode: no plugin runs until it is turned off",
            ));
        }
        if let Some(reason) = &rec.revoked {
            return Err(rpc_err(ErrorCode::Eperm, format!("`{id}` {} was revoked: {reason}", rec.ctx.version())));
        }
        let doc = self.ctx.state().snapshot();
        if !doc.is_enabled(id) {
            return Err(rpc_err(ErrorCode::Eperm, format!("`{id}` is disabled")));
        }
        if doc.file.suspended.contains(id) {
            return Err(rpc_err(ErrorCode::Eperm, format!("`{id}` is suspended after repeated crashes")));
        }
        if !doc.file.consented.contains_key(id) {
            return Err(rpc_err(ErrorCode::Eperm, format!("`{id}` has no recorded consent")));
        }
        // Grants are read now, not at the last reload, so a withdrawn grant never survives.
        let c = &rec.ctx;
        Ok(Arc::new(PluginCtx::new(c.manifest.clone(), &doc.granted(id), c.package_dir.clone(), c.source)))
    }

    pub(super) async fn reload(&self) -> RpcResult<()> {
        let installed = self
            .store
            .installed()
            .await
            .map_err(|e| internal(format!("cannot list installed plugins: {}", e.into_rpc().message)))?;
        let doc = self.ctx.state().snapshot();
        let next: BTreeMap<PluginId, PluginRecord> =
            installed.into_iter().filter_map(|p| self.record(p, &doc)).map(|r| (r.ctx.id.clone(), r)).collect();
        let changed = {
            let mut view = self.view.write().unwrap_or_else(|p| p.into_inner());
            let changed = *view != next;
            *view = next;
            changed
        };
        if changed {
            self.ctx.emit(Event::PluginsChanged);
        }
        Ok(())
    }

    /// The manifest of an installed version of `rec` (the current one is in memory).
    pub(super) fn version_manifest(&self, rec: &PluginRecord, v: &InstalledVersion) -> RpcResult<Arc<Manifest>> {
        if v.version == *rec.ctx.version() {
            return Ok(rec.ctx.manifest.clone());
        }
        match installed_manifest(&v.dir) {
            Ok(m) if m.id == rec.ctx.id && m.version == v.version => Ok(Arc::new(m)),
            Ok(_) => {
                Err(internal(format!("the manifest of {}@{} does not match its directory", rec.ctx.id, v.version)))
            }
            Err(e) => Err(internal(format!("cannot read the manifest of {}@{}: {e}", rec.ctx.id, v.version))),
        }
    }

    /// The manifest whose consent fields the user consented to (`state.json` `consented`), when
    /// that version is still installed. `None`: compare against nothing (full consent).
    pub(super) fn consented_manifest(&self, rec: &PluginRecord, doc: &StateDoc) -> Option<Arc<Manifest>> {
        let v = doc.file.consented.get(&rec.ctx.id)?;
        let v = Version::parse(v).ok()?;
        let iv = rec.installed.versions.iter().find(|x| x.version == v)?;
        self.version_manifest(rec, iv).ok()
    }

    /// Discard the staged packages of consents that will not be answered, and tell clients
    /// they are withdrawn (`consent.resolved {accepted: false}`).
    pub(super) async fn discard_all(&self, gone: Vec<PendingConsent>) {
        for p in gone {
            if let Some(s) = &p.staged {
                self.store.discard(s).await;
            }
            self.resolved(&p, false);
        }
        self.host_ui_changed();
    }

    /// A pending consent is no longer pending (§8.2 `consent.resolved`).
    pub(super) fn resolved(&self, p: &PendingConsent, accepted: bool) {
        self.ctx.emit(crate::events::Event::ConsentResolved { consent_id: p.request.consent_id.clone(), accepted });
    }

    /// Tell M5 whether a consent prompt is up (looks are suspended under host UI, §5.3).
    pub(super) fn host_ui_changed(&self) {
        self.ctx.set_host_ui(HostUiSource::Consent, !self.consents.is_empty());
    }

    fn spawn(&self, t: tokio::task::JoinHandle<()>) {
        self.tasks.lock().unwrap_or_else(|p| p.into_inner()).push(t);
    }
}

/// `ENOENT` for an id that is not installed.
pub fn not_installed(id: &PluginId) -> crate::types::RpcError {
    rpc_err(ErrorCode::Enoent, format!("`{id}` is not installed"))
}

/// How often expired consents are swept.
const JANITOR_EVERY: Duration = Duration::from_secs(30);

async fn janitor(core: Arc<RegistryCore>) {
    let mut tick = tokio::time::interval(JANITOR_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let gone = core.consents.expire(tokio::time::Instant::now(), core.cfg.consent_ttl);
                if !gone.is_empty() {
                    tracing::info!(count = gone.len(), "consent requests expired without an answer");
                    core.discard_all(gone).await;
                }
            }
            _ = core.ctx.shutdown_requested() => return,
        }
    }
}

async fn refresher(core: Arc<RegistryCore>) {
    if core.cfg.refresh_at_start {
        core.background_refresh().await;
    }
    let Some(every) = core.cfg.refresh_interval else { return };
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => core.background_refresh().await,
            _ = core.ctx.shutdown_requested() => return,
        }
    }
}

#[async_trait]
impl Component for BasicRegistry {
    async fn start(&self) -> Result<(), StartError> {
        let core = &self.core;
        core.configure_store();
        // A store that cannot be read must not keep hostd from starting (health and the UI
        // still work); no plugin runs until it can be read.
        if let Err(e) = core.reload().await {
            tracing::error!(error = %e, "cannot read the installed plugins");
        }
        // §4: revoked versions are disabled at start too (from the verified cached catalog).
        if let Some(snap) = core.store.cached() {
            core.apply_revocations(&snap).await;
        }
        core.started.store(true, std::sync::atomic::Ordering::SeqCst);
        core.spawn(tokio::spawn(janitor(core.clone())));
        core.spawn(tokio::spawn(refresher(core.clone())));
        Ok(())
    }

    async fn shutdown(&self) {
        let tasks: Vec<_> = std::mem::take(&mut *self.core.tasks.lock().unwrap_or_else(|p| p.into_inner()));
        for t in tasks {
            t.abort();
        }
        for p in self.core.consents.drain() {
            if let Some(s) = &p.staged {
                self.core.store.discard(s).await;
            }
        }
    }
}

#[async_trait]
impl Registry for BasicRegistry {
    fn list(&self) -> Vec<PluginRecord> {
        self.core.list()
    }

    fn get(&self, id: &PluginId) -> Option<PluginRecord> {
        self.core.get(id)
    }

    fn runnable(&self, id: &PluginId) -> RpcResult<Arc<PluginCtx>> {
        self.core.runnable(id)
    }

    async fn reload(&self) -> RpcResult<()> {
        self.core.reload().await
    }

    async fn enable(&self, id: &PluginId) -> RpcResult<()> {
        self.core.enable(id).await
    }

    async fn disable(&self, id: &PluginId) -> RpcResult<()> {
        self.core.disable(id).await
    }

    async fn uninstall(&self, id: &PluginId, purge: bool) -> RpcResult<()> {
        self.core.uninstall(id, purge).await
    }

    async fn rollback(&self, id: &PluginId) -> RpcResult<MaybeConsent> {
        self.core.rollback(id).await
    }

    async fn install_start(&self, source: &InstallSource) -> RpcResult<ConsentRequest> {
        self.core.install_start(source).await
    }

    async fn consent_answer(&self, p: &ConsentAnswerParams) -> RpcResult<()> {
        self.core.consent_answer(p).await
    }

    fn consent_pending(&self) -> Vec<ConsentRequest> {
        self.core.consents.list()
    }

    async fn consent_icon(&self, consent_id: &str, plugin: &PluginId, path: &str) -> RpcResult<Vec<u8>> {
        self.core.consent_icon(consent_id, plugin, path).await
    }

    async fn update_check(&self) -> RpcResult<Vec<UpdateInfo>> {
        self.core.update_check().await
    }

    async fn update_apply(&self, id: &PluginId) -> RpcResult<MaybeConsent> {
        self.core.update_apply(id).await
    }

    async fn catalog(&self, refresh: bool) -> RpcResult<StoreCatalogResult> {
        self.core.catalog(refresh).await
    }

    async fn search(&self, q: &str, category: Option<&str>) -> RpcResult<Vec<CatalogEntry>> {
        self.core.search(q, category).await
    }
}
