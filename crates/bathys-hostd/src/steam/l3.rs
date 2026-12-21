// SPDX-License-Identifier: GPL-2.0-or-later
//! L3 (§7.3): anchor packs, `l3.mounts`, point health and pauses.
//!
//! Anchor packs are `bathysphere.l3-anchors/1` JSON files (`packages/shim-l3/anchors/`, schema
//! `schema.json`; compat-ci's `l3-check` resolves them against every beta build) shipped in
//! `$prefix/share/bathysphere/l3/` and, while `developerMode` is on, in `data/l3/`. hostd checks
//! only the envelope ([`parse_pack`]: `schema`, `id`, an integer `version`, `appliesTo` with
//! `bundler` and the optional inclusive `minClstamp`/`maxClstamp`; at most [`MAX_PACK_BYTES`],
//! at most [`MAX_PACK_FILES`] files per directory) and never interprets a lookup: the packs are
//! data handed to shim-l3, which validates them fully and resolves them over the live page.
//! [`select_packs`] picks every pack that applies to the running build (the bundler of the
//! shim's `hello` and the CLSTAMP read from Steam's `steamui/` files): developer packs first,
//! then shipped ones, each highest version first. shim-l3 takes the highest version of a pack
//! id among the packs it accepts in full, the first one on a tie, so a developer pack replaces a
//! shipped pack of the same id with a version at least as high, and a developer pack shim-l3
//! refuses leaves the shipped one in use. Its start answers the index of the pack it took, and
//! health `l3.dataPack` names that pack.
//!
//! Mounts are the L3 contributions of enabled, runnable plugins: Quick Access tabs, game-page
//! sections, library context-menu entries and (Phase D) routes. A point whose self-test failed is paused: its
//! mounts leave `l3.mounts`, the shim's open instances of it are closed, and its surfaces fall
//! back to L1 ("paused on this Steam build"). A failed resolver pauses every point.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use bathys_proto::api::{Bundler, L3Point, PackSource, PointHealth};
use bathys_proto::shim::{L3Mount, MountPoint};

use crate::types::{Manifest, SurfaceKind};

/// The anchor pack schema id.
pub const PACK_SCHEMA: &str = "bathysphere.l3-anchors/1";
/// Largest pack file read.
pub const MAX_PACK_BYTES: u64 = 1024 * 1024;
/// At most this many pack files are looked at in one directory.
pub const MAX_PACK_FILES: usize = 256;
/// At most this many packs go to shim-l3 (it looks at no more).
pub const MAX_BOOT_PACKS: usize = 16;
/// The largest pack `version` (the schema's maximum).
pub const MAX_PACK_VERSION: u64 = 2_147_483_648;

/// An anchor pack whose envelope hostd checked.
#[derive(Debug, Clone, PartialEq)]
pub struct AnchorPack {
    /// Pack id (stable across versions, e.g. `steamui-webpack`).
    pub id: String,
    /// Pack version (higher is newer).
    pub version: u64,
    /// The bundler era it is for.
    pub bundler: Bundler,
    /// Lowest CLSTAMP it applies to (inclusive).
    pub min_clstamp: Option<u64>,
    /// Highest CLSTAMP it applies to (inclusive).
    pub max_clstamp: Option<u64>,
    /// The whole pack (handed to shim-l3 as data).
    pub json: Value,
    /// Shipped or developer.
    pub source: PackSource,
}

impl AnchorPack {
    /// Does the pack apply to a build of `bundler` with CLSTAMP `clstamp`?
    pub fn applies(&self, bundler: Bundler, clstamp: &str) -> bool {
        let Some(c) = clstamp_value(clstamp) else { return false };
        self.bundler == bundler && self.min_clstamp.is_none_or(|m| c >= m) && self.max_clstamp.is_none_or(|m| c <= m)
    }

    /// `<id>@<version>` (`health.l3.dataPack`).
    pub fn label(&self) -> String {
        format!("{}@{}", self.id, self.version)
    }
}

fn is_clstamp(s: &str) -> bool {
    !s.is_empty() && s.len() <= 12 && s.bytes().all(|b| b.is_ascii_digit())
}

fn clstamp_value(s: &str) -> Option<u64> {
    is_clstamp(s).then(|| s.parse().ok()).flatten()
}

fn is_pack_id(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=64).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'.' || *c == b'-')
}

