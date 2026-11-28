// SPDX-License-Identifier: GPL-2.0-or-later
//! The TUF catalog client (§9.1, §9.2), built on the `tough` crate.
//!
//! * Trust starts from the root pinned at `$prefix/share/bathysphere/root.json` (§2), or the newer
//!   root this device already updated to through TUF (tough's `state/tuf/root.json`), whichever
//!   has the higher version; both must be self-signed by their threshold.
//! * [`CatalogClient::refresh`] runs the TUF client workflow (root chain, timestamp, snapshot,
//!   targets and the `plugins` delegation) with expiry enforced, tough's datastore in
//!   `state/tuf/`, and this crate's own version floor ([`state`]) on top. It then downloads the
//!   two index targets (`index/catalog.json`, `index/revocations.json`), parses every package
//!   target's custom metadata strictly, cross-checks the catalog against it and caches the result.
//! * [`CatalogClient::resolve`] picks a version that is published, compatible with this host's
//!   API, not revoked and inside its staged rollout for this install's seed (§9.2).
//! * [`CatalogClient::download_and_verify`] downloads a package through tough (length and
//!   SHA-256 checked while streaming), opens it with the strict package reader and checks that the
//!   manifest's id, version, api, permissions, network hosts, layers and robustness match the
//!   target custom metadata.
//!
//! Errors are classified ([`StoreError`]) so "offline" reads as such, and the last verified
//! catalog and revocations stay usable (revocations apply at start, §4).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use bathys_proto::layers::{LayerSet, Robustness};
use bathys_proto::manifest::{Permission, PluginId};
use bathys_proto::paths::Paths;
use bathys_proto::store::{
    package_target, parse_install_seed, Catalog, CatalogEntry, CatalogMedia, CatalogVersion,
    TargetCustom, CATALOG_TARGET, INSTALL_SEED_BYTES, REVOCATIONS_TARGET,
};
use semver::{Version, VersionReq};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tough::schema::{Root, Signed};
use tough::{ExpirationEnforcement, IntoVec, Limits, Repository, RepositoryLoader, TargetName};
use url::Url;

use crate::error::{Result, StoreError};
use crate::package::{Package, MAX_COMPRESSED_BYTES};
use crate::revocation::{ProviderRefusals, ProviderRevocation, RevocationList};

pub mod state;
pub mod transport;

pub use state::PackageTarget;
use state::{Cached, StateDir, Versions};
pub use transport::{parse_catalog_url, CatalogTransport, Timeouts};

/// Size limits for downloads (TUF lengths bound every download; these bound what is accepted as
/// a length at all).
#[derive(Debug, Clone, Copy)]
pub struct ClientLimits {
    /// tough's limits for metadata.
    pub tuf: Limits,
    /// Largest `index/catalog.json`.
    pub max_catalog_bytes: u64,
    /// Largest `index/revocations.json`.
    pub max_revocations_bytes: u64,
    /// Largest `.bpk` target.
    pub max_package_bytes: u64,
}

impl Default for ClientLimits {
    fn default() -> Self {
        ClientLimits {
            tuf: Limits {
                max_root_size: 512 * 1024,
                max_targets_size: 10 * 1024 * 1024,
                max_timestamp_size: 64 * 1024,
                max_snapshot_size: 1024 * 1024,
                max_root_updates: 256,
            },
            max_catalog_bytes: 16 * 1024 * 1024,
            max_revocations_bytes: 2 * 1024 * 1024,
            max_package_bytes: MAX_COMPRESSED_BYTES as u64,
        }
    }
}

/// Client configuration.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Catalog base URL (holds `metadata/` and `targets/`).
    pub catalog_url: Url,
    /// The pinned root (`$prefix/share/bathysphere/root.json`).
    pub root: PathBuf,
    /// `state/tuf/`.
    pub tuf_dir: PathBuf,
    /// The 32 bytes of `rollout.installSeed`.
    pub install_seed: [u8; INSTALL_SEED_BYTES],
    /// This host's API version (offered versions must accept it).
    pub host_api: Version,
    /// hostd's shipped known-bad provider table (§4 Revocation).
    pub shipped_provider_refusals: Vec<ProviderRevocation>,
    /// Download limits.
    pub limits: ClientLimits,
    /// HTTP timeouts.
    pub timeouts: Timeouts,
}

impl ClientConfig {
    /// Configuration from the §2 paths, `settings.catalogUrl` and `settings.rollout.installSeed`.
    pub fn new(paths: &Paths, catalog_url: &str, install_seed_hex: &str) -> Result<ClientConfig> {
        let seed =
            parse_install_seed(install_seed_hex).map_err(|e| StoreError::Config(e.to_string()))?;
        let mut install_seed = [0u8; INSTALL_SEED_BYTES];
        install_seed.copy_from_slice(&seed);
        Ok(ClientConfig {
            catalog_url: parse_catalog_url(catalog_url)?,
            root: paths.shipped_tuf_root(),
            tuf_dir: paths.tuf_dir(),
            install_seed,
            host_api: bathys_proto::HOST_API_VERSION,
            shipped_provider_refusals: Vec::new(),
            limits: ClientLimits::default(),
            timeouts: Timeouts::default(),
        })
    }

