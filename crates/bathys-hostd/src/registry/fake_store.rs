// SPDX-License-Identifier: GPL-2.0-or-later
//! An in-process [`StoreBackend`] for tests and the integration harness.
//!
//! It lays out `data/plugins/` exactly like the real store (`<id>/<version>/` read-only,
//! `<id>/current` → `<version>`), so the registry and supervisor run against real files. Where
//! the real store reads a `.bpk`, the fake reads an **unpacked package directory** (the files a
//! `.bpk` would contain, `manifest.json` at its root): [`StoreBackend::open_file`] accepts such
//! a directory, and [`FakeStore::add_catalog_package`] registers one as a catalog package. The
//! same §3.1/§3.2 checks apply: regular files and directories only (a symlink anywhere refuses
//! the package), at most 2,000 entries and 50 MiB, a valid manifest whose package paths exist.
//! The SHA-256 it reports is over the sorted (path, contents) list, not over a tarball.
//!
//! Each version's source and SHA-256 are kept in `data/plugins/<id>/.fake-<version>.json`, so a
//! host restarted on the same `BATHYS_HOME` sees the same installed set. The leading dot keeps
//! the record from ever being a version directory's name (a pre-release such as
//! `1.0.0-a.fake.json` is a valid version).

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use bathys_proto::paths::Paths;

use super::store::{
    CatalogSnapshot, InstalledPlugin, InstalledVersion, StageId, StagedPackage, StoreBackend, StoreError,
};
use crate::types::{Manifest, PackageSource, PluginId};
use crate::util::{fs as ufs, random};

/// §3.1: at most 2,000 entries.
const MAX_ENTRIES: usize = 2000;
/// §3.1: at most 50 MiB uncompressed.
const MAX_BYTES: u64 = 50 * 1024 * 1024;
/// §3.2: a manifest is at most 256 KiB.
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;

#[derive(Debug, Default)]
struct Inner {
    next_stage: u64,
    staged: BTreeMap<StageId, PathBuf>,
    snapshot: Option<CatalogSnapshot>,
    catalog_packages: BTreeMap<(PluginId, Version), PathBuf>,
    refresh_error: Option<StoreError>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Sidecar {
    source: PackageSource,
    sha256: String,
}

/// The fake store. Clones share state.
#[derive(Debug, Clone)]
pub struct FakeStore {
    paths: Paths,
    inner: Arc<Mutex<Inner>>,
}

impl FakeStore {
    /// A fake over `paths.plugins_dir()`.
    pub fn new(paths: Paths) -> FakeStore {
        FakeStore { paths, inner: Arc::default() }
    }

    /// What [`StoreBackend::refresh`] and [`StoreBackend::cached`] return from now on.
    pub fn set_catalog(&self, snapshot: CatalogSnapshot) {
        self.lock().snapshot = Some(snapshot);
    }

    /// Make the next refreshes fail with `err` (`None` to succeed again).
    pub fn fail_refresh(&self, err: Option<StoreError>) {
        self.lock().refresh_error = err;
    }

