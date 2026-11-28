// SPDX-License-Identifier: GPL-2.0-or-later
//! The on-disk store of installed plugins (§2, §4).
//!
//! ```text
//! data/plugins/<id>/<version>/   extracted package, read-only (0555/0444)
//! data/plugins/<id>/current  ->  <version>     the active version (relative symlink)
//! data/plugins/<id>/previous ->  <version>     the version rollback returns to
//! data/plugins/<id>/.version-<version>.json    where it came from and the .bpk's SHA-256
//! data/plugin-data/<id>/                       the plugin's storage, secrets and files
//! ```
//!
//! [`InstalledStore::install`] keeps at most two versions: `current` and `previous`. hostd's
//! registry may instead drive the steps itself: [`InstalledStore::add_version`] (extract only),
//! [`InstalledStore::set_current`] once grants are written, [`InstalledStore::remove_version`]
//! and [`InstalledStore::remove_plugin`]. Which plugins are enabled, and what was granted, is
//! hostd's (`state.json`); this module only manages files. Nothing here follows a symlink
//! planted in `data/plugins/` (links are read, never traversed, and must name a version
//! directory next to them).
//!
//! Every operation holds an exclusive `flock` on `data/plugins/.lock` and is ordered so that a
//! crash at any point leaves a consistent store, which [`InstalledStore::recover`] (run by
//! [`InstalledStore::open`]) tidies:
//!
//! * install: extract into `<id>/.tmp-*`, sync, make read-only, write the version record, rename
//!   to `<version>` (or swap it with an existing `<version>` using `RENAME_EXCHANGE`), point
//!   `previous` at the old current, then `current` at the new version, then remove versions
//!   neither link names. The rename is the commit point: a version directory only ever appears
//!   complete. A crash before `current` moves leaves the old version active and the new one
//!   installed but not current (recovery keeps it; the next install removes it).
//! * rollback: `current` and `previous` are exchanged in one `RENAME_EXCHANGE`.
//! * uninstall: `<id>/` is renamed to `.trash-*` (it disappears at once), then deleted; with
//!   `purge` the same happens to `plugin-data/<id>/`. The media cache is always deleted (§2).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use bathys_proto::api::PackageSource;
use bathys_proto::manifest::{Manifest, PluginId};
use bathys_proto::paths::{Paths, PACKAGE_DIR_MODE};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::error::{Result, StoreError};
use crate::fsutil::{self, DirLock, TEMP_PREFIX};
use crate::package::{extract, Package};

/// Name of the active-version symlink.
pub const CURRENT: &str = "current";
/// Name of the rollback-target symlink.
pub const PREVIOUS: &str = "previous";
/// Lock file in `data/plugins/`.
pub const LOCK_FILE: &str = ".lock";
/// Prefix of directories being deleted.
pub const TRASH_PREFIX: &str = ".trash-";
/// Prefix of a version directory moved aside while it is replaced (no `RENAME_EXCHANGE`).
pub const REPLACED_PREFIX: &str = ".replaced-";

/// Schema of a version record.
pub const RECORD_SCHEMA: &str = "bathysphere.installed-version/1";

/// Prefix of version record files (a leading `.` keeps them apart from every semver directory
/// name, `1.0.0-x.json` included).
pub const RECORD_PREFIX: &str = ".version-";

/// `data/plugins/<id>/.version-<version>.json`: where an installed version came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VersionRecord {
    /// [`RECORD_SCHEMA`].
    pub schema: String,
    /// Version.
    pub version: Version,
    /// Catalog or local file.
    pub source: PackageSource,
    /// SHA-256 of the `.bpk` it was extracted from (lowercase hex).
    pub sha256: String,
}

fn record_name(v: &Version) -> String {
    format!("{RECORD_PREFIX}{v}.json")
}

/// One installed plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPlugin {
    /// Plugin id.
    pub id: PluginId,
    /// The active version (`None` if `current` is missing or broken).
    pub current: Option<Version>,
    /// The rollback target.
    pub previous: Option<Version>,
    /// Every version directory present, ascending.
    pub versions: Vec<Version>,
    /// The record of each version that has one (same order).
    pub records: Vec<VersionRecord>,
}

/// Result of an install or rollback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledVersion {
    /// Plugin id.
    pub id: PluginId,
    /// The now active version.
    pub version: Version,
    /// Its directory.
    pub dir: PathBuf,
    /// The version rollback would return to.
    pub previous: Option<Version>,
}

/// What [`InstalledStore::recover`] cleaned up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recovery {
    /// Leftover temporary and trash entries, and records without a version, removed.
    pub removed_temp: Vec<PathBuf>,
    /// Complete version directories neither `current` nor `previous` names (kept: hostd's
    /// registry may hold several versions, and removes them with `remove_version`).
    pub unreferenced: Vec<PathBuf>,
    /// Version directories moved back after an interrupted replacement.
    pub restored: Vec<PathBuf>,
    /// Plugins whose `current` link is missing or points nowhere (left as they are).
    pub broken: Vec<String>,
}

