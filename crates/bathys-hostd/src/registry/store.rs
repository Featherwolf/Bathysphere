// SPDX-License-Identifier: GPL-2.0-or-later
//! The `StoreBackend` contract between hostd and bathys-store (§9.2).
//!
//! hostd never touches TUF metadata, `.bpk` archives or the version directories itself: the
//! registry (M4) does every install, update, rollback, uninstall and revocation through this
//! trait. bathys-store implements it for production; [`super::fake_store::FakeStore`]
//! implements it for tests. **This file is a cross-crate contract**: a change needs the
//! bathys-store engineer and the integrator.
//!
//! What the backend guarantees (fail closed, §1):
//! - Everything it returns as a [`StagedPackage`] passed `Package::open` (§3.1 extraction rules)
//!   and `Manifest` validation (§3.2), including `check_package_paths`; a catalog package also
//!   matched its TUF target custom metadata (§9.2: id, version, api, permissions, network hosts,
//!   layers, robustness) and its TUF length and hashes.
//! - [`StoreBackend::install`] extracts into `data/plugins/<id>/<version>/` and makes it
//!   read-only (0555/0444), and records the version's [`PackageSource`] and package SHA-256
//!   next to it, so [`StoreBackend::installed`] can report them after a restart.
//! - Nothing it does follows a symlink planted in `data/plugins/`.
//!
//! What stays in hostd: consent, grants, the enabled set, plugin data (`data/plugin-data/`),
//! media cache cleanup, rollout decisions (with the seed from `rollout.installSeed`) and the
//! revocation policy (disable or uninstall, user notice).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use semver::Version;

use bathys_proto::store::{Catalog, Revocations, TargetCustom};

use crate::types::{ErrorCode, IntoRpc, Manifest, PackageSource, PluginId, RpcError};

/// Why a store operation failed. Maps onto §5.2 codes with [`IntoRpc`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// No catalog is configured, or the operation needs one (`ENOTSUP`).
    #[error("no catalog: {0}")]
    NoCatalog(String),
    /// DNS, connect, TLS or HTTP failure fetching metadata or a package (`ENET`).
    #[error("network: {0}")]
    Network(String),
    /// TUF verification, signature, length, hash or target-metadata mismatch: refused (`EPERM`).
    #[error("verification failed: {0}")]
    Verification(String),
    /// The package breaks §3.1 or its manifest breaks §3.2 (`EINVAL`).
    #[error("invalid package: {0}")]
    InvalidPackage(String),
    /// The manifest's `api` range does not include the host API (`EINVAL`, "incompatible").
    #[error("incompatible: {0}")]
    Incompatible(String),
    /// No such plugin, version or file (`ENOENT`).
    #[error("not found: {0}")]
    NotFound(String),
    /// The version is already installed, or another operation on the plugin is running (`EBUSY`).
    #[error("busy: {0}")]
    Busy(String),
    /// Local I/O failure (`EINTERNAL`).
    #[error("store I/O: {0}")]
    Io(String),
}

impl IntoRpc for StoreError {
    fn into_rpc(self) -> RpcError {
        let code = match &self {
            StoreError::NoCatalog(_) => ErrorCode::Enotsup,
            StoreError::Network(_) => ErrorCode::Enet,
            StoreError::Verification(_) => ErrorCode::Eperm,
            StoreError::InvalidPackage(_) | StoreError::Incompatible(_) => ErrorCode::Einval,
            StoreError::NotFound(_) => ErrorCode::Enoent,
            StoreError::Busy(_) => ErrorCode::Ebusy,
            StoreError::Io(_) => ErrorCode::Einternal,
        };
        RpcError::new(code, self.to_string())
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::NotFound {
            StoreError::NotFound(e.to_string())
        } else {
            StoreError::Io(e.to_string())
        }
    }
}

/// A Hw1 provider revocation (`revocations.json` `providers`, §9.1, §4 "Revocation"); proto
/// owns the type (strict parse, `ProviderName` rule).
pub use bathys_proto::store::ProviderRevocation;

/// The last verified catalog state (§9.1).
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogSnapshot {
    /// `targets/index/catalog.json`.
    pub catalog: Catalog,
    /// `targets/index/revocations.json`: `revoked` plugin versions and refused Hw1 `providers`.
    pub revocations: Revocations,
    /// Custom metadata of every package target (rollout percentages live here, §9.2).
    pub targets: Vec<TargetCustom>,
    /// When the metadata was last verified, Unix ms (`store.catalog` `fetchedAt`).
    pub fetched_at_ms: u64,
}

impl CatalogSnapshot {
    /// The target metadata of `id`@`version`.
    pub fn target(&self, id: &PluginId, version: &Version) -> Option<&TargetCustom> {
        self.targets.iter().find(|t| &t.id == id && &t.version == version)
    }
}

/// An opaque backend handle for staged package bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StageId(pub u64);

