// SPDX-License-Identifier: GPL-2.0-or-later
//! What the client keeps in `state/tuf/` besides tough's datastore:
//!
//! * `bathys-trusted.json`: the highest metadata versions this device has accepted (root,
//!   timestamp, snapshot and every role the snapshot lists) and the digests of the cached index
//!   files. Written atomically after every successful refresh. tough keeps its own copies of the
//!   last timestamp and snapshot for rollback checks, but skips the check when such a file is
//!   missing or unreadable (and writes them non-atomically); this record is checked on every
//!   refresh as well, so a damaged datastore cannot reopen a rollback.
//! * `bathys-cache/`: the last verified `catalog.json`, `revocations.json` and package target
//!   list, so revocations apply at start and the store can be browsed while offline.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bathys_proto::store::TargetCustom;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Result, StoreError};
use crate::fsutil;

/// File name of the trusted-versions record.
pub const TRUSTED_FILE: &str = "bathys-trusted.json";
/// Directory of cached index files.
pub const CACHE_DIR: &str = "bathys-cache";
/// Schema of the record.
pub const TRUSTED_SCHEMA: &str = "bathysphere.tuf-trusted/1";

/// A package target as the client indexed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageTarget {
    /// Target name (`packages/<id>/<id>-<version>.bpk`).
    pub name: String,
    /// Signed length.
    pub length: u64,
    /// Signed SHA-256 (lowercase hex).
    pub sha256: String,
    /// Validated custom metadata.
    pub custom: TargetCustom,
}

/// Versions of accepted metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Versions {
    /// root.json.
    pub root: u64,
    /// timestamp.json.
    pub timestamp: u64,
    /// snapshot.json.
    pub snapshot: u64,
    /// Every file the snapshot lists (`targets.json`, `plugins.json`, …) and its version.
    pub roles: BTreeMap<String, u64>,
}

impl Versions {
    /// The first version in `new` lower than in `self`, as a message.
    pub fn first_rollback(&self, new: &Versions) -> Option<String> {
        let pairs = [
            ("root.json", self.root, new.root),
            ("timestamp.json", self.timestamp, new.timestamp),
            ("snapshot.json", self.snapshot, new.snapshot),
        ];
        for (name, old, n) in pairs {
            if n < old {
                return Some(format!("{name} version {n} is older than version {old}"));
            }
        }
        for (name, old) in &self.roles {
            match new.roles.get(name) {
                Some(n) if n < old => {
                    return Some(format!("{name} version {n} is older than version {old}"))
                }
                None => return Some(format!("{name} is no longer listed in the snapshot")),
                _ => {}
            }
        }
        None
    }
}

/// `bathys-trusted.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedRecord {
    /// [`TRUSTED_SCHEMA`].
    pub schema: String,
    /// Highest versions accepted.
    pub versions: Versions,
    /// When the last refresh succeeded (RFC 3339).
    pub refreshed_at: String,
    /// Earliest expiry of the metadata of that refresh (RFC 3339).
    pub expires: String,
    /// sha256 of each cache file.
    pub cache: BTreeMap<String, String>,
    /// Key ids of the timestamp role when the versions were recorded (sorted hex).
    #[serde(default)]
    pub timestamp_keys: Vec<String>,
    /// Key ids of the snapshot role (sorted hex).
    #[serde(default)]
    pub snapshot_keys: Vec<String>,
}

impl TrustedRecord {
    /// The version floor to check new metadata against. TUF 5.3.11: when the timestamp or
    /// snapshot keys were rotated (recovery from a compromise), the trusted timestamp and
    /// snapshot are dropped so their versions may restart; the same applies here to their
    /// floors and to the role versions the old snapshot listed. The root floor always holds.
    pub fn floor(&self, timestamp_keys: &[String], snapshot_keys: &[String]) -> Versions {
        let rotated = (!self.timestamp_keys.is_empty() && self.timestamp_keys != timestamp_keys)
            || (!self.snapshot_keys.is_empty() && self.snapshot_keys != snapshot_keys);
        if rotated {
            Versions {
                root: self.versions.root,
                ..Versions::default()
            }
        } else {
            self.versions.clone()
        }
    }
}

