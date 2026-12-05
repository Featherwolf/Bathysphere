// SPDX-License-Identifier: GPL-2.0-or-later
//! Catalog installs, updates, the store view and revocations (§4, §8.2, §9).
//!
//! - Offered versions: compatible with the host API, not revoked (semver precedence,
//!   pre-releases included: `Revocations::find`), with TUF target metadata that shows no root
//!   action (not served yet), and in this install's rollout (`TargetCustom::offered` with the seed
//!   from `rollout.installSeed`; a missing or broken seed offers only 100 % rollouts: fail closed).
//! - `install.start {source: "catalog"}` stages the TUF-verified package (bathys-store checks
//!   the target metadata against the manifest, §9.2) and asks for consent; `{source: "file"}`
//!   needs `developerMode` and always shows the full prompt with the package's SHA-256.
//! - `update.check` lists newer offered versions of catalog-installed plugins; `needsConsent`
//!   is computed from the catalog data (permissions, network, media, backend, programs, actions, steamWrites and
//!   routes) because the other consent fields are only known once the package is downloaded: `update.apply`
//!   computes the exact change from the manifest and asks for consent whenever it is needed.
//! - Revocations are applied at start (cached catalog) and after every refresh.

use std::sync::Arc;

use semver::Version;

use bathys_proto::api::{ConsentRequest, InstallSource, MaybeConsent, PackageSource, StoreCatalogResult, UpdateInfo};
use bathys_proto::store::{parse_install_seed, CatalogEntry, CatalogMedia, CatalogVersion, RevocationAction};
use bathys_proto::HOST_API_VERSION;

use super::basic::RegistryCore;
use super::lifecycle::Switch;
use super::{CatalogSnapshot, PluginRecord, StagedPackage};
use crate::consent::{ConsentAction, RequestOptions};
use crate::types::{rpc_err, ErrorCode, IntoRpc, Manifest, PluginId, RpcResult};

impl RegistryCore {
    /// Pass the current `catalogUrl` and rollout seed to the store backend.
    pub(super) fn configure_store(&self) {
        let s = self.ctx.settings();
        self.store.configure(s.catalog_url.as_deref(), s.rollout.install_seed.as_deref().unwrap_or(""));
    }

    /// The configured `catalogUrl` (`ENOTSUP` when none); the backend is told about it first.
    pub(super) fn catalog_url(&self) -> RpcResult<String> {
        self.configure_store();
        self.ctx
            .settings()
            .catalog_url
            .ok_or_else(|| rpc_err(ErrorCode::Enotsup, "no catalog is configured (set catalogUrl first)"))
    }

    fn seed(&self) -> Option<Vec<u8>> {
        self.ctx.settings().rollout.install_seed.as_deref().and_then(|s| parse_install_seed(s).ok())
    }

    /// Is `id`@`v` offered to this install?
    pub(super) fn offered(
        &self,
        snap: &CatalogSnapshot,
        id: &PluginId,
        v: &CatalogVersion,
        seed: Option<&[u8]>,
    ) -> bool {
        if !v.api.matches(&HOST_API_VERSION) || snap.revocations.is_revoked(id.as_str(), &v.version) {
            return false;
        }
        match snap.target(id, &v.version) {
            Some(t) if t.api != v.api => false,
            Some(t) => match seed {
                Some(seed) => t.offered(seed),
                None => t.rollout.percent >= 100,
            },
            None => false,
        }
    }

    /// A downloaded package must be the catalog version that was offered: its id and version,
    /// marked as a catalog package, and matching the TUF target metadata of `snap` (permissions,
    /// network, api, layers, robustness; §9.2). bathys-store checks the same; hostd checks again
    /// so a store that hands back something else never reaches a prompt or an install. A
    /// mismatch discards the staged package (`EPERM`).
    async fn check_downloaded(
        &self,
        snap: &CatalogSnapshot,
        s: &StagedPackage,
        id: &PluginId,
        v: &Version,
    ) -> RpcResult<()> {
        let ok = &s.manifest.id == id
            && &s.manifest.version == v
            && s.source == PackageSource::Catalog
            && snap.target(id, v).is_some_and(|t| t.verify_manifest(&s.manifest).is_ok());
        if ok {
            return Ok(());
        }
        self.store.discard(s).await;
        tracing::error!(plugin = %id, version = %v, "the store returned a package the catalog did not offer");
        Err(rpc_err(ErrorCode::Eperm, "the downloaded package is not the version the catalog offered"))
    }