    /// Register an unpacked package directory as the catalog package `id`@`version` of its
    /// manifest, for [`StoreBackend::download`]. Validates it like [`StoreBackend::open_file`].
    pub fn add_catalog_package(&self, dir: &Path) -> Result<Arc<Manifest>, StoreError> {
        let (manifest, _) = check_package_dir(dir)?;
        self.lock().catalog_packages.insert((manifest.id.clone(), manifest.version.clone()), dir.to_owned());
        Ok(manifest)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn stage(&self, dir: &Path, source: PackageSource) -> Result<StagedPackage, StoreError> {
        let (manifest, (sha256, size)) = check_package_dir(dir)?;
        let mut inner = self.lock();
        inner.next_stage += 1;
        let stage = StageId(inner.next_stage);
        inner.staged.insert(stage, dir.to_owned());
        Ok(StagedPackage { stage, manifest, source, sha256, size })
    }

    fn sidecar_path(&self, id: &PluginId, version: &Version) -> PathBuf {
        self.paths.plugin_dir(id).join(format!(".fake-{version}.json"))
    }
}

/// Validate an unpacked package directory: entries, sizes, no symlinks, manifest, package paths.
/// Returns the manifest and (SHA-256 over sorted (path, contents), total bytes).
fn check_package_dir(dir: &Path) -> Result<(Arc<Manifest>, (String, u64)), StoreError> {
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(StoreError::InvalidPackage(format!("{} is not a package directory", dir.display())));
    }
    let mut files = BTreeMap::new();
    walk(dir, "", &mut files, &mut 0)?;
    let total: u64 = files.values().map(|v: &Vec<u8>| v.len() as u64).sum();
    let manifest_bytes =
        files.get("manifest.json").ok_or_else(|| StoreError::InvalidPackage("no manifest.json".into()))?;
    if manifest_bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(StoreError::InvalidPackage("manifest.json is larger than 256 KiB".into()));
    }
    let text = std::str::from_utf8(manifest_bytes)
        .map_err(|_| StoreError::InvalidPackage("manifest.json is not UTF-8".into()))?;
    let manifest = Manifest::parse(text).map_err(|e| {
        let msg = e.to_string();
        if msg.contains("incompatible") {
            StoreError::Incompatible(msg)
        } else {
            StoreError::InvalidPackage(msg)
        }
    })?;
    manifest.check_package_paths(|p| files.contains_key(p)).map_err(|e| StoreError::InvalidPackage(e.to_string()))?;
    let mut h = Sha256::new();
    for (path, bytes) in &files {
        h.update((path.len() as u64).to_le_bytes());
        h.update(path.as_bytes());
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    }
    Ok((Arc::new(manifest), (hex::encode(h.finalize()), total)))
}

fn walk(dir: &Path, rel: &str, files: &mut BTreeMap<String, Vec<u8>>, entries: &mut usize) -> Result<(), StoreError> {
    let mut names: Vec<_> = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    names.sort_by_key(|e| e.file_name());
    for e in names {
        *entries += 1;
        if *entries > MAX_ENTRIES {
            return Err(StoreError::InvalidPackage("more than 2,000 entries".into()));
        }
        let name = e.file_name().into_string().map_err(|_| StoreError::InvalidPackage("non-UTF-8 file name".into()))?;
        if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
            return Err(StoreError::InvalidPackage(format!("file name `{name}` is outside [A-Za-z0-9._-]")));
        }
        let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        let ft = e.file_type()?;
        if ft.is_dir() {
            walk(&e.path(), &path, files, entries)?;
        } else if ft.is_file() {
            let bytes = fs::read(e.path())?;
            let total: u64 = files.values().map(|v| v.len() as u64).sum::<u64>() + bytes.len() as u64;
            if total > MAX_BYTES {
                return Err(StoreError::InvalidPackage("more than 50 MiB".into()));
            }
            files.insert(path, bytes);
        } else {
            return Err(StoreError::InvalidPackage(format!("`{path}` is not a regular file or directory")));
        }
    }
    Ok(())
}

/// Copy `from` to `to` (regular files and directories only), then make `to` read-only.
fn copy_read_only(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let dest = to.join(e.file_name());
        let ft = e.file_type()?;
        if ft.is_dir() {
            copy_read_only(&e.path(), &dest)?;
        } else if ft.is_file() {
            fs::copy(e.path(), &dest)?;
            fs::set_permissions(&dest, fs::Permissions::from_mode(0o444))?;
        } else {
            return Err(std::io::Error::other("symlink or special file in package"));
        }
    }
    fs::set_permissions(to, fs::Permissions::from_mode(0o555))
}

/// Make a read-only tree writable again so it can be removed (never follows symlinks).
pub fn make_writable(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        for e in fs::read_dir(path)? {
            make_writable(&e?.path())?;
        }
    } else if meta.is_file() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o644))?;
    }
    Ok(())
}

