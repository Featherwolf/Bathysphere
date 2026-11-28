// SPDX-License-Identifier: GPL-2.0-or-later
//! `targets/index/revocations.json` (§9.1) and provider refusals (§4 Revocation, §11).
//!
//! ```json
//! {"revoked": [{"id", "versions": "<semver range>", "reason", "action": "disable"|"uninstall"}],
//!  "providers": [{"name", "versions": "<semver range>", "reason"}]}
//! ```
//!
//! Parsing is strict (unknown fields, bad ids, ranges or blank reasons are errors), because a
//! revocation list the client cannot read must not silently revoke less. Ranges compare by semver
//! precedence including pre-releases ([`bathys_proto::store::range_contains`]).
//!
//! `providers` entries only add refusals: [`ProviderRefusals`] is the union of hostd's shipped
//! known-bad table and the catalog's entries, so the catalog can never remove a shipped refusal,
//! and nothing in the catalog can grant a provider anything.

use std::sync::Arc;

use bathys_proto::manifest::PluginId;
use bathys_proto::store::{range_contains, Revocation, RevocationAction, Revocations};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

/// Longest `reason`, in chars.
pub const MAX_REASON_CHARS: usize = 300;
/// Longest provider `name`, in bytes.
pub const MAX_PROVIDER_NAME: usize = 128;

/// One `providers` entry: refuse Hw1 provider `name` at versions in `versions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRevocation {
    /// The provider's `ProviderName` (§11.5), compared exactly.
    pub name: String,
    /// `ProviderVersion` range.
    pub versions: VersionReq,
    /// Shown on the removal card.
    pub reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRevocation {
    id: PluginId,
    versions: VersionReq,
    reason: String,
    action: RevocationAction,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawList {
    revoked: Vec<RawRevocation>,
    #[serde(default)]
    providers: Vec<ProviderRevocation>,
}

fn check_reason(where_: &str, r: &str) -> Result<(), String> {
    if r.trim().is_empty() {
        return Err(format!("{where_}.reason is blank"));
    }
    if r.chars().count() > MAX_REASON_CHARS {
        return Err(format!(
            "{where_}.reason is longer than {MAX_REASON_CHARS} characters"
        ));
    }
    if bathys_proto::rules::has_control(r) {
        return Err(format!("{where_}.reason holds control characters"));
    }
    Ok(())
}

fn check_provider(where_: &str, p: &ProviderRevocation) -> Result<(), String> {
    if p.name.is_empty()
        || p.name.len() > MAX_PROVIDER_NAME
        || !bathys_proto::rules::is_printable_ascii(&p.name)
        || p.name.trim() != p.name
    {
        return Err(format!(
            "{where_}.name must be 1-{MAX_PROVIDER_NAME} printable ASCII characters"
        ));
    }
    check_reason(where_, &p.reason)
}

/// The catalog's revocation list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RevocationList {
    /// Revoked plugin versions.
    pub revoked: Vec<Revocation>,
    /// Refused provider versions.
    pub providers: Vec<ProviderRevocation>,
}

impl RevocationList {
    /// Parse and check `revocations.json`.
    pub fn parse(bytes: &[u8]) -> Result<RevocationList, String> {
        let raw: RawList =
            serde_json::from_slice(bytes).map_err(|e| format!("revocations.json: {e}"))?;
        let mut revoked = Vec::with_capacity(raw.revoked.len());
        for (i, r) in raw.revoked.into_iter().enumerate() {
            check_reason(&format!("revoked[{i}]"), &r.reason)?;
            revoked.push(Revocation {
                id: r.id,
                versions: r.versions,
                reason: r.reason,
                action: r.action,
            });
        }
        for (i, p) in raw.providers.iter().enumerate() {
            check_provider(&format!("providers[{i}]"), p)?;
        }
        Ok(RevocationList {
            revoked,
            providers: raw.providers,
        })
    }

    /// Check entries built in code (what `bathys-catalog revoke` adds).
    pub fn validate(&self) -> Result<(), String> {
        for (i, r) in self.revoked.iter().enumerate() {
            check_reason(&format!("revoked[{i}]"), &r.reason)?;
        }
        for (i, p) in self.providers.iter().enumerate() {
            check_provider(&format!("providers[{i}]"), p)?;
        }
        Ok(())
    }

    /// The JSON written to the catalog (deterministic).
    pub fn to_json(&self) -> Vec<u8> {
        #[derive(Serialize)]
        struct Out<'a> {
            revoked: &'a [Revocation],
            providers: &'a [ProviderRevocation],
        }
        let mut v = serde_json::to_vec_pretty(&Out {
            revoked: &self.revoked,
            providers: &self.providers,
        })
        .unwrap_or_default();
        v.push(b'\n');
        v
    }

    /// The strongest revocation covering `id`@`version` (`uninstall` beats `disable`).
    pub fn find(&self, id: &str, version: &Version) -> Option<&Revocation> {
        self.revoked
            .iter()
            .filter(|r| r.covers(id, version))
            .max_by_key(|r| r.action)
    }

    /// As the bathys-proto type (without `providers`).
    pub fn plugin_revocations(&self) -> Revocations {
        Revocations {
            revoked: self.revoked.clone(),
            providers: Vec::new(),
        }
    }
}

/// `(ProviderName, ProviderVersion) -> refused`, the shape of bathys-system's
/// `hw1::RevocationCheck`.
pub type RevocationCheck = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

/// Which Hw1 provider versions hostd must not use: hostd's shipped table ∪ the catalog's
/// `providers`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProviderRefusals {
    shipped: Vec<ProviderRevocation>,
    catalog: Vec<ProviderRevocation>,
}

