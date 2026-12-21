// SPDX-License-Identifier: GPL-2.0-or-later
//! Enable, disable, uninstall, rollback and consent answers (§4 "Registry & lifecycle",
//! "Consent").
//!
//! Every change to the installed set, the grants or the enabled set holds the registry's
//! lifecycle lock (`RegistryCore::lifecycle`), so two clients can never interleave an install with an
//! uninstall of the same plugin. Grants and the enabled set are written through
//! `ctx.state().update` (atomic, transactional); a failure after the state was written restores
//! the previous entries (fail closed: no plugin keeps grants for a version that did not
//! install).

use std::path::Path;
use std::sync::Arc;

use semver::Version;

use bathys_proto::api::{
    push_names, ConsentAnswerParams, ConsentRequest, MaybeConsent, PackageSource, Push, ToastPush,
};
use bathys_proto::manifest::{ConsentChange, ConsentField};

use super::basic::{not_installed, RegistryCore};
use super::data;
use super::{PluginRecord, StagedPackage};
use crate::consent::{self, ConsentAction, ConsentStore, PendingConsent, RequestOptions};
use crate::ctx::StateDoc;
use crate::events::Event;
use crate::types::{
    internal, rpc_err, DeactivateReason, ErrorCode, IntoRpc, Manifest, Permission, PluginId, RpcResult,
};

/// Largest icon read for a consent prompt (§5.1 media worker input limit).
pub const MAX_ICON_BYTES: u64 = 10 * 1024 * 1024;

/// How a version becomes current ([`RegistryCore::switch_to`]).
#[derive(Debug, Clone, Copy)]
pub(super) struct Switch {
    /// Grant everything the version requests (an accepted consent); else keep the grants,
    /// narrowed to what it requests (an update or rollback that needs no consent).
    pub grant_all: bool,
    /// A first install: enable it.
    pub new_install: bool,
    /// The package source changes (catalog ↔ file).
    pub replaces_source: bool,
    /// Keep the plugin's data and openUrl approvals on a source change.
    pub keep_data: bool,
}

/// The per-plugin entries of `state.json` a switch writes, to restore on failure.
#[derive(Debug, Clone)]
struct Saved {
    enabled: bool,
    granted: Option<Vec<Permission>>,
    consented: Option<String>,
    consented_api: Option<String>,
    consent_words: Option<u32>,
    approvals: Option<Vec<String>>,
}

impl Saved {
    fn of(d: &StateDoc, id: &PluginId) -> Saved {
        Saved {
            enabled: d.is_enabled(id),
            granted: d.file.granted.get(id).cloned(),
            consented: d.file.consented.get(id).cloned(),
            consented_api: d.file.consented_api.get(id).cloned(),
            consent_words: d.file.consent_words.get(id).copied(),
            approvals: d.file.open_url_approvals.get(id).cloned(),
        }
    }

    fn restore(self, d: &mut StateDoc, id: &PluginId) {
        d.set_enabled(id, self.enabled);
        put(&mut d.file.granted, id, self.granted);
        put(&mut d.file.consented, id, self.consented);
        put(&mut d.file.consented_api, id, self.consented_api);
        put(&mut d.file.consent_words, id, self.consent_words);
        put(&mut d.file.open_url_approvals, id, self.approvals);
    }
}

fn put<V>(m: &mut std::collections::BTreeMap<PluginId, V>, id: &PluginId, v: Option<V>) {
    match v {
        Some(v) => {
            m.insert(id.clone(), v);
        }
        None => {
            m.remove(id);
        }
    }
}

/// Read a package file below `dir` without following a symlink anywhere on the path.
pub fn read_package_file(dir: &Path, path: &str, max: u64) -> RpcResult<Vec<u8>> {
    if !bathys_proto::rules::is_package_path(path) {
        return Err(rpc_err(ErrorCode::Enoent, "not a package path"));
    }
    let mut p = dir.to_owned();
    for seg in path.split('/') {
        p.push(seg);
        let meta = std::fs::symlink_metadata(&p).map_err(IntoRpc::into_rpc)?;
        if meta.file_type().is_symlink() {
            return Err(rpc_err(ErrorCode::Eperm, "a package path goes through a symlink"));
        }
    }
    if !std::fs::symlink_metadata(&p).map_err(IntoRpc::into_rpc)?.is_file() {
        return Err(rpc_err(ErrorCode::Enoent, "not a regular file"));
    }
    crate::util::fs::read_limited(&p, max).map_err(|e| match e.kind() {
        std::io::ErrorKind::InvalidData => rpc_err(ErrorCode::Equota, "the file is too large"),
        _ => e.into_rpc(),
    })
}