impl Recovery {
    /// Did recovery change anything?
    pub fn is_clean(&self) -> bool {
        self.removed_temp.is_empty() && self.restored.is_empty()
    }
}

/// The installed-plugin store under a [`Paths`] layout.
#[derive(Debug, Clone)]
pub struct InstalledStore {
    plugins: PathBuf,
    plugin_data: PathBuf,
    media_cache: PathBuf,
}

fn ctx(what: impl Into<String>) -> impl FnOnce(io::Error) -> StoreError {
    let what = what.into();
    move |e| StoreError::io(what, e)
}

fn link_version(link: &Path) -> Option<Version> {
    let target = fs::read_link(link).ok()?;
    let name = target.to_str()?;
    if name.contains('/') {
        return None;
    }
    let v = Version::from_str(name).ok()?;
    // The link must point at an existing real directory of that exact name.
    let dir = link.parent()?.join(name);
    fs::symlink_metadata(&dir)
        .ok()
        .filter(|m| m.is_dir())
        .map(|_| v)
}

fn version_dirs(plugin_dir: &Path) -> io::Result<Vec<Version>> {
    let mut out = Vec::new();
    for ent in fs::read_dir(plugin_dir)? {
        let ent = ent?;
        let Ok(name) = ent.file_name().into_string() else {
            continue;
        };
        if let Ok(v) = Version::from_str(&name) {
            if v.to_string() == name && ent.file_type()?.is_dir() {
                out.push(v);
            }
        }
    }
    out.sort();
    Ok(out)
}

impl InstalledStore {
    /// The store for `paths` (nothing is touched).
    pub fn new(paths: &Paths) -> InstalledStore {
        InstalledStore {
            plugins: paths.plugins_dir(),
            plugin_data: paths.plugin_data_root(),
            media_cache: paths.cache_dir.join("media"),
        }
    }

    /// Create the directories if needed and run [`InstalledStore::recover`].
    pub fn open(paths: &Paths) -> Result<(InstalledStore, Recovery)> {
        let s = InstalledStore::new(paths);
        fsutil::ensure_dir(&s.plugins, PACKAGE_DIR_MODE)
            .map_err(ctx(format!("create {}", s.plugins.display())))?;
        let r = s.recover()?;
        Ok((s, r))
    }

    /// `data/plugins/`.
    pub fn plugins_dir(&self) -> &Path {
        &self.plugins
    }

    /// `data/plugins/<id>/`.
    pub fn plugin_dir(&self, id: &PluginId) -> PathBuf {
        self.plugins.join(id.as_str())
    }

    /// `data/plugins/<id>/<version>/`.
    pub fn version_dir(&self, id: &PluginId, v: &Version) -> PathBuf {
        self.plugin_dir(id).join(v.to_string())
    }

    /// `data/plugin-data/<id>/`.
    pub fn data_dir(&self, id: &PluginId) -> PathBuf {
        self.plugin_data.join(id.as_str())
    }

    fn lock(&self) -> Result<DirLock> {
        fsutil::ensure_dir(&self.plugins, PACKAGE_DIR_MODE)
            .map_err(ctx(format!("create {}", self.plugins.display())))?;
        DirLock::exclusive(&self.plugins.join(LOCK_FILE)).map_err(ctx("lock the plugin store"))
    }

    /// Install a checked package and make it the current version. The version that was current
    /// becomes `previous`; any other version is removed. Installing the version that is already
    /// present replaces its files (a local package over a catalog one, or a repair).
    pub fn install(&self, pkg: &Package, source: PackageSource) -> Result<InstalledVersion> {
        let _g = self.lock()?;
        let m = pkg.manifest();
        let id = &m.id;
        let version = m.version.clone();
        let vname = version.to_string();
        let pdir = self.plugin_dir(id);
        fsutil::ensure_dir(&pdir, PACKAGE_DIR_MODE)
            .map_err(ctx(format!("create {}", pdir.display())))?;
        let vdir = pdir.join(&vname);

        let tmp = extract::extract_to_temp(pkg.archive(), &pdir)
            .map_err(ctx(format!("extract {id} {vname}")))?;
        if let Err(e) = self.write_record(&pdir, pkg, source) {
            let _ = fsutil::remove_tree(&tmp);
            return Err(e);
        }
        let placed = (|| -> io::Result<()> {
            if fs::symlink_metadata(&vdir).is_err() {
                return fs::rename(&tmp, &vdir);
            }
            match fsutil::exchange(&tmp, &vdir) {
                Ok(()) => fsutil::remove_tree(&tmp),
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                    // Move the old tree aside under a name recovery can restore from.
                    let aside = fsutil::fresh_name(&pdir, &format!("{REPLACED_PREFIX}{vname}."))?;
                    fs::rename(&vdir, &aside)?;
                    fs::rename(&tmp, &vdir)?;
                    fsutil::fsync_dir(&pdir)?;
                    fsutil::remove_tree(&aside)
                }
                Err(e) => Err(e),
            }
        })();
        if let Err(e) = placed {
            let _ = fsutil::remove_tree(&tmp);
            return Err(StoreError::io(format!("place {id} {vname}"), e));
        }
        fsutil::fsync_dir(&pdir).map_err(ctx(format!("sync {}", pdir.display())))?;

