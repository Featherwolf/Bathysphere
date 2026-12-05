// SPDX-License-Identifier: MIT
//! Store and catalog types (§9.1) and staged rollout (§9.2).
//!
//! * [`Catalog`] / [`CatalogEntry`]: `targets/index/catalog.json`.
//! * [`Revocations`] — `targets/index/revocations.json`.
//! * [`TargetCustom`] — TUF target custom metadata of a `.bpk`.
//! * [`in_rollout`] — the staged rollout rule, exactly as specified.
//! * Target paths: [`CATALOG_TARGET`], [`REVOCATIONS_TARGET`], [`package_target`], [`icon_target`].

use semver::{Comparator, Op, Prerelease, Version, VersionReq};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::layers::{LayerSet, Robustness};
use crate::manifest::{ActionDecl, Manifest, Permission, PluginId, RouteDef, SteamWrite, Upstream};

/// TUF target name of the catalog index.
pub const CATALOG_TARGET: &str = "index/catalog.json";
/// TUF target name of the revocation list.
pub const REVOCATIONS_TARGET: &str = "index/revocations.json";
/// TUF delegation that signs `packages/*`.
pub const PLUGINS_DELEGATION: &str = "plugins";
/// The only `catalogVersion`.
pub const CATALOG_VERSION: u32 = 1;
/// Length of `rollout.installSeed` in bytes (64 hex characters).
pub const INSTALL_SEED_BYTES: usize = 32;

/// File types a package may hold under `assets/` (§3.1): images (png, jpg, jpeg, webp), json,
/// cube (3D LUT) and txt. Anything else there (a ReShade `.fx`, a script, an archive) refuses the
/// package.
pub const ASSET_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "json", "cube", "txt"];

/// Most bytes all files under `assets/` may hold together (§3.1).
pub const MAX_ASSETS_BYTES: u64 = 20 * 1024 * 1024;

/// Check the `assets/` part of a package's file list (§3.1): every regular file under `assets/`
/// has one of [`ASSET_EXTENSIONS`] (compared exactly), and their sizes add up to at most
/// [`MAX_ASSETS_BYTES`]. `files` are `(path, size)` of the package's regular files, paths as in
/// the archive without a leading `./`. Returns the first problem.
pub fn check_package_assets<'a>(files: impl IntoIterator<Item = (&'a str, u64)>) -> Result<(), String> {
    let mut total: u64 = 0;
    for (path, size) in files {
        let Some(rest) = path.strip_prefix("assets/") else { continue };
        let ext = rest.rsplit_once('.').filter(|(stem, _)| !stem.is_empty() && !stem.ends_with('/'));
        match ext {
            Some((_, ext)) if ASSET_EXTENSIONS.contains(&ext) => {}
            _ => return Err(format!("`{path}`: files under assets/ must end in .{} (§3.1)", ASSET_EXTENSIONS.join(", ."))),
        }
        total = total.saturating_add(size);
        if total > MAX_ASSETS_BYTES {
            return Err(format!("assets/ holds more than {} MiB", MAX_ASSETS_BYTES / (1024 * 1024)));
        }
    }
    Ok(())
}

/// `packages/<id>/<id>-<version>.bpk`.
pub fn package_target(id: &PluginId, version: &Version) -> String {
    format!("packages/{id}/{id}-{version}.bpk")
}

/// `icons/<id>.png`.
pub fn icon_target(id: &PluginId) -> String {
    format!("icons/{id}.png")
}

// ---------------------------------------------------------------------------------------------
// Catalog
// ---------------------------------------------------------------------------------------------

/// `targets/index/catalog.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    /// Always [`CATALOG_VERSION`].
    pub catalog_version: u32,
    /// All plugins.
    pub plugins: Vec<CatalogEntry>,
}

/// One plugin in the catalog: id, name, description, authors, categories, icon target, versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    /// Plugin id.
    pub id: PluginId,
    /// Name (from the newest version's manifest).
    pub name: String,
    /// Description.
    pub description: String,
    /// Authors.
    #[serde(default)]
    pub authors: Vec<String>,
    /// Categories.
    #[serde(default)]
    pub categories: Vec<String>,
    /// Icon target ([`icon_target`]), if the plugin has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Published versions, newest first.
    pub versions: Vec<CatalogVersion>,
}

