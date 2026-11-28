// SPDX-License-Identifier: GPL-2.0-or-later
//! [`StoreBackend`] over the real bathys-store (§9.2): what production hostd uses. Owner: M4.
//!
//! - **Catalog**: one `bathys_store::CatalogClient` (TUF through tough, pinned root
//!   `$prefix/share/bathysphere/root.json`, datastore `state/tuf/`), created when hostd first
//!   tells the backend its `catalogUrl` and `rollout.installSeed` ([`StoreBackend::configure`])
//!   and re-pointed when the URL changes (the client keeps its version floor and last view, so a
//!   mirror must serve the same signed metadata). [`StoreBackend::cached`] is the client's view,
//!   fresh or from an earlier run; downloads need a refresh in this process and refresh first.
//! - **Packages**: catalog packages come from `download_and_verify` (TUF length and hashes,
//!   §3.1 package checks, manifest = target custom metadata); local ones from
//!   `Package::open` over the file's bytes (at most [`MAX_BPK_BYTES`]). Both stay in memory
//!   until consent decides.
//! - **Installed store**: `bathys_store::InstalledStore` (`add_version` without moving
//!   `current`, `set_current`, `remove_version`, `remove_plugin`), crash recovery at open.
//!
//! Errors map onto hostd's [`StoreError`]: offline → `Network`; any TUF, signature, integrity,
//! metadata, clock, revocation or target-metadata failure → `Verification`; package refusals →
//! `InvalidPackage`; a host API mismatch → `Incompatible`; unknown, not offered or not installed
//! → `NotFound`; configuration (no pinned root, bad URL) → `NoCatalog`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use semver::Version;

use bathys_proto::paths::Paths;
use bathys_proto::store::Revocations;

use super::store::{
    CatalogSnapshot, InstalledPlugin, InstalledVersion, ProviderRevocation, StageId, StagedPackage, StoreBackend,
    StoreError,
};
use crate::types::{PackageSource, PluginId};

/// Largest local `.bpk` read (§3.1: 50 MiB uncompressed; a compressed package is smaller).
pub const MAX_BPK_BYTES: u64 = 50 * 1024 * 1024;

fn map(e: bathys_store::StoreError) -> StoreError {
    use bathys_store::StoreError as S;
    let msg = e.to_string();
    match e {
        S::Offline(_) | S::NotRefreshed => StoreError::Network(msg),
        S::Expired { .. } | S::Rollback(_) | S::Signature(_) | S::Integrity(_) | S::Metadata(_) | S::Clock(_) => {
            StoreError::Verification(msg)
        }
        S::Revoked { .. } | S::Mismatch(_) => StoreError::Verification(msg),
        S::NotFound(_) | S::NotOffered { .. } | S::NotInstalled(_) | S::NoPrevious(_) => StoreError::NotFound(msg),
        S::Incompatible { .. } => StoreError::Incompatible(msg),
        S::Package(_) => StoreError::InvalidPackage(msg),
        S::Busy(_) => StoreError::Busy(msg),
        S::Config(_) => StoreError::NoCatalog(msg),
        S::Io { .. } => StoreError::Io(msg),
    }
}

struct Staged {
    package: bathys_store::Package,
    source: PackageSource,
}

#[derive(Default)]
struct Client {
    url: Option<String>,
    seed: String,
    client: Option<Arc<bathys_store::CatalogClient>>,
}

/// The real store.
pub struct RealStore {
    paths: Paths,
    installed: bathys_store::InstalledStore,
    client: Mutex<Client>,
    staged: Mutex<BTreeMap<StageId, Staged>>,
    next: AtomicU64,
}

impl std::fmt::Debug for RealStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealStore").field("plugins", &self.paths.plugins_dir()).finish_non_exhaustive()
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| StoreError::Io(format!("store task: {e}")))?
}

impl RealStore {
    /// Open the installed store under `paths` (with crash recovery).
    pub fn open(paths: &Paths) -> Result<RealStore, StoreError> {
        let (installed, recovery) = bathys_store::InstalledStore::open(paths).map_err(map)?;
        if !recovery.is_clean() {
            tracing::warn!(?recovery, "the installed-plugin store recovered from an interrupted operation");
        }
        Ok(RealStore {
            paths: paths.clone(),
            installed,
            client: Mutex::new(Client::default()),
            staged: Mutex::new(BTreeMap::new()),
            next: AtomicU64::new(1),
        })
    }