/// Check a pack's envelope: `schema`, `id`, `version`, `appliesTo` (strictly: an unknown
/// `appliesTo` field is a condition hostd cannot check, so the pack is refused). The rest is
/// shim-l3's to validate.
pub fn parse_pack(bytes: &[u8], source: PackSource) -> Result<AnchorPack, String> {
    if bytes.len() as u64 > MAX_PACK_BYTES {
        return Err("larger than 1 MiB".into());
    }
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("not JSON: {e}"))?;
    let o = v.as_object().ok_or("a pack is a JSON object")?;
    if o.get("schema").and_then(Value::as_str) != Some(PACK_SCHEMA) {
        return Err(format!("`schema` must be {PACK_SCHEMA}"));
    }
    let id = o.get("id").and_then(Value::as_str).filter(|s| is_pack_id(s)).ok_or("`id` must be a pack id")?;
    let version = o
        .get("version")
        .and_then(Value::as_u64)
        .filter(|n| (1..=MAX_PACK_VERSION).contains(n))
        .ok_or("`version` must be an integer from 1")?;
    let at = o.get("appliesTo").and_then(Value::as_object).ok_or("`appliesTo` must be an object")?;
    if let Some(k) = at.keys().find(|k| !["bundler", "minClstamp", "maxClstamp"].contains(&k.as_str())) {
        return Err(format!("appliesTo: unknown field `{k}`"));
    }
    let bundler = match at.get("bundler").and_then(Value::as_str) {
        Some("webpack") => Bundler::Webpack,
        Some("vite") => Bundler::Vite,
        _ => return Err("`appliesTo.bundler` must be webpack or vite".into()),
    };
    let bound = |k: &str| -> Result<Option<u64>, String> {
        match at.get(k) {
            None => Ok(None),
            Some(Value::String(s)) => {
                clstamp_value(s).map(Some).ok_or_else(|| format!("`appliesTo.{k}` must be a CLSTAMP"))
            }
            Some(_) => Err(format!("`appliesTo.{k}` must be a CLSTAMP")),
        }
    };
    let (min_clstamp, max_clstamp) = (bound("minClstamp")?, bound("maxClstamp")?);
    if let (Some(a), Some(b)) = (min_clstamp, max_clstamp) {
        if b < a {
            return Err("`appliesTo.maxClstamp` is below minClstamp".into());
        }
    }
    Ok(AnchorPack { id: id.to_owned(), version, bundler, min_clstamp, max_clstamp, json: v, source })
}

fn read_pack(path: &Path, source: PackSource) -> Option<AnchorPack> {
    // Never follows a symlink: only regular files count.
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_PACK_BYTES {
        return None;
    }
    let bytes = crate::util::fs::read_limited(path, MAX_PACK_BYTES).ok()?;
    match parse_pack(&bytes, source) {
        Ok(p) => Some(p),
        Err(e) => {
            tracing::warn!(file = %path.display(), reason = %e, "ignoring an invalid L3 anchor pack");
            None
        }
    }
}

/// The packs in `dir` (`*.json`, not hidden, at most [`MAX_PACK_FILES`] in file-name order) whose
/// envelope is valid.
pub fn read_packs(dir: &Path, source: PackSource) -> Vec<AnchorPack> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".json") && !n.starts_with('.'))
        .collect();
    names.sort();
    names.truncate(MAX_PACK_FILES);
    names.into_iter().filter_map(|n| read_pack(&dir.join(n), source)).collect()
}

/// The packs that apply to a `bundler` build with CLSTAMP `clstamp`, in the order shim-l3 is
/// given them: developer packs (only when `developer` is given, i.e. developer mode is on)
/// first, then shipped ones, each highest version first (then by id); at most
/// [`MAX_BOOT_PACKS`].
pub fn select_packs(release: &Path, developer: Option<&Path>, bundler: Bundler, clstamp: &str) -> Vec<AnchorPack> {
    let mut out = Vec::new();
    for (dir, source) in
        developer.map(|d| (d, PackSource::Developer)).into_iter().chain([(release, PackSource::Release)])
    {
        let mut packs: Vec<AnchorPack> =
            read_packs(dir, source).into_iter().filter(|p| p.applies(bundler, clstamp)).collect();
        packs.sort_by(|a, b| b.version.cmp(&a.version).then_with(|| a.id.cmp(&b.id)));
        out.extend(packs);
    }
    out.truncate(MAX_BOOT_PACKS);
    out
}