/// The cached index files.
#[derive(Debug, Clone)]
pub struct Cached {
    /// `catalog.json` bytes.
    pub catalog: Vec<u8>,
    /// `revocations.json` bytes.
    pub revocations: Vec<u8>,
    /// Package targets.
    pub packages: Vec<PackageTarget>,
}

fn sha(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

/// `state/tuf/` helper.
#[derive(Debug, Clone)]
pub struct StateDir {
    dir: PathBuf,
}

impl StateDir {
    /// `dir` is `state/tuf/`.
    pub fn new(dir: &Path) -> StateDir {
        StateDir {
            dir: dir.to_path_buf(),
        }
    }

    /// The directory.
    pub fn path(&self) -> &Path {
        &self.dir
    }

    /// Create `state/tuf/` (0700) and the cache directory.
    pub fn ensure(&self) -> Result<()> {
        fsutil::ensure_dir(&self.dir, 0o700)
            .map_err(|e| StoreError::io(format!("create {}", self.dir.display()), e))?;
        let c = self.dir.join(CACHE_DIR);
        fsutil::ensure_dir(&c, 0o700)
            .map_err(|e| StoreError::io(format!("create {}", c.display()), e))
    }

    /// The record, or the default (all zero) when there is none. A record that exists but cannot
    /// be read is an error: losing the version floor would reopen rollbacks.
    pub fn record(&self) -> Result<TrustedRecord> {
        let p = self.dir.join(TRUSTED_FILE);
        match std::fs::read(&p) {
            Ok(b) => {
                let r: TrustedRecord = serde_json::from_slice(&b).map_err(|e| {
                    StoreError::Metadata(format!(
                        "{} is unreadable ({e}); remove it only if you trust the catalog",
                        p.display()
                    ))
                })?;
                if r.schema != TRUSTED_SCHEMA {
                    return Err(StoreError::Metadata(format!(
                        "{} has an unknown schema",
                        p.display()
                    )));
                }
                Ok(r)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(TrustedRecord {
                schema: TRUSTED_SCHEMA.into(),
                ..TrustedRecord::default()
            }),
            Err(e) => Err(StoreError::io(format!("read {}", p.display()), e)),
        }
    }

    /// Persist a successful refresh: cache files first, then the record that names their digests.
    pub fn save(
        &self,
        versions: &Versions,
        keys: (&[String], &[String]),
        refreshed_at: &str,
        expires: &str,
        cached: &Cached,
    ) -> Result<()> {
        self.ensure()?;
        let packages = serde_json::to_vec(&cached.packages)
            .map_err(|e| StoreError::Metadata(e.to_string()))?;
        let mut digests = BTreeMap::new();
        for (name, bytes) in [
            ("catalog.json", &cached.catalog),
            ("revocations.json", &cached.revocations),
            ("packages.json", &packages),
        ] {
            let p = self.dir.join(CACHE_DIR).join(name);
            fsutil::atomic_write(&p, bytes, 0o600)
                .map_err(|e| StoreError::io(format!("write {}", p.display()), e))?;
            digests.insert(name.to_owned(), sha(bytes));
        }
        let record = TrustedRecord {
            schema: TRUSTED_SCHEMA.into(),
            versions: versions.clone(),
            refreshed_at: refreshed_at.to_owned(),
            expires: expires.to_owned(),
            cache: digests,
            timestamp_keys: keys.0.to_vec(),
            snapshot_keys: keys.1.to_vec(),
        };
        let bytes =
            serde_json::to_vec_pretty(&record).map_err(|e| StoreError::Metadata(e.to_string()))?;
        let p = self.dir.join(TRUSTED_FILE);
        fsutil::atomic_write(&p, &bytes, 0o600)
            .map_err(|e| StoreError::io(format!("write {}", p.display()), e))
    }

    /// The cached index files, if present and matching the record's digests.
    pub fn cached(&self, record: &TrustedRecord) -> Option<Cached> {
        let read = |name: &str| -> Option<Vec<u8>> {
            let b = std::fs::read(self.dir.join(CACHE_DIR).join(name)).ok()?;
            (record.cache.get(name) == Some(&sha(&b))).then_some(b)
        };
        let catalog = read("catalog.json")?;
        let revocations = read("revocations.json")?;
        let packages = serde_json::from_slice(&read("packages.json")?).ok()?;
        Some(Cached {
            catalog,
            revocations,
            packages,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_detection() {
        let old = Versions {
            root: 1,
            timestamp: 5,
            snapshot: 4,
            roles: [("targets.json".into(), 3), ("plugins.json".into(), 2)]
                .into_iter()
                .collect(),
        };
        let mut new = old.clone();
        assert_eq!(old.first_rollback(&new), None);
        new.timestamp = 6;
        new.roles.insert("plugins.json".into(), 3);
        assert_eq!(old.first_rollback(&new), None);
        let mut bad = new.clone();
        bad.snapshot = 3;
        assert!(old.first_rollback(&bad).unwrap().contains("snapshot.json"));
        let mut gone = new.clone();
        gone.roles.remove("plugins.json");
        assert!(old
            .first_rollback(&gone)
            .unwrap()
            .contains("no longer listed"));
        let mut role = new;
        role.roles.insert("targets.json".into(), 2);
        assert!(old.first_rollback(&role).unwrap().contains("targets.json"));
    }

    #[test]
    fn key_rotation_resets_timestamp_and_snapshot_floors() {
        let r = TrustedRecord {
            schema: TRUSTED_SCHEMA.into(),
            versions: Versions {
                root: 2,
                timestamp: 50,
                snapshot: 40,
                roles: [("targets.json".into(), 9)].into_iter().collect(),
            },
            timestamp_keys: vec!["t1".into()],
            snapshot_keys: vec!["s1".into()],
            ..TrustedRecord::default()
        };
        assert_eq!(r.floor(&["t1".into()], &["s1".into()]), r.versions);
        let rotated = r.floor(&["t2".into()], &["s1".into()]);
        assert_eq!(
            rotated,
            Versions {
                root: 2,
                ..Versions::default()
            }
        );
        assert!(rotated
            .first_rollback(&Versions {
                root: 2,
                timestamp: 1,
                snapshot: 1,
                roles: BTreeMap::new()
            })
            .is_none());
        assert_eq!(r.floor(&["t1".into()], &["s2".into()]).timestamp, 0);
        // A record from before key ids were kept: nothing to compare, the floor holds.
        let old = TrustedRecord {
            timestamp_keys: vec![],
            snapshot_keys: vec![],
            ..r.clone()
        };
        assert_eq!(old.floor(&["x".into()], &["y".into()]), r.versions);
    }

    #[test]
    fn record_and_cache_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let s = StateDir::new(&d.path().join("tuf"));
        let r0 = s.record().unwrap();
        assert_eq!(r0.versions, Versions::default());
        let v = Versions {
            root: 1,
            timestamp: 2,
            snapshot: 2,
            roles: BTreeMap::new(),
        };
        let c = Cached {
            catalog: b"{}".to_vec(),
            revocations: b"{\"revoked\":[]}".to_vec(),
            packages: vec![],
        };
        s.save(
            &v,
            (&["aa".into()], &["bb".into()]),
            "2026-01-01T00:00:00Z",
            "2026-01-02T00:00:00Z",
            &c,
        )
        .unwrap();
        let r = s.record().unwrap();
        assert_eq!(r.versions, v);
        assert!(s.cached(&r).is_some());
        std::fs::write(
            d.path().join("tuf").join(CACHE_DIR).join("catalog.json"),
            b"tampered",
        )
        .unwrap();
        assert!(s.cached(&r).is_none(), "digest mismatch ignores the cache");
        std::fs::write(d.path().join("tuf").join(TRUSTED_FILE), b"garbage").unwrap();
        assert!(
            s.record().is_err(),
            "an unreadable record is an error, not a reset"
        );
    }
}
