// SPDX-License-Identifier: GPL-2.0-or-later
//! L3 (§7.3): data packs, `l3.mounts`, point health and pauses.
//!
//! Data packs are `bathysphere.l3-datapack/1` JSON files (`{schema, steamui: {clstamp,
//! bundler}, symbols}`; `clstamp` a string or a list of strings) shipped in
//! `$prefix/share/bathysphere/l3/` and, while `developerMode` is on, in `data/l3/` (developer
//! packs win then, so a developer can try a newer pack). hostd checks the shape and the required
//! symbols but never interprets a locator: the pack is data handed to shim-l3. A pack must name
//! the CLSTAMP read from Steam's `steamui/` files, and its bundler must match the shim's
//! `hello`.
//!
//! Mounts are the L3 contributions of enabled, runnable plugins: Quick Access tabs, game-page
//! sections and library context-menu entries. A point whose self-test failed is paused: its
//! mounts leave `l3.mounts`, the shim's open instances of it are closed, and its surfaces fall
//! back to L1 ("paused on this Steam build"). A failed resolver pauses every point.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use bathys_proto::api::{Bundler, L3Point, PackSource, PointHealth};
use bathys_proto::shim::{L3Mount, MountPoint};

use crate::types::{Manifest, SurfaceKind};

/// The data pack schema id.
pub const PACK_SCHEMA: &str = "bathysphere.l3-datapack/1";
/// Symbols every pack must have (§7.3).
pub const REQUIRED_SYMBOLS: &[&str] = &[
    "react",
    "reactDom",
    "focusable",
    "dialogButton",
    "modalRoot",
    "showModal",
    "textField",
    "appDetailsAnchor",
    "qamTabs",
];
/// Largest pack file read.
pub const MAX_PACK_BYTES: u64 = 1024 * 1024;
/// At most this many pack files are looked at in one directory.
pub const MAX_PACK_FILES: usize = 256;

/// A pack that serves the running build.
#[derive(Debug, Clone, PartialEq)]
pub struct DataPack {
    /// The builds it serves.
    pub clstamps: Vec<String>,
    /// webpack or Vite.
    pub bundler: Bundler,
    /// The whole pack (handed to shim-l3 as data).
    pub json: Value,
    /// Shipped or developer.
    pub source: PackSource,
}

fn is_clstamp(s: &str) -> bool {
    !s.is_empty() && s.len() <= 12 && s.bytes().all(|b| b.is_ascii_digit())
}

fn only(o: &serde_json::Map<String, Value>, keys: &[&str], what: &str) -> Result<(), String> {
    match o.keys().find(|k| !keys.contains(&k.as_str())) {
        Some(k) => Err(format!("{what}: unknown field `{k}`")),
        None => Ok(()),
    }
}

/// Check a pack (strict shape, required symbols).
pub fn parse_pack(bytes: &[u8], source: PackSource) -> Result<DataPack, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("not JSON: {e}"))?;
    let o = v.as_object().ok_or("a pack is a JSON object")?;
    only(o, &["schema", "steamui", "symbols"], "pack")?;
    if o.get("schema").and_then(Value::as_str) != Some(PACK_SCHEMA) {
        return Err(format!("`schema` must be {PACK_SCHEMA}"));
    }
    let su = o.get("steamui").and_then(Value::as_object).ok_or("`steamui` must be an object")?;
    only(su, &["clstamp", "bundler"], "steamui")?;
    let clstamps: Vec<String> = match su.get("clstamp") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) if !a.is_empty() && a.len() <= 256 => a
            .iter()
            .map(|x| x.as_str().map(str::to_owned).ok_or("`clstamp` entries are strings"))
            .collect::<Result<_, _>>()?,
        _ => return Err("`steamui.clstamp` must be a CLSTAMP or a list of them".into()),
    };
    if !clstamps.iter().all(|c| is_clstamp(c)) {
        return Err("a CLSTAMP is digits".into());
    }
    let bundler = match su.get("bundler").and_then(Value::as_str) {
        Some("webpack") => Bundler::Webpack,
        Some("vite") => Bundler::Vite,
        _ => return Err("`steamui.bundler` must be webpack or vite".into()),
    };
    let symbols = o.get("symbols").and_then(Value::as_object).ok_or("`symbols` must be an object")?;
    if symbols.len() > 256 {
        return Err("at most 256 symbols".into());
    }
    for (k, loc) in symbols {
        if k.is_empty() || k.len() > 64 || !bathys_proto::callable::is_js_ident(k) {
            return Err("symbol names are identifiers".into());
        }
        if !loc.is_object() {
            return Err(format!("symbol `{k}`: a locator is an object"));
        }
    }
    if let Some(m) = REQUIRED_SYMBOLS.iter().find(|s| !symbols.contains_key(**s)) {
        return Err(format!("required symbol `{m}` is missing"));
    }
    Ok(DataPack { clstamps, bundler, json: v, source })
}

fn read_pack(path: &Path, source: PackSource) -> Option<DataPack> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_PACK_BYTES {
        return None;
    }
    let bytes = crate::util::fs::read_limited(path, MAX_PACK_BYTES).ok()?;
    match parse_pack(&bytes, source) {
        Ok(p) => Some(p),
        Err(e) => {
            tracing::warn!(file = %path.display(), reason = %e, "ignoring an invalid L3 data pack");
            None
        }
    }
}

