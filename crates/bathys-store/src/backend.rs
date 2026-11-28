// SPDX-License-Identifier: GPL-2.0-or-later
//! The store API hostd uses: [`StoreBackend`], implemented by [`Store`] (the TUF client plus the
//! installed store).
//!
//! The install flow (§4): `resolve` (catalog data for the first consent screen) →
//! `download_and_verify` (TUF-verified bytes, strict package checks, manifest = target metadata;
//! hostd builds the `ConsentRequest` from the verified manifest) → after consent,
//! `install_bytes` (checked again, extracted read-only, made current). Enabling, granting and
//! `state.json` stay in hostd.

use std::sync::Arc;

use bathys_proto::api::PackageSource;
use bathys_proto::manifest::PluginId;
use bathys_proto::paths::Paths;
use bathys_proto::store::{CatalogEntry, TargetCustom};
use semver::Version;

use crate::client::{
    CatalogClient, CatalogView, ClientConfig, Offer, RefreshReport, RevocationState,
    RevokedInstall, VerifiedPackage,
};
use crate::error::{Result, StoreError};
use crate::installed::{InstalledPlugin, InstalledStore, InstalledVersion, Recovery};
use crate::package::Package;

/// Where a package to install comes from.
#[derive(Debug, Clone)]
pub enum InstallSource {
    /// From the catalog: it must match this target metadata, be the exact bytes of a package
    /// target in the verified catalog view (signed SHA-256), and must not be revoked.
    Catalog(Box<TargetCustom>),
    /// A developer-mode local package (§4; hostd checks `developerMode` and shows the full
    /// prompt with the SHA-256).
    Local,
}

/// The store operations hostd needs (object-safe, so hostd can hold an `Arc<dyn StoreBackend>`
/// and tests can substitute their own).
#[async_trait::async_trait]
pub trait StoreBackend: Send + Sync {
    /// Verify fresh metadata and re-index the catalog; reports installed versions that are now
    /// revoked.
    async fn refresh(&self) -> Result<RefreshReport>;
    /// The catalog, filtered to versions this install is offered.
    fn catalog(&self) -> Result<CatalogView>;
    /// Search offered entries.
    fn search(&self, query: &str, category: Option<&str>) -> Result<Vec<CatalogEntry>>;
    /// The offer (with pre-download consent data) for a plugin at a version or its newest
    /// offered version.
    async fn resolve(&self, id: &str, version: Option<&Version>) -> Result<Offer>;
    /// Download through TUF and verify the package of an offer.
    async fn download_and_verify(&self, offer: &Offer) -> Result<VerifiedPackage>;
    /// Revocations and provider refusals in force.
    fn revocations(&self) -> Result<RevocationState>;
    /// Install `.bpk` bytes (after consent) and make them the current version.
    async fn install_bytes(&self, bytes: &[u8], source: InstallSource) -> Result<InstalledVersion>;
}

/// The real store: [`CatalogClient`] + [`InstalledStore`].
#[derive(Debug)]
pub struct Store {
    client: Arc<CatalogClient>,
    installed: InstalledStore,
}

impl Store {
    /// Open the store: the installed store (with crash recovery) and the catalog client (with the
    /// cached view of an earlier run). No network I/O.
    pub fn open(paths: &Paths, config: ClientConfig) -> Result<(Store, Recovery)> {
        let (installed, recovery) = InstalledStore::open(paths)?;
        let client = Arc::new(CatalogClient::new(config)?);
        Ok((Store { client, installed }, recovery))
    }

    /// The catalog client.
    pub fn client(&self) -> &CatalogClient {
        &self.client
    }

    /// The installed store.
    pub fn installed(&self) -> &InstalledStore {
        &self.installed
    }

    /// Installed versions (current and rollback targets) covered by a revocation in force.
    pub fn revoked_installed(&self) -> Result<Vec<RevokedInstall>> {
        let rs = self.client.revocations();
        let mut out = Vec::new();
        for p in self.installed.list()? {
            for v in &p.versions {
                if let Some(r) = rs.list.find(p.id.as_str(), v) {
                    out.push(RevokedInstall {
                        id: p.id.clone(),
                        version: v.clone(),
                        current: p.current.as_ref() == Some(v),
                        action: r.action,
                        reason: r.reason.clone(),
                    });
                }
            }
        }
        Ok(out)
    }