/// One published version in [`CatalogEntry::versions`] (a summary of its [`TargetCustom`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogVersion {
    /// Version.
    pub version: Version,
    /// Host API range.
    pub api: VersionReq,
    /// Robustness label.
    pub robustness: Robustness,
    /// Permissions requested.
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// Network hosts (object entries flattened to their `host`).
    #[serde(default)]
    pub network: Vec<String>,
    /// The manifest's `media`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<CatalogMedia>,
    /// The manifest has a `backend` (Phase D).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub backend: bool,
    /// The manifest's `programs` (Phase D).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<String>,
    /// The manifest's `actions` (Phase D).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionDecl>,
    /// The manifest's `steamWrites` (Phase D).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steam_writes: Vec<SteamWrite>,
    /// The manifest's `contributes.routes` (Phase D).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<RouteDef>,
    /// The manifest's `upstream` (Phase D).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<Upstream>,
}

/// The manifest's `media` as the catalog shows it (§9.1).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogMedia {
    /// Image sources (hostnames or `@group`s).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// Video sources.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub video: Vec<String>,
}

impl CatalogMedia {
    /// The catalog view of a manifest's `media` (`None` when it has none).
    pub fn of(m: &crate::manifest::Media) -> Option<CatalogMedia> {
        (!m.is_empty()).then(|| CatalogMedia {
            images: m.images.iter().map(|s| s.as_str().to_owned()).collect(),
            video: m.video.iter().map(|s| s.as_str().to_owned()).collect(),
        })
    }
}

/// The manifest's network hosts, object entries flattened to their `host` (§9.1).
pub fn flat_network(m: &Manifest) -> Vec<String> {
    m.network.iter().map(|h| h.host.clone()).collect()
}

/// Problems in catalog data.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// Unsupported `catalogVersion`.
    #[error("unsupported catalogVersion {0}")]
    CatalogVersion(u32),
    /// A field is invalid.
    #[error("{field}: {reason}")]
    Invalid {
        /// Field path.
        field: String,
        /// Why.
        reason: String,
    },
    /// Target metadata disagrees with the package manifest.
    #[error("target metadata `{field}` does not match the package manifest")]
    Mismatch {
        /// Field name.
        field: &'static str,
    },
    /// Bad install seed.
    #[error("install seed must be {INSTALL_SEED_BYTES} bytes as lowercase hex")]
    InstallSeed,
}

fn invalid(field: impl Into<String>, reason: impl Into<String>) -> StoreError {
    StoreError::Invalid { field: field.into(), reason: reason.into() }
}

impl Catalog {
    /// Parse and check `catalog.json`: UTF-8 JSON with no member named twice in one object
    /// ([`crate::strict::find_duplicate_key`]), the [`Catalog`] shape, then [`Catalog::validate`].
    pub fn parse(bytes: &[u8]) -> Result<Catalog, StoreError> {
        let text = std::str::from_utf8(bytes).map_err(|_| invalid("catalog.json", "not UTF-8"))?;
        match crate::strict::find_duplicate_key(text) {
            Err(e) => return Err(invalid("catalog.json", e.to_string())),
            Ok(Some(dup)) => return Err(invalid(dup.pointer, "member appears twice")),
            Ok(None) => {}
        }
        let catalog: Catalog = serde_json::from_str(text).map_err(|e| invalid("catalog.json", e.to_string()))?;
        catalog.validate()?;
        Ok(catalog)
    }