/// The pack shim-l3 would take from a selection judged by the envelopes alone, as its
/// `choosePack` does: the highest version of the one pack id, the first one on a tie; `None`
/// when the selection is empty or names more than one id (shim-l3 then refuses them all).
/// shim-l3 also drops packs whose body it refuses, so health uses the index its start answers
/// (`{status, pack}`) and this guess only when a start did not say.
pub fn chosen(packs: &[AnchorPack]) -> Option<&AnchorPack> {
    let first = packs.first()?;
    if packs.iter().any(|p| p.id != first.id) {
        return None;
    }
    packs.iter().fold(None, |best: Option<&AnchorPack>, p| match best {
        Some(b) if b.version >= p.version => Some(b),
        _ => Some(p),
    })
}

/// Why no pack applies (L3 health).
pub fn no_pack_reason(bundler: Bundler, clstamp: &str) -> String {
    let b = match bundler {
        Bundler::Webpack => "webpack",
        Bundler::Vite => "vite",
    };
    format!("no anchor pack for {b} build {clstamp}")
}

/// The §7.1 order of the points (health lists them in it).
pub const POINT_ORDER: [L3Point; 8] = [
    L3Point::Resolver,
    L3Point::GamePage,
    L3Point::QuickAccessTab,
    L3Point::ContextMenu,
    L3Point::Media,
    L3Point::Route,
    L3Point::Elements,
    L3Point::HomeSuggestion,
];

/// The mount point of a surface kind (panels are L1 only).
pub fn mount_point(kind: SurfaceKind) -> Option<MountPoint> {
    match kind {
        SurfaceKind::QuickAccessTab => Some(MountPoint::QuickAccessTab),
        SurfaceKind::GamePageSection => Some(MountPoint::GamePage),
        SurfaceKind::Route => Some(MountPoint::Route),
        // Store-page sections are drawn in the store page, not by shim-l3.
        SurfaceKind::Panel | SurfaceKind::StorePageSection => None,
    }
}

/// The mount points a failed self-test pauses.
pub fn paused_points(points: &HashMap<L3Point, PointHealth>) -> HashSet<MountPoint> {
    let failed = |p: L3Point| points.get(&p).is_some_and(|h| !h.ok);
    let mut out = HashSet::new();
    if failed(L3Point::Resolver) {
        out.extend([
            MountPoint::GamePage,
            MountPoint::QuickAccessTab,
            MountPoint::ContextMenu,
            MountPoint::Route,
            MountPoint::HomeSuggestion,
        ]);
    }
    if failed(L3Point::GamePage) {
        out.insert(MountPoint::GamePage);
    }
    if failed(L3Point::QuickAccessTab) {
        out.insert(MountPoint::QuickAccessTab);
    }
    if failed(L3Point::ContextMenu) {
        out.insert(MountPoint::ContextMenu);
    }
    if failed(L3Point::Route) {
        out.insert(MountPoint::Route);
    }
    if failed(L3Point::HomeSuggestion) {
        out.insert(MountPoint::HomeSuggestion);
    }
    out
}

/// The mounts of one plugin's manifest, minus paused points.
pub fn plugin_mounts(m: &Manifest, paused: &HashSet<MountPoint>) -> Vec<L3Mount> {
    let mut out = Vec::new();
    let mk = |point, id: &str, title: &str, icon: Option<&String>| L3Mount {
        plugin: m.id.clone(),
        plugin_name: m.name.clone(),
        point,
        id: id.to_owned(),
        title: title.to_owned(),
        icon: icon.or(m.icon.as_ref()).map(|i| format!("asset:{i}")),
    };
    if !paused.contains(&MountPoint::QuickAccessTab) {
        out.extend(
            m.contributes
                .quick_access_tabs
                .iter()
                .map(|t| mk(MountPoint::QuickAccessTab, &t.id, &t.title, t.icon.as_ref())),
        );
    }
    if !paused.contains(&MountPoint::GamePage) {
        out.extend(m.contributes.game_page_sections.iter().map(|s| mk(MountPoint::GamePage, &s.id, &s.title, None)));
    }
    if !paused.contains(&MountPoint::ContextMenu) {
        out.extend(
            m.contributes.library_context_menu.iter().map(|e| mk(MountPoint::ContextMenu, &e.id, &e.label, None)),
        );
    }
    if !paused.contains(&MountPoint::Route) {
        out.extend(m.contributes.routes.iter().map(|r| mk(MountPoint::Route, &r.id, &r.title, None)));
    }
    out
}