    /// `<catalog>/metadata/`.
    pub fn metadata_url(&self) -> Url {
        self.catalog_url
            .join("metadata/")
            .unwrap_or_else(|_| self.catalog_url.clone())
    }

    /// `<catalog>/targets/`.
    pub fn targets_url(&self) -> Url {
        self.catalog_url
            .join("targets/")
            .unwrap_or_else(|_| self.catalog_url.clone())
    }
}

/// The verified catalog as the client sees it.
#[derive(Debug, Clone)]
pub struct View {
    /// `catalog.json` as published (validated).
    pub catalog: Catalog,
    /// `revocations.json`.
    pub revocations: RevocationList,
    /// Package targets by target name.
    pub packages: BTreeMap<String, PackageTarget>,
    /// From a refresh in this process (false: the cache from an earlier run).
    pub fresh: bool,
    /// When it was verified (RFC 3339).
    pub refreshed_at: Option<String>,
    /// Earliest metadata expiry at that time (RFC 3339).
    pub expires: Option<String>,
    /// Problems that made versions unavailable (catalog and targets disagree, bad metadata).
    pub warnings: Vec<String>,
}

impl View {
    /// [`View::refreshed_at`] as Unix milliseconds.
    pub fn refreshed_at_ms(&self) -> Option<u64> {
        let t: jiff::Timestamp = self.refreshed_at.as_deref()?.parse().ok()?;
        u64::try_from(t.as_millisecond()).ok()
    }

    /// The custom metadata of every package target (what hostd's rollout and update logic reads).
    pub fn target_customs(&self) -> Vec<TargetCustom> {
        self.packages.values().map(|p| p.custom.clone()).collect()
    }
}

fn same_set<T: Ord + Clone>(a: &[T], b: &[T]) -> bool {
    let mut a = a.to_vec();
    let mut b = b.to_vec();
    a.sort();
    b.sort();
    a == b
}

impl View {
    fn build(
        catalog_bytes: &[u8],
        revocations_bytes: &[u8],
        packages: Vec<PackageTarget>,
        fresh: bool,
        refreshed_at: Option<String>,
        expires: Option<String>,
        mut warnings: Vec<String>,
    ) -> Result<View> {
        let catalog: Catalog = serde_json::from_slice(catalog_bytes)
            .map_err(|e| StoreError::Metadata(format!("{CATALOG_TARGET}: {e}")))?;
        catalog
            .validate()
            .map_err(|e| StoreError::Metadata(format!("{CATALOG_TARGET}: {e}")))?;
        let revocations = RevocationList::parse(revocations_bytes).map_err(StoreError::Metadata)?;
        let packages: BTreeMap<String, PackageTarget> =
            packages.into_iter().map(|p| (p.name.clone(), p)).collect();
        let mut catalog = catalog;
        for e in &mut catalog.plugins {
            if e.icon
                .as_deref()
                .is_some_and(|i| i != bathys_proto::store::icon_target(&e.id))
            {
                warnings.push(format!(
                    "{}: icon must be {}; ignored",
                    e.id,
                    bathys_proto::store::icon_target(&e.id)
                ));
                e.icon = None;
            }
        }
        for e in &catalog.plugins {
            for v in &e.versions {
                let name = package_target(&e.id, &v.version);
                match packages.get(&name) {
                    None => warnings.push(format!(
                        "{} {}: listed in the catalog but no signed package target",
                        e.id, v.version
                    )),
                    Some(p) if !consistent(v, &p.custom) => warnings.push(format!(
                        "{} {}: catalog entry disagrees with the signed target metadata",
                        e.id, v.version
                    )),
                    Some(_) => {}
                }
            }
        }
        Ok(View {
            catalog,
            revocations,
            packages,
            fresh,
            refreshed_at,
            expires,
            warnings,
        })
    }
}

/// Does a catalog version summary agree with the target's custom metadata?
fn consistent(v: &CatalogVersion, c: &TargetCustom) -> bool {
    v.version == c.version
        && v.api == c.api
        && v.robustness == c.robustness
        && same_set(&v.permissions, &c.permissions)
        && same_set(&v.network, &c.network)
}

/// What the consent prompt can show before the download (§4): the catalog's summary of the
/// version. The full prompt is built from the verified manifest, which must match it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsentPreview {
    /// Robustness label.
    pub robustness: Robustness,
    /// Declared layers.
    pub layers: LayerSet,
    /// Requested permissions.
    pub permissions: Vec<Permission>,
    /// Network hosts.
    pub network: Vec<String>,
    /// Media sources.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<CatalogMedia>,
    /// Host API range.
    pub api: VersionReq,
}

/// A version the catalog offers to this install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    /// Plugin id.
    pub id: PluginId,
    /// Version.
    pub version: Version,
    /// Name.
    pub name: String,
    /// Description.
    pub description: String,
    /// Authors.
    pub authors: Vec<String>,
    /// Categories.
    pub categories: Vec<String>,
    /// Icon target, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Package target name.
    pub target: String,
    /// Signed length of the `.bpk`.
    pub length: u64,
    /// Signed SHA-256 of the `.bpk`.
    pub sha256: String,
    /// The target's custom metadata.
    pub custom: TargetCustom,
    /// Consent data known before download.
    pub consent: ConsentPreview,
}