    /// Check version, unique ids, non-empty unique version lists.
    pub fn validate(&self) -> Result<(), StoreError> {
        if self.catalog_version != CATALOG_VERSION {
            return Err(StoreError::CatalogVersion(self.catalog_version));
        }
        let mut ids = std::collections::HashSet::new();
        for (i, p) in self.plugins.iter().enumerate() {
            if !ids.insert(p.id.as_str()) {
                return Err(invalid(format!("plugins[{i}].id"), format!("`{}` listed twice", p.id)));
            }
            if p.versions.is_empty() {
                return Err(invalid(format!("plugins[{i}].versions"), "must list at least one version"));
            }
            let mut seen = std::collections::HashSet::new();
            for (j, v) in p.versions.iter().enumerate() {
                if !seen.insert(&v.version) {
                    return Err(invalid(format!("plugins[{i}].versions[{j}]"), format!("{} listed twice", v.version)));
                }
                for (k, h) in v.network.iter().enumerate() {
                    if let Err(reason) = crate::rules::check_hostname(h) {
                        return Err(invalid(format!("plugins[{i}].versions[{j}].network[{k}]"), reason));
                    }
                }
                if let Some(m) = &v.media {
                    for (list, name) in [(&m.images, "images"), (&m.video, "video")] {
                        for (k, src) in list.iter().enumerate() {
                            let ok = match src.strip_prefix('@') {
                                Some(g) => !g.is_empty() && g.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                                None => crate::rules::is_hostname(src),
                            };
                            if !ok {
                                return Err(invalid(
                                    format!("plugins[{i}].versions[{j}].media.{name}[{k}]"),
                                    "must be a hostname or an `@group`",
                                ));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Find a plugin.
    pub fn get(&self, id: &str) -> Option<&CatalogEntry> {
        self.plugins.iter().find(|p| p.id == id)
    }
}

impl CatalogEntry {
    /// The newest version whose `api` range accepts `host_api` and that `offered` allows (e.g.
    /// rollout and revocation filters).
    pub fn newest_compatible(&self, host_api: &Version, mut offered: impl FnMut(&CatalogVersion) -> bool) -> Option<&CatalogVersion> {
        self.versions.iter().filter(|v| v.api.matches(host_api) && offered(v)).max_by(|a, b| a.version.cmp(&b.version))
    }

    /// Does this entry match a store search (case-insensitive substring of id, name,
    /// description or an author; optional exact category)?
    pub fn matches_search(&self, q: &str, category: Option<&str>) -> bool {
        if let Some(c) = category {
            if !self.categories.iter().any(|x| x == c) {
                return false;
            }
        }
        let q = q.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        std::iter::once(self.id.as_str())
            .chain([self.name.as_str(), self.description.as_str()])
            .chain(self.authors.iter().map(String::as_str))
            .any(|s| s.to_lowercase().contains(&q))
    }
}

// ---------------------------------------------------------------------------------------------
// Revocations
// ---------------------------------------------------------------------------------------------

/// What to do with a revoked version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RevocationAction {
    /// Disable it (data kept, user told).
    Disable,
    /// Uninstall it.
    Uninstall,
}

/// One revocation: `{"id", "versions": "<semver range>", "reason", "action"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revocation {
    /// Plugin id.
    pub id: PluginId,
    /// Revoked versions.
    pub versions: VersionReq,
    /// Shown to the user.
    pub reason: String,
    /// Action.
    pub action: RevocationAction,
}

impl Revocation {
    /// Does this revocation cover `id`@`version`? Pre-releases inside the range are covered too
    /// (see [`range_contains`]).
    pub fn covers(&self, id: &str, version: &Version) -> bool {
        self.id == id && range_contains(&self.versions, version)
    }
}

/// Longest revocation `reason`, in characters.
pub const MAX_REVOCATION_REASON_CHARS: usize = 300;

/// Is `s` a Hw1 `ProviderName` (`^[a-z0-9][a-z0-9-]{0,31}$`, `schemas/hw1.xml`)?
pub fn is_provider_name(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=32).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// One `providers` entry of `revocations.json`: hostd refuses Hw1 provider `name` at versions in
/// `versions` (§4 Revocation, §11.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRevocation {
    /// The provider's `ProviderName` ([`is_provider_name`]), compared exactly.
    pub name: String,
    /// `ProviderVersion` range.
    pub versions: VersionReq,
    /// Shown on the removal card.
    pub reason: String,
}

impl ProviderRevocation {
    /// Does this entry refuse `name`@`version`? Pre-releases inside the range are covered too.
    pub fn covers(&self, name: &str, version: &Version) -> bool {
        self.name == name && range_contains(&self.versions, version)
    }
}

/// `targets/index/revocations.json` (§9.1): plugin versions to disable or uninstall, and Hw1
/// provider versions hostd refuses. Decoding is strict ([`Revocations::validate`]): a list the
/// client cannot read must not silently revoke less.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Revocations {
    /// Revoked versions.
    pub revoked: Vec<Revocation>,
    /// Refused provider versions (absent when there are none).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<ProviderRevocation>,
}

impl<'de> Deserialize<'de> for Revocations {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            revoked: Vec<Revocation>,
            #[serde(default)]
            providers: Vec<ProviderRevocation>,
        }
        let raw: Raw = crate::strict::deserialize_object(d)?;
        let r = Revocations { revoked: raw.revoked, providers: raw.providers };
        r.validate().map_err(serde::de::Error::custom)?;
        Ok(r)
    }
}

fn check_reason(at: &str, r: &str) -> Result<(), String> {
    if r.trim().is_empty() {
        return Err(format!("{at}.reason is blank"));
    }
    if r.chars().count() > MAX_REVOCATION_REASON_CHARS {
        return Err(format!("{at}.reason is longer than {MAX_REVOCATION_REASON_CHARS} characters"));
    }
    if crate::rules::has_control(r) {
        return Err(format!("{at}.reason holds control characters"));
    }
    Ok(())
}

impl Revocations {
    /// Parse and check `revocations.json`.
    pub fn parse(bytes: &[u8]) -> Result<Revocations, String> {
        let text = std::str::from_utf8(bytes).map_err(|_| "revocations.json: not UTF-8".to_owned())?;
        if let Some(dup) = crate::strict::find_duplicate_key(text).map_err(|e| format!("revocations.json: {e}"))? {
            return Err(format!("revocations.json: member `{}` appears twice", dup.pointer));
        }
        serde_json::from_str(text).map_err(|e| format!("revocations.json: {e}"))
    }