impl RegistryCore {
    /// Stop a plugin and end everything it holds, in the order §4 needs: the sandbox, then the
    /// hardware leases, then the notification for everyone else.
    pub(super) async fn deactivate(&self, id: &PluginId, reason: DeactivateReason) {
        // During the registry's own start (revocations from the cached catalog) the supervisor
        // and hardware have not started: nothing of the plugin runs or holds a lease yet.
        if self.started.load(std::sync::atomic::Ordering::SeqCst) {
            let svc = self.ctx.svc();
            svc.supervisor.stop_plugin(id, reason).await;
            svc.hardware.plugin_deactivated(id, reason).await;
        }
        self.ctx.emit(Event::PluginDeactivated { plugin: id.clone(), reason });
    }

    /// §12 Re-asked: the root helper forgets the plugin's approvals (on uninstall, a source switch without `keepData`
    /// and a revocation); one it could not forget is retried before the plugin's next `actions.run`.
    pub(super) async fn forget_approvals(&self, id: &PluginId) {
        if let Err(e) = crate::broker::actions::forget(&self.ctx, id, None).await {
            tracing::warn!(plugin = %id, error = %e, "the root helper could not forget the plugin's approvals yet");
        }
    }

    /// Tell the user something about a plugin (a host-written `toast`).
    pub(super) fn notify(&self, id: &PluginId, name: &str, title: &str, body: String) {
        let push = ToastPush {
            plugin: id.clone(),
            plugin_name: name.to_owned(),
            title: title.to_owned(),
            body: Some(body),
            duration_ms: bathys_proto::rpc::broker::limits::TOAST_DEFAULT_MS,
        };
        self.ctx.clients().broadcast(&Push::new(push_names::TOAST, &push));
    }

    /// What the user has to consent to for `m` given what is granted for `rec` now: permissions
    /// not granted, and the consent fields that differ from the consented version (all of them
    /// when that version is no longer installed: fail closed).
    pub(super) fn change_from_granted(&self, rec: &PluginRecord, doc: &StateDoc, m: &Manifest) -> ConsentChange {
        let granted = doc.granted(&rec.ctx.id);
        let mut c = match self.consented_manifest(rec, doc) {
            Some(g) => m.consent_change(&g),
            None => ConsentChange { added_permissions: Vec::new(), changed: ConsentField::ALL.to_vec() },
        };
        c.added_permissions = m.permissions.iter().copied().filter(|p| !granted.contains(p)).collect();
        c
    }

    /// Create a pending consent, push `consent.request` to trusted clients and return it.
    pub(super) async fn new_consent(
        &self,
        manifest: Arc<Manifest>,
        action: ConsentAction,
        staged: Option<StagedPackage>,
        target: Option<Version>,
        opts: RequestOptions,
    ) -> RpcResult<ConsentRequest> {
        let request = match ConsentStore::new_id()
            .map_err(|e| internal(format!("no random source for a consent id: {e}")))
            .and_then(|id| consent::build_request(&self.ctx, &self.groups, id, &manifest, opts))
        {
            Ok(r) => r,
            Err(e) => {
                if let Some(s) = &staged {
                    self.store.discard(s).await;
                }
                return Err(e);
            }
        };
        let pending = PendingConsent {
            request: request.clone(),
            action,
            manifest,
            staged,
            target,
            created_ms: self.ctx.now_ms(),
            created_at: tokio::time::Instant::now(),
        };
        let replaced = self.consents.insert(pending);
        self.discard_all(replaced).await;
        // Trusted clients only (`push_names::receivable`): Home, the overlay and the CLI.
        self.ctx.clients().broadcast(&Push::new(push_names::CONSENT_REQUEST, &request));
        tracing::info!(plugin = %request.plugin.id, version = %request.plugin.version, "consent requested");
        Ok(request)
    }

    // --- plugin.enable / plugin.disable --------------------------------------------------------