    /// The catalog: the cached snapshot (or a refresh when there is none), or a refresh. A
    /// refresh applies revocations.
    pub(super) async fn snapshot(&self, refresh: bool) -> RpcResult<CatalogSnapshot> {
        let url = self.catalog_url()?;
        if !refresh {
            if let Some(s) = self.store.cached() {
                return Ok(s);
            }
        }
        let s = self.store.refresh(&url).await.map_err(IntoRpc::into_rpc)?;
        self.apply_revocations(&s).await;
        Ok(s)
    }

    /// The offered entries of `snap`, in catalog order, each with only its offered versions.
    fn offered_entries(&self, snap: &CatalogSnapshot) -> Vec<CatalogEntry> {
        let seed = self.seed();
        snap.catalog
            .plugins
            .iter()
            .filter_map(|e| {
                let versions: Vec<CatalogVersion> =
                    e.versions.iter().filter(|v| self.offered(snap, &e.id, v, seed.as_deref())).cloned().collect();
                (!versions.is_empty()).then(|| CatalogEntry { versions, ..e.clone() })
            })
            .collect()
    }

    pub(super) async fn catalog(&self, refresh: bool) -> RpcResult<StoreCatalogResult> {
        let snap = self.snapshot(refresh).await?;
        Ok(StoreCatalogResult { plugins: self.offered_entries(&snap), fetched_at: Some(snap.fetched_at_ms) })
    }

    pub(super) async fn search(&self, q: &str, category: Option<&str>) -> RpcResult<Vec<CatalogEntry>> {
        let snap = self.snapshot(false).await?;
        Ok(self.offered_entries(&snap).into_iter().filter(|e| e.matches_search(q, category)).collect())
    }

