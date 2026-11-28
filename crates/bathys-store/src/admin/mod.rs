// SPDX-License-Identifier: GPL-2.0-or-later
//! Catalog repository tooling (`bathys-catalog`, run by maintainers in CI).
//!
//! A repository directory:
//!
//! ```text
//! bathys-catalog.json        expiry policy and the `plugins` delegation's public keys (not served)
//! staged/                    a root waiting for offline signatures (key ceremony, not served)
//! metadata/                  1.root.json … N.root.json, root.json, targets.json, plugins.json,
//!                            snapshot.json, timestamp.json (served)
//! targets/index/catalog.json, targets/index/revocations.json,
//! targets/packages/<id>/<id>-<version>.bpk, targets/icons/<id>.png (served)
//! ```
//!
//! Roles (§9.1): root 3-of-5 (offline keys; software keys only for tests), `targets` and the
//! `plugins` delegation (`packages/*`, terminating) signed by the release job, `snapshot` and
//! `timestamp` online keys, timestamp expiring after 1 day. Consistent snapshots are off, so the
//! layout is exactly the §9.1 one. Every metadata file is written with sorted keys, so publishing
//! the same state twice gives the same bytes apart from versions, expiries and signatures.
//!
//! Every change goes through [`Repo::publish`]: load the published state, edit it, write the
//! target files, then re-sign whichever of `plugins`, `targets`, `snapshot` and `timestamp`
//! changed, in that order, each file replaced atomically.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};
use bathys_proto::manifest::PluginId;
use bathys_proto::store::{
    icon_target, package_target, Catalog, CatalogEntry, Review, Revocation, RevocationAction,
    Rollout, TargetCustom, CATALOG_TARGET, CATALOG_VERSION, PLUGINS_DELEGATION, REVOCATIONS_TARGET,
};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tough::schema::decoded::{Decoded, Hex};
use tough::schema::key::Key;
use tough::schema::{
    DelegatedRole, Delegations, Hashes, Metafile, PathPattern, PathSet, Role, RoleKeys, RoleType,
    Root, Signed, Snapshot, Target, Targets, Timestamp,
};
use tough::TargetName;

use crate::fsutil;
use crate::package::Package;
use crate::revocation::{ProviderRevocation, RevocationList};

pub mod keys;
pub mod review;
pub mod serve;
pub mod verify;

use keys::{
    key_id, sign_with, DetachedSignature, KeyRing, SigningRequest, SoftKey, REQUEST_SCHEMA,
};

/// Repository configuration file.
pub const CONFIG_FILE: &str = "bathys-catalog.json";
/// Its schema.
pub const CONFIG_SCHEMA: &str = "bathysphere.catalog-repo/1";
/// TUF spec version written into metadata.
pub const SPEC_VERSION: &str = "1.0.0";
/// Root keys (§9.1).
pub const ROOT_KEYS: usize = 5;
/// Root threshold (§9.1).
pub const ROOT_THRESHOLD: u64 = 3;
/// The `plugins` delegation's path pattern.
pub const PLUGINS_PATHS: &str = "packages/*";

/// Expiry policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Expiries {
    /// root.json, days.
    pub root_days: i64,
    /// targets.json, days.
    pub targets_days: i64,
    /// plugins.json, days.
    pub plugins_days: i64,
    /// snapshot.json, days.
    pub snapshot_days: i64,
    /// timestamp.json, hours (§9.1: 1 day).
    pub timestamp_hours: i64,
}

impl Default for Expiries {
    fn default() -> Self {
        Expiries {
            root_days: 365,
            targets_days: 90,
            plugins_days: 90,
            snapshot_days: 7,
            timestamp_hours: 24,
        }
    }
}

/// Public keys and threshold of the `plugins` delegation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelegationKeys {
    /// Public keys.
    pub keys: Vec<Key>,
    /// Signatures needed.
    pub threshold: u64,
}

/// `bathys-catalog.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepoConfig {
    /// [`CONFIG_SCHEMA`].
    pub schema: String,
    /// Expiry policy.
    pub expires: Expiries,
    /// The `plugins` delegation.
    pub plugins: DelegationKeys,
}

/// Times used by a publish (tests pass explicit expiries to make metadata that is already
/// expired or expires soon).
#[derive(Debug, Clone, Copy)]
pub struct PublishOptions {
    /// "Now" for expiries and dates.
    pub now: jiff::Timestamp,
    /// Override timestamp.json's expiry.
    pub timestamp_expires: Option<jiff::Timestamp>,
    /// Override snapshot.json's expiry.
    pub snapshot_expires: Option<jiff::Timestamp>,
    /// Override targets.json's and plugins.json's expiry.
    pub targets_expires: Option<jiff::Timestamp>,
}

impl Default for PublishOptions {
    fn default() -> Self {
        PublishOptions {
            now: jiff::Timestamp::now(),
            timestamp_expires: None,
            snapshot_expires: None,
            targets_expires: None,
        }
    }
}

/// Which roles a publish must re-sign even if their content did not change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bump {
    /// plugins.json.
    pub plugins: bool,
    /// targets.json.
    pub targets: bool,
    /// snapshot.json.
    pub snapshot: bool,
    /// timestamp.json.
    pub timestamp: bool,
}

impl Bump {
    /// Every role.
    pub const ALL: Bump = Bump {
        plugins: true,
        targets: true,
        snapshot: true,
        timestamp: true,
    };
}

/// What a publish changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublishReport {
    /// Role files written, with their new versions.
    pub written: Vec<(String, u64)>,
    /// Target files written.
    pub files: Vec<String>,
}

