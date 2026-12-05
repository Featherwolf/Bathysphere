// SPDX-License-Identifier: GPL-2.0-or-later
//! M4 consent: pending consent requests (§4 "Consent", §8.2 `ConsentRequest`).
//!
//! **Owner: M4.** Internal to M4: the registry creates requests ([`build_request`]) and keeps
//! them in a [`ConsentStore`] until a trusted client answers (`consent.answer`, checked by
//! `api::check_access`) or they expire; the API pushes `consent.request` to trusted clients only
//! (`push_names::receivable`). Rules kept here:
//!
//! - **All or nothing**: a request is accepted or declined as a whole; accepting grants every
//!   permission the manifest requests (the registry writes the grants).
//! - **The prompt's content comes from the package**: the request is built from the validated
//!   manifest of the staged (or, for a rollback, installed) version, plus host-written parts:
//!   the robustness label, the hardware envelope from [`crate::hardware::Hardware::consent_envelope`]
//!   (this device's `hw.*` lines, or `hw.none`), the media group members from hostd's
//!   `media-groups.json`, the re-encoded icon path, `sha256` and `source: "file"` for local
//!   packages, the update diff and `replacesSource`. Its `lines` are the prompt (§4.1): catalogue
//!   lines with the values the manifest names, which every renderer shows and nothing else.
//! - **Input delay**: an `accept: true` that arrives within [`INPUT_DELAY`] of the request is
//!   refused with `EBUSY` and the request stays pending (§4: prompts ignore input for the first
//!   1 s; enforced here too so no client can accept a prompt the user never saw).
//! - **One pending request per plugin**: a new request for the same plugin replaces the old one
//!   (whose staged package the caller discards).
//! - **Expiry**: requests older than [`CONSENT_TTL`] are dropped and their staged packages
//!   discarded.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use semver::Version;
use tokio::time::Instant;

use bathys_proto::api::{ConsentContext, ConsentRequest};
use bathys_proto::consent::{self, ConsentLine};
use bathys_proto::manifest::{ConsentChange, ConsentField, MediaGroups};
use bathys_proto::paths::Paths;

use crate::ctx::HostCtx;
use crate::registry::StagedPackage;
use crate::types::{rpc_err, ErrorCode, Manifest, Permission, PluginId, RpcResult};
use crate::util::random;

/// §4: prompts ignore input for the first second.
pub const INPUT_DELAY: Duration = Duration::from_secs(1);
/// How long a request waits for an answer before it is dropped (the spec sets no limit; a
/// staged package must not stay around for ever).
pub const CONSENT_TTL: Duration = Duration::from_secs(15 * 60);
/// Most requests pending at once (one per plugin; the spec sets no limit). Each holds a staged
/// package of up to 50 MiB in memory, and a web client may start catalog installs, so beyond
/// this the oldest request is dropped (its package discarded) for the new one.
pub const MAX_PENDING: usize = 16;

/// What a pending consent would do once accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentAction {
    /// A first install.
    Install,
    /// An update of an installed plugin (or a reinstall at another version).
    Update,
    /// A rollback to the previous installed version.
    Rollback,
}

/// One pending consent.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingConsent {
    /// The request as clients see it (`consentId` included).
    pub request: ConsentRequest,
    /// What accepting does.
    pub action: ConsentAction,
    /// The manifest the user is asked to consent to.
    pub manifest: Arc<Manifest>,
    /// The staged package to install (`None` when the version is already installed: a rollback,
    /// or an update to a version kept from before a rollback).
    pub staged: Option<StagedPackage>,
    /// The installed version to make current when `staged` is `None`.
    pub target: Option<Version>,
    /// When it was created, Unix ms.
    pub created_ms: u64,
    /// When it was created, monotonic (input delay and expiry).
    pub created_at: Instant,
}

impl PendingConsent {
    /// The plugin it is for.
    pub fn plugin(&self) -> &PluginId {
        &self.manifest.id
    }
}

/// Pending consents by id.
#[derive(Debug, Default)]
pub struct ConsentStore {
    pending: Mutex<BTreeMap<String, PendingConsent>>,
}

impl ConsentStore {
    /// An empty store.
    pub fn new() -> ConsentStore {
        ConsentStore::default()
    }

