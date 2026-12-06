// SPDX-License-Identifier: GPL-2.0-or-later
//! M4 registry: installed plugins, versions, grants and revocation (§4 "Registry &
//! lifecycle", "Consent", "Revocation", "Safe mode", §9).
//!
//! **Owner: M4.** The [`Registry`] trait is the contract M1, M2, M3 and M5 build against: its
//! read side ([`Registry::list`], [`Registry::get`], [`Registry::runnable`],
//! [`Registry::reload`]) is what they call; the lifecycle methods below it are M4's own API ops.
//! [`store`] is the cross-crate contract with bathys-store; [`fake_store`] its test
//! implementation. The implementation is [`basic`] (state and the read side), [`lifecycle`]
//! (enable, disable, uninstall, rollback, consent answers), [`catalog`] (install, update,
//! catalog, revocation) and [`data`] (plugin data removal).
//!
//! Rules (§4):
//! - **Consent first**: nothing installs, updates or rolls back to a version whose consent
//!   fields need consent before a trusted client accepted its [`crate::consent`] request; an
//!   update or rollback that needs no consent installs at once and keeps the grants (narrowed
//!   to what the new version requests). Until an update is accepted the old version stays and
//!   runs. Local packages always show the full prompt.
//! - **Ordering**: on disable, uninstall, revocation and replacement the registry calls
//!   `supervisor.stop_plugin`, then `hardware.plugin_deactivated`, then emits
//!   [`crate::events::Event::PluginDeactivated`], so a lease never outlives its plugin.
//! - **Revocation**: at start (cached catalog) and on every refresh, a revoked current version
//!   is disabled (`action: "disable"`) or uninstalled with its data kept (`"uninstall"`), and the
//!   user is told (a `toast` push); a revoked previous version cannot be rolled back to (`EPERM`).
//! - **Safe mode**: nothing is runnable ([`Registry::runnable`] is `EPERM`).
//! - **Fail closed**: an installed version whose manifest cannot be read, or whose current
//!   consent record is missing, does not run; a version with a Steam write the plugin-callable
//!   list does not hold gets no prompt and is never made current (`ENOTSUP`,
//!   [`crate::consent::steam_write_reasons`]).
//!
//! Tests: unit tests against [`fake_store::FakeStore`] and a temp `BATHYS_HOME`; integration
//! tests through the API (`tests/api_*.rs`).

pub mod basic;
pub mod catalog;
pub mod data;
pub mod fake_store;
pub mod lifecycle;
pub mod real_store;
pub mod store;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use bathys_proto::api::{
    ConsentAnswerParams, ConsentRequest, InstallSource, MaybeConsent, StoreCatalogResult, UpdateInfo,
};
use bathys_proto::paths::Paths;
use bathys_proto::store::CatalogEntry;

pub use store::{
    CatalogSnapshot, InstalledPlugin, InstalledVersion, StagedPackage, StoreBackend, StoreError, UnlinkedStore,
};

use crate::ctx::HostCtx;
use crate::types::{PluginCtx, PluginId, RpcResult};
use crate::Component;

/// M4 registry configuration.
#[derive(Debug, Clone)]
pub struct RegistryConfig {
    /// The store backend (§9.2).
    pub store: Arc<dyn StoreBackend>,
    /// An `accept: true` within this of the request is refused (§4: prompts ignore input for
    /// the first 1 s).
    pub consent_input_delay: Duration,
    /// Pending consents older than this are dropped.
    pub consent_ttl: Duration,
    /// Automatic catalog refreshes (update checks and revocations) while `autoUpdate` is on and
    /// a `catalogUrl` is set; `None`: only at start and when a client asks.
    pub refresh_interval: Option<Duration>,
    /// Refresh the catalog at start (in the background) when `autoUpdate` is on.
    pub refresh_at_start: bool,
}

impl RegistryConfig {
    /// Production: the real bathys-store ([`real_store::RealStore`]: TUF catalog, strict
    /// `.bpk` reader, installed-plugin store). An installed store that cannot be opened (a
    /// foreign owner, an unreadable directory) falls back to [`UnlinkedStore`], logged and
    /// shown in health: no plugin runs and nothing installs, hostd still starts (fail closed).
    pub fn production(paths: &Paths) -> RegistryConfig {
        let store: Arc<dyn StoreBackend> = match real_store::RealStore::open(paths) {
            Ok(s) => Arc::new(s),
            Err(e) => {
                tracing::error!(error = %e, "cannot open the installed-plugin store");
                Arc::new(UnlinkedStore)
            }
        };
        RegistryConfig {
            store,
            consent_input_delay: crate::consent::INPUT_DELAY,
            consent_ttl: crate::consent::CONSENT_TTL,
            refresh_interval: Some(Duration::from_secs(24 * 60 * 60)),
            refresh_at_start: true,
        }
    }

    /// Tests: a [`fake_store::FakeStore`] over `paths`, no input delay, no automatic refreshes.
    pub fn fake(paths: &Paths) -> RegistryConfig {
        RegistryConfig {
            store: Arc::new(fake_store::FakeStore::new(paths.clone())),
            consent_input_delay: Duration::ZERO,
            consent_ttl: crate::consent::CONSENT_TTL,
            refresh_interval: None,
            refresh_at_start: false,
        }
    }
}