    /// The rules the types do not carry: every `reason` is 1–300 characters without control
    /// characters and not blank; every provider `name` is a `ProviderName`.
    pub fn validate(&self) -> Result<(), String> {
        for (i, r) in self.revoked.iter().enumerate() {
            check_reason(&format!("revoked[{i}]"), &r.reason)?;
        }
        for (i, p) in self.providers.iter().enumerate() {
            if !is_provider_name(&p.name) {
                return Err(format!("providers[{i}].name must match ^[a-z0-9][a-z0-9-]{{0,31}}$"));
            }
            check_reason(&format!("providers[{i}]"), &p.reason)?;
        }
        Ok(())
    }

    /// The entry refusing provider `name`@`version`, if any.
    pub fn find_provider(&self, name: &str, version: &Version) -> Option<&ProviderRevocation> {
        self.providers.iter().find(|p| p.covers(name, version))
    }

    /// The strongest revocation covering `id`@`version` (`uninstall` beats `disable`).
    pub fn find(&self, id: &str, version: &Version) -> Option<&Revocation> {
        self.revoked.iter().filter(|r| r.covers(id, version)).max_by_key(|r| r.action)
    }

    /// Is `id`@`version` revoked?
    pub fn is_revoked(&self, id: &str, version: &Version) -> bool {
        self.find(id, version).is_some()
    }
}

/// Does `req` contain `v`, comparing by semver precedence only?
///
/// Unlike [`VersionReq::matches`], a pre-release is not excluded just because no comparator
/// names the same `major.minor.patch` with a pre-release: for revocations, `<1.2.1` must also
/// cover `1.2.1-beta.1` and `1.0.0-rc.1` (fail closed). Each comparator is turned into a
/// `[lower, upper)` interval exactly as Cargo/semver define it, then compared by precedence.
pub fn range_contains(req: &VersionReq, v: &Version) -> bool {
    req.comparators.iter().all(|c| comparator_contains(c, v))
}

fn ver(major: u64, minor: u64, patch: u64) -> Version {
    Version::new(major, minor, patch)
}

/// Strip build metadata (ignored for precedence).
fn precedence(v: &Version) -> Version {
    let mut v = v.clone();
    v.build = semver::BuildMetadata::EMPTY;
    v
}

/// `M.m.p-0`: the lowest version with that `major.minor.patch` (every pre-release of `M.m.p` is
/// ≥ it). Used as an inclusive lower bound (so pre-releases of the bound are covered) and as an
/// exclusive upper bound (so no pre-release of the next version slips under it).
fn lowest(major: u64, minor: u64, patch: u64) -> Version {
    let mut v = ver(major, minor, patch);
    v.pre = Prerelease::new("0").unwrap_or(Prerelease::EMPTY);
    v
}

/// The lowest version above every `maj[.mi[.pa]].*`: bump the last given part, carrying into the
/// part before it when that overflows `u64` (`1.18446744073709551615` is followed by `2.0.0`).
/// `None` means there is none: the bound is +∞. Components are `u64` in semver, so a range like
/// `>1.18446744073709551615` must not overflow (it would panic, or wrap and cover `1.0.0`).
fn next_after(maj: u64, mi: Option<u64>, pa: Option<u64>) -> Option<Version> {
    let by_patch = match (mi, pa) {
        (Some(mi), Some(pa)) => pa.checked_add(1).map(|p| lowest(maj, mi, p)),
        _ => None,
    };
    let by_minor = || mi.and_then(|mi| mi.checked_add(1)).map(|m| lowest(maj, m, 0));
    let by_major = || maj.checked_add(1).map(|m| lowest(m, 0, 0));
    by_patch.or_else(by_minor).or_else(by_major)
}

/// `v < hi`, where `None` is +∞.
fn below(v: &Version, hi: Option<Version>) -> bool {
    hi.is_none_or(|h| *v < h)
}

fn comparator_contains(c: &Comparator, v: &Version) -> bool {
    let v = &precedence(v);
    let maj = c.major;
    let exact = || {
        let mut x = ver(maj, c.minor.unwrap_or(0), c.patch.unwrap_or(0));
        x.pre = c.pre.clone();
        x
    };
    // Lower bound of a partial version `maj[.min[.patch]]` (with any pre-release of that version).
    let lower_partial = || match (c.minor, c.patch) {
        (Some(mi), Some(pa)) => {
            let mut x = ver(maj, mi, pa);
            x.pre = c.pre.clone();
            if x.pre.is_empty() {
                // Include pre-releases of the lower bound itself (fail closed for revocation).
                x = lowest(maj, mi, pa);
            }
            x
        }
        (Some(mi), None) => lowest(maj, mi, 0),
        _ => lowest(maj, 0, 0),
    };
    // Exclusive upper bound after bumping the last given part (`None` = no upper bound).
    let upper_bump = || match (c.minor, c.patch) {
        (Some(mi), Some(pa)) => next_after(maj, Some(mi), Some(pa)),
        (Some(mi), None) => next_after(maj, Some(mi), None),
        _ => next_after(maj, None, None),
    };
    match c.op {
        // `=1.2.3` (or `=1.2.3-rc.1`) covers exactly that version; `=1.2` is `1.2.*`.
        Op::Exact => match (c.minor, c.patch) {
            (Some(_), Some(_)) => *v == exact(),
            _ => *v >= lower_partial() && below(v, upper_bump()),
        },
        Op::Greater => match (c.minor, c.patch) {
            (Some(_), Some(_)) => *v > exact(),
            // Nothing lies above `MAX.MAX.*`.
            _ => upper_bump().is_some_and(|hi| *v >= hi),
        },
        Op::GreaterEq => *v >= lower_partial(),
        Op::Less => match (c.minor, c.patch) {
            (Some(_), Some(_)) => *v < exact(),
            (Some(mi), None) => *v < ver(maj, mi, 0),
            _ => *v < ver(maj, 0, 0),
        },
        Op::LessEq => match (c.minor, c.patch) {
            (Some(_), Some(_)) => *v <= exact(),
            _ => below(v, upper_bump()),
        },
        Op::Tilde => {
            let lo = lower_partial();
            let hi = match c.minor {
                Some(mi) => next_after(maj, Some(mi), None),
                None => next_after(maj, None, None),
            };
            *v >= lo && below(v, hi)
        }
        Op::Caret => {
            let lo = lower_partial();
            let hi = match (c.minor, c.patch) {
                _ if maj > 0 => next_after(maj, None, None),
                (Some(mi), _) if mi > 0 => next_after(0, Some(mi), None),
                (Some(0), Some(pa)) => next_after(0, Some(0), Some(pa)),
                (Some(_), None) => Some(lowest(0, 1, 0)),
                _ => Some(lowest(1, 0, 0)),
            };
            *v >= lo && below(v, hi)
        }
        Op::Wildcard => *v >= lower_partial() && below(v, upper_bump()),
        // `semver::Op` is non-exhaustive; an operator we do not know matches nothing in a
        // positive sense, so treat it as covering (fail closed for revocations).
        _ => true,
    }
}

// ---------------------------------------------------------------------------------------------
// Target custom metadata
// ---------------------------------------------------------------------------------------------

/// `review` of [`TargetCustom`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    /// TUF target (or CI artifact name) of the review report.
    pub report_target: String,
    /// Maintainer who approved.
    pub approved_by: String,
    /// Approval date, `YYYY-MM-DD`.
    pub date: String,
}