    /// Install a package [`StoreBackend::download_and_verify`] returned.
    pub async fn install_verified(&self, v: &VerifiedPackage) -> Result<InstalledVersion> {
        self.check_catalog_install(v.package.manifest(), &v.offer.custom, v.package.sha256())?;
        let installed = self.installed.clone();
        let pkg = v.package.clone();
        tokio::task::spawn_blocking(move || installed.install(&pkg, PackageSource::Catalog))
            .await
            .map_err(|e| StoreError::io("install task", std::io::Error::other(e.to_string())))?
    }

    fn check_catalog_install(
        &self,
        m: &bathys_proto::Manifest,
        custom: &TargetCustom,
        sha256: &str,
    ) -> Result<()> {
        custom.verify_manifest(m)?;
        // "From the catalog" is recorded with the version and decides whether plugin data
        // carries over (§4: a local package replacing a catalog one starts with empty data), so
        // only the bytes the signed metadata names may carry it, never other bytes that happen
        // to have a matching manifest.
        let name = bathys_proto::store::package_target(&m.id, &m.version);
        let view = self.client.view().ok_or(StoreError::NotRefreshed)?;
        match view.packages.get(&name) {
            Some(pt) if pt.sha256 == sha256 => pt.custom.verify_manifest(m)?,
            Some(_) => {
                return Err(StoreError::Integrity(format!(
                    "{name}: these bytes are not the package the catalog signed"
                )))
            }
            None => {
                return Err(StoreError::NotFound(format!(
                    "{name} (no signed package target)"
                )))
            }
        }
        if let Some(r) = self
            .client
            .revocations()
            .list
            .find(m.id.as_str(), &m.version)
        {
            return Err(StoreError::Revoked {
                id: m.id.to_string(),
                version: m.version.to_string(),
                reason: r.reason.clone(),
            });
        }
        Ok(())
    }

    /// Installed plugins.
    pub fn list_installed(&self) -> Result<Vec<InstalledPlugin>> {
        self.installed.list()
    }

    /// Roll back to the previous version (hostd checks revocation and consent first, §4).
    pub async fn rollback(&self, id: &PluginId) -> Result<InstalledVersion> {
        let installed = self.installed.clone();
        let id = id.clone();
        tokio::task::spawn_blocking(move || installed.rollback(&id))
            .await
            .map_err(|e| StoreError::io("rollback task", std::io::Error::other(e.to_string())))?
    }

    /// Uninstall, keeping or purging the plugin's data.
    pub async fn uninstall(&self, id: &PluginId, purge: bool) -> Result<()> {
        let installed = self.installed.clone();
        let id = id.clone();
        tokio::task::spawn_blocking(move || installed.uninstall(&id, purge))
            .await
            .map_err(|e| StoreError::io("uninstall task", std::io::Error::other(e.to_string())))?
    }
}

#[async_trait::async_trait]
impl StoreBackend for Store {
    async fn refresh(&self) -> Result<RefreshReport> {
        let mut r = self.client.refresh().await?;
        r.revoked_installed = self.revoked_installed()?;
        Ok(r)
    }

    fn catalog(&self) -> Result<CatalogView> {
        self.client.catalog()
    }

    fn search(&self, query: &str, category: Option<&str>) -> Result<Vec<CatalogEntry>> {
        self.client.search(query, category)
    }

    async fn resolve(&self, id: &str, version: Option<&Version>) -> Result<Offer> {
        self.client.resolve(id, version)
    }

    async fn download_and_verify(&self, offer: &Offer) -> Result<VerifiedPackage> {
        self.client.download_and_verify(offer).await
    }

    fn revocations(&self) -> Result<RevocationState> {
        Ok(self.client.revocations())
    }

    async fn install_bytes(&self, bytes: &[u8], source: InstallSource) -> Result<InstalledVersion> {
        let bytes = bytes.to_vec();
        let pkg = tokio::task::spawn_blocking(move || Package::open(&bytes))
            .await
            .map_err(|e| StoreError::io("package task", std::io::Error::other(e.to_string())))??;
        let origin = match &source {
            InstallSource::Catalog(custom) => {
                self.check_catalog_install(pkg.manifest(), custom, pkg.sha256())?;
                PackageSource::Catalog
            }
            InstallSource::Local => PackageSource::File,
        };
        let installed = self.installed.clone();
        tokio::task::spawn_blocking(move || installed.install(&pkg, origin))
            .await
            .map_err(|e| StoreError::io("install task", std::io::Error::other(e.to_string())))?
    }
}