#[async_trait]
impl StoreBackend for FakeStore {
    async fn refresh(&self, catalog_url: &str) -> Result<CatalogSnapshot, StoreError> {
        if catalog_url.is_empty() {
            return Err(StoreError::NoCatalog("no catalogUrl configured".into()));
        }
        let inner = self.lock();
        if let Some(e) = &inner.refresh_error {
            return Err(e.clone());
        }
        inner.snapshot.clone().ok_or_else(|| StoreError::Network("fake catalog has no snapshot".into()))
    }

    fn cached(&self) -> Option<CatalogSnapshot> {
        self.lock().snapshot.clone()
    }

    async fn download(
        &self,
        _catalog_url: &str,
        id: &PluginId,
        version: &Version,
    ) -> Result<StagedPackage, StoreError> {
        let dir = self
            .lock()
            .catalog_packages
            .get(&(id.clone(), version.clone()))
            .cloned()
            .ok_or_else(|| StoreError::NotFound(format!("{id}@{version} is not in the catalog")))?;
        self.stage(&dir, PackageSource::Catalog)
    }

    async fn open_file(&self, path: &Path) -> Result<StagedPackage, StoreError> {
        self.stage(path, PackageSource::File)
    }

    async fn discard(&self, staged: &StagedPackage) {
        self.lock().staged.remove(&staged.stage);
    }

    async fn staged_file(&self, staged: &StagedPackage, path: &str, max: u64) -> Result<Vec<u8>, StoreError> {
        if !bathys_proto::rules::is_package_path(path) {
            return Err(StoreError::InvalidPackage(format!("`{path}` is not a package path")));
        }
        let dir = self
            .lock()
            .staged
            .get(&staged.stage)
            .cloned()
            .ok_or_else(|| StoreError::NotFound("staged package is gone".into()))?;
        // Walk the segments without following a symlink anywhere (the package checks refused
        // them at staging, but the directory may have changed since).
        let mut p = dir;
        for seg in path.split('/') {
            p.push(seg);
            let meta = fs::symlink_metadata(&p)?;
            if meta.file_type().is_symlink() {
                return Err(StoreError::InvalidPackage(format!("`{path}` goes through a symlink")));
            }
        }
        let meta = fs::symlink_metadata(&p)?;
        if !meta.is_file() {
            return Err(StoreError::InvalidPackage(format!("`{path}` is not a regular file")));
        }
        ufs::read_limited(&p, max).map_err(|e| match e.kind() {
            std::io::ErrorKind::InvalidData => {
                StoreError::InvalidPackage(format!("`{path}` is larger than {max} bytes"))
            }
            _ => StoreError::from(e),
        })
    }

    async fn install(&self, staged: &StagedPackage) -> Result<InstalledVersion, StoreError> {
        let src = self
            .lock()
            .staged
            .remove(&staged.stage)
            .ok_or_else(|| StoreError::NotFound("staged package is gone".into()))?;
        // Re-check: the staged directory may have changed since it was opened.
        let (manifest, (sha256, _)) = check_package_dir(&src)?;
        if sha256 != staged.sha256 {
            return Err(StoreError::Verification("package changed after it was opened".into()));
        }
        let id = &manifest.id;
        let version = &manifest.version;
        let dest = self.paths.plugin_version_dir(id, version);
        if fs::symlink_metadata(&dest).is_ok() {
            return Err(StoreError::Busy(format!("{id}@{version} is already installed")));
        }
        let plugin_dir = self.paths.plugin_dir(id);
        fs::create_dir_all(&plugin_dir)?;
        let tmp = plugin_dir.join(format!(".staging-{}", random::try_hex(8)?));
        if let Err(e) = copy_read_only(&src, &tmp).and_then(|()| fs::rename(&tmp, &dest)) {
            let _ = make_writable(&tmp).and_then(|()| fs::remove_dir_all(&tmp));
            return Err(e.into());
        }
        let side = serde_json::to_vec(&Sidecar { source: staged.source, sha256: sha256.clone() })
            .map_err(|e| StoreError::Io(e.to_string()))?;
        ufs::write_atomic(&self.sidecar_path(id, version), &side, 0o644)?;
        Ok(InstalledVersion { version: version.clone(), dir: dest, source: staged.source, sha256 })
    }