/// `rollout` of [`TargetCustom`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rollout {
    /// Percentage of installs offered this version, 0–100.
    pub percent: u8,
    /// When the current percentage took effect, `YYYY-MM-DD` or RFC 3339.
    pub since: String,
}

/// Custom metadata of a `.bpk` target in TUF `targets`/`plugins` metadata (§9.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetCustom {
    /// Plugin id.
    pub id: PluginId,
    /// Version.
    pub version: Version,
    /// Host API range.
    pub api: VersionReq,
    /// Permissions.
    pub permissions: Vec<Permission>,
    /// Network hosts.
    pub network: Vec<String>,
    /// Robustness label.
    pub robustness: Robustness,
    /// Declared layers.
    pub layers: LayerSet,
    /// The manifest has a `backend` (Phase D).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub backend: bool,
    /// The manifest's `programs` (Phase D).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<String>,
    /// The manifest's `actions` (Phase D).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionDecl>,
    /// The manifest's `steamWrites` (Phase D).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steam_writes: Vec<SteamWrite>,
    /// The manifest's `contributes.routes` (Phase D).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<RouteDef>,
    /// The manifest's `upstream` (Phase D).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<Upstream>,
    /// Git commit the package was built from (40 or 64 lowercase hex).
    pub source_commit: String,
    /// Review record.
    pub review: Review,
    /// Staged rollout.
    pub rollout: Rollout,
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 10
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
        && (b.len() == 10 || b[10] == b'T')
}