/// One installed plugin as the other modules see it.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginRecord {
    /// The current version's context (manifest, grants intersected with requests, package dir,
    /// source).
    pub ctx: Arc<PluginCtx>,
    /// The store's view (all versions, SHA-256).
    pub installed: InstalledPlugin,
    /// In the enabled set.
    pub enabled: bool,
    /// Revoked by the catalog, with the reason shown to the user.
    pub revoked: Option<String>,
    /// The crash breaker suspended its `steam.call`/`steam.store.get` (§4).
    pub shim_calls_suspended: bool,
}

/// The registry contract.
#[async_trait]
pub trait Registry: Component {
    /// Every installed plugin (its current version), sorted by id. Cheap: served from memory.
    fn list(&self) -> Vec<PluginRecord>;

    /// One installed plugin.
    fn get(&self, id: &PluginId) -> Option<PluginRecord>;

    /// The context to start `id`'s sandbox with. Errors: `ENOENT` (not installed), `EPERM`
    /// (disabled, revoked, suspended after crashes, no consent recorded for the current
    /// version, or safe mode). The supervisor calls this before every start; a grant change
    /// makes the next call return a new context.
    fn runnable(&self, id: &PluginId) -> RpcResult<Arc<PluginCtx>>;

    /// Re-read the store and `state.json`; emits [`crate::events::Event::PluginsChanged`] when
    /// the result differs. Errors: `EINTERNAL` when the store cannot be read (the previous view
    /// is kept).
    async fn reload(&self) -> RpcResult<()>;

    // --- M4's lifecycle ops (§8.2; access is checked by the API before these run) ------------

    /// `plugin.enable`: add to the enabled set and clear a crash suspension and a crash-breaker
    /// suspension of `steam.call`. Errors: `ENOENT`, `EPERM` (revoked, or no consent recorded).
    async fn enable(&self, id: &PluginId) -> RpcResult<()>;

    /// `plugin.disable`: stop it and remove it from the enabled set. Errors: `ENOENT`.
    async fn disable(&self, id: &PluginId) -> RpcResult<()>;

    /// `plugin.uninstall {id, purge?}`: stop it, remove every installed version, its grants and
    /// approvals and its media cache; its data (`storage`, `secrets`, `files/`), setting
    /// values and log only with `purge`. Errors: `ENOENT`.
    async fn uninstall(&self, id: &PluginId, purge: bool) -> RpcResult<()>;

    /// `plugin.rollback`: make the previous installed version current. Errors: `ENOENT` (no
    /// previous version), `EPERM` (it is revoked). Returns a consent request (also pushed) when
    /// its consent fields differ from what is granted now; the rollback happens on accept.
    async fn rollback(&self, id: &PluginId) -> RpcResult<MaybeConsent>;

    /// `install.start`: stage the package (catalog via TUF, or a local file in developer mode)
    /// and return its consent request (also pushed as `consent.request`). Errors: `ENOTSUP` (no
    /// catalog), `EPERM` (developer mode off for a file, revoked, verification failed),
    /// `ENOENT`, `EINVAL` (invalid or incompatible package), `ENET`, `EBUSY` (that version is
    /// installed).
    async fn install_start(&self, source: &InstallSource) -> RpcResult<ConsentRequest>;

    /// `consent.answer`: accept (install, update or roll back, granting everything requested)
    /// or decline (nothing changes). Errors: `EINVAL` (unknown or expired id), `EBUSY` (an
    /// accept within the input delay; the request stays pending), and the install errors.
    async fn consent_answer(&self, p: &ConsentAnswerParams) -> RpcResult<()>;

    /// `consent.pending`: every pending request, oldest first.
    fn consent_pending(&self) -> Vec<ConsentRequest>;

    /// The raw icon bytes of a pending consent's package for `plugin` at `path` (the
    /// `plugin.icon` path of its request), at most 10 MiB. Errors: `ENOENT`.
    async fn consent_icon(&self, consent_id: &str, plugin: &PluginId, path: &str) -> RpcResult<Vec<u8>>;

    /// `update.check`: refresh the catalog (falling back to the cached copy when the network
    /// fails) and list the catalog plugins with a newer offered version. Errors: `ENOTSUP` (no
    /// catalog), `ENET` (no catalog could be read at all).
    async fn update_check(&self) -> RpcResult<Vec<UpdateInfo>>;

    /// `update.apply`: download the newest offered version and install it, or return its
    /// consent request when it needs new consent. Errors: `ENOENT` (not installed or no update),
    /// `EINVAL` (a local package: update it with `install.start {source: "file"}`), and the
    /// install errors.
    async fn update_apply(&self, id: &PluginId) -> RpcResult<MaybeConsent>;

    /// `store.catalog {refresh?}`: the offered catalog entries (compatible, not revoked, in this
    /// install's rollout) and when the catalog was last verified. Errors: `ENOTSUP` (no
    /// catalog), `ENET`, `EPERM` (verification failed).
    async fn catalog(&self, refresh: bool) -> RpcResult<StoreCatalogResult>;

    /// `store.search {q, category?}`: matching offered entries in catalog order.
    async fn search(&self, q: &str, category: Option<&str>) -> RpcResult<Vec<CatalogEntry>>;
}

/// Build M4's registry.
pub fn build(ctx: &HostCtx, config: RegistryConfig) -> Arc<dyn Registry> {
    Arc::new(basic::BasicRegistry::new(ctx.clone(), config))
}