/// A downloaded package whose bytes, archive, manifest and target metadata all check out.
#[derive(Debug, Clone)]
pub struct VerifiedPackage {
    /// The offer it was downloaded for.
    pub offer: Offer,
    /// The opened package (manifest included).
    pub package: Package,
    /// The `.bpk` bytes.
    pub bytes: Vec<u8>,
}

/// The catalog, filtered to what this install is offered.
#[derive(Debug, Clone)]
pub struct CatalogView {
    /// Entries with at least one offered version; `versions` lists only offered ones, newest
    /// first.
    pub catalog: Catalog,
    /// Verified in this process (false: cached from an earlier run, possibly stale).
    pub fresh: bool,
    /// When it was verified.
    pub refreshed_at: Option<String>,
}

/// The revocation state hostd applies.
#[derive(Debug, Clone)]
pub struct RevocationState {
    /// The catalog's list (empty when none was ever verified).
    pub list: RevocationList,
    /// Shipped ∪ catalog provider refusals.
    pub providers: Arc<ProviderRefusals>,
    /// A catalog list has been verified (now or in an earlier run).
    pub verified: bool,
    /// From a refresh in this process.
    pub fresh: bool,
}

/// What a refresh found.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshReport {
    /// When (RFC 3339).
    pub refreshed_at: String,
    /// Earliest metadata expiry (RFC 3339).
    pub expires: String,
    /// Versions accepted.
    pub root_version: u64,
    /// Timestamp version.
    pub timestamp_version: u64,
    /// Snapshot version.
    pub snapshot_version: u64,
    /// Targets version.
    pub targets_version: u64,
    /// Plugins in the catalog with at least one offered version.
    pub offered_plugins: usize,
    /// Package targets indexed.
    pub package_targets: usize,
    /// Versions excluded and why.
    pub warnings: Vec<String>,
    /// Installed versions that are now revoked (filled by [`crate::Store`]).
    pub revoked_installed: Vec<RevokedInstall>,
    /// Provider refusals now in force (shipped and catalog).
    pub providers: Vec<ProviderRevocation>,
}

/// An installed version covered by a revocation: hostd disables (or uninstalls) it at once and
/// tells the user (§4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokedInstall {
    /// Plugin id.
    pub id: PluginId,
    /// The revoked installed version.
    pub version: Version,
    /// Is it the current version (false: only the rollback target)?
    pub current: bool,
    /// What to do.
    pub action: bathys_proto::store::RevocationAction,
    /// Why.
    pub reason: String,
}

const CUSTOM_KEYS: [&str; 10] = [
    "id",
    "version",
    "api",
    "permissions",
    "network",
    "robustness",
    "layers",
    "sourceCommit",
    "review",
    "rollout",
];

fn exact_keys(
    obj: &serde_json::Map<String, Value>,
    keys: &[&str],
    what: &str,
) -> std::result::Result<(), String> {
    for k in obj.keys() {
        if !keys.contains(&k.as_str()) {
            return Err(format!("{what}: unknown field `{k}`"));
        }
    }
    for k in keys {
        if !obj.contains_key(*k) {
            return Err(format!("{what}: missing field `{k}`"));
        }
    }
    Ok(())
}

/// Parse and check a package target's custom metadata (§9.1): exactly the specified fields,
/// [`TargetCustom::validate`], unique permissions and hosts, and a target name that is
/// `packages/<id>/<id>-<version>.bpk` for its own id and version.
pub fn parse_custom(
    name: &str,
    custom: &HashMap<String, Value>,
) -> std::result::Result<TargetCustom, String> {
    let obj: serde_json::Map<String, Value> =
        custom.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    exact_keys(&obj, &CUSTOM_KEYS, "custom")?;
    match obj.get("review") {
        Some(Value::Object(r)) => {
            exact_keys(r, &["reportTarget", "approvedBy", "date"], "custom.review")?
        }
        _ => return Err("custom.review must be an object".into()),
    }
    match obj.get("rollout") {
        Some(Value::Object(r)) => exact_keys(r, &["percent", "since"], "custom.rollout")?,
        _ => return Err("custom.rollout must be an object".into()),
    }
    let c: TargetCustom =
        serde_json::from_value(Value::Object(obj)).map_err(|e| format!("custom: {e}"))?;
    c.validate().map_err(|e| format!("custom: {e}"))?;
    if package_target(&c.id, &c.version) != name {
        return Err(format!(
            "custom describes {} {} but the target is {name}",
            c.id, c.version
        ));
    }
    let mut p = c.permissions.clone();
    p.sort();
    p.dedup();
    let mut n = c.network.clone();
    n.sort();
    n.dedup();
    if p.len() != c.permissions.len() || n.len() != c.network.len() {
        return Err("custom: duplicate permissions or network hosts".into());
    }
    Ok(c)
}