impl TargetCustom {
    /// Describe a package from its manifest (what `bathys-catalog` writes).
    pub fn from_manifest(m: &Manifest, source_commit: impl Into<String>, review: Review, rollout: Rollout) -> TargetCustom {
        TargetCustom {
            id: m.id.clone(),
            version: m.version.clone(),
            api: m.api.clone(),
            permissions: m.permissions.clone(),
            network: flat_network(m),
            robustness: m.robustness(),
            layers: m.declared_layers(),
            backend: m.backend.is_some(),
            programs: m.programs.clone(),
            actions: m.actions.clone(),
            steam_writes: m.steam_writes.clone(),
            routes: m.contributes.routes.clone(),
            upstream: m.upstream.clone(),
            source_commit: source_commit.into(),
            review,
            rollout,
        }
    }

    /// Field checks: `sourceCommit` hex, network hosts (§3.2 rules), `rollout.percent` ≤ 100,
    /// dates, non-blank review fields, robustness consistent with layers.
    pub fn validate(&self) -> Result<(), StoreError> {
        let c = &self.source_commit;
        if !(crate::rules::is_lower_hex(c, 40) || crate::rules::is_lower_hex(c, 64)) {
            return Err(invalid("sourceCommit", "must be a 40- or 64-character lowercase hex commit id"));
        }
        for (i, h) in self.network.iter().enumerate() {
            if let Err(reason) = crate::rules::check_hostname(h) {
                return Err(invalid(format!("network[{i}]"), reason));
            }
        }
        if self.rollout.percent > 100 {
            return Err(invalid("rollout.percent", "must be 0 to 100"));
        }
        if !is_date(&self.rollout.since) {
            return Err(invalid("rollout.since", "must be YYYY-MM-DD or an RFC 3339 time"));
        }
        if !is_date(&self.review.date) {
            return Err(invalid("review.date", "must be YYYY-MM-DD"));
        }
        if self.review.approved_by.trim().is_empty() || self.review.report_target.trim().is_empty() {
            return Err(invalid("review", "approvedBy and reportTarget are required"));
        }
        if Robustness::of_layers(self.layers) != self.robustness {
            return Err(invalid("robustness", "does not match layers"));
        }
        Ok(())
    }