    pub(super) async fn enable(&self, id: &PluginId) -> RpcResult<()> {
        let _g = self.lifecycle.lock().await;
        let rec = self.installed(id)?;
        if let Some(reason) = &rec.revoked {
            return Err(rpc_err(
                ErrorCode::Eperm,
                format!("{} {} was revoked: {reason}", rec.ctx.name(), rec.ctx.version()),
            ));
        }
        self.ctx.state().update(|d| {
            if !d.file.consented.contains_key(id) {
                return Err(rpc_err(ErrorCode::Eperm, format!("`{id}` has no recorded consent")));
            }
            d.set_enabled(id, true);
            // Re-enabling also lifts a crash-breaker suspension of steam.call (§4).
            d.file.shim_calls_suspended.remove(id);
            Ok(())
        })?;
        self.reload().await?;
        // Clears a crash suspension and starts a background plugin.
        self.ctx.svc().supervisor.clear_suspension(id).await;
        tracing::info!(plugin = %id, "enabled");
        Ok(())
    }

    pub(super) async fn disable(&self, id: &PluginId) -> RpcResult<()> {
        let _g = self.lifecycle.lock().await;
        self.installed(id)?;
        self.ctx.state().update(|d| {
            d.set_enabled(id, false);
            Ok(())
        })?;
        self.reload().await?;
        self.deactivate(id, DeactivateReason::Disabled).await;
        tracing::info!(plugin = %id, "disabled");
        Ok(())
    }

    // --- plugin.uninstall ----------------------------------------------------------------------

    pub(super) async fn uninstall(&self, id: &PluginId, purge: bool) -> RpcResult<()> {
        let _g = self.lifecycle.lock().await;
        self.uninstall_locked(id, purge, DeactivateReason::Uninstalled).await
    }

    /// Uninstall with the lifecycle lock held (also used by revocation).
    pub(super) async fn uninstall_locked(&self, id: &PluginId, purge: bool, reason: DeactivateReason) -> RpcResult<()> {
        self.installed(id)?;
        // Not runnable from here on, so nothing restarts it while it goes.
        self.ctx.state().update(|d| {
            d.set_enabled(id, false);
            Ok(())
        })?;
        self.deactivate(id, reason).await;
        if reason != DeactivateReason::Revoked {
            self.forget_approvals(id).await;
        }
        let pending = self.consents.take_for_plugin(id);
        self.discard_all(pending).await;
        self.store.remove_plugin(id).await.map_err(IntoRpc::into_rpc)?;
        let r = self.ctx.state().update(|d| {
            let kept = d.file.plugin_settings.remove(id).filter(|_| !purge);
            d.forget_plugin(id);
            d.file.plugin_settings.extend(kept.map(|s| (id.clone(), s)));
            Ok(())
        });
        if let Err(e) = r {
            tracing::error!(plugin = %id, error = %e, "could not remove the plugin's grants from state.json");
        }
        if purge {
            if let Err(e) = data::remove_plugin_data(self.ctx.paths(), id) {
                tracing::error!(plugin = %id, error = %e, "could not delete the plugin's data");
            }
            if let Err(e) = self.ctx.svc().supervisor.remove_logs(id) {
                tracing::error!(plugin = %id, error = %e, "could not delete the plugin's log");
            }
        }
        if let Err(e) = data::remove_media_cache(self.ctx.paths(), id) {
            tracing::warn!(plugin = %id, error = %e, "could not delete the plugin's media cache");
        }
        self.reload().await?;
        tracing::info!(plugin = %id, purge, "uninstalled");
        Ok(())
    }

    // --- plugin.rollback ----------------------------------------------------------------------

    pub(super) async fn rollback(&self, id: &PluginId) -> RpcResult<MaybeConsent> {
        let _g = self.lifecycle.lock().await;
        let rec = self.installed(id)?;
        let prev = rec.installed.previous().cloned().ok_or_else(|| {
            rpc_err(ErrorCode::Enoent, format!("{} has no previous version to roll back to", rec.ctx.name()))
        })?;
        if let Some(r) = self.store.cached().and_then(|s| s.revocations.find(id.as_str(), &prev.version).cloned()) {
            return Err(rpc_err(
                ErrorCode::Eperm,
                format!("{} {} was revoked: {}", rec.ctx.name(), prev.version, r.reason),
            ));
        }
        let m = self.version_manifest(&rec, &prev)?;
        let doc = self.ctx.state().snapshot();
        let change = self.change_from_granted(&rec, &doc, &m);
        if change.needs_consent() {
            let opts = RequestOptions {
                local: prev.source == PackageSource::File,
                sha256: Some(prev.sha256.clone()).filter(|s| !s.is_empty()),
                update: Some((rec.ctx.version().to_string(), change)),
                replaces_source: prev.source != rec.ctx.source,
            };
            let req = self.new_consent(m, ConsentAction::Rollback, None, Some(prev.version.clone()), opts).await?;
            return Ok(MaybeConsent { consent: Some(Box::new(req)) });
        }
        let sw = Switch {
            grant_all: false,
            new_install: false,
            replaces_source: prev.source != rec.ctx.source,
            keep_data: true,
        };
        self.switch_to(&m, sw, false).await?;
        tracing::info!(plugin = %id, to = %prev.version, "rolled back");
        Ok(MaybeConsent::default())
    }