/// Map a tough error to a [`StoreError`].
pub fn classify(e: tough::error::Error) -> StoreError {
    use tough::error::Error as E;
    let msg = e.to_string();
    match &e {
        E::ExpiredMetadata { role, .. } => StoreError::Expired {
            role: role.to_string(),
        },
        E::OlderMetadata { .. }
        | E::OlderSnapshotInTimestamp { .. }
        | E::SnapshotRoleRollback { .. }
        | E::SnapshotRoleMissing { .. } => StoreError::Rollback(msg),
        E::SystemTimeSteppedBackward { .. } => StoreError::Clock(msg),
        E::VerifyMetadata { .. }
        | E::VerifyTrustedMetadata { .. }
        | E::VerifyRoleMetadata { .. } => StoreError::Signature(msg),
        E::HashMismatch { .. } | E::MaxSizeExceeded { .. } | E::VersionMismatch { .. } => {
            StoreError::Integrity(msg)
        }
        E::MaxUpdatesExceeded { .. } => StoreError::Metadata(msg),
        _ => classify_chain(&e).unwrap_or(StoreError::Metadata(msg)),
    }
}

fn classify_chain(top: &(dyn std::error::Error + 'static)) -> Option<StoreError> {
    let full = top.to_string();
    let mut cur: Option<&(dyn std::error::Error + 'static)> = top.source();
    while let Some(e) = cur {
        if let Some(t) = e.downcast_ref::<tough::error::Error>() {
            match t {
                tough::error::Error::HashMismatch { .. }
                | tough::error::Error::MaxSizeExceeded { .. } => {
                    return Some(StoreError::Integrity(t.to_string()))
                }
                tough::error::Error::ExpiredMetadata { role, .. } => {
                    return Some(StoreError::Expired {
                        role: role.to_string(),
                    })
                }
                _ => {}
            }
        }
        if let Some(r) = e.downcast_ref::<reqwest::Error>() {
            if r.is_connect() || r.is_timeout() || r.is_request() || r.is_body() {
                return Some(StoreError::Offline(full));
            }
        }
        if let Some(t) = e.downcast_ref::<transport::TooSlow>() {
            return Some(StoreError::Offline(format!("{t} ({full})")));
        }
        if let Some(transport::HttpStatus(s)) = e.downcast_ref::<transport::HttpStatus>() {
            return Some(if *s >= 500 || *s == 429 || *s == 408 {
                StoreError::Offline(format!("the catalog server answered HTTP {s}: {full}"))
            } else {
                StoreError::Metadata(format!("the catalog server answered HTTP {s}: {full}"))
            });
        }
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            use std::io::ErrorKind as K;
            if matches!(
                io.kind(),
                K::ConnectionRefused
                    | K::ConnectionReset
                    | K::ConnectionAborted
                    | K::TimedOut
                    | K::NotConnected
                    | K::UnexpectedEof
            ) {
                return Some(StoreError::Offline(full));
            }
            if io.kind() == K::NotFound {
                return Some(StoreError::Metadata(format!(
                    "missing catalog file: {full}"
                )));
            }
        }
        cur = e.source();
    }
    None
}

fn earliest_expiry(repo: &Repository) -> jiff::Timestamp {
    [
        repo.root().signed.expires,
        repo.timestamp().signed.expires,
        repo.snapshot().signed.expires,
        repo.targets().signed.expires,
    ]
    .into_iter()
    .min()
    .unwrap_or_else(jiff::Timestamp::now)
}

fn versions_of(repo: &Repository) -> Versions {
    Versions {
        root: repo.root().signed.version.get(),
        timestamp: repo.timestamp().signed.version.get(),
        snapshot: repo.snapshot().signed.version.get(),
        roles: repo
            .snapshot()
            .signed
            .meta
            .iter()
            .map(|(k, m)| (k.clone(), m.version.get()))
            .collect(),
    }
}

/// Read a signed root file and check it is signed by its own threshold.
fn read_root(bytes: &[u8]) -> std::result::Result<Signed<Root>, String> {
    let r: Signed<Root> = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    r.signed.verify_role(&r).map_err(|e| e.to_string())?;
    Ok(r)
}

#[derive(Debug, Clone)]
struct Endpoint {
    url: Url,
    transport: CatalogTransport,
}

impl Endpoint {
    fn new(url: Url, timeouts: Timeouts) -> Result<Endpoint> {
        Ok(Endpoint {
            transport: CatalogTransport::new(url.clone(), timeouts)?,
            url,
        })
    }

    fn metadata_url(&self) -> Url {
        self.url
            .join("metadata/")
            .unwrap_or_else(|_| self.url.clone())
    }

    fn targets_url(&self) -> Url {
        self.url
            .join("targets/")
            .unwrap_or_else(|_| self.url.clone())
    }
}

/// The TUF catalog client.
#[derive(Debug)]
pub struct CatalogClient {
    config: ClientConfig,
    endpoint: RwLock<Endpoint>,
    state: StateDir,
    view: RwLock<Option<Arc<View>>>,
    repo: RwLock<Option<Arc<Repository>>>,
    refresh_lock: tokio::sync::Mutex<()>,
}

impl CatalogClient {
    /// A client for `config`. Loads the cached view of an earlier run (if any) so revocations
    /// and the catalog are available before the first refresh. Does no network I/O.
    pub fn new(config: ClientConfig) -> Result<CatalogClient> {
        let endpoint = Endpoint::new(config.catalog_url.clone(), config.timeouts)?;
        let state = StateDir::new(&config.tuf_dir);
        let client = CatalogClient {
            config,
            endpoint: RwLock::new(endpoint),
            state,
            view: RwLock::new(None),
            repo: RwLock::new(None),
            refresh_lock: tokio::sync::Mutex::new(()),
        };
        client.load_cache();
        Ok(client)
    }

    fn load_cache(&self) {
        let Ok(record) = self.state.record() else {
            return;
        };
        let Some(Cached {
            catalog,
            revocations,
            packages,
        }) = self.state.cached(&record)
        else {
            return;
        };
        if let Ok(v) = View::build(
            &catalog,
            &revocations,
            packages,
            false,
            Some(record.refreshed_at.clone()),
            Some(record.expires.clone()),
            Vec::new(),
        ) {
            *self.view.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(v));
        }
    }

    /// The configuration (its `catalog_url` is the one the client was created with; see
    /// [`CatalogClient::catalog_url`]).
    pub fn config(&self) -> &ClientConfig {
        &self.config
    }

    /// The catalog URL in use.
    pub fn catalog_url(&self) -> Url {
        self.endpoint
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .url
            .clone()
    }

    /// Switch to another catalog URL (`settings.catalogUrl` changed). The pinned root, the
    /// datastore and the version floor stay: a mirror must serve the same signed metadata. The
    /// verified repository of the old URL is dropped (downloads need a refresh); the last view
    /// stays available. A no-op when the URL is unchanged.
    pub fn set_catalog_url(&self, catalog_url: &str) -> Result<()> {
        let url = parse_catalog_url(catalog_url)?;
        let mut ep = self.endpoint.write().unwrap_or_else(|e| e.into_inner());
        if ep.url == url {
            return Ok(());
        }
        *ep = Endpoint::new(url, self.config.timeouts)?;
        *self.repo.write().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }

    /// The current view (fresh or cached), if any.
    pub fn view(&self) -> Option<Arc<View>> {
        self.view.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn fresh_repo(&self) -> Result<Arc<Repository>> {
        self.repo
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(StoreError::NotRefreshed)
    }

    /// The root to start from: the pinned one, or tough's stored root when it is newer.
    fn trusted_root(&self) -> Result<Vec<u8>> {
        let shipped = std::fs::read(&self.config.root).map_err(|e| {
            StoreError::Config(format!(
                "pinned TUF root {}: {e}",
                self.config.root.display()
            ))
        })?;
        let pinned = read_root(&shipped).map_err(|e| {
            StoreError::Config(format!(
                "pinned TUF root {} is invalid: {e}",
                self.config.root.display()
            ))
        })?;
        if let Ok(stored) = std::fs::read(self.state.path().join("root.json")) {
            if let Ok(r) = read_root(&stored) {
                if r.signed.version > pinned.signed.version {
                    return Ok(stored);
                }
            }
        }
        Ok(shipped)
    }

    /// Run the TUF update workflow and re-index the catalog (see the module docs). The whole
    /// refresh is bounded by [`Timeouts::refresh`]: a mirror that stalls or trickles cannot hold
    /// it (and the refresh lock) open, so a later refresh can still bring new revocations.
    pub async fn refresh(&self) -> Result<RefreshReport> {
        let _g = self.refresh_lock.lock().await;
        let limit = self.config.timeouts.refresh;
        match tokio::time::timeout(limit, self.refresh_locked()).await {
            Ok(r) => r,
            Err(_) => Err(StoreError::Offline(format!(
                "slow retrieval: the catalog refresh did not finish within {limit:?}"
            ))),
        }
    }

    async fn refresh_locked(&self) -> Result<RefreshReport> {
        self.state.ensure()?;
        let root = self.trusted_root()?;
        let ep = self
            .endpoint
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let repo = RepositoryLoader::new(&root, ep.metadata_url(), ep.targets_url())
            .transport(ep.transport.clone())
            .limits(self.config.limits.tuf)
            .datastore(self.state.path())
            .expiration_enforcement(ExpirationEnforcement::Safe)
            .load()
            .await
            .map_err(classify)?;

        let record = self.state.record()?;
        let versions = versions_of(&repo);
        let role_keys = |role: tough::schema::RoleType| -> Vec<String> {
            let mut ids: Vec<String> = repo
                .root()
                .signed
                .roles
                .get(&role)
                .map(|r| r.keyids.iter().map(hex::encode).collect())
                .unwrap_or_default();
            ids.sort();
            ids
        };
        let (ts_keys, snap_keys) = (
            role_keys(tough::schema::RoleType::Timestamp),
            role_keys(tough::schema::RoleType::Snapshot),
        );
        if let Some(why) = record.floor(&ts_keys, &snap_keys).first_rollback(&versions) {
            return Err(StoreError::Rollback(why));
        }

        let catalog = self
            .fetch_target(&repo, CATALOG_TARGET, self.config.limits.max_catalog_bytes)
            .await?;
        let revocations = self
            .fetch_target(
                &repo,
                REVOCATIONS_TARGET,
                self.config.limits.max_revocations_bytes,
            )
            .await?;

        let mut warnings = Vec::new();
        let mut packages = Vec::new();
        let mut names: Vec<&TargetName> = repo.all_targets().map(|(n, _)| n).collect();
        names.sort_by(|a, b| a.raw().cmp(b.raw()));
        names.dedup_by(|a, b| a.raw() == b.raw());
        for name in names {
            if !name.raw().starts_with("packages/") {
                continue;
            }
            let Ok(t) = repo.targets().signed.find_target(name, false) else {
                continue;
            };
            match parse_custom(name.raw(), &t.custom) {
                Ok(custom) if t.length <= self.config.limits.max_package_bytes => {
                    packages.push(PackageTarget {
                        name: name.raw().to_owned(),
                        length: t.length,
                        sha256: hex::encode(&t.hashes.sha256),
                        custom,
                    });
                }
                Ok(_) => warnings.push(format!(
                    "{}: larger than {} bytes",
                    name.raw(),
                    self.config.limits.max_package_bytes
                )),
                Err(e) => warnings.push(format!("{}: {e}", name.raw())),
            }
        }

        let now = jiff::Timestamp::now().to_string();
        let expires = earliest_expiry(&repo).to_string();
        let view = View::build(
            &catalog,
            &revocations,
            packages.clone(),
            true,
            Some(now.clone()),
            Some(expires.clone()),
            warnings,
        )?;
        self.state.save(
            &versions,
            (&ts_keys, &snap_keys),
            &now,
            &expires,
            &Cached {
                catalog,
                revocations,
                packages,
            },
        )?;

        let providers = ProviderRefusals::new(
            self.config.shipped_provider_refusals.clone(),
            view.revocations.providers.clone(),
        );
        let report = RefreshReport {
            refreshed_at: now,
            expires,
            root_version: versions.root,
            timestamp_version: versions.timestamp,
            snapshot_version: versions.snapshot,
            targets_version: repo.targets().signed.version.get(),
            offered_plugins: 0,
            package_targets: view.packages.len(),
            warnings: view.warnings.clone(),
            revoked_installed: Vec::new(),
            providers: providers.entries().cloned().collect(),
        };
        *self.repo.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(repo));
        *self.view.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(view));
        let offered = self.catalog().map(|c| c.catalog.plugins.len()).unwrap_or(0);
        Ok(RefreshReport {
            offered_plugins: offered,
            ..report
        })
    }

    /// Forget the latest time tough has seen (`latest_known_time.json`), after the user fixed a
    /// clock that was set far ahead. Only a trusted client should offer this.
    pub fn reset_clock_floor(&self) -> Result<()> {
        let p = self.state.path().join("latest_known_time.json");
        match std::fs::remove_file(&p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(StoreError::io(format!("remove {}", p.display()), e)),
        }
    }

    async fn fetch_target(&self, repo: &Repository, name: &str, max: u64) -> Result<Vec<u8>> {
        let tn = TargetName::new(name)
            .map_err(|e| StoreError::Metadata(format!("target name {name}: {e}")))?;
        let target = repo
            .targets()
            .signed
            .find_target(&tn, false)
            .map_err(|_| StoreError::NotFound(format!("target {name}")))?;
        if target.length > max {
            return Err(StoreError::Integrity(format!(
                "{name} is signed with length {} (larger than the {max} bytes allowed)",
                target.length
            )));
        }
        let stream = repo
            .read_target(&tn)
            .await
            .map_err(classify)?
            .ok_or_else(|| StoreError::NotFound(format!("target {name}")))?;
        let bytes = stream.into_vec().await.map_err(classify)?;
        if bytes.len() as u64 != target.length
            || hex::encode(Sha256::digest(&bytes)) != hex::encode(&target.hashes.sha256)
        {
            return Err(StoreError::Integrity(format!(
                "{name} does not match its signed length and hash"
            )));
        }
        Ok(bytes)
    }

    /// Is this version offered to this install? `Ok` with its package target if so.
    fn check_offered<'v>(
        &self,
        view: &'v View,
        entry: &CatalogEntry,
        v: &CatalogVersion,
    ) -> Result<&'v PackageTarget> {
        let name = package_target(&entry.id, &v.version);
        let pt = view.packages.get(&name).ok_or_else(|| {
            StoreError::NotFound(format!(
                "{} {} (no signed package target)",
                entry.id, v.version
            ))
        })?;
        if !consistent(v, &pt.custom) {
            return Err(StoreError::Metadata(format!(
                "{} {}: catalog entry disagrees with the signed target metadata",
                entry.id, v.version
            )));
        }
        if !pt.custom.api.matches(&self.config.host_api) {
            return Err(StoreError::Incompatible {
                id: entry.id.to_string(),
                version: v.version.to_string(),
                api: pt.custom.api.to_string(),
                host: self.config.host_api.to_string(),
            });
        }
        if let Some(r) = view.revocations.find(entry.id.as_str(), &v.version) {
            return Err(StoreError::Revoked {
                id: entry.id.to_string(),
                version: v.version.to_string(),
                reason: r.reason.clone(),
            });
        }
        if !pt.custom.offered(&self.config.install_seed) {
            return Err(StoreError::NotOffered {
                id: entry.id.to_string(),
                version: v.version.to_string(),
            });
        }
        Ok(pt)
    }

    /// The catalog filtered to versions this install is offered.
    pub fn catalog(&self) -> Result<CatalogView> {
        let view = self.view().ok_or(StoreError::NotRefreshed)?;
        let mut plugins = Vec::new();
        for e in &view.catalog.plugins {
            let mut versions: Vec<CatalogVersion> = e
                .versions
                .iter()
                .filter(|v| self.check_offered(&view, e, v).is_ok())
                .cloned()
                .collect();
            if versions.is_empty() {
                continue;
            }
            versions.sort_by(|a, b| b.version.cmp(&a.version));
            plugins.push(CatalogEntry {
                versions,
                ..e.clone()
            });
        }
        Ok(CatalogView {
            catalog: Catalog {
                catalog_version: view.catalog.catalog_version,
                plugins,
            },
            fresh: view.fresh,
            refreshed_at: view.refreshed_at.clone(),
        })
    }

    /// Offered entries matching a search (case-insensitive substring of id, name, description or
    /// an author; optional exact category).
    pub fn search(&self, query: &str, category: Option<&str>) -> Result<Vec<CatalogEntry>> {
        Ok(self
            .catalog()?
            .catalog
            .plugins
            .into_iter()
            .filter(|e| e.matches_search(query, category))
            .collect())
    }

    /// The offer for `id` at `version`, or at the newest offered version.
    pub fn resolve(&self, id: &str, version: Option<&Version>) -> Result<Offer> {
        let view = self.view().ok_or(StoreError::NotRefreshed)?;
        let entry = view
            .catalog
            .get(id)
            .ok_or_else(|| StoreError::NotFound(id.to_owned()))?;
        let (cv, pt) = match version {
            Some(want) => {
                let cv = entry
                    .versions
                    .iter()
                    .find(|v| &v.version == want)
                    .ok_or_else(|| StoreError::NotFound(format!("{id} {want}")))?;
                (cv, self.check_offered(&view, entry, cv)?)
            }
            None => {
                let mut sorted: Vec<&CatalogVersion> = entry.versions.iter().collect();
                sorted.sort_by(|a, b| b.version.cmp(&a.version));
                let mut first_err = None;
                let mut found = None;
                for cv in sorted {
                    match self.check_offered(&view, entry, cv) {
                        Ok(pt) => {
                            found = Some((cv, pt));
                            break;
                        }
                        Err(e) => {
                            first_err.get_or_insert(e);
                        }
                    }
                }
                match found {
                    Some(f) => f,
                    None => {
                        return Err(first_err.unwrap_or_else(|| StoreError::NotFound(id.to_owned())))
                    }
                }
            }
        };
        Ok(offer_of(entry, cv, pt))
    }

    /// Download and verify `id`@`version` without applying rollout or revocations (for callers
    /// that apply those policies themselves, like hostd's registry). The version must be listed
    /// in the catalog with a consistent signed package target; TUF length and hashes, the strict
    /// package reader and the manifest/target-metadata match all apply.
    pub async fn download_target(&self, id: &str, version: &Version) -> Result<VerifiedPackage> {
        let repo = self.fresh_repo()?;
        let view = self.view().ok_or(StoreError::NotRefreshed)?;
        let entry = view
            .catalog
            .get(id)
            .ok_or_else(|| StoreError::NotFound(id.to_owned()))?;
        let cv = entry
            .versions
            .iter()
            .find(|v| &v.version == version)
            .ok_or_else(|| StoreError::NotFound(format!("{id} {version}")))?;
        let pt = view
            .packages
            .get(&package_target(&entry.id, version))
            .ok_or_else(|| {
                StoreError::NotFound(format!("{id} {version} (no signed package target)"))
            })?;
        if !consistent(cv, &pt.custom) {
            return Err(StoreError::Metadata(format!(
                "{id} {version}: catalog entry disagrees with the signed target metadata"
            )));
        }
        let offer = offer_of(entry, cv, pt);
        let bytes = self
            .fetch_target(&repo, &pt.name, self.config.limits.max_package_bytes)
            .await?;
        let package = verify_package(&bytes, &pt.sha256, &pt.custom)?;
        check_preview(&offer, &package)?;
        Ok(VerifiedPackage {
            offer,
            package,
            bytes,
        })
    }
}