    fn lock_client(&self) -> std::sync::MutexGuard<'_, Client> {
        self.client.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The client for `url`, created or re-pointed as needed.
    fn client_for(&self, url: &str) -> Result<Arc<bathys_store::CatalogClient>, StoreError> {
        let mut c = self.lock_client();
        if let Some(cl) = c.client.clone() {
            if c.url.as_deref() != Some(url) {
                cl.set_catalog_url(url).map_err(map)?;
                c.url = Some(url.to_owned());
            }
            return Ok(cl);
        }
        let cfg = bathys_store::ClientConfig::new(&self.paths, url, &c.seed).map_err(map)?;
        let cl = Arc::new(bathys_store::CatalogClient::new(cfg).map_err(map)?);
        c.client = Some(cl.clone());
        c.url = Some(url.to_owned());
        Ok(cl)
    }

    fn snapshot_of(view: &bathys_store::client::View) -> CatalogSnapshot {
        CatalogSnapshot {
            catalog: view.catalog.clone(),
            revocations: Revocations {
                revoked: view.revocations.revoked.clone(),
                providers: view
                    .revocations
                    .providers
                    .iter()
                    .map(|p| ProviderRevocation {
                        name: p.name.clone(),
                        versions: p.versions.clone(),
                        reason: p.reason.clone(),
                    })
                    .collect(),
            },
            targets: view.target_customs(),
            fetched_at_ms: view.refreshed_at_ms().unwrap_or(0),
        }
    }

    fn stage(&self, package: bathys_store::Package, source: PackageSource, size: u64) -> StagedPackage {
        let stage = StageId(self.next.fetch_add(1, Ordering::Relaxed));
        let staged = StagedPackage {
            stage,
            manifest: Arc::new(package.manifest().clone()),
            source,
            sha256: package.sha256().to_owned(),
            size,
        };
        self.staged.lock().unwrap_or_else(|p| p.into_inner()).insert(stage, Staged { package, source });
        staged
    }
}

#[async_trait]
impl StoreBackend for RealStore {
    async fn refresh(&self, catalog_url: &str) -> Result<CatalogSnapshot, StoreError> {
        if catalog_url.is_empty() {
            return Err(StoreError::NoCatalog("no catalogUrl configured".into()));
        }
        let client = self.client_for(catalog_url)?;
        let report = client.refresh().await.map_err(map)?;
        for w in &report.warnings {
            tracing::warn!(warning = %w, "catalog");
        }
        let view =
            client.view().ok_or_else(|| StoreError::Verification("no verified catalog after a refresh".into()))?;
        Ok(RealStore::snapshot_of(&view))
    }

    fn configure(&self, catalog_url: Option<&str>, install_seed: &str) {
        {
            let mut c = self.lock_client();
            if c.seed != install_seed {
                // A new seed means another install identity: start a new client.
                c.seed = install_seed.to_owned();
                c.client = None;
                c.url = None;
            }
        }
        if let Some(url) = catalog_url {
            if let Err(e) = self.client_for(url) {
                tracing::error!(error = %e, "cannot set up the catalog client");
            }
        }
    }

    fn cached(&self) -> Option<CatalogSnapshot> {
        let client = self.lock_client().client.clone()?;
        client.view().map(|v| RealStore::snapshot_of(&v))
    }

    async fn download(&self, catalog_url: &str, id: &PluginId, version: &Version) -> Result<StagedPackage, StoreError> {
        let client = self.client_for(catalog_url)?;
        let verified = match client.resolve(id.as_str(), Some(version)) {
            Ok(offer) => match client.download_and_verify(&offer).await {
                Err(bathys_store::StoreError::NotRefreshed) => None,
                other => Some(other.map_err(map)?),
            },
            Err(bathys_store::StoreError::NotRefreshed) => None,
            Err(e) => return Err(map(e)),
        };
        let verified = match verified {
            Some(v) => v,
            // Downloads need metadata verified in this process.
            None => {
                client.refresh().await.map_err(map)?;
                let offer = client.resolve(id.as_str(), Some(version)).map_err(map)?;
                client.download_and_verify(&offer).await.map_err(map)?
            }
        };
        let size = verified.bytes.len() as u64;
        Ok(self.stage(verified.package, PackageSource::Catalog, size))
    }