    // --- consent.answer -------------------------------------------------------------------------

    pub(super) async fn consent_answer(&self, p: &ConsentAnswerParams) -> RpcResult<()> {
        let unknown = || {
            rpc_err(ErrorCode::Einval, "no pending consent request has this id (it was answered, replaced or expired)")
        };
        let pc = self.consents.get(&p.consent_id).ok_or_else(unknown)?;
        if p.accept && pc.created_at.elapsed() < self.cfg.consent_input_delay {
            return Err(rpc_err(ErrorCode::Ebusy, "the prompt ignores input for its first second; answer again"));
        }
        // Taken exactly once: a second answer to the same id is refused.
        let pc = self.consents.take(&p.consent_id).ok_or_else(unknown)?;
        self.host_ui_changed();
        if !p.accept {
            if let Some(s) = &pc.staged {
                self.store.discard(s).await;
            }
            self.resolved(&pc, false);
            tracing::info!(plugin = %pc.plugin(), "consent declined");
            return Ok(());
        }
        let _g = self.lifecycle.lock().await;
        let r = self.apply_consent(&pc, p.keep_data.unwrap_or(false)).await;
        if r.is_err() {
            if let Some(s) = &pc.staged {
                self.store.discard(s).await;
            }
        }
        self.resolved(&pc, r.is_ok());
        r
    }

    /// Carry out an accepted consent (lifecycle lock held).
    async fn apply_consent(&self, pc: &PendingConsent, keep_data: bool) -> RpcResult<()> {
        let m = &pc.manifest;
        let id = &m.id;
        let existing = self.get(id);
        // The installed set may have changed since the prompt was built (another install,
        // an uninstall): refuse rather than apply a prompt that no longer describes the change.
        let expected_from = pc.request.update.as_ref().map(|u| u.from.clone());
        let now_from = existing.as_ref().map(|r| r.ctx.version().to_string());
        if expected_from != now_from {
            return Err(rpc_err(
                ErrorCode::Ebusy,
                format!("{} changed since the prompt was shown; start again", m.name),
            ));
        }
        if let Some(snap) = self.store.cached() {
            if pc.request.source == PackageSource::Catalog && snap.revocations.is_revoked(id.as_str(), &m.version) {
                return Err(rpc_err(ErrorCode::Eperm, format!("{} {} was revoked", m.name, m.version)));
            }
        }
        let fresh = existing.is_none();
        let installed_here = match (&pc.staged, &pc.target) {
            (Some(staged), _) => {
                let v = self.store.install(staged).await.map_err(IntoRpc::into_rpc)?;
                if v.version != m.version {
                    return Err(internal("the store installed a different version than the prompt showed"));
                }
                true
            }
            (None, Some(target))
                if existing.as_ref().is_some_and(|r| r.installed.versions.iter().any(|v| &v.version == target)) =>
            {
                false
            }
            _ => {
                return Err(rpc_err(ErrorCode::Ebusy, format!("the version of {} this prompt was for is gone", m.name)))
            }
        };
        let sw = Switch { grant_all: true, new_install: fresh, replaces_source: pc.request.replaces_source, keep_data };
        if let Err(e) = self.switch_to(m, sw, installed_here).await {
            if installed_here {
                let undo = if fresh {
                    self.store.remove_plugin(id).await
                } else {
                    self.store.remove_version(id, &m.version).await
                };
                if let Err(u) = undo {
                    tracing::error!(plugin = %id, error = %u, "could not remove a version that failed to install");
                }
            }
            let _ = self.reload().await;
            return Err(e);
        }
        tracing::info!(plugin = %id, version = %m.version, action = ?pc.action, "consent accepted");
        Ok(())
    }