fn offer_of(entry: &CatalogEntry, cv: &CatalogVersion, pt: &PackageTarget) -> Offer {
    let c = &pt.custom;
    Offer {
        id: entry.id.clone(),
        version: cv.version.clone(),
        name: entry.name.clone(),
        description: entry.description.clone(),
        authors: entry.authors.clone(),
        categories: entry.categories.clone(),
        icon: entry.icon.clone(),
        target: pt.name.clone(),
        length: pt.length,
        sha256: pt.sha256.clone(),
        custom: c.clone(),
        consent: ConsentPreview {
            robustness: c.robustness,
            layers: c.layers,
            permissions: c.permissions.clone(),
            network: c.network.clone(),
            media: cv.media.clone(),
            api: c.api.clone(),
        },
    }
}

impl CatalogClient {
    /// Download the offer's package through TUF and verify it (module docs). The offer is checked
    /// again against the current view (still published with the same hash, still offered, not
    /// revoked).
    pub async fn download_and_verify(&self, offer: &Offer) -> Result<VerifiedPackage> {
        let repo = self.fresh_repo()?;
        let current = self.resolve(offer.id.as_str(), Some(&offer.version))?;
        if current.sha256 != offer.sha256
            || current.length != offer.length
            || current.custom != offer.custom
        {
            return Err(StoreError::Metadata(format!(
                "{} {} changed in the catalog since it was resolved; resolve it again",
                offer.id, offer.version
            )));
        }
        let bytes = self
            .fetch_target(&repo, &offer.target, self.config.limits.max_package_bytes)
            .await?;
        let package = verify_package(&bytes, &offer.sha256, &offer.custom)?;
        check_preview(&current, &package)?;
        Ok(VerifiedPackage {
            offer: current,
            package,
            bytes,
        })
    }