    async fn set_current(&self, id: &PluginId, version: &Version) -> Result<(), StoreError> {
        let dir = self.paths.plugin_version_dir(id, version);
        if !fs::symlink_metadata(&dir).map(|m| m.is_dir()).unwrap_or(false) {
            return Err(StoreError::NotFound(format!("{id}@{version} is not installed")));
        }
        let link = self.paths.plugin_current_link(id);
        let tmp = self.paths.plugin_dir(id).join(format!(".current-{}", random::try_hex(8)?));
        std::os::unix::fs::symlink(version.to_string(), &tmp)?;
        fs::rename(&tmp, &link).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })?;
        Ok(())
    }

    async fn installed(&self) -> Result<Vec<InstalledPlugin>, StoreError> {
        let root = self.paths.plugins_dir();
        let entries = match fs::read_dir(&root) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for e in entries {
            let e = e?;
            let Some(name) = e.file_name().to_str().map(str::to_owned) else { continue };
            let Ok(id) = PluginId::new(name) else { continue };
            if !e.file_type()?.is_dir() {
                continue;
            }
            let mut versions = Vec::new();
            for v in fs::read_dir(e.path())? {
                let v = v?;
                if !v.file_type()?.is_dir() {
                    continue;
                }
                let Some(Ok(version)) = v.file_name().to_str().map(Version::parse) else { continue };
                let side: Option<Sidecar> =
                    fs::read(self.sidecar_path(&id, &version)).ok().and_then(|b| serde_json::from_slice(&b).ok());
                let (source, sha256) =
                    side.map(|s| (s.source, s.sha256)).unwrap_or((PackageSource::File, String::new()));
                versions.push(InstalledVersion { dir: v.path(), version, source, sha256 });
            }
            versions.sort_by(|a, b| a.version.cmp(&b.version));
            let current = fs::read_link(self.paths.plugin_current_link(&id))
                .ok()
                .and_then(|t| t.to_str().and_then(|s| Version::parse(s).ok()))
                .and_then(|cv| versions.iter().find(|v| v.version == cv).cloned());
            match current {
                Some(current) => out.push(InstalledPlugin { id, current, versions }),
                None => tracing::warn!(plugin = %id, "installed plugin has no valid `current` link; skipped"),
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    async fn remove_version(&self, id: &PluginId, version: &Version) -> Result<(), StoreError> {
        let current = fs::read_link(self.paths.plugin_current_link(id)).ok();
        if current.as_deref().and_then(Path::to_str) == Some(version.to_string().as_str()) {
            return Err(StoreError::Busy(format!("{id}@{version} is the current version")));
        }
        let dir = self.paths.plugin_version_dir(id, version);
        make_writable(&dir)?;
        fs::remove_dir_all(&dir)?;
        let _ = fs::remove_file(self.sidecar_path(id, version));
        Ok(())
    }

    async fn remove_plugin(&self, id: &PluginId) -> Result<(), StoreError> {
        let dir = self.paths.plugin_dir(id);
        if fs::symlink_metadata(&dir).is_err() {
            return Err(StoreError::NotFound(format!("{id} is not installed")));
        }
        make_writable(&dir)?;
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(dir: &Path, id: &str, version: &str) -> PathBuf {
        let p = dir.join(format!("{id}-{version}"));
        fs::create_dir_all(&p).unwrap();
        fs::write(
            p.join("manifest.json"),
            format!(r#"{{"manifestVersion":1,"id":"{id}","name":"Fake","version":"{version}","description":"d","api":"^1.1"}}"#),
        )
        .unwrap();
        fs::write(p.join("main.js"), "export {}").unwrap();
        p
    }

    #[tokio::test]
    async fn install_set_current_list_and_remove() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        let store = FakeStore::new(paths.clone());
        let src = package(d.path(), "io.example.fake.one", "1.0.0");
        let staged = store.open_file(&src).await.unwrap();
        assert_eq!(staged.source, PackageSource::File);
        let v = store.install(&staged).await.unwrap();
        assert_eq!(fs::metadata(v.dir.join("main.js")).unwrap().permissions().mode() & 0o777, 0o444);
        assert!(store.installed().await.unwrap().is_empty(), "no current link yet");
        let id = staged.manifest.id.clone();
        store.set_current(&id, &staged.manifest.version).await.unwrap();
        let list = store.installed().await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].current.sha256, staged.sha256);
        let staged2 = store.open_file(&package(d.path(), "io.example.fake.one", "1.1.0")).await.unwrap();
        store.install(&staged2).await.unwrap();
        store.set_current(&id, &staged2.manifest.version).await.unwrap();
        let list = store.installed().await.unwrap();
        assert_eq!(list[0].previous().unwrap().version, Version::new(1, 0, 0));
        assert!(matches!(store.remove_version(&id, &Version::new(1, 1, 0)).await, Err(StoreError::Busy(_))));
        store.remove_version(&id, &Version::new(1, 0, 0)).await.unwrap();
        store.remove_plugin(&id).await.unwrap();
        assert!(store.installed().await.unwrap().is_empty());
    }

    /// STORE-PLUGIN-DIR-LAYOUT: a version's record can never take a version directory's name
    /// (`1.0.0-a`'s record used to be `1.0.0-a.fake.json`, itself a valid version).
    #[tokio::test]
    async fn version_records_never_collide_with_version_directories() {
        let d = tempfile::tempdir().unwrap();
        let store = FakeStore::new(Paths::under(d.path()));
        let id = PluginId::new("io.example.fake.clash").unwrap();
        let mut sha = BTreeMap::new();
        for v in ["1.0.0-a", "1.0.0-a.fake.json"] {
            let staged = store.open_file(&package(d.path(), id.as_str(), v)).await.unwrap();
            store.install(&staged).await.unwrap_or_else(|e| panic!("{v}: {e:?}"));
            sha.insert(staged.manifest.version.clone(), staged.sha256.clone());
            store.set_current(&id, &staged.manifest.version).await.unwrap();
        }
        let list = store.installed().await.unwrap();
        assert_eq!(list[0].versions.len(), 2);
        for v in &list[0].versions {
            assert!(v.dir.is_dir(), "{}", v.version);
            assert_eq!(Some(&v.sha256), sha.get(&v.version), "{}", v.version);
        }
        assert!(store.paths.plugin_dir(&id).join(".fake-1.0.0-a.json").is_file());
    }

    #[tokio::test]
    async fn refuses_symlinks_and_bad_manifests() {
        let d = tempfile::tempdir().unwrap();
        let store = FakeStore::new(Paths::under(d.path()));
        let src = package(d.path(), "io.example.fake.two", "1.0.0");
        std::os::unix::fs::symlink("/etc/passwd", src.join("assets")).unwrap();
        assert!(matches!(store.open_file(&src).await, Err(StoreError::InvalidPackage(_))));
        let bad = d.path().join("bad");
        fs::create_dir(&bad).unwrap();
        fs::write(bad.join("manifest.json"), "{}").unwrap();
        assert!(matches!(store.open_file(&bad).await, Err(StoreError::InvalidPackage(_))));
        let missing_main = d.path().join("nomain");
        fs::create_dir(&missing_main).unwrap();
        fs::write(
            missing_main.join("manifest.json"),
            r#"{"manifestVersion":1,"id":"io.example.fake.three","name":"F","version":"1.0.0","description":"d","api":"^1.1"}"#,
        )
        .unwrap();
        assert!(matches!(store.open_file(&missing_main).await, Err(StoreError::InvalidPackage(_))));
    }
}