/// A verified package, not yet installed. Dropping it without [`StoreBackend::install`] or
/// [`StoreBackend::discard`] leaks only a staging file, which the backend cleans at its next
/// start.
#[derive(Debug, Clone, PartialEq)]
pub struct StagedPackage {
    /// Backend handle.
    pub stage: StageId,
    /// The validated manifest.
    pub manifest: Arc<Manifest>,
    /// Catalog or local file.
    pub source: PackageSource,
    /// SHA-256 of the `.bpk`, lowercase hex (shown in the consent prompt for local packages).
    pub sha256: String,
    /// Size of the `.bpk` in bytes.
    pub size: u64,
}

/// One installed version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledVersion {
    /// Version.
    pub version: Version,
    /// `data/plugins/<id>/<version>/` (read-only).
    pub dir: PathBuf,
    /// Where it came from.
    pub source: PackageSource,
    /// SHA-256 of the `.bpk` it was extracted from.
    pub sha256: String,
}

/// One installed plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPlugin {
    /// Plugin id.
    pub id: PluginId,
    /// The version `data/plugins/<id>/current` points at.
    pub current: InstalledVersion,
    /// Every installed version, oldest first (the current one included).
    pub versions: Vec<InstalledVersion>,
}

impl InstalledPlugin {
    /// The newest installed version older than the current one (the rollback target, §4).
    pub fn previous(&self) -> Option<&InstalledVersion> {
        self.versions.iter().filter(|v| v.version < self.current.version).max_by(|a, b| a.version.cmp(&b.version))
    }
}

/// The store, as hostd uses it. All methods may block on I/O; they are `async` so a real
/// backend can run downloads and extraction off the runtime threads.
#[async_trait]
pub trait StoreBackend: Send + Sync + fmt::Debug {
    /// §9.2 `refresh()`: verify TUF metadata against the pinned root (`$prefix/share/bathysphere/
    /// root.json`, then `state/tuf/`), cache it in `state/tuf/`, and read `catalog.json` and
    /// `revocations.json`. `catalog_url` is the `catalogUrl` setting.
    ///
    /// Errors: `NoCatalog` (no URL), `Network`, `Verification` (any TUF failure: the cached
    /// state is kept and nothing newer is trusted).
    async fn refresh(&self, catalog_url: &str) -> Result<CatalogSnapshot, StoreError>;

    /// Tell the backend the current `catalogUrl` (`None`: none) and `rollout.installSeed`
    /// (64 hex), before the first [`StoreBackend::cached`] and whenever the URL may have changed,
    /// so a backend that keeps a catalog client can load its cache from an earlier run and
    /// filter offers with the same seed as hostd. Added by M4 (additive, with a default that
    /// does nothing); cheap when nothing changed.
    fn configure(&self, _catalog_url: Option<&str>, _install_seed: &str) {}

    /// The last verified snapshot, without network access (`None` before the first refresh and
    /// when no verified metadata is cached).
    fn cached(&self) -> Option<CatalogSnapshot>;

    /// §9.2 `download(id, version)`: fetch the `.bpk` verified by TUF length and hashes, then
    /// `Package::open`, manifest validation and the target-metadata match.
    ///
    /// Errors: `NotFound` (not in the catalog), `Network`, `Verification`, `InvalidPackage`,
    /// `Incompatible`.
    async fn download(&self, catalog_url: &str, id: &PluginId, version: &Version) -> Result<StagedPackage, StoreError>;

    /// Open a local `.bpk` (developer mode, `install.start {source: "file"}`, §4, §9.4): the same
    /// checks as [`StoreBackend::download`] except TUF. `path` is absolute.
    ///
    /// Errors: `NotFound`, `InvalidPackage`, `Incompatible`, `Io`.
    async fn open_file(&self, path: &Path) -> Result<StagedPackage, StoreError>;

    /// Drop a staged package that will not be installed (consent declined or expired).
    async fn discard(&self, staged: &StagedPackage);

    /// Read one file of a staged package, for the consent prompt's icon (§8.2
    /// `ConsentRequest.plugin.icon`): `path` is a package path (§3.2 syntax, checked by the
    /// caller), read without following symlinks, at most `max` bytes (`InvalidPackage` when
    /// larger). Added by M4 (additive, with a default): a backend that cannot read staged files
    /// answers `NotFound` and the prompt draws its placeholder icon.
    async fn staged_file(&self, _staged: &StagedPackage, path: &str, _max: u64) -> Result<Vec<u8>, StoreError> {
        Err(StoreError::NotFound(format!("`{path}` cannot be read from a staged package by this backend")))
    }

    /// Extract a staged package into `data/plugins/<id>/<version>/`, read-only, and record its
    /// source and SHA-256. Does **not** move `current` (the registry does that with
    /// [`StoreBackend::set_current`] once grants are written).
    ///
    /// Errors: `Busy` (that version is already installed), `InvalidPackage`, `Io`.
    async fn install(&self, staged: &StagedPackage) -> Result<InstalledVersion, StoreError>;