    /// Download and verify a package target regardless of rollout and revocation (what
    /// `bathys-catalog verify` checks for every published package).
    pub async fn fetch_package(&self, target: &PackageTarget) -> Result<Package> {
        let repo = self.fresh_repo()?;
        let bytes = self
            .fetch_target(&repo, &target.name, self.config.limits.max_package_bytes)
            .await?;
        verify_package(&bytes, &target.sha256, &target.custom)
    }

    /// Download any target of the fresh repository (icons, index files) with TUF checks.
    pub async fn fetch(&self, name: &str, max: u64) -> Result<Vec<u8>> {
        let repo = self.fresh_repo()?;
        self.fetch_target(&repo, name, max).await
    }

    /// The revocation list and provider refusals in force.
    pub fn revocations(&self) -> RevocationState {
        let view = self.view();
        let list = view
            .as_ref()
            .map(|v| v.revocations.clone())
            .unwrap_or_default();
        let providers = Arc::new(ProviderRefusals::new(
            self.config.shipped_provider_refusals.clone(),
            list.providers.clone(),
        ));
        RevocationState {
            verified: view.is_some(),
            fresh: view.as_ref().is_some_and(|v| v.fresh),
            list,
            providers,
        }
    }
}

/// The consent preview shown before the download (§4) must be what the verified manifest says:
/// the custom metadata covers id, version, api, permissions, network, layers and robustness
/// ([`verify_package`]); the media sources come from `catalog.json` and are checked here.
fn check_preview(offer: &Offer, pkg: &Package) -> Result<()> {
    if offer.consent.media != CatalogMedia::of(&pkg.manifest().media) {
        return Err(StoreError::Metadata(format!(
            "{} {}: the catalog's media sources differ from the package manifest's",
            offer.id, offer.version
        )));
    }
    Ok(())
}