    /// §9.2: the package manifest's id and version must match this metadata. The other fields
    /// the store shows before download (api, permissions, network, robustness, layers, and Phase
    /// D's backend, programs, actions, steamWrites, routes and upstream) must match too, so a consent prompt never
    /// shows less than the package asks for.
    pub fn verify_manifest(&self, m: &Manifest) -> Result<(), StoreError> {
        fn same_set<T: Ord + Clone>(a: &[T], b: &[T]) -> bool {
            let mut a = a.to_vec();
            let mut b = b.to_vec();
            a.sort();
            b.sort();
            a == b
        }
        if self.id != m.id {
            return Err(StoreError::Mismatch { field: "id" });
        }
        if self.version != m.version {
            return Err(StoreError::Mismatch { field: "version" });
        }
        if self.api != m.api {
            return Err(StoreError::Mismatch { field: "api" });
        }
        if !same_set(&self.permissions, &m.permissions) {
            return Err(StoreError::Mismatch { field: "permissions" });
        }
        if !same_set(&self.network, &flat_network(m)) {
            return Err(StoreError::Mismatch { field: "network" });
        }
        if self.layers != m.declared_layers() {
            return Err(StoreError::Mismatch { field: "layers" });
        }
        if self.robustness != m.robustness() {
            return Err(StoreError::Mismatch { field: "robustness" });
        }
        if self.backend != m.backend.is_some() {
            return Err(StoreError::Mismatch { field: "backend" });
        }
        if !same_set(&self.programs, &m.programs) {
            return Err(StoreError::Mismatch { field: "programs" });
        }
        if self.actions != m.actions {
            return Err(StoreError::Mismatch { field: "actions" });
        }
        if self.steam_writes != m.steam_writes {
            return Err(StoreError::Mismatch { field: "steamWrites" });
        }
        if self.routes != m.contributes.routes {
            return Err(StoreError::Mismatch { field: "routes" });
        }
        if self.upstream != m.upstream {
            return Err(StoreError::Mismatch { field: "upstream" });
        }
        Ok(())
    }

    /// Is this version offered to an install with `seed` ([`in_rollout`])?
    pub fn offered(&self, seed: &[u8]) -> bool {
        in_rollout(seed, self.id.as_str(), &self.version.to_string(), self.rollout.percent)
    }

    /// Summary for the catalog index.
    pub fn to_catalog_version(&self) -> CatalogVersion {
        CatalogVersion {
            version: self.version.clone(),
            api: self.api.clone(),
            robustness: self.robustness,
            permissions: self.permissions.clone(),
            network: self.network.clone(),
            media: None,
            backend: self.backend,
            programs: self.programs.clone(),
            actions: self.actions.clone(),
            steam_writes: self.steam_writes.clone(),
            routes: self.routes.clone(),
            upstream: self.upstream.clone(),
        }
    }

    /// [`TargetCustom::to_catalog_version`] plus the manifest's `media` (what `bathys-catalog`
    /// writes into `catalog.json`).
    pub fn to_catalog_version_with(&self, m: &Manifest) -> CatalogVersion {
        CatalogVersion { media: CatalogMedia::of(&m.media), ..self.to_catalog_version() }
    }
}

// ---------------------------------------------------------------------------------------------
// Rollout
// ---------------------------------------------------------------------------------------------

/// Staged rollout (§9.2): a version is offered iff
/// `u16::from_be_bytes(sha256(seed ‖ id ‖ version)[..2]) % 100 < percent`.
///
/// `‖` is plain byte concatenation (no separators): the raw seed bytes, then the UTF-8 id, then
/// the canonical version string (`Version::to_string()`). `percent ≥ 100` always offers, `0`
/// never does.
pub fn in_rollout(seed: &[u8], id: &str, version: &str, percent: u8) -> bool {
    rollout_bucket(seed, id, version) < u16::from(percent)
}

/// The bucket 0–99 of an install for `id`@`version` (see [`in_rollout`]).
pub fn rollout_bucket(seed: &[u8], id: &str, version: &str) -> u16 {
    let mut h = Sha256::new();
    h.update(seed);
    h.update(id.as_bytes());
    h.update(version.as_bytes());
    let digest = h.finalize();
    u16::from_be_bytes([digest[0], digest[1]]) % 100
}

/// Decode `rollout.installSeed` (lowercase hex of [`INSTALL_SEED_BYTES`] bytes).
pub fn parse_install_seed(hex_seed: &str) -> Result<Vec<u8>, StoreError> {
    if !crate::rules::is_lower_hex(hex_seed, INSTALL_SEED_BYTES * 2) {
        return Err(StoreError::InstallSeed);
    }
    hex::decode(hex_seed).map_err(|_| StoreError::InstallSeed)
}

/// Encode seed bytes for `rollout.installSeed`.
pub fn format_install_seed(seed: &[u8; INSTALL_SEED_BYTES]) -> String {
    hex::encode(seed)
}

#[cfg(test)]
mod tests;