impl ProviderRefusals {
    /// Combine the shipped table and the catalog's entries.
    pub fn new(
        shipped: Vec<ProviderRevocation>,
        catalog: Vec<ProviderRevocation>,
    ) -> ProviderRefusals {
        ProviderRefusals { shipped, catalog }
    }

    /// The refusal covering `name` at `version`, shipped entries first. A version that is not
    /// semver cannot be checked against any range; when the name has an entry it is refused
    /// (fail closed), reported with that entry.
    pub fn find(&self, name: &str, version: &str) -> Option<&ProviderRevocation> {
        let parsed = Version::parse(version.trim()).ok();
        self.entries().find(|r| {
            r.name == name
                && parsed
                    .as_ref()
                    .is_none_or(|v| range_contains(&r.versions, v))
        })
    }

    /// Is `name` at `version` refused?
    pub fn is_refused(&self, name: &str, version: &str) -> bool {
        self.find(name, version).is_some()
    }

    /// Every entry, shipped ones first.
    pub fn entries(&self) -> impl Iterator<Item = &ProviderRevocation> {
        self.shipped.iter().chain(&self.catalog)
    }

    /// The catalog's entries only.
    pub fn catalog_entries(&self) -> &[ProviderRevocation] {
        &self.catalog
    }

    /// A predicate in the shape bathys-system's `Hw1Client::with_revocation` takes:
    /// `(ProviderName, ProviderVersion) -> revoked`.
    pub fn check_fn(self: Arc<Self>) -> RevocationCheck {
        Arc::new(move |name: &str, version: &str| self.is_refused(name, version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_parse() {
        let ok = br#"{"revoked":[{"id":"io.github.a.b","versions":"<1.2.1","reason":"Leaks data","action":"disable"}],"providers":[{"name":"oxp3-hw","versions":">=0.3.0, <0.3.2","reason":"Fan revert bug"}]}"#;
        let l = RevocationList::parse(ok).unwrap();
        assert!(
            l.find("io.github.a.b", &Version::parse("1.2.1-beta.1").unwrap())
                .is_some(),
            "pre-releases below the bound"
        );
        assert!(l
            .find("io.github.a.b", &Version::parse("1.2.1").unwrap())
            .is_none());
        assert_eq!(
            RevocationList::parse(&l.to_json()).unwrap(),
            l,
            "round trip"
        );
        assert!(
            RevocationList::parse(br#"{"revoked":[]}"#)
                .unwrap()
                .providers
                .is_empty(),
            "providers optional"
        );
        for bad in [
            &br#"{"revoked":[],"extra":1}"#[..],
            br#"{"revoked":[{"id":"io.github.a.b","versions":"<1","reason":"x","action":"disable","more":1}]}"#,
            br#"{"revoked":[{"id":"BAD","versions":"<1","reason":"x","action":"disable"}]}"#,
            br#"{"revoked":[{"id":"io.github.a.b","versions":"not a range","reason":"x","action":"disable"}]}"#,
            br#"{"revoked":[{"id":"io.github.a.b","versions":"<1","reason":"  ","action":"disable"}]}"#,
            br#"{"revoked":[{"id":"io.github.a.b","versions":"<1","reason":"x","action":"delete"}]}"#,
            br#"{"revoked":[],"providers":[{"name":"","versions":"*","reason":"x"}]}"#,
            br#"{"revoked":[],"providers":[{"name":"p","versions":"*","reason":"x\u0007"}]}"#,
            br#"{"providers":[]}"#,
        ] {
            assert!(RevocationList::parse(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn strongest_action_wins() {
        let l = RevocationList::parse(br#"{"revoked":[{"id":"io.github.a.b","versions":"*","reason":"x","action":"disable"},{"id":"io.github.a.b","versions":"=1.0.0","reason":"y","action":"uninstall"}]}"#).unwrap();
        assert_eq!(
            l.find("io.github.a.b", &Version::new(1, 0, 0))
                .unwrap()
                .action,
            RevocationAction::Uninstall
        );
        assert_eq!(
            l.find("io.github.a.b", &Version::new(2, 0, 0))
                .unwrap()
                .action,
            RevocationAction::Disable
        );
    }

    #[test]
    fn providers_union_never_removes_shipped() {
        let shipped = vec![ProviderRevocation {
            name: "oxp3-hw".into(),
            versions: VersionReq::parse("<0.2.0").unwrap(),
            reason: "shipped".into(),
        }];
        let catalog = vec![ProviderRevocation {
            name: "oxp3-hw".into(),
            versions: VersionReq::parse(">=0.5.0, <0.5.3").unwrap(),
            reason: "catalog".into(),
        }];
        let p = ProviderRefusals::new(shipped.clone(), catalog);
        assert_eq!(p.find("oxp3-hw", "0.1.9").unwrap().reason, "shipped");
        assert_eq!(p.find("oxp3-hw", "0.5.2").unwrap().reason, "catalog");
        assert!(
            p.is_refused("oxp3-hw", "0.5.3-rc.1"),
            "pre-release below the upper bound is covered (precedence)"
        );
        assert!(!p.is_refused("oxp3-hw", "0.4.0"));
        assert!(!p.is_refused("other", "0.1.0"));
        assert!(
            p.is_refused("oxp3-hw", "garbage"),
            "unparseable version of a listed provider: refused"
        );
        assert!(!p.is_refused("other", "garbage"));
        // An empty catalog list leaves the shipped table in force.
        let only = ProviderRefusals::new(shipped, Vec::new());
        assert!(only.is_refused("oxp3-hw", "0.1.0"));
        let f = Arc::new(only).check_fn();
        assert!(f("oxp3-hw", "0.1.0"));
        assert!(!f("oxp3-hw", "1.0.0"));
    }
}