    /// The newest offered version of `rec` newer than its current one.
    fn offered_update<'a>(&self, snap: &'a CatalogSnapshot, rec: &PluginRecord) -> Option<&'a CatalogVersion> {
        let seed = self.seed();
        let current = rec.ctx.version();
        snap.catalog.get(rec.ctx.id.as_str())?.newest_compatible(&HOST_API_VERSION, |v| {
            &v.version > current && self.offered(snap, &rec.ctx.id, v, seed.as_deref())
        })
    }

    /// `needsConsent` from what the catalog shows before download (see the module docs).
    fn estimate_needs_consent(&self, rec: &PluginRecord, v: &CatalogVersion) -> bool {
        let doc = self.ctx.state().snapshot();
        // An update already on disk (kept from before a rollback) is known exactly.
        if let Some(iv) = rec.installed.versions.iter().find(|x| x.version == v.version) {
            return match self.version_manifest(rec, iv) {
                Ok(m) => self.change_from_granted(rec, &doc, &m).needs_consent(),
                Err(_) => true,
            };
        }
        let Some(g) = self.consented_manifest(rec, &doc) else { return true };
        let granted = doc.granted(&rec.ctx.id);
        let mut network: Vec<String> = bathys_proto::store::flat_network(&g);
        let mut offered_net = v.network.clone();
        network.sort();
        offered_net.sort();
        v.permissions.iter().any(|p| !granted.contains(p))
            || network != offered_net
            || v.media != CatalogMedia::of(&g.media)
            || v.backend != g.backend.is_some()
            || v.programs != g.programs
            || v.actions != g.actions
            || v.steam_writes != g.steam_writes
            || v.routes != g.contributes.routes
    }

    pub(super) async fn update_check(&self) -> RpcResult<Vec<UpdateInfo>> {
        let snap = match self.snapshot(true).await {
            Ok(s) => s,
            Err(e) if e.code == ErrorCode::Enet => match self.store.cached() {
                Some(s) => {
                    tracing::warn!(error = %e, "catalog refresh failed; using the cached catalog");
                    s
                }
                None => return Err(e),
            },
            Err(e) => return Err(e),
        };
        Ok(self
            .list()
            .into_iter()
            .filter(|r| r.ctx.source == PackageSource::Catalog)
            .filter_map(|r| {
                let v = self.offered_update(&snap, &r)?;
                Some(UpdateInfo {
                    id: r.ctx.id.clone(),
                    from: r.ctx.version().to_string(),
                    to: v.version.to_string(),
                    needs_consent: self.estimate_needs_consent(&r, v),
                })
            })
            .collect())
    }

    pub(super) async fn update_apply(&self, id: &PluginId) -> RpcResult<MaybeConsent> {
        let rec = self.installed(id)?;
        if rec.ctx.source == PackageSource::File {
            return Err(rpc_err(
                ErrorCode::Einval,
                "a local package is not updated from the catalog: install the new package with install.start {source: \"file\"}",
            ));
        }
        let snap = self.snapshot(false).await?;
        let v = self
            .offered_update(&snap, &rec)
            .map(|v| v.version.clone())
            .ok_or_else(|| rpc_err(ErrorCode::Enoent, format!("no update of {} is available", rec.ctx.name())))?;
        self.stage_update(&snap, &rec, &v, false).await
    }

    /// Get version `v` of an installed plugin onto disk (or find it there) and install it, or
    /// ask for consent when it needs it. `auto`: an automatic update, which never asks (an
    /// update that needs consent waits for the user).
    async fn stage_update(
        &self,
        snap: &CatalogSnapshot,
        rec: &PluginRecord,
        v: &Version,
        auto: bool,
    ) -> RpcResult<MaybeConsent> {
        let id = &rec.ctx.id;
        let (manifest, staged, target): (Arc<Manifest>, Option<StagedPackage>, Option<Version>) =
            match rec.installed.versions.iter().find(|x| &x.version == v) {
                Some(iv) => (self.version_manifest(rec, iv)?, None, Some(v.clone())),
                None => {
                    let url = self.catalog_url()?;
                    let s = self.store.download(&url, id, v).await.map_err(IntoRpc::into_rpc)?;
                    self.check_downloaded(snap, &s, id, v).await?;
                    (s.manifest.clone(), Some(s), None)
                }
            };
        let doc = self.ctx.state().snapshot();
        let change = self.change_from_granted(rec, &doc, &manifest);
        if change.needs_consent() {
            if auto {
                if let Some(s) = &staged {
                    self.store.discard(s).await;
                }
                return Ok(MaybeConsent::default());
            }
            let opts = RequestOptions {
                local: false,
                sha256: None,
                update: Some((rec.ctx.version().to_string(), change)),
                replaces_source: false,
            };
            let req = self.new_consent(manifest, ConsentAction::Update, staged, target, opts).await?;
            return Ok(MaybeConsent { consent: Some(Box::new(req)) });
        }
        let _g = self.lifecycle.lock().await;
        // Re-check under the lock: the plugin may have changed while the package downloaded.
        if !self.get(id).is_some_and(|now| now.ctx.version() == rec.ctx.version()) {
            if let Some(s) = &staged {
                self.store.discard(s).await;
            }
            return Err(rpc_err(ErrorCode::Ebusy, format!("{} changed while the update downloaded", rec.ctx.name())));
        }
        let installed_here = match &staged {
            Some(s) => {
                if let Err(e) = self.store.install(s).await {
                    self.store.discard(s).await;
                    return Err(e.into_rpc());
                }
                true
            }
            None => false,
        };
        let sw = Switch { grant_all: false, new_install: false, replaces_source: false, keep_data: true };
        if let Err(e) = self.switch_to(&manifest, sw, true).await {
            if installed_here {
                let _ = self.store.remove_version(id, v).await;
            }
            return Err(e);
        }
        tracing::info!(plugin = %id, from = %rec.ctx.version(), to = %v, "updated");
        Ok(MaybeConsent::default())
    }

    pub(super) async fn install_start(&self, source: &InstallSource) -> RpcResult<ConsentRequest> {
        match source {
            InstallSource::Catalog { id, version } => self.install_from_catalog(id, version.as_ref()).await,
            InstallSource::File { path } => self.install_from_file(path).await,
        }
    }

    async fn install_from_catalog(&self, id: &PluginId, version: Option<&Version>) -> RpcResult<ConsentRequest> {
        let url = self.catalog_url()?;
        let snap = self.snapshot(false).await?;
        let entry = snap
            .catalog
            .get(id.as_str())
            .ok_or_else(|| rpc_err(ErrorCode::Enoent, format!("`{id}` is not in the catalog")))?;
        let seed = self.seed();
        let v = match version {
            Some(want) => {
                let cv = entry
                    .versions
                    .iter()
                    .find(|x| &x.version == want)
                    .ok_or_else(|| rpc_err(ErrorCode::Enoent, format!("`{id}` {want} is not in the catalog")))?;
                if let Some(r) = snap.revocations.find(id.as_str(), want) {
                    return Err(rpc_err(ErrorCode::Eperm, format!("`{id}` {want} was revoked: {}", r.reason)));
                }
                if !cv.api.matches(&HOST_API_VERSION) {
                    return Err(rpc_err(
                        ErrorCode::Einval,
                        format!("`{id}` {want} is incompatible with host API {HOST_API_VERSION}"),
                    ));
                }
                if !self.offered(&snap, id, cv, seed.as_deref()) {
                    return Err(rpc_err(ErrorCode::Enoent, format!("`{id}` {want} is not offered to this device yet")));
                }
                want.clone()
            }
            None => entry
                .newest_compatible(&HOST_API_VERSION, |cv| self.offered(&snap, id, cv, seed.as_deref()))
                .map(|cv| cv.version.clone())
                .ok_or_else(|| rpc_err(ErrorCode::Enoent, format!("no version of `{id}` is offered to this device")))?,
        };
        let existing = self.get(id);
        if let Some(r) = &existing {
            if r.ctx.version() == &v {
                return Err(rpc_err(ErrorCode::Ebusy, format!("{} {v} is already installed", r.ctx.name())));
            }
        }
        let on_disk = existing.as_ref().and_then(|r| r.installed.versions.iter().find(|x| x.version == v).cloned());
        let (manifest, staged, target) = match (&existing, on_disk) {
            (Some(r), Some(iv)) => (self.version_manifest(r, &iv)?, None, Some(v.clone())),
            _ => {
                let s = self.store.download(&url, id, &v).await.map_err(IntoRpc::into_rpc)?;
                self.check_downloaded(&snap, &s, id, &v).await?;
                (s.manifest.clone(), Some(s), None)
            }
        };
        let doc = self.ctx.state().snapshot();
        let (action, update, replaces_source) = match &existing {
            Some(r) => (
                ConsentAction::Update,
                Some((r.ctx.version().to_string(), self.change_from_granted(r, &doc, &manifest))),
                r.ctx.source != PackageSource::Catalog,
            ),
            None => (ConsentAction::Install, None, false),
        };
        let opts = RequestOptions { local: false, sha256: None, update, replaces_source };
        self.new_consent(manifest, action, staged, target, opts).await
    }

    async fn install_from_file(&self, path: &str) -> RpcResult<ConsentRequest> {
        if !self.ctx.settings().developer_mode {
            return Err(rpc_err(
                ErrorCode::Eperm,
                "installing a local package needs developer mode (settings: developerMode)",
            ));
        }
        let s = self.store.open_file(std::path::Path::new(path)).await.map_err(IntoRpc::into_rpc)?;
        let manifest = s.manifest.clone();
        let existing = self.get(&manifest.id);
        if let Some(r) = &existing {
            if r.installed.versions.iter().any(|v| v.version == manifest.version) {
                self.store.discard(&s).await;
                return Err(rpc_err(
                    ErrorCode::Ebusy,
                    format!(
                        "{} {} is already installed; give the package a new version",
                        r.ctx.name(),
                        manifest.version
                    ),
                ));
            }
        }
        let doc = self.ctx.state().snapshot();
        let (action, update, replaces_source) = match &existing {
            Some(r) => (
                ConsentAction::Update,
                Some((r.ctx.version().to_string(), self.change_from_granted(r, &doc, &manifest))),
                r.ctx.source != PackageSource::File,
            ),
            None => (ConsentAction::Install, None, false),
        };
        // §4: a local install or update always shows the full prompt, with the SHA-256.
        let opts = RequestOptions { local: true, sha256: Some(s.sha256.clone()), update, replaces_source };
        self.new_consent(manifest, action, Some(s), None, opts).await
    }

    /// Disable or uninstall every installed plugin whose current version `snap` revokes, and
    /// drop pending consents for revoked versions (§4 "Revocation").
    pub(super) async fn apply_revocations(&self, snap: &CatalogSnapshot) {
        // Provider revocations (§9.1 `providers`) go to M5, which adds them to its shipped
        // known-bad table and stops using a matching Hw1 provider.
        self.ctx.svc().hardware.set_provider_revocations(
            snap.revocations.providers.iter().map(|p| (p.name.clone(), p.versions.clone())).collect(),
        );
        let _g = self.lifecycle.lock().await;
        if let Err(e) = self.reload().await {
            tracing::error!(error = %e, "cannot re-read the installed plugins for revocations");
        }
        for rec in self.list() {
            let id = rec.ctx.id.clone();
            let version = rec.ctx.version().clone();
            let Some(r) = snap.revocations.find(id.as_str(), &version).cloned() else { continue };
            let first =
                self.revoked_seen.lock().unwrap_or_else(|p| p.into_inner()).insert((id.clone(), version.clone()));
            let name = rec.ctx.name().to_owned();
            let (title, notify) = match r.action {
                RevocationAction::Disable => {
                    if rec.enabled {
                        let res = self.ctx.state().update(|d| {
                            d.set_enabled(&id, false);
                            Ok(())
                        });
                        if let Err(e) = res {
                            tracing::error!(plugin = %id, error = %e, "cannot disable a revoked plugin");
                            continue;
                        }
                        self.deactivate(&id, crate::types::DeactivateReason::Revoked).await;
                        tracing::warn!(plugin = %id, %version, "revoked version disabled");
                    }
                    ("Plugin turned off", rec.enabled)
                }
                RevocationAction::Uninstall => {
                    match self.uninstall_locked(&id, false, crate::types::DeactivateReason::Revoked).await {
                        Ok(()) => tracing::warn!(plugin = %id, %version, "revoked version uninstalled (data kept)"),
                        Err(e) => {
                            tracing::error!(plugin = %id, error = %e, "cannot uninstall a revoked plugin");
                            continue;
                        }
                    }
                    ("Plugin removed", true)
                }
            };
            if first {
                // §12: once the plugin is stopped, the helper forgets its approvals, and the notice names the root
                // actions they ran.
                let ran = crate::broker::actions::ran(&self.ctx.paths().helper_socket(), &rec.ctx.manifest).await;
                self.forget_approvals(&id).await;
                let ran = if ran.is_empty() {
                    String::new()
                } else {
                    format!(" (it ran these admin actions: {})", ran.join(", "))
                };
                if notify {
                    self.notify(
                        &id,
                        &name,
                        title,
                        format!("{name} {version} was withdrawn from the catalog: {}{ran}", r.reason),
                    );
                }
            }
        }
        // A prompt for a version revoked since it was shown can no longer be accepted.
        let revoked: Vec<String> = self
            .consents
            .list()
            .into_iter()
            .filter(|c| {
                c.source == PackageSource::Catalog
                    && Version::parse(&c.plugin.version)
                        .is_ok_and(|v| snap.revocations.is_revoked(c.plugin.id.as_str(), &v))
            })
            .map(|c| c.consent_id)
            .collect();
        let gone: Vec<_> = revoked.iter().filter_map(|id| self.consents.take(id)).collect();
        if !gone.is_empty() {
            self.discard_all(gone).await;
        }
        if let Err(e) = self.reload().await {
            tracing::error!(error = %e, "cannot re-read the installed plugins after revocations");
        }
    }

    /// The automatic refresh (`autoUpdate` on and a catalog set): revocations, then every update
    /// that needs no consent. Failures are logged; nothing is retried before the next interval.
    pub(super) async fn background_refresh(&self) {
        let s = self.ctx.settings();
        if !s.auto_update || s.catalog_url.is_none() {
            return;
        }
        let snap = match self.snapshot(true).await {
            Ok(snap) => snap,
            Err(e) => {
                tracing::warn!(error = %e, "automatic catalog refresh failed");
                return;
            }
        };
        for rec in self.list().into_iter().filter(|r| r.ctx.source == PackageSource::Catalog) {
            let Some(v) = self.offered_update(&snap, &rec).map(|v| v.version.clone()) else { continue };
            match self.stage_update(&snap, &rec, &v, true).await {
                Ok(_) => {}
                Err(e) => tracing::warn!(plugin = %rec.ctx.id, error = %e, "automatic update failed"),
            }
        }
    }
}