    /// A fresh consent id: 128 random bits as 32 lowercase hex.
    pub fn new_id() -> std::io::Result<String> {
        random::try_hex(16)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, PendingConsent>> {
        self.pending.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Add a pending consent (keyed by `request.consent_id`). Returns the requests it replaces
    /// (an older pending request for the same plugin, and the oldest ones beyond
    /// [`MAX_PENDING`]), whose staged packages the caller discards.
    pub fn insert(&self, p: PendingConsent) -> Vec<PendingConsent> {
        let mut map = self.lock();
        let old: Vec<String> = map.iter().filter(|(_, x)| x.plugin() == p.plugin()).map(|(k, _)| k.clone()).collect();
        let mut replaced: Vec<PendingConsent> = old.into_iter().filter_map(|k| map.remove(&k)).collect();
        while map.len() >= MAX_PENDING {
            let Some(oldest) = map.iter().min_by_key(|(_, x)| (x.created_at, x.created_ms)).map(|(k, _)| k.clone())
            else {
                break;
            };
            replaced.extend(map.remove(&oldest));
        }
        map.insert(p.request.consent_id.clone(), p);
        replaced
    }

    /// `consent.pending`: every pending request, oldest first.
    pub fn list(&self) -> Vec<ConsentRequest> {
        let mut v: Vec<PendingConsent> = self.lock().values().cloned().collect();
        v.sort_by_key(|p| (p.created_at, p.created_ms));
        v.into_iter().map(|p| p.request).collect()
    }

    /// A copy of one pending consent.
    pub fn get(&self, consent_id: &str) -> Option<PendingConsent> {
        self.lock().get(consent_id).cloned()
    }

    /// Remove and return a pending consent (an answer takes it exactly once).
    pub fn take(&self, consent_id: &str) -> Option<PendingConsent> {
        self.lock().remove(consent_id)
    }

    /// Remove and return every pending consent of `plugin` (uninstall, revocation).
    pub fn take_for_plugin(&self, plugin: &PluginId) -> Vec<PendingConsent> {
        let mut map = self.lock();
        let ids: Vec<String> = map.iter().filter(|(_, p)| p.plugin() == plugin).map(|(k, _)| k.clone()).collect();
        ids.into_iter().filter_map(|k| map.remove(&k)).collect()
    }

    /// Remove every pending consent older than `ttl` at `now` and return them (the caller
    /// discards their staged packages).
    pub fn expire(&self, now: Instant, ttl: Duration) -> Vec<PendingConsent> {
        let mut map = self.lock();
        let old: Vec<String> = map
            .iter()
            .filter(|(_, p)| now.saturating_duration_since(p.created_at) > ttl)
            .map(|(k, _)| k.clone())
            .collect();
        old.into_iter().filter_map(|k| map.remove(&k)).collect()
    }

    /// Remove and return every pending consent (shutdown).
    pub fn drain(&self) -> Vec<PendingConsent> {
        std::mem::take(&mut *self.lock()).into_values().collect()
    }

    /// Number of pending requests.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// No pending requests?
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }
}

/// hostd's media groups (`$prefix/share/bathysphere/media-groups.json`, else the built-in v1.1
/// groups); a broken file falls back to the built-in groups and is logged.
pub fn load_media_groups(paths: &Paths) -> MediaGroups {
    let path = paths.media_groups_file();
    match crate::util::fs::read_limited(&path, 256 * 1024) {
        Ok(bytes) => match String::from_utf8(bytes)
            .map_err(|e| e.to_string())
            .and_then(|t| MediaGroups::parse(&t).map_err(|e| e.to_string()))
        {
            Ok(g) => g,
            Err(e) => {
                tracing::error!(error = %e, "media-groups.json is invalid; using the built-in groups");
                MediaGroups::builtin()
            }
        },
        Err(_) => MediaGroups::builtin(),
    }
}

/// The host path that serves the re-encoded icon of a pending consent's package (§8.2
/// `plugin.icon`): `/plugin-assets/<id>/<icon>?consent=<consentId>`.
pub fn icon_path(m: &Manifest, consent_id: &str) -> Option<String> {
    m.icon.as_ref().map(|icon| format!("/plugin-assets/{}/{icon}?consent={consent_id}", m.id))
}

/// What a request needs beyond the manifest.
#[derive(Debug, Clone, Default)]
pub struct RequestOptions {
    /// A local (`source: "file"`) package.
    pub local: bool,
    /// SHA-256 of the package (shown for local packages only).
    pub sha256: Option<String>,
    /// The installed version and the change, for updates and rollbacks.
    pub update: Option<(String, ConsentChange)>,
    /// A local package replaces a catalog-installed plugin, or the reverse.
    pub replaces_source: bool,
}

/// `ConsentRequest.hardware` (§8.2) from the envelope: the text of what the prompt shows under each requested
/// permission this device serves (`system.profiles`: its own line). [`ConsentRequest::new`] gives one it cannot serve
/// "Not available on this device", `hw.none`'s text.
fn hardware_texts(m: &Manifest, hw: &BTreeMap<Permission, Vec<ConsentLine>>) -> BTreeMap<Permission, Vec<String>> {
    let texts = |l: &[ConsentLine]| l.iter().map(|l| l.text(str::to_owned)).collect();
    (hw.iter().filter(|(p, _)| m.has_permission(**p)))
        .map(|(p, l)| (*p, if l.is_empty() { texts(&[ConsentLine::new(p.as_str(), [])]) } else { texts(l) }))
        .collect()
}

/// Refuse a manifest that uses a Phase D field this hostd cannot serve yet (`ENOTSUP`): routes. The registry
/// calls it wherever a package is admitted, updated, enabled or run, so none of them exists and no prompt shows one
/// (fail closed).
pub fn refuse_phase_d(m: &Manifest) -> RpcResult<()> {
    let used = [("contributes.routes", !m.contributes.routes.is_empty())];
    match used.into_iter().find(|(_, u)| *u) {
        Some((field, _)) => {
            Err(rpc_err(ErrorCode::Enotsup, format!("{} uses `{field}`, which this Bathysphere can't run yet", m.name)))
        }
        None => Ok(()),
    }
}

/// The reviewed `reason` of each of `m`'s Steam writes (§7.2), from the plugin-callable list hostd compiles in. A
/// write the list does not hold as a write refuses the package (`ENOTSUP`): this Bathysphere cannot run it.
pub fn steam_write_reasons(m: &Manifest) -> RpcResult<BTreeMap<String, String>> {
    let list = crate::steam::compiled_callable();
    (m.steam_writes.iter())
        .map(|w| match list.methods.get(&w.method).filter(|e| e.kind == bathys_proto::callable::Kind::Write) {
            Some(e) => Ok((w.method.clone(), e.reason.clone())),
            None => Err(rpc_err(
                ErrorCode::Enotsup,
                format!(
                    "{} changes `{}` in Steam, which is not a reviewed Steam write of this Bathysphere",
                    m.name, w.method
                ),
            )),
        })
        .collect()
}

/// Build the `ConsentRequest` the prompt shows for `m` (§4, §8.2); [`refuse_phase_d`] first.
pub fn build_request(
    ctx: &HostCtx,
    groups: &MediaGroups,
    consent_id: String,
    m: &Manifest,
    o: RequestOptions,
) -> RpcResult<ConsentRequest> {
    refuse_phase_d(m)?;
    let action_descriptions = crate::broker::actions::descriptions(m)?;
    let steam_write_reasons = steam_write_reasons(m)?;
    let hw = ctx.svc().hardware.consent_envelope();
    let icon = icon_path(m, &consent_id);
    let mut update = o.update;
    // Routes are refused above, so `changed` never names them, even when every field counts as changed because the
    // consented version is gone (§8.2).
    if let Some((_, change)) = &mut update {
        change.changed.retain(|f| ConsentField::ALL[..14].contains(f));
    }
    let mut c = ConsentContext {
        consent_id,
        local: o.local,
        sha256: if o.local { o.sha256 } else { None },
        icon,
        update,
        replaces_source: o.replaces_source,
        hardware_lines: hardware_texts(m, &hw),
        action_descriptions,
        steam_write_reasons,
        ..ConsentContext::default()
    };
    c.lines = consent::prompt(m, &c, groups, &hw);
    ConsentRequest::new(m, c, groups).map_err(|e| rpc_err(ErrorCode::Einval, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::store::StageId;
    use crate::types::PackageSource;
    use bathys_proto::consent::LineValue;

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.consent.one","name":"One","version":"1.0.0",
        "description":"d","api":"^1.1","icon":"assets/icon.png","permissions":["storage","system.fan","network"],
        "network":["api.example.com",{"host":"sync.example.com","reason":"Sync","when":"sync"}],
        "media":{"images":["@steam-media"]},
        "settings":[{"key":"sync","type":"toggle","label":"Sync","default":false}]}"#;

    fn pending(id: &str, m: &Manifest, at: Instant) -> PendingConsent {
        let d = tempfile::tempdir().unwrap();
        let ctx = crate::testing::ctx(d.path());
        let request =
            build_request(&ctx, &MediaGroups::builtin(), id.to_owned(), m, RequestOptions::default()).unwrap();
        PendingConsent {
            request,
            action: ConsentAction::Install,
            manifest: Arc::new(m.clone()),
            staged: Some(StagedPackage {
                stage: StageId(1),
                manifest: Arc::new(m.clone()),
                source: PackageSource::Catalog,
                sha256: "00".repeat(32),
                size: 1,
            }),
            target: None,
            created_ms: 1,
            created_at: at,
        }
    }

    /// A backend, its programs and the Decky plugin a package forks are asked for with their §4.1 lines, the fork as
    /// checked only from the catalog. Steam writes are asked for by their reviewed reasons, and a write the
    /// plugin-callable list does not hold is refused (`ENOTSUP`); routes get no prompt yet: `ENOTSUP` naming the field.
    #[tokio::test]
    async fn backends_and_writes_are_asked_for_and_the_rest_of_phase_d_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let ctx = crate::testing::ctx(d.path());
        let base = r#"{"manifestVersion":1,"id":"io.example.consent.d","name":"D","version":"1.0.0","description":"d","api":"^1.2""#;
        let build = |m: &Manifest, local: bool| {
            let o = RequestOptions { local, sha256: Some("ab".repeat(32)), ..RequestOptions::default() };
            build_request(&ctx, &MediaGroups::builtin(), "0".repeat(32), m, o)
        };
        let fork = Manifest::parse(&format!(
            r#"{base},"backend":"main.py","programs":["/usr/bin/ffprobe"],
            "upstream":{{"repo":"https://github.com/a/b","commit":"0123456789abcdef0123456789abcdef01234567"}}}}"#
        ))
        .unwrap();
        let ids = |r: &ConsentRequest| r.lines.iter().map(|l| l.id.clone()).collect::<Vec<_>>();
        let r = build(&fork, false).unwrap();
        assert_eq!(ids(&r), ["fork.catalog", "prompt.can", "backend", "programs"]);
        assert!(r.backend && r.upstream.as_ref().unwrap().checked);
        assert_eq!(r.programs, ["/usr/bin/ffprobe"]);
        let r = build(&fork, true).unwrap();
        assert_eq!(ids(&r), ["source.local", "fork.local", "prompt.can", "backend", "programs"]);
        assert!(!r.upstream.unwrap().checked);
        let writes = |w: &str| {
            Manifest::parse(&format!(r#"{base},"permissions":["steam.shim"],"steamWrites":[{w}]}}"#)).unwrap()
        };
        let r = build(&writes(r#"{"method":"Apps.SetAppResolutionOverride","background":true}"#), false).unwrap();
        assert_eq!(ids(&r), ["prompt.can", "steam.shim", "steam.writes.background"]);
        assert_eq!(
            r.lines[2].text(str::to_owned),
            "Make these changes in Steam while its panel is closed: Change the resolution a game runs at"
        );
        assert_eq!(
            (r.steam_writes[0].reason.as_str(), r.steam_writes[0].background),
            ("Change the resolution a game runs at", true)
        );
        for method in ["Apps.SetAppHidden", "Apps.SetThirdPartyControllerConfiguration"] {
            let e = build(&writes(&format!(r#"{{"method":"{method}"}}"#)), false).unwrap_err();
            assert_eq!(e.code, ErrorCode::Enotsup, "{method}: not a reviewed write");
            assert!(e.message.contains(method), "{e:?}");
        }
        let m = Manifest::parse(&format!(
            r#"{base},"contributes":{{"routes":[{{"id":"big","title":"Big","path":"/notes/:appid"}}]}}}}"#
        ))
        .unwrap();
        let e = build(&m, false).unwrap_err();
        assert_eq!(e.code, ErrorCode::Enotsup);
        assert!(e.message.contains("`contributes.routes`, which this Bathysphere can't run yet"), "{e:?}");
    }

    /// `hardware` keeps the envelope's text: under a permission this device serves, its `hw.*` lines, or its own
    /// line (`system.profiles`); one it cannot serve and one not requested have no entry.
    #[test]
    fn hardware_keeps_the_envelope_as_text() {
        let m = Manifest::parse(
            r#"{"manifestVersion":1,"id":"io.example.consent.hw","name":"Hw","version":"1.0.0","description":"d",
            "api":"^1.1","permissions":["system.fan","system.performance","system.profiles"]}"#,
        )
        .unwrap();
        let tdp =
            ConsentLine::new("hw.tdp", [("min", LineValue::Text("3".into())), ("max", LineValue::Text("15".into()))]);
        let hw = BTreeMap::from([
            (Permission::SystemPerformance, vec![tdp]),
            (Permission::SystemProfiles, vec![]),
            (Permission::SystemBattery, vec![ConsentLine::new("hw.chargeBehaviour", [])]),
        ]);
        assert_eq!(
            hardware_texts(&m, &hw),
            BTreeMap::from([
                (Permission::SystemPerformance, vec!["Set the power limit: 3 to 15 W".to_owned()]),
                (
                    Permission::SystemProfiles,
                    vec!["Switch power settings by itself (games, charger, battery)".to_owned()]
                ),
            ])
        );
    }

    #[test]
    fn ids_are_128_bit_hex() {
        let id = ConsentStore::new_id().unwrap();
        assert_eq!(id.len(), 32);
        assert!(bathys_proto::api::is_dialog_id(&id), "same shape as dialog ids");
    }

    #[tokio::test]
    async fn request_shows_hosts_groups_hardware_and_icon() {
        let m = Manifest::parse(M).unwrap();
        let p = pending("0123456789abcdef0123456789abcdef", &m, Instant::now());
        let r = &p.request;
        assert_eq!(r.source, PackageSource::Catalog);
        assert_eq!(r.sha256, None, "sha256 only for local packages");
        assert_eq!(r.network.len(), 2);
        assert_eq!(r.network[1].when.as_deref(), Some("sync"));
        assert_eq!(r.media.groups["@steam-media"].len(), 27, "every member of the group is shown");
        assert_eq!(r.hardware.len(), 1, "one entry per hardware permission");
        assert!(!r.hardware[0].lines.is_empty());
        // The prompt (§4.1); the fake hardware has reported no envelope yet.
        let ids: Vec<&str> = r.lines.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, ["prompt.can", "storage", "network", "network.when", "media.group", "system.fan", "hw.none"]);
        assert_eq!(
            r.plugin.icon.as_deref(),
            Some("/plugin-assets/io.example.consent.one/assets/icon.png?consent=0123456789abcdef0123456789abcdef")
        );
        // The wire form is a valid ConsentRequest.
        let v = serde_json::to_value(r).unwrap();
        bathys_proto::api::check_push(&bathys_proto::api::Push { ev: "consent.request".into(), p: v }).unwrap();
    }

    #[tokio::test]
    async fn one_pending_per_plugin_take_once_and_expiry() {
        let m = Manifest::parse(M).unwrap();
        let s = ConsentStore::new();
        let t0 = Instant::now();
        assert!(s.insert(pending("a".repeat(32).as_str(), &m, t0)).is_empty());
        let replaced = s.insert(pending("b".repeat(32).as_str(), &m, t0));
        assert_eq!(replaced.len(), 1, "a second request for the same plugin replaces the first");
        assert_eq!(s.len(), 1);
        assert!(s.take(&"a".repeat(32)).is_none());
        assert!(s.get(&"b".repeat(32)).is_some());
        assert!(s.expire(t0 + CONSENT_TTL, CONSENT_TTL).is_empty(), "not older than the ttl yet");
        assert_eq!(s.expire(t0 + CONSENT_TTL + Duration::from_millis(1), CONSENT_TTL).len(), 1);
        assert!(s.is_empty());
        s.insert(pending("c".repeat(32).as_str(), &m, t0));
        assert_eq!(s.take_for_plugin(&m.id).len(), 1);
        assert!(s.list().is_empty());
    }

    /// Attack: a web client starts a catalog install of every plugin in the catalog, each one
    /// pinning a staged package in memory for 15 minutes. At most [`MAX_PENDING`] stay; the
    /// oldest are handed back for discarding.
    #[tokio::test]
    async fn pending_requests_are_bounded() {
        let s = ConsentStore::new();
        let t0 = Instant::now();
        let mut dropped = Vec::new();
        for i in 0..MAX_PENDING + 5 {
            let text = M.replace("io.example.consent.one", &format!("io.example.consent.p{i}"));
            let m = Manifest::parse(&text).unwrap();
            let id = format!("{i:032x}");
            dropped.extend(s.insert(pending(&id, &m, t0 + Duration::from_millis(i as u64))));
        }
        assert_eq!(s.len(), MAX_PENDING);
        assert_eq!(dropped.len(), 5, "the oldest requests are returned so their packages are discarded");
        assert_eq!(dropped[0].request.consent_id, format!("{:032x}", 0));
        assert!(s.get(&format!("{:032x}", MAX_PENDING + 4)).is_some(), "the newest is kept");
    }
}