/// The editable state of a publish.
#[derive(Debug, Clone)]
pub struct Edit {
    /// `index/catalog.json`.
    pub catalog: Catalog,
    /// `index/revocations.json`.
    pub revocations: RevocationList,
    /// Targets of the `plugins` role (package targets).
    pub packages: BTreeMap<String, Target>,
    /// Other top-level targets (icons). The two index targets are regenerated from
    /// [`Edit::catalog`] and [`Edit::revocations`].
    pub top: BTreeMap<String, Target>,
    files: Vec<(String, Vec<u8>)>,
}

fn sha256(b: &[u8]) -> Vec<u8> {
    Sha256::digest(b).to_vec()
}

/// A TUF target entry for `bytes` with `custom` metadata.
pub fn target_of(bytes: &[u8], custom: HashMap<String, Value>) -> Target {
    Target {
        length: bytes.len() as u64,
        hashes: Hashes {
            sha256: Decoded::from(sha256(bytes)),
            _extra: HashMap::new(),
        },
        custom,
        _extra: HashMap::new(),
    }
}

/// [`TargetCustom`] as a TUF custom map.
pub fn custom_map(c: &TargetCustom) -> anyhow::Result<HashMap<String, Value>> {
    match serde_json::to_value(c)? {
        Value::Object(m) => Ok(m.into_iter().collect()),
        _ => bail!("custom metadata is not an object"),
    }
}

impl Edit {
    /// Add a package target (bytes written to `targets/<name>`) with its custom metadata.
    pub fn add_package(
        &mut self,
        name: &str,
        bytes: Vec<u8>,
        custom: &TargetCustom,
    ) -> anyhow::Result<()> {
        self.packages
            .insert(name.to_owned(), target_of(&bytes, custom_map(custom)?));
        self.files.push((name.to_owned(), bytes));
        Ok(())
    }

    /// Add or replace a top-level target file (icons).
    pub fn add_top_file(&mut self, name: &str, bytes: Vec<u8>) {
        self.top
            .insert(name.to_owned(), target_of(&bytes, HashMap::new()));
        self.files.push((name.to_owned(), bytes));
    }

    /// Replace a package target's custom metadata (the bytes stay).
    pub fn set_custom(&mut self, name: &str, custom: &TargetCustom) -> anyhow::Result<()> {
        let t = self
            .packages
            .get_mut(name)
            .ok_or_else(|| anyhow!("no package target {name}"))?;
        t.custom = custom_map(custom)?;
        Ok(())
    }

    /// The validated custom metadata of a package target.
    pub fn custom(&self, name: &str) -> anyhow::Result<TargetCustom> {
        let t = self
            .packages
            .get(name)
            .ok_or_else(|| anyhow!("no package target {name}"))?;
        crate::client::parse_custom(name, &t.custom).map_err(|e| anyhow!(e))
    }
}

/// Serialize with every object's keys sorted (tough's types hold `HashMap`s), pretty-printed.
pub fn sorted_json<T: Serialize>(v: &T) -> anyhow::Result<Vec<u8>> {
    fn sort(v: Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut entries: Vec<(String, Value)> = m.into_iter().collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Object(entries.into_iter().map(|(k, v)| (k, sort(v))).collect())
            }
            Value::Array(a) => Value::Array(a.into_iter().map(sort).collect()),
            other => other,
        }
    }
    let mut out = serde_json::to_vec_pretty(&sort(serde_json::to_value(v)?))?;
    out.push(b'\n');
    Ok(out)
}

fn nz(v: u64) -> NonZeroU64 {
    NonZeroU64::new(v).unwrap_or(NonZeroU64::MIN)
}

fn plus(now: jiff::Timestamp, secs: i64) -> jiff::Timestamp {
    jiff::Timestamp::from_second(now.as_second() + secs).unwrap_or(now)
}