    async fn open_file(&self, path: &Path) -> Result<StagedPackage, StoreError> {
        let p = path.to_owned();
        let (package, size) = blocking(move || {
            let meta = std::fs::symlink_metadata(&p)?;
            if !meta.is_file() {
                return Err(StoreError::InvalidPackage(format!("{} is not a regular file", p.display())));
            }
            let bytes = crate::util::fs::read_limited(&p, MAX_BPK_BYTES).map_err(|e| match e.kind() {
                std::io::ErrorKind::InvalidData => {
                    StoreError::InvalidPackage(format!("larger than {MAX_BPK_BYTES} bytes"))
                }
                _ => StoreError::from(e),
            })?;
            let size = bytes.len() as u64;
            let pkg = bathys_store::Package::open(&bytes).map_err(|e| map(e.into()))?;
            Ok((pkg, size))
        })
        .await?;
        Ok(self.stage(package, PackageSource::File, size))
    }

    async fn discard(&self, staged: &StagedPackage) {
        self.staged.lock().unwrap_or_else(|p| p.into_inner()).remove(&staged.stage);
    }

    async fn staged_file(&self, staged: &StagedPackage, path: &str, max: u64) -> Result<Vec<u8>, StoreError> {
        let map = self.staged.lock().unwrap_or_else(|p| p.into_inner());
        let s = map.get(&staged.stage).ok_or_else(|| StoreError::NotFound("staged package is gone".into()))?;
        let bytes =
            s.package.file(path).ok_or_else(|| StoreError::NotFound(format!("`{path}` is not in the package")))?;
        if bytes.len() as u64 > max {
            return Err(StoreError::InvalidPackage(format!("`{path}` is larger than {max} bytes")));
        }
        Ok(bytes.to_vec())
    }

    async fn install(&self, staged: &StagedPackage) -> Result<InstalledVersion, StoreError> {
        let s = self
            .staged
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&staged.stage)
            .ok_or_else(|| StoreError::NotFound("staged package is gone".into()))?;
        if s.package.sha256() != staged.sha256 {
            return Err(StoreError::Verification("the staged package changed".into()));
        }
        let installed = self.installed.clone();
        let source = s.source;
        let (record, id) = blocking(move || {
            let id = s.package.manifest().id.clone();
            installed.add_version(&s.package, source).map(|r| (r, id)).map_err(map)
        })
        .await?;
        Ok(InstalledVersion {
            dir: self.installed.version_dir(&id, &record.version),
            version: record.version,
            source: record.source,
            sha256: record.sha256,
        })
    }

    async fn set_current(&self, id: &PluginId, version: &Version) -> Result<(), StoreError> {
        let (installed, id, version) = (self.installed.clone(), id.clone(), version.clone());
        blocking(move || installed.set_current(&id, &version).map_err(map)).await
    }

    async fn installed(&self) -> Result<Vec<InstalledPlugin>, StoreError> {
        let installed = self.installed.clone();
        let list = blocking(move || installed.list().map_err(map)).await?;
        let mut out = Vec::new();
        for p in list {
            let Some(current) = p.current.clone() else {
                tracing::warn!(plugin = %p.id, "installed plugin has no valid `current` link; skipped");
                continue;
            };
            let versions: Vec<InstalledVersion> = p
                .versions
                .iter()
                .map(|v| {
                    let rec = p.records.iter().find(|r| &r.version == v);
                    InstalledVersion {
                        version: v.clone(),
                        dir: self.installed.version_dir(&p.id, v),
                        // A version without a record is treated as local (fail closed: a local
                        // package never counts as catalog-verified).
                        source: rec.map(|r| r.source).unwrap_or(PackageSource::File),
                        sha256: rec.map(|r| r.sha256.clone()).unwrap_or_default(),
                    }
                })
                .collect();
            let Some(cur) = versions.iter().find(|v| v.version == current).cloned() else { continue };
            out.push(InstalledPlugin { id: p.id, current: cur, versions });
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    async fn remove_version(&self, id: &PluginId, version: &Version) -> Result<(), StoreError> {
        let (installed, id, version) = (self.installed.clone(), id.clone(), version.clone());
        blocking(move || installed.remove_version(&id, &version).map_err(map)).await
    }

    async fn remove_plugin(&self, id: &PluginId) -> Result<(), StoreError> {
        let (installed, id) = (self.installed.clone(), id.clone());
        blocking(move || installed.remove_plugin(&id).map_err(map)).await
    }
}