/// Check downloaded `.bpk` bytes against their target: SHA-256, the strict package reader, and
/// the manifest against the custom metadata (§9.2).
pub fn verify_package(bytes: &[u8], sha256: &str, custom: &TargetCustom) -> Result<Package> {
    if hex::encode(Sha256::digest(bytes)) != sha256 {
        return Err(StoreError::Integrity(
            "package bytes do not match the signed hash".into(),
        ));
    }
    let pkg = Package::open(bytes)?;
    custom.verify_manifest(pkg.manifest())?;
    Ok(pkg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom_json() -> HashMap<String, Value> {
        let v = serde_json::json!({
            "id": "io.github.test.hello", "version": "1.0.0", "api": "^1.1", "permissions": [], "network": [],
            "robustness": "outsideSteam", "layers": [], "sourceCommit": "0123456789abcdef0123456789abcdef01234567",
            "review": {"reportTarget": "r.json", "approvedBy": "maint", "date": "2026-01-01"},
            "rollout": {"percent": 100, "since": "2026-01-01"}
        });
        v.as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    #[test]
    fn custom_metadata_is_strict() {
        let name = "packages/io.github.test.hello/io.github.test.hello-1.0.0.bpk";
        parse_custom(name, &custom_json()).unwrap();
        assert!(
            parse_custom("packages/x/y.bpk", &custom_json()).is_err(),
            "name must match id and version"
        );
        let mut extra = custom_json();
        extra.insert("more".into(), Value::Bool(true));
        assert!(parse_custom(name, &extra).is_err());
        let mut missing = custom_json();
        missing.remove("layers");
        assert!(parse_custom(name, &missing).is_err());
        let mut review = custom_json();
        review.insert("review".into(), serde_json::json!({"reportTarget": "r", "approvedBy": "m", "date": "2026-01-01", "x": 1}));
        assert!(parse_custom(name, &review).is_err());
        let mut pct = custom_json();
        pct.insert(
            "rollout".into(),
            serde_json::json!({"percent": 101, "since": "2026-01-01"}),
        );
        assert!(parse_custom(name, &pct).is_err());
        let mut dup = custom_json();
        dup.insert(
            "permissions".into(),
            serde_json::json!(["storage", "storage"]),
        );
        assert!(parse_custom(name, &dup).is_err());
        let mut rob = custom_json();
        rob.insert("robustness".into(), Value::String("mayPause".into()));
        assert!(
            parse_custom(name, &rob).is_err(),
            "robustness must follow layers"
        );
    }
}