    /// Make `m`'s version current (lifecycle lock held; its files are installed): stop the
    /// running version, write grants and the enabled set, move `current`, keep only the current
    /// and the previous version, reload. `prune` removes versions older than the previous one.
    pub(super) async fn switch_to(&self, m: &Arc<Manifest>, sw: Switch, prune: bool) -> RpcResult<()> {
        crate::broker::actions::descriptions(m)?;
        consent::steam_write_reasons(m)?;
        let id = &m.id;
        let existing = self.get(id);
        if existing.is_some() {
            self.deactivate(id, DeactivateReason::Replaced).await;
        }
        let wipe = sw.replaces_source && !sw.keep_data && existing.is_some();
        if wipe {
            data::remove_plugin_data(self.ctx.paths(), id)
                .map_err(|e| internal(format!("cannot clear the plugin's data: {e}")))?;
            self.forget_approvals(id).await;
            // D-SOURCE-SWITCH: another source's package inherits none of the old one's hardware
            // state either: its automatic rules go as on uninstall (its leases ended above).
            if self.started.load(std::sync::atomic::Ordering::SeqCst) {
                self.ctx.svc().hardware.plugin_deactivated(id, DeactivateReason::Uninstalled).await;
            }
        }
        let saved = self.ctx.state().update(|d| {
            let saved = Saved::of(d, id);
            let granted = if sw.grant_all {
                m.permissions.clone()
            } else {
                let old = d.granted(id);
                m.permissions.iter().copied().filter(|p| old.contains(p)).collect()
            };
            d.set_consent(id, &m.version, granted);
            // §7.2: a consent this host asked; one given before 1.2.0 gets no Steam writes or registrations.
            if sw.grant_all {
                d.file.consented_api.insert(id.clone(), bathys_proto::HOST_API_VERSION_STR.to_owned());
                d.file.consent_words.insert(id.clone(), bathys_proto::CONSENT_WORDS);
            }
            if sw.new_install {
                d.set_enabled(id, true);
            }
            if wipe {
                d.file.open_url_approvals.remove(id);
                d.file.hardware_confirms.remove(id);
            }
            Ok(saved)
        })?;
        if let Err(e) = self.store.set_current(id, &m.version).await {
            let r = self.ctx.state().update(|d| {
                saved.restore(d, id);
                Ok(())
            });
            if let Err(re) = r {
                tracing::error!(plugin = %id, error = %re, "could not restore state.json after a failed switch");
            }
            return Err(e.into_rpc());
        }
        self.reload().await?;
        if prune {
            self.prune(id).await;
        }
        // A start that raced the switch ran the old version: stop it so the next start runs
        // the new one.
        if self.ctx.svc().supervisor.status(id).state == crate::types::PluginState::Running {
            self.ctx.svc().supervisor.stop_plugin(id, DeactivateReason::Replaced).await;
        }
        Ok(())
    }

    /// Keep only the current and the previous version of `id` (§4: rollback goes to the
    /// previous installed version).
    async fn prune(&self, id: &PluginId) {
        let Some(rec) = self.get(id) else { return };
        let keep_prev = rec.installed.previous().map(|v| v.version.clone());
        let current = rec.ctx.version().clone();
        let old: Vec<Version> = rec
            .installed
            .versions
            .iter()
            .map(|v| v.version.clone())
            .filter(|v| *v < current && Some(v) != keep_prev.as_ref())
            .collect();
        for v in old {
            if let Err(e) = self.store.remove_version(id, &v).await {
                tracing::warn!(plugin = %id, version = %v, error = %e, "could not remove an old version");
            }
        }
        let _ = self.reload().await;
    }

    /// The raw icon bytes of a pending consent's package (§8.2 `plugin.icon`).
    pub(super) async fn consent_icon(&self, consent_id: &str, plugin: &PluginId, path: &str) -> RpcResult<Vec<u8>> {
        let gone = || rpc_err(ErrorCode::Enoent, "no such consent icon");
        let pc = self.consents.get(consent_id).ok_or_else(gone)?;
        if pc.plugin() != plugin || pc.manifest.icon.as_deref() != Some(path) {
            return Err(gone());
        }
        match (&pc.staged, &pc.target) {
            (Some(s), _) => self.store.staged_file(s, path, MAX_ICON_BYTES).await.map_err(|_| gone()),
            (None, Some(v)) => {
                let rec = self.get(plugin).ok_or_else(|| not_installed(plugin))?;
                let iv = rec.installed.versions.iter().find(|x| &x.version == v).ok_or_else(gone)?;
                read_package_file(&iv.dir, path, MAX_ICON_BYTES)
            }
            (None, None) => Err(gone()),
        }
    }
}