        let old_current = link_version(&pdir.join(CURRENT));
        let mut previous = link_version(&pdir.join(PREVIOUS));
        if let Some(c) = old_current.as_ref().filter(|c| **c != version) {
            fsutil::replace_symlink(&pdir.join(PREVIOUS), Path::new(&c.to_string()))
                .map_err(ctx("update previous link"))?;
            previous = Some(c.clone());
        }
        fsutil::replace_symlink(&pdir.join(CURRENT), Path::new(&vname))
            .map_err(ctx("update current link"))?;
        if previous.as_ref() == Some(&version) {
            // Reinstalling what `previous` named: nothing to roll back to any more.
            let _ = fs::remove_file(pdir.join(PREVIOUS));
            previous = None;
        }
        self.prune(&pdir, &version, previous.as_ref())?;
        Ok(InstalledVersion {
            id: id.clone(),
            version,
            dir: vdir,
            previous,
        })
    }

    fn write_record(&self, pdir: &Path, pkg: &Package, source: PackageSource) -> Result<()> {
        let v = &pkg.manifest().version;
        let rec = VersionRecord {
            schema: RECORD_SCHEMA.into(),
            version: v.clone(),
            source,
            sha256: pkg.sha256().to_owned(),
        };
        let bytes = serde_json::to_vec_pretty(&rec)
            .map_err(|e| StoreError::io("encode version record", io::Error::other(e)))?;
        let p = pdir.join(record_name(v));
        fsutil::atomic_write(&p, &bytes, 0o644).map_err(ctx(format!("write {}", p.display())))
    }

    fn read_record(pdir: &Path, v: &Version) -> Option<VersionRecord> {
        let b = fs::read(pdir.join(record_name(v))).ok()?;
        serde_json::from_slice::<VersionRecord>(&b)
            .ok()
            .filter(|r| r.schema == RECORD_SCHEMA && &r.version == v)
    }

    /// Remove version directories other than `keep` and `previous` (and their records).
    fn prune(
        &self,
        pdir: &Path,
        keep: &Version,
        previous: Option<&Version>,
    ) -> Result<Vec<PathBuf>> {
        let mut removed = Vec::new();
        for v in version_dirs(pdir).map_err(ctx(format!("list {}", pdir.display())))? {
            if &v != keep && Some(&v) != previous {
                let d = pdir.join(v.to_string());
                self.delete_dir(pdir, &d)?;
                let _ = fs::remove_file(pdir.join(record_name(&v)));
                removed.push(d);
            }
        }
        Ok(removed)
    }

    /// Extract a checked package into `data/plugins/<id>/<version>/` (read-only) and record its
    /// source and SHA-256, without moving `current` (hostd's registry does that with
    /// [`InstalledStore::set_current`] once grants are written). [`StoreError::Busy`] if that
    /// version is already installed.
    pub fn add_version(&self, pkg: &Package, source: PackageSource) -> Result<VersionRecord> {
        let _g = self.lock()?;
        let m = pkg.manifest();
        let pdir = self.plugin_dir(&m.id);
        fsutil::ensure_dir(&pdir, PACKAGE_DIR_MODE)
            .map_err(ctx(format!("create {}", pdir.display())))?;
        let vdir = pdir.join(m.version.to_string());
        if fs::symlink_metadata(&vdir).is_ok() {
            return Err(StoreError::Busy(format!(
                "{} {} is already installed",
                m.id, m.version
            )));
        }
        let tmp = extract::extract_to_temp(pkg.archive(), &pdir)
            .map_err(ctx(format!("extract {} {}", m.id, m.version)))?;
        let placed = self.write_record(&pdir, pkg, source).and_then(|()| {
            fs::rename(&tmp, &vdir).map_err(ctx(format!("place {}", vdir.display())))
        });
        if let Err(e) = placed {
            let _ = fsutil::remove_tree(&tmp);
            let _ = fs::remove_file(pdir.join(record_name(&m.version)));
            return Err(e);
        }
        fsutil::fsync_dir(&pdir).map_err(ctx("sync"))?;
        Ok(
            Self::read_record(&pdir, &m.version).unwrap_or(VersionRecord {
                schema: RECORD_SCHEMA.into(),
                version: m.version.clone(),
                source,
                sha256: pkg.sha256().into(),
            }),
        )
    }

    /// Point `current` at an installed version (atomic symlink swap); the version that was
    /// current becomes `previous`.
    pub fn set_current(&self, id: &PluginId, version: &Version) -> Result<()> {
        let _g = self.lock()?;
        let pdir = self.plugin_dir(id);
        let vname = version.to_string();
        match fs::symlink_metadata(pdir.join(&vname)) {
            Ok(m) if m.is_dir() => {}
            _ => {
                return Err(StoreError::NotFound(format!(
                    "{id} {version} is not installed"
                )))
            }
        }
        if let Some(c) = link_version(&pdir.join(CURRENT)).filter(|c| c != version) {
            fsutil::replace_symlink(&pdir.join(PREVIOUS), Path::new(&c.to_string()))
                .map_err(ctx("update previous link"))?;
        }
        fsutil::replace_symlink(&pdir.join(CURRENT), Path::new(&vname))
            .map_err(ctx("update current link"))?;
        if link_version(&pdir.join(PREVIOUS)).as_ref() == Some(version) {
            let _ = fs::remove_file(pdir.join(PREVIOUS));
        }
        Ok(())
    }

    /// Remove one installed version (and its record). Never the current one
    /// ([`StoreError::Busy`]).
    pub fn remove_version(&self, id: &PluginId, version: &Version) -> Result<()> {
        let _g = self.lock()?;
        let pdir = self.plugin_dir(id);
        if link_version(&pdir.join(CURRENT)).as_ref() == Some(version) {
            return Err(StoreError::Busy(format!(
                "{id} {version} is the current version"
            )));
        }
        let d = pdir.join(version.to_string());
        if fs::symlink_metadata(&d).is_err() {
            return Err(StoreError::NotFound(format!(
                "{id} {version} is not installed"
            )));
        }
        if link_version(&pdir.join(PREVIOUS)).as_ref() == Some(version) {
            let _ = fs::remove_file(pdir.join(PREVIOUS));
        }
        self.delete_dir(&pdir, &d)?;
        let _ = fs::remove_file(pdir.join(record_name(version)));
        Ok(())
    }

    /// Remove `data/plugins/<id>/` entirely, leaving plugin data and the media cache to the
    /// caller (hostd's uninstall). [`InstalledStore::uninstall`] does all three.
    pub fn remove_plugin(&self, id: &PluginId) -> Result<()> {
        let _g = self.lock()?;
        let pdir = self.plugin_dir(id);
        if fs::symlink_metadata(&pdir).is_err() {
            return Err(StoreError::NotInstalled(id.to_string()));
        }
        self.delete_dir(&self.plugins, &pdir)
    }

    /// Rename aside, then delete (so a half-deleted tree never looks like a version).
    fn delete_dir(&self, parent: &Path, d: &Path) -> Result<()> {
        let trash = fsutil::fresh_name(parent, TRASH_PREFIX).map_err(ctx("pick a trash name"))?;
        fs::rename(d, &trash).map_err(ctx(format!("move {} aside", d.display())))?;
        fsutil::fsync_dir(parent).map_err(ctx("sync"))?;
        fsutil::remove_tree(&trash).map_err(ctx(format!("delete {}", trash.display())))
    }

    /// Make `previous` current and the current version `previous` (§4 rollback). Whether the
    /// rollback is allowed (revocation, consent) is hostd's decision.
    pub fn rollback(&self, id: &PluginId) -> Result<InstalledVersion> {
        let _g = self.lock()?;
        let pdir = self.plugin_dir(id);
        if fs::symlink_metadata(&pdir).is_err() {
            return Err(StoreError::NotInstalled(id.to_string()));
        }
        let cur = link_version(&pdir.join(CURRENT))
            .ok_or_else(|| StoreError::NotInstalled(id.to_string()))?;
        let prev = link_version(&pdir.join(PREVIOUS))
            .filter(|p| *p != cur)
            .ok_or_else(|| StoreError::NoPrevious(id.to_string()))?;
        match fsutil::exchange(&pdir.join(CURRENT), &pdir.join(PREVIOUS)) {
            Ok(()) => fsutil::fsync_dir(&pdir).map_err(ctx("sync"))?,
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                // Not atomic: current first. Recovery keeps the other version if previous ends
                // up equal to current.
                fsutil::replace_symlink(&pdir.join(CURRENT), Path::new(&prev.to_string()))
                    .map_err(ctx("update current link"))?;
                fsutil::replace_symlink(&pdir.join(PREVIOUS), Path::new(&cur.to_string()))
                    .map_err(ctx("update previous link"))?;
            }
            Err(e) => return Err(StoreError::io("swap current and previous", e)),
        }
        Ok(InstalledVersion {
            id: id.clone(),
            dir: pdir.join(prev.to_string()),
            version: prev,
            previous: Some(cur),
        })
    }

    /// Remove the plugin's files; with `purge` also its data (`plugin-data/<id>/`). Its media
    /// cache is always removed (§2).
    pub fn uninstall(&self, id: &PluginId, purge: bool) -> Result<()> {
        let _g = self.lock()?;
        let pdir = self.plugin_dir(id);
        if fs::symlink_metadata(&pdir).is_err() {
            return Err(StoreError::NotInstalled(id.to_string()));
        }
        self.delete_dir(&self.plugins, &pdir)?;
        fsutil::remove_tree(&self.media_cache.join(id.as_str()))
            .map_err(ctx("delete the media cache"))?;
        if purge {
            self.purge_data_locked(id)?;
        }
        Ok(())
    }

    /// Delete `plugin-data/<id>/` (purge, or a catalog ↔ local swap without "Keep this plugin's
    /// data", §4).
    pub fn purge_data(&self, id: &PluginId) -> Result<()> {
        let _g = self.lock()?;
        self.purge_data_locked(id)
    }

    fn purge_data_locked(&self, id: &PluginId) -> Result<()> {
        let d = self.data_dir(id);
        if fs::symlink_metadata(&d).is_err() {
            return Ok(());
        }
        self.delete_dir(&self.plugin_data, &d)
    }

    /// One plugin's state, `None` when not installed.
    pub fn get(&self, id: &PluginId) -> Result<Option<InstalledPlugin>> {
        let pdir = self.plugin_dir(id);
        match fs::symlink_metadata(&pdir) {
            Ok(m) if m.is_dir() => {}
            _ => return Ok(None),
        }
        let versions = version_dirs(&pdir).map_err(ctx(format!("list {}", pdir.display())))?;
        let records = versions
            .iter()
            .filter_map(|v| Self::read_record(&pdir, v))
            .collect();
        Ok(Some(InstalledPlugin {
            id: id.clone(),
            current: link_version(&pdir.join(CURRENT)),
            previous: link_version(&pdir.join(PREVIOUS)),
            versions,
            records,
        }))
    }

    /// Every installed plugin, by id.
    pub fn list(&self) -> Result<Vec<InstalledPlugin>> {
        let mut out = Vec::new();
        let rd = match fs::read_dir(&self.plugins) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(StoreError::io("list plugins", e)),
        };
        for ent in rd {
            let ent = ent.map_err(ctx("list plugins"))?;
            let Ok(name) = ent.file_name().into_string() else {
                continue;
            };
            let Ok(id) = PluginId::new(name) else {
                continue;
            };
            if let Some(p) = self.get(&id)? {
                out.push(p);
            }
        }
        out.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        Ok(out)
    }

    /// The manifest of an installed version (re-validated).
    pub fn manifest(&self, id: &PluginId, v: &Version) -> Result<Manifest> {
        let p = self.version_dir(id, v).join("manifest.json");
        let text = fs::read_to_string(&p).map_err(ctx(format!("read {}", p.display())))?;
        Manifest::parse(&text)
            .map_err(|e| StoreError::Package(crate::package::PackageError::Manifest(e)))
    }

    /// Tidy up after a crash: remove temporary and trash entries and orphaned records, restore a
    /// version directory that was moved aside mid-replacement, and repair `previous` after an
    /// interrupted non-atomic rollback. Version directories are never removed here.
    pub fn recover(&self) -> Result<Recovery> {
        let _g = self.lock()?;
        let mut r = Recovery::default();
        for root in [&self.plugins, &self.plugin_data] {
            let Ok(rd) = fs::read_dir(root) else { continue };
            for ent in rd.flatten() {
                let name = ent.file_name().to_string_lossy().into_owned();
                if name.starts_with(TRASH_PREFIX) || name.starts_with(TEMP_PREFIX) {
                    let p = ent.path();
                    fsutil::remove_tree(&p).map_err(ctx(format!("delete {}", p.display())))?;
                    r.removed_temp.push(p);
                }
            }
        }
        let Ok(rd) = fs::read_dir(&self.plugins) else {
            return Ok(r);
        };
        let mut ids: Vec<PluginId> = rd
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|n| PluginId::new(n).ok())
            .collect();
        ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        for id in ids {
            let pdir = self.plugin_dir(&id);
            let entries: Vec<String> = fs::read_dir(&pdir)
                .map_err(ctx(format!("list {}", pdir.display())))?
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            for name in &entries {
                let p = pdir.join(name);
                if let Some(rest) = name.strip_prefix(REPLACED_PREFIX) {
                    let vname = rest.rsplit_once('.').map(|(v, _)| v).unwrap_or(rest);
                    let target = pdir.join(vname);
                    if Version::from_str(vname).is_ok() && fs::symlink_metadata(&target).is_err() {
                        fs::rename(&p, &target)
                            .map_err(ctx(format!("restore {}", target.display())))?;
                        r.restored.push(target);
                    } else {
                        fsutil::remove_tree(&p).map_err(ctx(format!("delete {}", p.display())))?;
                        r.removed_temp.push(p);
                    }
                } else if name.starts_with(TEMP_PREFIX) || name.starts_with(TRASH_PREFIX) {
                    fsutil::remove_tree(&p).map_err(ctx(format!("delete {}", p.display())))?;
                    r.removed_temp.push(p);
                }
            }
            // A record whose version directory is gone (crash before the rename).
            for name in &entries {
                if let Some(v) = name
                    .strip_prefix(RECORD_PREFIX)
                    .and_then(|n| n.strip_suffix(".json"))
                    .and_then(|v| Version::from_str(v).ok())
                {
                    if fs::symlink_metadata(pdir.join(v.to_string())).is_err() {
                        let p = pdir.join(name);
                        let _ = fs::remove_file(&p);
                        r.removed_temp.push(p);
                    }
                }
            }
            let current = link_version(&pdir.join(CURRENT));
            let mut previous = link_version(&pdir.join(PREVIOUS));
            let versions = version_dirs(&pdir).map_err(ctx(format!("list {}", pdir.display())))?;
            let Some(cur) = current else {
                if versions.is_empty() {
                    // An empty plugin directory (crash during the first install): remove it.
                    let _ = self.delete_dir(&self.plugins, &pdir);
                } else {
                    r.broken.push(id.to_string());
                }
                continue;
            };
            if fs::symlink_metadata(pdir.join(PREVIOUS)).is_ok() && previous.is_none() {
                let _ = fs::remove_file(pdir.join(PREVIOUS));
            }
            if previous.as_ref() == Some(&cur) {
                // Interrupted non-atomic rollback: the other version is the rollback target.
                previous = versions.iter().rev().find(|v| **v != cur).cloned();
                match &previous {
                    Some(p) => {
                        fsutil::replace_symlink(&pdir.join(PREVIOUS), Path::new(&p.to_string()))
                            .map_err(ctx("repair previous link"))?
                    }
                    None => {
                        let _ = fs::remove_file(pdir.join(PREVIOUS));
                    }
                }
            }
            r.unreferenced.extend(
                versions
                    .iter()
                    .filter(|v| **v != cur && Some(*v) != previous.as_ref())
                    .map(|v| pdir.join(v.to_string())),
            );
        }
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn pkg(version: &str, main: &str) -> Package {
        let manifest = format!(
            r#"{{"manifestVersion":1,"id":"io.github.test.hello","name":"Hello","version":"{version}","description":"Says hello.","api":"^1.1"}}"#
        );
        let files: BTreeMap<String, Vec<u8>> = [
            ("manifest.json".to_owned(), manifest.into_bytes()),
            ("main.js".to_owned(), main.as_bytes().to_vec()),
            ("assets/a.txt".to_owned(), b"a".to_vec()),
        ]
        .into_iter()
        .collect();
        Package::open(&crate::package::write::pack(&files).unwrap()).unwrap()
    }

    fn id() -> PluginId {
        PluginId::new("io.github.test.hello").unwrap()
    }

    impl InstalledStore {
        fn install_test(&self, p: &Package) -> Result<InstalledVersion> {
            self.install(p, PackageSource::Catalog)
        }
    }

    #[test]
    fn registry_driven_steps_and_records() {
        let (_d, s) = setup();
        let a = pkg("1.0.0", "1;");
        let r = s.add_version(&a, PackageSource::File).unwrap();
        assert_eq!(
            (r.source, r.sha256.as_str()),
            (PackageSource::File, a.sha256())
        );
        assert!(matches!(
            s.add_version(&a, PackageSource::File),
            Err(StoreError::Busy(_))
        ));
        let p = s.get(&id()).unwrap().unwrap();
        assert_eq!(p.current, None, "add_version does not move current");
        s.set_current(&id(), &Version::new(1, 0, 0)).unwrap();
        s.add_version(&pkg("1.1.0", "2;"), PackageSource::Catalog)
            .unwrap();
        s.set_current(&id(), &Version::new(1, 1, 0)).unwrap();
        let p = s.get(&id()).unwrap().unwrap();
        assert_eq!(p.current, Some(Version::new(1, 1, 0)));
        assert_eq!(p.previous, Some(Version::new(1, 0, 0)));
        assert_eq!(
            p.records.iter().map(|r| r.source).collect::<Vec<_>>(),
            vec![PackageSource::File, PackageSource::Catalog]
        );
        assert!(
            matches!(
                s.remove_version(&id(), &Version::new(1, 1, 0)),
                Err(StoreError::Busy(_))
            ),
            "never the current one"
        );
        assert!(matches!(
            s.set_current(&id(), &Version::new(9, 0, 0)),
            Err(StoreError::NotFound(_))
        ));
        s.remove_version(&id(), &Version::new(1, 0, 0)).unwrap();
        let p = s.get(&id()).unwrap().unwrap();
        assert_eq!(p.versions, vec![Version::new(1, 1, 0)]);
        assert_eq!(p.previous, None);
        assert!(!s.plugin_dir(&id()).join(".version-1.0.0.json").exists());
        // A pre-release whose name ends in `.json` does not collide with any record.
        s.add_version(&pkg("1.0.0-x", "x;"), PackageSource::File)
            .unwrap();
        s.add_version(&pkg("1.0.0-x.json", "y;"), PackageSource::File)
            .unwrap();
        let p = s.get(&id()).unwrap().unwrap();
        assert_eq!(p.records.len(), 3);
        assert!(s.recover().unwrap().is_clean());
        assert!(s.recover().unwrap().is_clean());
        s.remove_plugin(&id()).unwrap();
        assert!(s.get(&id()).unwrap().is_none());
    }

    #[test]
    fn planted_symlinks_are_not_followed() {
        let (d, s) = setup();
        s.install_test(&pkg("1.0.0", "1;")).unwrap();
        let pdir = s.plugin_dir(&id());
        // `current` pointing outside the plugin directory is treated as broken, never followed.
        let outside = d.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::remove_file(pdir.join(CURRENT)).unwrap();
        std::os::unix::fs::symlink(&outside, pdir.join(CURRENT)).unwrap();
        assert_eq!(s.get(&id()).unwrap().unwrap().current, None);
        // A version "directory" that is a symlink is not a version.
        std::os::unix::fs::symlink(&outside, pdir.join("2.0.0")).unwrap();
        assert_eq!(
            s.get(&id()).unwrap().unwrap().versions,
            vec![Version::new(1, 0, 0)]
        );
        s.uninstall(&id(), true).unwrap();
        assert!(
            outside.exists(),
            "uninstall never deletes through a symlink"
        );
    }

    fn setup() -> (tempfile::TempDir, InstalledStore) {
        let d = tempfile::tempdir().unwrap();
        let (s, r) = InstalledStore::open(&Paths::under(d.path())).unwrap();
        assert!(r.is_clean());
        (d, s)
    }

    #[test]
    fn install_update_rollback_uninstall() {
        let (d, s) = setup();
        let a = s.install_test(&pkg("1.0.0", "1;")).unwrap();
        assert_eq!(a.previous, None);
        let link = fs::read_link(s.plugin_dir(&id()).join(CURRENT)).unwrap();
        assert_eq!(link, Path::new("1.0.0"), "relative link");
        let b = s.install_test(&pkg("1.1.0", "2;")).unwrap();
        assert_eq!(b.previous, Some(Version::new(1, 0, 0)));
        let c = s.install_test(&pkg("1.2.0", "3;")).unwrap();
        assert_eq!(c.previous, Some(Version::new(1, 1, 0)));
        let p = s.get(&id()).unwrap().unwrap();
        assert_eq!(
            p.versions,
            vec![Version::new(1, 1, 0), Version::new(1, 2, 0)],
            "only current and previous kept"
        );
        let back = s.rollback(&id()).unwrap();
        assert_eq!(back.version, Version::new(1, 1, 0));
        assert_eq!(back.previous, Some(Version::new(1, 2, 0)));
        assert_eq!(
            fs::read(s.plugin_dir(&id()).join("current/main.js")).unwrap(),
            b"2;"
        );
        // Rolling "back" again returns to 1.2.0.
        assert_eq!(s.rollback(&id()).unwrap().version, Version::new(1, 2, 0));
        // Update after rollback keeps the version that was current.
        s.rollback(&id()).unwrap();
        let e = s.install_test(&pkg("1.3.0", "4;")).unwrap();
        assert_eq!(e.previous, Some(Version::new(1, 1, 0)));
        assert_eq!(
            s.manifest(&id(), &Version::new(1, 3, 0)).unwrap().version,
            Version::new(1, 3, 0)
        );

        let data = s.data_dir(&id());
        fs::create_dir_all(data.join("files")).unwrap();
        fs::write(data.join("storage.json"), b"{}").unwrap();
        let cache = d.path().join("cache/media").join(id().as_str());
        fs::create_dir_all(&cache).unwrap();
        s.uninstall(&id(), false).unwrap();
        assert!(s.get(&id()).unwrap().is_none());
        assert!(
            data.join("storage.json").exists(),
            "data kept without purge"
        );
        assert!(!cache.exists(), "media cache always removed");
        s.install_test(&pkg("1.0.0", "1;")).unwrap();
        s.uninstall(&id(), true).unwrap();
        assert!(!data.exists(), "purged");
        assert!(matches!(
            s.uninstall(&id(), true),
            Err(StoreError::NotInstalled(_))
        ));
        assert!(s.recover().unwrap().is_clean());
    }

    #[test]
    fn reinstall_same_version_replaces_files() {
        let (_d, s) = setup();
        s.install_test(&pkg("1.0.0", "old;")).unwrap();
        s.install_test(&pkg("2.0.0", "two;")).unwrap();
        s.rollback(&id()).unwrap();
        let r = s.install_test(&pkg("1.0.0", "new;")).unwrap();
        assert_eq!(r.previous, Some(Version::new(2, 0, 0)));
        assert_eq!(
            fs::read(s.plugin_dir(&id()).join("current/main.js")).unwrap(),
            b"new;"
        );
        let mode = fs::metadata(s.version_dir(&id(), &Version::new(1, 0, 0)))
            .unwrap()
            .permissions();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(mode.mode() & 0o777, 0o555);
        assert!(s.recover().unwrap().is_clean());
    }

    #[test]
    fn no_previous() {
        let (_d, s) = setup();
        s.install_test(&pkg("1.0.0", "1;")).unwrap();
        assert!(matches!(s.rollback(&id()), Err(StoreError::NoPrevious(_))));
        assert!(matches!(
            s.rollback(&PluginId::new("io.github.x.y").unwrap()),
            Err(StoreError::NotInstalled(_))
        ));
    }

    #[test]
    fn recovery_after_simulated_crashes() {
        let (_d, s) = setup();
        s.install_test(&pkg("1.0.0", "1;")).unwrap();
        s.install_test(&pkg("1.1.0", "2;")).unwrap();
        let pdir = s.plugin_dir(&id());
        // 1. Crash after extraction, before rename: a .tmp- tree (read-only).
        let tmp = extract::extract_to_temp(pkg("1.2.0", "3;").archive(), &pdir).unwrap();
        // 2. Crash after rename, before the links moved: an unreferenced version dir.
        extract::extract_new(pkg("1.3.0", "4;").archive(), &pdir, "1.3.0").unwrap();
        // 3. Crash mid-replacement without RENAME_EXCHANGE: 1.1.0 moved aside, not yet replaced.
        fs::rename(pdir.join("1.1.0"), pdir.join(".replaced-1.1.0.abc123")).unwrap();
        // 3b. Crash after the record was written, before the rename: a record without a version.
        fs::write(pdir.join(".version-1.5.0.json"), b"{}").unwrap();
        // 4. Crash during uninstall of another plugin: a trash dir at the top.
        extract::extract_new(pkg("9.9.9", "x").archive(), s.plugins_dir(), ".trash-xyz").unwrap();
        let r = s.recover().unwrap();
        assert!(r.removed_temp.contains(&tmp));
        assert!(r.removed_temp.iter().any(|p| p.ends_with(".trash-xyz")));
        assert!(r.removed_temp.contains(&pdir.join(".version-1.5.0.json")));
        assert_eq!(
            r.unreferenced,
            vec![pdir.join("1.3.0")],
            "complete but not current: reported, kept"
        );
        assert_eq!(r.restored, vec![pdir.join("1.1.0")]);
        let p = s.get(&id()).unwrap().unwrap();
        assert_eq!(p.current, Some(Version::new(1, 1, 0)));
        assert_eq!(p.previous, Some(Version::new(1, 0, 0)));
        assert_eq!(
            p.versions,
            vec![
                Version::new(1, 0, 0),
                Version::new(1, 1, 0),
                Version::new(1, 3, 0)
            ]
        );
        assert_eq!(fs::read(pdir.join("current/main.js")).unwrap(), b"2;");
        // The next install keeps only current and previous again.
        s.install_test(&pkg("1.4.0", "5;")).unwrap();
        assert_eq!(
            s.get(&id()).unwrap().unwrap().versions,
            vec![Version::new(1, 1, 0), Version::new(1, 4, 0)]
        );
        s.rollback(&id()).unwrap();

        // 5. Interrupted non-atomic rollback: previous == current. The other version becomes
        // previous again.
        fsutil::replace_symlink(&pdir.join(PREVIOUS), Path::new("1.1.0")).unwrap();
        let r = s.recover().unwrap();
        assert!(r.unreferenced.is_empty());
        assert_eq!(
            s.get(&id()).unwrap().unwrap().previous,
            Some(Version::new(1, 4, 0))
        );
        assert!(s.recover().unwrap().is_clean());
    }

    #[test]
    fn broken_current_is_reported_not_guessed() {
        let (_d, s) = setup();
        s.install_test(&pkg("1.0.0", "1;")).unwrap();
        let pdir = s.plugin_dir(&id());
        fs::remove_file(pdir.join(CURRENT)).unwrap();
        let r = s.recover().unwrap();
        assert_eq!(r.broken, vec![id().to_string()]);
        assert_eq!(s.get(&id()).unwrap().unwrap().current, None);
    }
}