    /// Point `data/plugins/<id>/current` at `version` atomically (symlink swap).
    ///
    /// Errors: `NotFound` (version not installed), `Io`.
    async fn set_current(&self, id: &PluginId, version: &Version) -> Result<(), StoreError>;

    /// Every installed plugin. A plugin directory without a valid `current` link is left out and
    /// logged (it cannot run).
    async fn installed(&self) -> Result<Vec<InstalledPlugin>, StoreError>;

    /// Remove one installed version (never the current one: `Busy`).
    async fn remove_version(&self, id: &PluginId, version: &Version) -> Result<(), StoreError>;

    /// Remove `data/plugins/<id>/` entirely (uninstall). Plugin data is hostd's to delete.
    async fn remove_plugin(&self, id: &PluginId) -> Result<(), StoreError>;
}

/// The installed set keyed by id (helper for the registry).
pub fn by_id(list: Vec<InstalledPlugin>) -> BTreeMap<PluginId, InstalledPlugin> {
    list.into_iter().map(|p| (p.id.clone(), p)).collect()
}

/// The production backend until bathys-store is linked in (the integrator replaces it with the
/// real crate): nothing is installed and every operation is refused with `NoCatalog`, so hostd
/// starts, runs no plugins, and says why (fail closed).
#[derive(Debug, Default, Clone, Copy)]
pub struct UnlinkedStore;

const UNLINKED: &str = "bathys-store is not linked into this build";

#[async_trait]
impl StoreBackend for UnlinkedStore {
    async fn refresh(&self, _catalog_url: &str) -> Result<CatalogSnapshot, StoreError> {
        Err(StoreError::NoCatalog(UNLINKED.into()))
    }
    fn cached(&self) -> Option<CatalogSnapshot> {
        None
    }
    async fn download(
        &self,
        _catalog_url: &str,
        _id: &PluginId,
        _version: &Version,
    ) -> Result<StagedPackage, StoreError> {
        Err(StoreError::NoCatalog(UNLINKED.into()))
    }
    async fn open_file(&self, _path: &Path) -> Result<StagedPackage, StoreError> {
        Err(StoreError::NoCatalog(UNLINKED.into()))
    }
    async fn discard(&self, _staged: &StagedPackage) {}
    async fn install(&self, _staged: &StagedPackage) -> Result<InstalledVersion, StoreError> {
        Err(StoreError::NoCatalog(UNLINKED.into()))
    }
    async fn set_current(&self, _id: &PluginId, _version: &Version) -> Result<(), StoreError> {
        Err(StoreError::NoCatalog(UNLINKED.into()))
    }
    async fn installed(&self) -> Result<Vec<InstalledPlugin>, StoreError> {
        Ok(Vec::new())
    }
    async fn remove_version(&self, _id: &PluginId, _version: &Version) -> Result<(), StoreError> {
        Err(StoreError::NoCatalog(UNLINKED.into()))
    }
    async fn remove_plugin(&self, _id: &PluginId) -> Result<(), StoreError> {
        Err(StoreError::NoCatalog(UNLINKED.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(current: &str, versions: &[&str]) -> InstalledPlugin {
        let v = |s: &str| InstalledVersion {
            version: Version::parse(s).unwrap(),
            dir: PathBuf::from(format!("/p/{s}")),
            source: PackageSource::Catalog,
            sha256: String::new(),
        };
        InstalledPlugin {
            id: PluginId::new("io.example.rollback.target").unwrap(),
            current: v(current),
            versions: versions.iter().map(|s| v(s)).collect(),
        }
    }

    /// STORE-ROLLBACK-TARGET (D-ROLLBACK-TARGET, §4): the rollback target is the newest installed
    /// version older than the current one, not the version that was current before (an undo).
    #[test]
    fn the_rollback_target_is_the_newest_older_version() {
        let p = installed("2.0.0", &["1.0.0", "1.5.0", "2.0.0", "2.1.0"]);
        assert_eq!(p.previous().unwrap().version, Version::new(1, 5, 0), "newer versions are never a target");
        // After rolling back from 2.1.0 to 2.0.0, rolling back again goes to 1.5.0, not to 2.1.0.
        let p = installed("2.0.0", &["1.5.0", "2.0.0", "2.1.0"]);
        assert_eq!(p.previous().unwrap().version, Version::new(1, 5, 0));
        // Pre-releases order by semver precedence.
        let p = installed("1.0.0", &["1.0.0-rc.1", "1.0.0-beta.2", "1.0.0"]);
        assert_eq!(p.previous().unwrap().version, Version::parse("1.0.0-rc.1").unwrap());
        assert!(installed("1.0.0", &["1.0.0", "1.2.0"]).previous().is_none(), "nothing older");
    }
}