/// The pack in `dir` serving `clstamp`: `<clstamp>.json` first, else any `*.json` whose
/// `clstamp` list names it (file-name order).
pub fn find_pack(dir: &Path, clstamp: &str, source: PackSource) -> Option<DataPack> {
    if !is_clstamp(clstamp) {
        return None;
    }
    if let Some(p) = read_pack(&dir.join(format!("{clstamp}.json")), source) {
        if p.clstamps.iter().any(|c| c == clstamp) {
            return Some(p);
        }
    }
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".json") && !n.starts_with('.'))
        .collect();
    names.sort();
    names.truncate(MAX_PACK_FILES);
    names.into_iter().filter_map(|n| read_pack(&dir.join(n), source)).find(|p| p.clstamps.iter().any(|c| c == clstamp))
}

/// The pack for `clstamp`: a developer pack (only when `developer` is given, i.e. developer mode
/// is on), else a shipped one.
pub fn select_pack(release: &Path, developer: Option<&Path>, clstamp: &str) -> Option<DataPack> {
    developer
        .and_then(|d| find_pack(d, clstamp, PackSource::Developer))
        .or_else(|| find_pack(release, clstamp, PackSource::Release))
}

/// The §7.1 order of the points (health lists them in it).
pub const POINT_ORDER: [L3Point; 5] =
    [L3Point::Resolver, L3Point::GamePage, L3Point::QuickAccessTab, L3Point::ContextMenu, L3Point::Media];

/// The mount point of a surface kind (panels are L1 only).
pub fn mount_point(kind: SurfaceKind) -> Option<MountPoint> {
    match kind {
        SurfaceKind::QuickAccessTab => Some(MountPoint::QuickAccessTab),
        SurfaceKind::GamePageSection => Some(MountPoint::GamePage),
        SurfaceKind::Panel => None,
    }
}

/// The mount points a failed self-test pauses.
pub fn paused_points(points: &HashMap<L3Point, PointHealth>) -> HashSet<MountPoint> {
    let failed = |p: L3Point| points.get(&p).is_some_and(|h| !h.ok);
    let mut out = HashSet::new();
    if failed(L3Point::Resolver) {
        out.extend([MountPoint::GamePage, MountPoint::QuickAccessTab, MountPoint::ContextMenu]);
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

    fn pack(clstamp: Value) -> Value {
        let symbols: serde_json::Map<String, Value> =
            REQUIRED_SYMBOLS.iter().map(|s| ((*s).to_owned(), json!({"kind": "export", "names": ["x"]}))).collect();
        json!({"schema": PACK_SCHEMA, "steamui": {"clstamp": clstamp, "bundler": "vite"}, "symbols": symbols})
    }

    #[test]
    fn pack_rules() {
        let p = parse_pack(pack(json!("11272995")).to_string().as_bytes(), PackSource::Release).unwrap();
        assert_eq!(p.clstamps, ["11272995"]);
        assert_eq!(p.bundler, Bundler::Vite);
        assert!(parse_pack(pack(json!(["1", "2"])).to_string().as_bytes(), PackSource::Release).is_ok());
        let mut bad = pack(json!("1"));
        bad["symbols"].as_object_mut().unwrap().remove("qamTabs");
        assert!(parse_pack(bad.to_string().as_bytes(), PackSource::Release).unwrap_err().contains("qamTabs"));
        let mut bad = pack(json!("1"));
        bad["extra"] = json!(1);
        assert!(parse_pack(bad.to_string().as_bytes(), PackSource::Release).is_err());
        assert!(parse_pack(pack(json!("../x")).to_string().as_bytes(), PackSource::Release).is_err());
        let mut bad = pack(json!("1"));
        bad["symbols"]["react"] = json!("eval('x')");
        assert!(
            parse_pack(bad.to_string().as_bytes(), PackSource::Release).is_err(),
            "a locator is data, never code text"
        );
    }

    #[test]
    fn pack_lookup_and_developer_preference() {
        let rel = tempfile::tempdir().unwrap();
        let dev = tempfile::tempdir().unwrap();
        std::fs::write(rel.path().join("multi.json"), pack(json!(["100", "200"])).to_string()).unwrap();
        std::fs::write(rel.path().join("300.json"), pack(json!("300")).to_string()).unwrap();
        assert_eq!(find_pack(rel.path(), "200", PackSource::Release).unwrap().clstamps, ["100", "200"]);
        assert_eq!(find_pack(rel.path(), "300", PackSource::Release).unwrap().clstamps, ["300"]);
        assert!(find_pack(rel.path(), "400", PackSource::Release).is_none());
        std::fs::write(dev.path().join("dev.json"), pack(json!("300")).to_string()).unwrap();
        assert_eq!(select_pack(rel.path(), Some(dev.path()), "300").unwrap().source, PackSource::Developer);
        assert_eq!(select_pack(rel.path(), None, "300").unwrap().source, PackSource::Release);
    }

    #[test]
    fn pauses_and_mounts() {
        let m = Manifest::parse(
            r#"{"manifestVersion":1,"id":"io.example.l3.test","name":"L3 Test","version":"1.0.0","description":"d","api":"^1.1",
                "contributes":{"quickAccessTabs":[{"id":"qam","title":"Tab"}],"gamePageSections":[{"id":"notes","title":"Notes"}],
                "libraryContextMenu":[{"id":"open","label":"Open"}]}}"#,
        )
        .unwrap();
        assert_eq!(plugin_mounts(&m, &HashSet::new()).len(), 3);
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
        assert_eq!(mounts.iter().map(|x| x.point).collect::<Vec<_>>(), [MountPoint::GamePage, MountPoint::ContextMenu]);
        assert_eq!(points_state(&points), Some((true, Some("paused on this Steam build: Quick Access tab".into()))));
        points.insert(L3Point::Resolver, PointHealth { point: L3Point::Resolver, ok: false, reason: None });
        assert_eq!(paused_points(&points).len(), 3);
        assert!(!points_state(&points).unwrap().0);
    }
}