/// L3 layer health from the points reported so far (`None`: nothing reported yet).
pub fn points_state(points: &HashMap<L3Point, PointHealth>) -> Option<(bool, Option<String>)> {
    if points.is_empty() {
        return None;
    }
    if points.get(&L3Point::Resolver).is_some_and(|h| !h.ok) {
        return Some((false, Some("paused on this Steam build: the resolver self-test failed".into())));
    }
    let failed: Vec<&str> = POINT_ORDER
        .iter()
        .filter(|p| points.get(p).is_some_and(|h| !h.ok))
        .map(|p| match p {
            L3Point::Resolver => "resolver",
            L3Point::GamePage => "game page",
            L3Point::QuickAccessTab => "Quick Access tab",
            L3Point::ContextMenu => "context menu",
            L3Point::Media => "media",
            L3Point::Route => "pages",
            L3Point::Elements => "element look",
            L3Point::HomeSuggestion => "home suggestion",
        })
        .collect();
    if failed.is_empty() {
        Some((true, None))
    } else {
        Some((true, Some(format!("paused on this Steam build: {}", failed.join(", ")))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pack(id: &str, version: u64, applies: Value) -> Value {
        json!({"schema": PACK_SCHEMA, "id": id, "version": version, "appliesTo": applies, "description": "d",
               "points": {}, "lookups": []})
    }

    fn parse(v: &Value) -> Result<AnchorPack, String> {
        parse_pack(v.to_string().as_bytes(), PackSource::Release)
    }

    #[test]
    fn envelope_rules() {
        let p = parse(&pack("steamui-vite", 3, json!({"bundler": "vite", "minClstamp": "100", "maxClstamp": "200"})))
            .unwrap();
        assert_eq!((p.id.as_str(), p.version, p.bundler), ("steamui-vite", 3, Bundler::Vite));
        assert_eq!((p.min_clstamp, p.max_clstamp), (Some(100), Some(200)));
        assert_eq!(p.label(), "steamui-vite@3");
        assert!(p.applies(Bundler::Vite, "100") && p.applies(Bundler::Vite, "200"), "bounds are inclusive");
        assert!(!p.applies(Bundler::Vite, "99") && !p.applies(Bundler::Vite, "201"));
        assert!(!p.applies(Bundler::Webpack, "150"), "the bundler must match");
        assert!(!p.applies(Bundler::Vite, "abc") && !p.applies(Bundler::Vite, ""), "a build is a CLSTAMP");
        let open = parse(&pack("steamui-webpack", 1, json!({"bundler": "webpack"}))).unwrap();
        assert!(open.applies(Bundler::Webpack, "1") && open.applies(Bundler::Webpack, "999999999999"));
        // The shipped packs pass the envelope check.
        for era in ["webpack", "vite"] {
            let path = format!("{}/../../packages/shim-l3/anchors/{era}.json", env!("CARGO_MANIFEST_DIR"));
            let p = parse_pack(&std::fs::read(&path).unwrap(), PackSource::Release).unwrap();
            assert_eq!(p.id, format!("steamui-{era}"));
            assert!(p.applies(if era == "vite" { Bundler::Vite } else { Bundler::Webpack }, "11272995"), "{era}");
        }
        let bad = [
            json!([]),
            pack("steamui-vite", 1, json!({"bundler": "vite"}))
                .tap(|v| v["schema"] = json!("bathysphere.l3-datapack/1")),
            pack("Steamui", 1, json!({"bundler": "vite"})),
            pack("", 1, json!({"bundler": "vite"})),
            pack(&"a".repeat(65), 1, json!({"bundler": "vite"})),
            pack("steamui-vite", 0, json!({"bundler": "vite"})),
            pack("steamui-vite", 1, json!({"bundler": "vite"})).tap(|v| v["version"] = json!(1.5)),
            pack("steamui-vite", 1, json!({"bundler": "vite"})).tap(|v| v["version"] = json!("1")),
            pack("steamui-vite", MAX_PACK_VERSION + 1, json!({"bundler": "vite"})),
            pack("steamui-vite", 1, json!({"bundler": "rollup"})),
            pack("steamui-vite", 1, json!({})),
            pack("steamui-vite", 1, json!("vite")),
            pack("steamui-vite", 1, json!({"bundler": "vite", "branch": "beta"})),
            pack("steamui-vite", 1, json!({"bundler": "vite", "minClstamp": 100})),
            pack("steamui-vite", 1, json!({"bundler": "vite", "minClstamp": "12\n"})),
            pack("steamui-vite", 1, json!({"bundler": "vite", "minClstamp": "1234567890123"})),
            pack("steamui-vite", 1, json!({"bundler": "vite", "minClstamp": "200", "maxClstamp": "100"})),
        ];
        for (i, b) in bad.iter().enumerate() {
            assert!(parse(b).is_err(), "bad pack {i}: {b}");
        }
        // The old data-pack format is refused, and so is anything over 1 MiB.
        let old = json!({"schema": "bathysphere.l3-datapack/1", "steamui": {"clstamp": "1", "bundler": "vite"}, "symbols": {}});
        assert!(parse(&old).unwrap_err().contains(PACK_SCHEMA));
        let mut big = pack("steamui-vite", 1, json!({"bundler": "vite"}));
        big["description"] = json!("x".repeat(MAX_PACK_BYTES as usize));
        assert!(parse(&big).is_err());
        // Lookups are never interpreted: hostd hands them on as they are.
        let mut odd = pack("steamui-vite", 1, json!({"bundler": "vite"}));
        odd["lookups"] = json!([{"id": "x", "find": "eval('x')"}]);
        assert_eq!(parse(&odd).unwrap().json["lookups"][0]["find"], "eval('x')");
    }

    trait Tap: Sized {
        fn tap(self, f: impl FnOnce(&mut Self)) -> Self;
    }
    impl Tap for Value {
        fn tap(mut self, f: impl FnOnce(&mut Self)) -> Self {
            f(&mut self);
            self
        }
    }

    #[test]
    fn selection_order_sources_and_limits() {
        let rel = tempfile::tempdir().unwrap();
        let dev = tempfile::tempdir().unwrap();
        let w = |dir: &Path, name: &str, v: &Value| std::fs::write(dir.join(name), v.to_string()).unwrap();
        w(rel.path(), "steamui-webpack.json", &pack("steamui-webpack", 2, json!({"bundler": "webpack"})));
        w(rel.path(), "old.json", &pack("steamui-webpack", 1, json!({"bundler": "webpack"})));
        w(rel.path(), "steamui-vite.json", &pack("steamui-vite", 2, json!({"bundler": "vite"})));
        w(rel.path(), "later.json", &pack("steamui-vite", 3, json!({"bundler": "vite", "minClstamp": "500"})));
        w(rel.path(), ".hidden.json", &pack("steamui-vite", 9, json!({"bundler": "vite"})));
        w(rel.path(), "notes.txt", &pack("steamui-vite", 9, json!({"bundler": "vite"})));
        std::fs::write(rel.path().join("broken.json"), "{").unwrap();
        let labels = |v: &[AnchorPack]| v.iter().map(|p| (p.label(), p.source)).collect::<Vec<_>>();
        let r = select_packs(rel.path(), None, Bundler::Webpack, "300");
        assert_eq!(
            labels(&r),
            [
                ("steamui-webpack@2".to_owned(), PackSource::Release),
                ("steamui-webpack@1".to_owned(), PackSource::Release)
            ]
        );
        assert_eq!(chosen(&r).unwrap().label(), "steamui-webpack@2");
        let r = select_packs(rel.path(), None, Bundler::Vite, "300");
        assert_eq!(labels(&r), [("steamui-vite@2".to_owned(), PackSource::Release)], "below minClstamp of v3");
        let r = select_packs(rel.path(), None, Bundler::Vite, "600");
        assert_eq!(r.iter().map(AnchorPack::label).collect::<Vec<_>>(), ["steamui-vite@3", "steamui-vite@2"]);
        assert!(select_packs(rel.path(), None, Bundler::Vite, "x").is_empty());
        assert_eq!(no_pack_reason(Bundler::Vite, "11272995"), "no anchor pack for vite build 11272995");

        // Developer packs come first; shim-l3 takes the highest version of the id, the first
        // on a tie, so a developer pack of the same version wins.
        w(dev.path(), "mine.json", &pack("steamui-vite", 3, json!({"bundler": "vite"})));
        let r = select_packs(rel.path(), Some(dev.path()), Bundler::Vite, "600");
        assert_eq!(
            labels(&r),
            [
                ("steamui-vite@3".to_owned(), PackSource::Developer),
                ("steamui-vite@3".to_owned(), PackSource::Release),
                ("steamui-vite@2".to_owned(), PackSource::Release)
            ]
        );
        assert_eq!(chosen(&r).unwrap().source, PackSource::Developer);
        // Only while developer mode is on (the caller passes no developer dir otherwise).
        assert!(select_packs(rel.path(), None, Bundler::Vite, "600").iter().all(|p| p.source == PackSource::Release));
        // Two ids: shim-l3 refuses them all, and health names no pack.
        w(dev.path(), "other.json", &pack("my-vite", 1, json!({"bundler": "vite"})));
        let r = select_packs(rel.path(), Some(dev.path()), Bundler::Vite, "600");
        assert_eq!(r.len(), 4);
        assert!(chosen(&r).is_none());

        // A symlinked pack is never read; neither is a pack over 1 MiB.
        let real = tempfile::tempdir().unwrap();
        w(real.path(), "p.json", &pack("linked", 1, json!({"bundler": "webpack"})));
        let links = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(real.path().join("p.json"), links.path().join("p.json")).unwrap();
        let mut big = pack("big", 1, json!({"bundler": "webpack"}));
        big["description"] = json!("x".repeat(MAX_PACK_BYTES as usize));
        w(links.path(), "big.json", &big);
        assert!(select_packs(links.path(), None, Bundler::Webpack, "1").is_empty());

        // At most 256 files per directory are looked at, and at most 16 packs go to shim-l3.
        let many = tempfile::tempdir().unwrap();
        for i in 0..300 {
            w(many.path(), &format!("p{i:03}.json"), &pack("steamui-webpack", 1 + i, json!({"bundler": "webpack"})));
        }
        assert_eq!(read_packs(many.path(), PackSource::Release).len(), MAX_PACK_FILES);
        let r = select_packs(many.path(), None, Bundler::Webpack, "1");
        assert_eq!(r.len(), MAX_BOOT_PACKS);
        assert_eq!(r[0].version, 256, "p000..p255 are read; the highest version first");
    }

    #[test]
    fn pauses_and_mounts() {
        let m = Manifest::parse(
            r#"{"manifestVersion":1,"id":"io.example.l3.test","name":"L3 Test","version":"1.0.0","description":"d","api":"^1.2",
                "icon":"assets/icon.png","contributes":{"quickAccessTabs":[{"id":"qam","title":"Tab"}],
                "gamePageSections":[{"id":"notes","title":"Notes"}],"libraryContextMenu":[{"id":"open","label":"Open"}],
                "routes":[{"id":"big","title":"Big","path":"/big"}]}}"#,
        )
        .unwrap();
        let all = plugin_mounts(&m, &HashSet::new());
        assert_eq!(all.len(), 4);
        // A route's mount carries the plugin's name and icon for the bar the page has in Steam (§7.3).
        let route = &all[3];
        assert_eq!((route.point, route.id.as_str(), route.title.as_str()), (MountPoint::Route, "big", "Big"));
        assert_eq!((route.plugin_name.as_str(), route.icon.as_deref()), ("L3 Test", Some("asset:assets/icon.png")));
        assert_eq!(mount_point(SurfaceKind::Route), Some(MountPoint::Route));
        let route_failed =
            HashMap::from([(L3Point::Route, PointHealth { point: L3Point::Route, ok: false, reason: None })]);
        assert_eq!(paused_points(&route_failed), [MountPoint::Route].into_iter().collect());
        assert_eq!(plugin_mounts(&m, &paused_points(&route_failed)).len(), 3);
        assert_eq!(points_state(&route_failed), Some((true, Some("paused on this Steam build: pages".into()))));
        let mut points = HashMap::new();
        assert_eq!(points_state(&points), None);
        points.insert(
            L3Point::QuickAccessTab,
            PointHealth { point: L3Point::QuickAccessTab, ok: false, reason: Some("x".into()) },
        );
        points.insert(L3Point::Resolver, PointHealth { point: L3Point::Resolver, ok: true, reason: None });
        let paused = paused_points(&points);
        assert_eq!(paused, [MountPoint::QuickAccessTab].into_iter().collect());
        let mounts = plugin_mounts(&m, &paused);
        assert_eq!(
            mounts.iter().map(|x| x.point).collect::<Vec<_>>(),
            [MountPoint::GamePage, MountPoint::ContextMenu, MountPoint::Route]
        );
        assert_eq!(points_state(&points), Some((true, Some("paused on this Steam build: Quick Access tab".into()))));
        points.insert(L3Point::Resolver, PointHealth { point: L3Point::Resolver, ok: false, reason: None });
        assert_eq!(
            paused_points(&points).len(),
            5,
            "a failed resolver pauses every point, routes and the home suggestion included"
        );
        assert!(!points_state(&points).unwrap().0);
    }
}