fn read_json<T: for<'de> Deserialize<'de>>(p: &Path) -> anyhow::Result<Option<T>> {
    match std::fs::read(p) {
        Ok(b) => Ok(Some(
            serde_json::from_slice(&b).with_context(|| format!("parse {}", p.display()))?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {}", p.display())),
    }
}

fn write_file(p: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    fsutil::atomic_write(p, bytes, 0o644).with_context(|| format!("write {}", p.display()))
}

fn role_keys(root: &Root, role: RoleType) -> anyhow::Result<(Vec<Decoded<Hex>>, u64)> {
    let rk = root
        .roles
        .get(&role)
        .ok_or_else(|| anyhow!("root has no {role} role"))?;
    Ok((rk.keyids.clone(), rk.threshold.get()))
}

fn sign_role<T: Role + Clone>(
    name: &str,
    role: T,
    keyids: &[Decoded<Hex>],
    threshold: u64,
    ring: &KeyRing,
) -> anyhow::Result<Signed<T>> {
    let canonical = role
        .canonical_form()
        .map_err(|e| anyhow!("canonical form of {name}: {e}"))?;
    let signatures = sign_with(name, &canonical, keyids, threshold, ring)?;
    Ok(Signed {
        signed: role,
        signatures,
    })
}

fn metafile(version: u64, bytes: &[u8]) -> Metafile {
    Metafile {
        length: Some(bytes.len() as u64),
        hashes: Some(Hashes {
            sha256: Decoded::from(sha256(bytes)),
            _extra: HashMap::new(),
        }),
        version: nz(version),
        _extra: HashMap::new(),
    }
}

/// Build a root (consistent snapshots off; one key id list and threshold per top-level role).
pub fn build_root(
    version: u64,
    expires: jiff::Timestamp,
    root: &[Key],
    targets: &[Key],
    snapshot: &[Key],
    timestamp: &[Key],
    root_threshold: u64,
) -> anyhow::Result<Root> {
    let mut keys = HashMap::new();
    let mut roles = HashMap::new();
    for (role, list, threshold) in [
        (RoleType::Root, root, root_threshold),
        (RoleType::Targets, targets, 1),
        (RoleType::Snapshot, snapshot, 1),
        (RoleType::Timestamp, timestamp, 1),
    ] {
        if list.is_empty() || (list.len() as u64) < threshold {
            bail!("{role} needs at least {threshold} key(s)");
        }
        let mut ids = Vec::new();
        for k in list {
            let id = key_id(k)?;
            if ids.contains(&id) {
                bail!("{role} lists the same key twice");
            }
            keys.insert(id.clone(), k.clone());
            ids.push(id);
        }
        roles.insert(
            role,
            RoleKeys {
                keyids: ids,
                threshold: nz(threshold),
                _extra: HashMap::new(),
            },
        );
    }
    Ok(Root {
        spec_version: SPEC_VERSION.into(),
        consistent_snapshot: false,
        version: nz(version),
        expires,
        keys,
        roles,
        _extra: HashMap::new(),
    })
}

/// Generated software keys (tests and local catalogs).
#[derive(Debug)]
pub struct SoftwareKeys {
    /// Where the PEM files were written.
    pub dir: PathBuf,
    /// All of them.
    pub ring: KeyRing,
}

/// The published state of a repository.
#[derive(Debug, Clone)]
pub struct Published {
    /// root.json.
    pub root: Signed<Root>,
    /// targets.json.
    pub targets: Option<Signed<Targets>>,
    /// plugins.json.
    pub plugins: Option<Signed<Targets>>,
    /// snapshot.json.
    pub snapshot: Option<Signed<Snapshot>>,
    /// timestamp.json.
    pub timestamp: Option<Signed<Timestamp>>,
}

/// Status of a root waiting for offline signatures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootStatus {
    /// Root version.
    pub version: u64,
    /// Valid signatures by the new root's own root keys.
    pub have: usize,
    /// Signatures the new root needs from its own keys.
    pub need: u64,
    /// Valid signatures by the published root's keys (0 for version 1).
    pub have_previous: usize,
    /// Signatures needed from the published root's keys (0 for version 1).
    pub need_previous: u64,
    /// Written to `metadata/` (both thresholds met).
    pub published: bool,
}

/// New key lists for a root update; `None` keeps the role's current keys.
#[derive(Debug, Clone, Default)]
pub struct RootKeysUpdate {
    /// Root keys (5, threshold 3).
    pub root: Option<Vec<Key>>,
    /// Targets keys.
    pub targets: Option<Vec<Key>>,
    /// Snapshot keys.
    pub snapshot: Option<Vec<Key>>,
    /// Timestamp keys.
    pub timestamp: Option<Vec<Key>>,
}

/// A catalog repository directory.
#[derive(Debug, Clone)]
pub struct Repo {
    dir: PathBuf,
    config: RepoConfig,
}

impl Repo {
    /// Open an existing repository.
    pub fn open(dir: &Path) -> anyhow::Result<Repo> {
        let config: RepoConfig = read_json(&dir.join(CONFIG_FILE))?.ok_or_else(|| {
            anyhow!(
                "{} is not a catalog repository (no {CONFIG_FILE})",
                dir.display()
            )
        })?;
        if config.schema != CONFIG_SCHEMA {
            bail!("{CONFIG_FILE}: unknown schema {}", config.schema);
        }
        Ok(Repo {
            dir: dir.to_path_buf(),
            config,
        })
    }

    /// The directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The configuration.
    pub fn config(&self) -> &RepoConfig {
        &self.config
    }

    /// `metadata/`.
    pub fn metadata_dir(&self) -> PathBuf {
        self.dir.join("metadata")
    }

    /// `targets/`.
    pub fn targets_dir(&self) -> PathBuf {
        self.dir.join("targets")
    }

    fn refuse_existing(dir: &Path) -> anyhow::Result<()> {
        if dir.join(CONFIG_FILE).exists() || dir.join("metadata/root.json").exists() {
            bail!("{} already holds a catalog repository", dir.display());
        }
        Ok(())
    }

    fn create(dir: &Path, config: RepoConfig) -> anyhow::Result<Repo> {
        Repo::refuse_existing(dir)?;
        for sub in [
            "metadata",
            "targets/index",
            "targets/packages",
            "targets/icons",
            "staged",
        ] {
            std::fs::create_dir_all(dir.join(sub))
                .with_context(|| format!("create {}", dir.join(sub).display()))?;
        }
        write_file(&dir.join(CONFIG_FILE), &sorted_json(&config)?)?;
        Ok(Repo {
            dir: dir.to_path_buf(),
            config,
        })
    }

    /// Create a repository with freshly generated software keys (written to `key_dir`, 0600):
    /// `root-1.pem` … `root-5.pem`, `targets.pem`, `plugins.pem`, `snapshot.pem`, `timestamp.pem`
    /// and a `.pub.pem` beside each. Root is 3-of-5 as in production, but with software keys this
    /// is for tests and local catalogs only.
    pub fn init_software(
        dir: &Path,
        key_dir: &Path,
        opts: &PublishOptions,
    ) -> anyhow::Result<(Repo, SoftwareKeys)> {
        Repo::refuse_existing(dir)?;
        std::fs::create_dir_all(key_dir)
            .with_context(|| format!("create {}", key_dir.display()))?;
        let mut ring = KeyRing::new();
        let mut gen = |name: &str| -> anyhow::Result<Key> {
            let (k, pem) = SoftKey::generate()?;
            // Never replace an existing key file.
            for (file, bytes, mode) in [
                (format!("{name}.pem"), pem.into_bytes(), 0o600),
                (
                    format!("{name}.pub.pem"),
                    k.public_pem().into_bytes(),
                    0o644,
                ),
            ] {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let p = key_dir.join(file);
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(mode)
                    .open(&p)
                    .with_context(|| {
                        format!("create {} (key files are never replaced)", p.display())
                    })?;
                f.write_all(&bytes)?;
                f.sync_all()?;
            }
            let key = k.tuf_key().clone();
            ring.push(k);
            Ok(key)
        };
        let root_keys: Vec<Key> = (1..=ROOT_KEYS)
            .map(|i| gen(&format!("root-{i}")))
            .collect::<anyhow::Result<_>>()?;
        let targets = gen("targets")?;
        let plugins = gen("plugins")?;
        let snapshot = gen("snapshot")?;
        let timestamp = gen("timestamp")?;
        let config = RepoConfig {
            schema: CONFIG_SCHEMA.into(),
            expires: Expiries::default(),
            plugins: DelegationKeys {
                keys: vec![plugins],
                threshold: 1,
            },
        };
        let repo = Repo::create(dir, config)?;
        let root = build_root(
            1,
            plus(opts.now, repo.config.expires.root_days * 86400),
            &root_keys,
            &[targets],
            &[snapshot],
            &[timestamp],
            ROOT_THRESHOLD,
        )?;
        let (ids, threshold) = role_keys(&root, RoleType::Root)?;
        let signed = sign_role("root", root, &ids, threshold, &ring)?;
        repo.write_root(&signed)?;
        repo.publish(&ring, opts, Bump::ALL, |_| Ok(()))?;
        Ok((
            repo,
            SoftwareKeys {
                dir: key_dir.to_path_buf(),
                ring,
            },
        ))
    }

    /// Key-ceremony mode: create a repository whose root keys are offline. Writes the unsigned
    /// root to `staged/root.json` and a signing request to `request_out`; nothing is published
    /// until [`Repo::attach_root_signatures`] has collected 3 of the 5 root signatures.
    #[allow(clippy::too_many_arguments)]
    pub fn init_ceremony(
        dir: &Path,
        root_keys: &[Key],
        targets: &[Key],
        plugins: &[Key],
        snapshot: &[Key],
        timestamp: &[Key],
        request_out: &Path,
        opts: &PublishOptions,
    ) -> anyhow::Result<Repo> {
        if root_keys.len() != ROOT_KEYS {
            bail!(
                "the root role needs exactly {ROOT_KEYS} public keys (--root-key, given {})",
                root_keys.len()
            );
        }
        if plugins.is_empty() {
            bail!("the plugins delegation needs a key (--plugins-key)");
        }
        Repo::refuse_existing(dir)?;
        let config = RepoConfig {
            schema: CONFIG_SCHEMA.into(),
            expires: Expiries::default(),
            plugins: DelegationKeys {
                keys: plugins.to_vec(),
                threshold: 1,
            },
        };
        // Check the keys before anything is created.
        let root = build_root(
            1,
            plus(opts.now, config.expires.root_days * 86400),
            root_keys,
            targets,
            snapshot,
            timestamp,
            ROOT_THRESHOLD,
        )?;
        let repo = Repo::create(dir, config)?;
        repo.stage_root(root, request_out)?;
        Ok(repo)
    }

    fn staged_root_path(&self) -> PathBuf {
        self.dir.join("staged/root.json")
    }

    /// Stage root version N+1 (renewal with the same keys, or key rotation) and write its signing
    /// request. It is published by [`Repo::attach_root_signatures`] once signed by 3 of its own
    /// root keys and by the threshold of the current root's keys (TUF 5.3.4).
    pub fn stage_root_update(
        &self,
        update: &RootKeysUpdate,
        request_out: &Path,
        opts: &PublishOptions,
    ) -> anyhow::Result<SigningRequest> {
        if self.staged_root_path().exists() {
            bail!(
                "a root is already waiting for signatures ({})",
                self.staged_root_path().display()
            );
        }
        let cur = self.published()?.root.signed;
        let keys_of = |role: RoleType| -> anyhow::Result<Vec<Key>> {
            let rk = cur
                .roles
                .get(&role)
                .ok_or_else(|| anyhow!("root has no {role} role"))?;
            rk.keyids
                .iter()
                .map(|id| {
                    cur.keys
                        .get(id)
                        .cloned()
                        .ok_or_else(|| anyhow!("root lacks key {}", hex::encode(id)))
                })
                .collect()
        };
        let pick = |new: &Option<Vec<Key>>, role: RoleType| -> anyhow::Result<Vec<Key>> {
            match new {
                Some(k) => Ok(k.clone()),
                None => keys_of(role),
            }
        };
        let root_keys = pick(&update.root, RoleType::Root)?;
        if root_keys.len() != ROOT_KEYS {
            bail!(
                "the root role needs exactly {ROOT_KEYS} keys (given {})",
                root_keys.len()
            );
        }
        let root = build_root(
            cur.version.get() + 1,
            plus(opts.now, self.config.expires.root_days * 86400),
            &root_keys,
            &pick(&update.targets, RoleType::Targets)?,
            &pick(&update.snapshot, RoleType::Snapshot)?,
            &pick(&update.timestamp, RoleType::Timestamp)?,
            ROOT_THRESHOLD,
        )?;
        self.stage_root(root, request_out)
    }

    fn stage_root(&self, root: Root, request_out: &Path) -> anyhow::Result<SigningRequest> {
        let canonical = root
            .canonical_form()
            .map_err(|e| anyhow!("canonical root: {e}"))?;
        let (ids, threshold) = role_keys(&root, RoleType::Root)?;
        let (prev_ids, prev_threshold) =
            match read_json::<Signed<Root>>(&self.metadata_dir().join("root.json"))? {
                Some(p) => role_keys(&p.signed, RoleType::Root)?,
                None => (Vec::new(), 0),
            };
        let req = SigningRequest {
            schema: REQUEST_SCHEMA.into(),
            role: "root".into(),
            version: root.version.get(),
            canonical: hex::encode(&canonical),
            sha256: hex::encode(sha256(&canonical)),
            keyids: ids.iter().map(hex::encode).collect(),
            threshold,
            previous_keyids: prev_ids.iter().map(hex::encode).collect(),
            previous_threshold: prev_threshold,
            readable: serde_json::from_slice(&sorted_json(&root)?)?,
        };
        write_file(
            &self.staged_root_path(),
            &sorted_json(&Signed {
                signed: root,
                signatures: Vec::new(),
            })?,
        )?;
        write_file(request_out, &sorted_json(&req)?)?;
        Ok(req)
    }

    /// Attach offline signatures to the staged root. Once the threshold of its own root keys (and,
    /// for a new version, of the previous root's) is met, it is written to `metadata/`.
    pub fn attach_root_signatures(&self, sigs: &[DetachedSignature]) -> anyhow::Result<RootStatus> {
        let mut staged: Signed<Root> = read_json(&self.staged_root_path())?
            .ok_or_else(|| anyhow!("no root is waiting for signatures (staged/root.json)"))?;
        let digest = hex::encode(sha256(
            &staged
                .signed
                .canonical_form()
                .map_err(|e| anyhow!("canonical root: {e}"))?,
        ));
        let (ids, threshold) = role_keys(&staged.signed, RoleType::Root)?;
        let prev = read_json::<Signed<Root>>(&self.metadata_dir().join("root.json"))?;
        if let Some(p) = &prev {
            if p.signed.version.get() + 1 != staged.signed.version.get() {
                bail!(
                    "staged root version {} does not follow published root {}",
                    staged.signed.version,
                    p.signed.version
                );
            }
        }
        let (prev_ids, prev_threshold) = match &prev {
            Some(p) => role_keys(&p.signed, RoleType::Root)?,
            None => (Vec::new(), 0),
        };
        // Does `one` verify with `holder`'s root keys (a copy of `holder` needing one signature)?
        let verifies = |holder: &Root, one: &tough::schema::Signature| -> bool {
            let mut checker = holder.clone();
            if let Some(rk) = checker.roles.get_mut(&RoleType::Root) {
                rk.threshold = NonZeroU64::MIN;
            }
            checker
                .verify_role(&Signed {
                    signed: staged.signed.clone(),
                    signatures: vec![one.clone()],
                })
                .is_ok()
        };
        for s in sigs {
            if s.role != "root" || s.version != staged.signed.version.get() || s.sha256 != digest {
                bail!(
                    "signature by {} is for another request (role {}, version {}, sha256 {})",
                    s.keyid,
                    s.role,
                    s.version,
                    s.sha256
                );
            }
            let keyid: Decoded<Hex> = s
                .keyid
                .parse()
                .map_err(|e| anyhow!("key id {}: {e}", s.keyid))?;
            if !ids.contains(&keyid) && !prev_ids.contains(&keyid) {
                bail!(
                    "key {} is not a root key of this root or of the published root",
                    s.keyid
                );
            }
            let sig: Decoded<Hex> = s
                .sig
                .parse()
                .map_err(|e| anyhow!("signature by {}: {e}", s.keyid))?;
            let one = tough::schema::Signature {
                keyid: keyid.clone(),
                sig,
            };
            let ok_new = ids.contains(&keyid) && verifies(&staged.signed, &one);
            let ok_old = prev
                .as_ref()
                .is_some_and(|p| prev_ids.contains(&keyid) && verifies(&p.signed, &one));
            if !ok_new && !ok_old {
                bail!("signature by {} does not verify", s.keyid);
            }
            if !staged.signatures.iter().any(|x| x.keyid == keyid) {
                staged.signatures.push(one);
            }
        }
        let have = staged
            .signatures
            .iter()
            .filter(|x| ids.contains(&x.keyid))
            .count();
        let have_previous = staged
            .signatures
            .iter()
            .filter(|x| prev_ids.contains(&x.keyid))
            .count();
        let mut status = RootStatus {
            version: staged.signed.version.get(),
            have,
            need: threshold,
            have_previous,
            need_previous: prev_threshold,
            published: false,
        };
        if (have as u64) < threshold || (have_previous as u64) < prev_threshold {
            write_file(&self.staged_root_path(), &sorted_json(&staged)?)?;
            return Ok(status);
        }
        staged
            .signed
            .verify_role(&staged)
            .map_err(|e| anyhow!("root does not verify: {e}"))?;
        if let Some(p) = &prev {
            p.signed.verify_role(&staged).map_err(|e| {
                anyhow!(
                    "the new root is not signed by the threshold of the current root's keys: {e}"
                )
            })?;
        }
        self.write_root(&staged)?;
        std::fs::remove_file(self.staged_root_path()).ok();
        status.published = true;
        Ok(status)
    }

    fn write_root(&self, root: &Signed<Root>) -> anyhow::Result<()> {
        let bytes = sorted_json(root)?;
        let v = root.signed.version.get();
        write_file(&self.metadata_dir().join(format!("{v}.root.json")), &bytes)?;
        write_file(&self.metadata_dir().join("root.json"), &bytes)
    }

    /// The published metadata.
    pub fn published(&self) -> anyhow::Result<Published> {
        let m = self.metadata_dir();
        let root = read_json(&m.join("root.json"))?
            .ok_or_else(|| anyhow!("no published root (finish the key ceremony first)"))?;
        Ok(Published {
            root,
            targets: read_json(&m.join("targets.json"))?,
            plugins: read_json(&m.join(format!("{PLUGINS_DELEGATION}.json")))?,
            snapshot: read_json(&m.join("snapshot.json"))?,
            timestamp: read_json(&m.join("timestamp.json"))?,
        })
    }

    fn load_edit(&self, p: &Published) -> anyhow::Result<Edit> {
        let t = self.targets_dir();
        let catalog = match read_json::<Catalog>(&t.join(CATALOG_TARGET))? {
            Some(c) => c,
            None => Catalog {
                catalog_version: CATALOG_VERSION,
                plugins: Vec::new(),
            },
        };
        let revocations = match std::fs::read(t.join(REVOCATIONS_TARGET)) {
            Ok(b) => RevocationList::parse(&b).map_err(|e| anyhow!(e))?,
            Err(_) => RevocationList::default(),
        };
        let packages = p
            .plugins
            .as_ref()
            .map(|s| {
                s.signed
                    .targets
                    .iter()
                    .map(|(k, v)| (k.raw().to_owned(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let top = p
            .targets
            .as_ref()
            .map(|s| {
                s.signed
                    .targets
                    .iter()
                    .filter(|(k, _)| k.raw() != CATALOG_TARGET && k.raw() != REVOCATIONS_TARGET)
                    .map(|(k, v)| (k.raw().to_owned(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Edit {
            catalog,
            revocations,
            packages,
            top,
            files: Vec::new(),
        })
    }

    fn delegations(&self) -> anyhow::Result<Delegations> {
        let mut keys = HashMap::new();
        let mut keyids = Vec::new();
        for k in &self.config.plugins.keys {
            let id = key_id(k)?;
            keys.insert(id.clone(), k.clone());
            keyids.push(id);
        }
        Ok(Delegations {
            keys,
            roles: vec![DelegatedRole {
                name: PLUGINS_DELEGATION.into(),
                keyids,
                threshold: nz(self.config.plugins.threshold),
                paths: PathSet::Paths(vec![
                    PathPattern::new(PLUGINS_PATHS).map_err(|e| anyhow!("{e}"))?
                ]),
                terminating: true,
                targets: None,
            }],
        })
    }

    /// Load the published state, let `edit` change it, write the target files and re-sign every
    /// role whose content changed (and those `bump` names).
    pub fn publish(
        &self,
        ring: &KeyRing,
        opts: &PublishOptions,
        bump: Bump,
        edit: impl FnOnce(&mut Edit) -> anyhow::Result<()>,
    ) -> anyhow::Result<PublishReport> {
        let p = self.published()?;
        let mut e = self.load_edit(&p)?;
        edit(&mut e)?;
        e.revocations.validate().map_err(|m| anyhow!(m))?;
        e.catalog.validate().map_err(|m| anyhow!("catalog: {m}"))?;
        let mut report = PublishReport::default();
        let exp = &self.config.expires;
        let now = opts.now;

        for (name, bytes) in &e.files {
            write_file(&self.targets_dir().join(name), bytes)?;
            report.files.push(name.clone());
        }
        let mut catalog_bytes = serde_json::to_vec_pretty(&e.catalog)?;
        catalog_bytes.push(b'\n');
        let revocations_bytes = e.revocations.to_json();
        write_file(&self.targets_dir().join(CATALOG_TARGET), &catalog_bytes)?;
        write_file(
            &self.targets_dir().join(REVOCATIONS_TARGET),
            &revocations_bytes,
        )?;

        let tn = |s: &str| TargetName::new(s).map_err(|err| anyhow!("target name {s}: {err}"));
        let mut plugin_targets = HashMap::new();
        for (k, v) in &e.packages {
            plugin_targets.insert(tn(k)?, v.clone());
        }
        let mut top_targets = HashMap::new();
        for (k, v) in &e.top {
            top_targets.insert(tn(k)?, v.clone());
        }
        top_targets.insert(
            tn(CATALOG_TARGET)?,
            target_of(&catalog_bytes, HashMap::new()),
        );
        top_targets.insert(
            tn(REVOCATIONS_TARGET)?,
            target_of(&revocations_bytes, HashMap::new()),
        );
        let delegations = self.delegations()?;

        // plugins.json
        let plugins_changed = p
            .plugins
            .as_ref()
            .is_none_or(|s| s.signed.targets != plugin_targets)
            || bump.plugins;
        let plugins_signed = if plugins_changed {
            let version = p.plugins.as_ref().map_or(1, |s| s.signed.version.get() + 1);
            let t = Targets {
                spec_version: SPEC_VERSION.into(),
                version: nz(version),
                expires: opts
                    .targets_expires
                    .unwrap_or_else(|| plus(now, exp.plugins_days * 86400)),
                targets: plugin_targets,
                delegations: None,
                _extra: HashMap::new(),
            };
            let ids: Vec<Decoded<Hex>> = delegations.roles[0].keyids.clone();
            Some(sign_role(
                PLUGINS_DELEGATION,
                t,
                &ids,
                self.config.plugins.threshold,
                ring,
            )?)
        } else {
            None
        };

        // targets.json
        let targets_changed = p.targets.as_ref().is_none_or(|s| {
            s.signed.targets != top_targets || s.signed.delegations.as_ref() != Some(&delegations)
        }) || bump.targets;
        let targets_signed = if targets_changed {
            let version = p.targets.as_ref().map_or(1, |s| s.signed.version.get() + 1);
            let t = Targets {
                spec_version: SPEC_VERSION.into(),
                version: nz(version),
                expires: opts
                    .targets_expires
                    .unwrap_or_else(|| plus(now, exp.targets_days * 86400)),
                targets: top_targets,
                delegations: Some(delegations),
                _extra: HashMap::new(),
            };
            let (ids, th) = role_keys(&p.root.signed, RoleType::Targets)?;
            Some(sign_role("targets", t, &ids, th, ring)?)
        } else {
            None
        };

        let m = self.metadata_dir();
        let plugins_file = m.join(format!("{PLUGINS_DELEGATION}.json"));
        let (plugins_bytes, plugins_version) = match &plugins_signed {
            Some(s) => (sorted_json(s)?, s.signed.version.get()),
            None => (
                std::fs::read(&plugins_file)?,
                p.plugins.as_ref().map_or(1, |s| s.signed.version.get()),
            ),
        };
        let (targets_bytes, targets_version) = match &targets_signed {
            Some(s) => (sorted_json(s)?, s.signed.version.get()),
            None => (
                std::fs::read(m.join("targets.json"))?,
                p.targets.as_ref().map_or(1, |s| s.signed.version.get()),
            ),
        };

        // snapshot.json
        let snapshot_changed =
            plugins_changed || targets_changed || bump.snapshot || p.snapshot.is_none();
        let snapshot_signed = if snapshot_changed {
            let version = p
                .snapshot
                .as_ref()
                .map_or(1, |s| s.signed.version.get() + 1);
            let mut s = Snapshot::new(
                SPEC_VERSION.into(),
                nz(version),
                opts.snapshot_expires
                    .unwrap_or_else(|| plus(now, exp.snapshot_days * 86400)),
            );
            s.meta.insert(
                "targets.json".into(),
                metafile(targets_version, &targets_bytes),
            );
            s.meta.insert(
                format!("{PLUGINS_DELEGATION}.json"),
                metafile(plugins_version, &plugins_bytes),
            );
            let (ids, th) = role_keys(&p.root.signed, RoleType::Snapshot)?;
            Some(sign_role("snapshot", s, &ids, th, ring)?)
        } else {
            None
        };
        let (snapshot_bytes, snapshot_version) = match &snapshot_signed {
            Some(s) => (sorted_json(s)?, s.signed.version.get()),
            None => (
                std::fs::read(m.join("snapshot.json"))?,
                p.snapshot.as_ref().map_or(1, |s| s.signed.version.get()),
            ),
        };

        // timestamp.json
        let timestamp_signed = if snapshot_changed || bump.timestamp || p.timestamp.is_none() {
            let version = p
                .timestamp
                .as_ref()
                .map_or(1, |s| s.signed.version.get() + 1);
            let mut t = Timestamp::new(
                SPEC_VERSION.into(),
                nz(version),
                opts.timestamp_expires
                    .unwrap_or_else(|| plus(now, exp.timestamp_hours * 3600)),
            );
            t.meta.insert(
                "snapshot.json".into(),
                metafile(snapshot_version, &snapshot_bytes),
            );
            let (ids, th) = role_keys(&p.root.signed, RoleType::Timestamp)?;
            Some(sign_role("timestamp", t, &ids, th, ring)?)
        } else {
            None
        };

        if let Some(s) = &plugins_signed {
            write_file(&plugins_file, &plugins_bytes)?;
            report
                .written
                .push((format!("{PLUGINS_DELEGATION}.json"), s.signed.version.get()));
        }
        if let Some(s) = &targets_signed {
            write_file(&m.join("targets.json"), &targets_bytes)?;
            report
                .written
                .push(("targets.json".into(), s.signed.version.get()));
        }
        if let Some(s) = &snapshot_signed {
            write_file(&m.join("snapshot.json"), &snapshot_bytes)?;
            report
                .written
                .push(("snapshot.json".into(), s.signed.version.get()));
        }
        if let Some(t) = &timestamp_signed {
            write_file(&m.join("timestamp.json"), &sorted_json(t)?)?;
            report
                .written
                .push(("timestamp.json".into(), t.signed.version.get()));
        }
        Ok(report)
    }

    /// `add-package`: publish a reviewed package (see [`AddPackage`]).
    pub fn add_package(
        &self,
        bpk: &[u8],
        review_report: &[u8],
        a: &AddPackage,
        ring: &KeyRing,
        opts: &PublishOptions,
    ) -> anyhow::Result<TargetCustom> {
        let pkg = Package::open(bpk).context("the package is refused")?;
        pkg.check_catalog_files()?;
        let report = review::ReviewReport::parse(review_report)?;
        report.check(&pkg, a.allow_findings)?;
        let m = pkg.manifest().clone();
        let date = a
            .date
            .clone()
            .unwrap_or_else(|| opts.now.strftime("%Y-%m-%d").to_string());
        let custom = TargetCustom::from_manifest(
            &m,
            a.source_commit.clone(),
            Review {
                report_target: a.report_target.clone(),
                approved_by: a.approved_by.clone(),
                date: date.clone(),
            },
            Rollout {
                percent: a.rollout_percent,
                since: date,
            },
        );
        custom.validate().map_err(|e| anyhow!("{e}"))?;
        let name = package_target(&m.id, &m.version);
        let cv = custom.to_catalog_version_with(&m);
        self.publish(ring, opts, Bump::default(), |e| {
            if e.packages.contains_key(&name) {
                bail!(
                    "{} {} is already published; versions are immutable (publish a new version)",
                    m.id,
                    m.version
                );
            }
            e.add_package(&name, bpk.to_vec(), &custom)?;
            let pos = e.catalog.plugins.iter().position(|p| p.id == m.id);
            let entry = match pos {
                Some(i) => &mut e.catalog.plugins[i],
                None => {
                    e.catalog.plugins.push(CatalogEntry {
                        id: m.id.clone(),
                        name: m.name.clone(),
                        description: m.description.clone(),
                        authors: m.authors.clone(),
                        categories: m.categories.clone(),
                        icon: None,
                        versions: Vec::new(),
                    });
                    e.catalog
                        .plugins
                        .sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
                    let i = e
                        .catalog
                        .plugins
                        .iter()
                        .position(|p| p.id == m.id)
                        .unwrap_or(0);
                    &mut e.catalog.plugins[i]
                }
            };
            let newest = entry.versions.iter().all(|v| v.version < m.version);
            entry.versions.push(cv.clone());
            entry.versions.sort_by(|a, b| b.version.cmp(&a.version));
            let mut icon_file = None;
            if newest {
                entry.name = m.name.clone();
                entry.description = m.description.clone();
                entry.authors = m.authors.clone();
                entry.categories = m.categories.clone();
                match m
                    .icon
                    .as_deref()
                    .filter(|i| i.ends_with(".png"))
                    .and_then(|i| pkg.file(i))
                {
                    Some(png) if png.starts_with(b"\x89PNG\r\n\x1a\n") => {
                        entry.icon = Some(icon_target(&m.id));
                        icon_file = Some(png.to_vec());
                    }
                    _ => entry.icon = None,
                }
            }
            if let Some(png) = icon_file {
                e.add_top_file(&icon_target(&m.id), png);
            }
            Ok(())
        })?;
        Ok(custom)
    }

    /// `revoke`: add a plugin revocation.
    pub fn revoke(
        &self,
        id: &PluginId,
        versions: VersionReq,
        reason: &str,
        action: RevocationAction,
        ring: &KeyRing,
        opts: &PublishOptions,
    ) -> anyhow::Result<()> {
        let r = Revocation {
            id: id.clone(),
            versions,
            reason: reason.to_owned(),
            action,
        };
        self.publish(ring, opts, Bump::default(), |e| {
            e.revocations.revoked.push(r);
            Ok(())
        })
        .map(|_| ())
    }

    /// `revoke --provider`: refuse a Hw1 provider version range (§9.1 `providers`).
    pub fn revoke_provider(
        &self,
        p: ProviderRevocation,
        ring: &KeyRing,
        opts: &PublishOptions,
    ) -> anyhow::Result<()> {
        self.publish(ring, opts, Bump::default(), |e| {
            e.revocations.providers.push(p);
            Ok(())
        })
        .map(|_| ())
    }

    /// `rollout`: set a published version's rollout percentage.
    pub fn rollout(
        &self,
        id: &PluginId,
        version: &Version,
        percent: u8,
        ring: &KeyRing,
        opts: &PublishOptions,
    ) -> anyhow::Result<TargetCustom> {
        if percent > 100 {
            bail!("rollout percent must be 0 to 100");
        }
        let name = package_target(id, version);
        let mut out = None;
        self.publish(ring, opts, Bump::default(), |e| {
            let mut c = e.custom(&name)?;
            c.rollout = Rollout {
                percent,
                since: opts.now.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
            };
            e.set_custom(&name, &c)?;
            out = Some(c);
            Ok(())
        })?;
        out.ok_or_else(|| anyhow!("rollout not applied"))
    }

    /// `refresh-timestamp`: a new timestamp (and a new snapshot when it expires within 3 days or
    /// `snapshot` is set).
    pub fn refresh_timestamp(
        &self,
        ring: &KeyRing,
        opts: &PublishOptions,
        snapshot: bool,
    ) -> anyhow::Result<PublishReport> {
        let p = self.published()?;
        let soon = p
            .snapshot
            .as_ref()
            .is_none_or(|s| s.signed.expires.as_second() - opts.now.as_second() < 3 * 86400);
        self.publish(
            ring,
            opts,
            Bump {
                timestamp: true,
                snapshot: snapshot || soon,
                ..Bump::default()
            },
            |_| Ok(()),
        )
    }

    /// `sign`: re-sign the given roles with fresh versions and expiries.
    pub fn resign(
        &self,
        ring: &KeyRing,
        opts: &PublishOptions,
        bump: Bump,
    ) -> anyhow::Result<PublishReport> {
        self.publish(ring, opts, bump, |_| Ok(()))
    }
}

/// Options of [`Repo::add_package`].
#[derive(Debug, Clone)]
pub struct AddPackage {
    /// Maintainer who approved (`review.approvedBy`).
    pub approved_by: String,
    /// Commit the package was built from (40 or 64 hex).
    pub source_commit: String,
    /// `review.reportTarget` (CI artifact name of the report).
    pub report_target: String,
    /// Initial rollout percentage.
    pub rollout_percent: u8,
    /// Approval date (`YYYY-MM-DD`; default today).
    pub date: Option<String>,
    /// Accept a report with high or critical findings.
    pub allow_findings: bool,
}
