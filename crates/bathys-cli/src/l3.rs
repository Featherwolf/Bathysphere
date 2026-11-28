// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys l3 add <file>` (SPEC §7.3): copy a developer L3 anchor pack to `data/l3/<id>.json`.
//! Only while `developerMode` is on (hostd reads `data/l3/` only then). The CLI checks the
//! envelope the way hostd does when it loads the pack (`schema`, `id`, `version`, `appliesTo`, at
//! most 1 MiB, a regular file); the lookups are shim-l3's to validate. The copy is atomic: a
//! hidden temporary file next to the target (hostd skips hidden files), fsynced, renamed over it.

use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::time::Duration;

use bathys_proto::api::{op_names as n, StateFile};
use bathys_proto::Paths;
use serde_json::{json, Value};

use crate::args::Args;
use crate::client::Client;
use crate::text::esc;
use crate::{Done, Fail, EXIT_FAILED, EXIT_REFUSED, EXIT_USAGE};

/// The anchor pack schema id (`packages/shim-l3/anchors/schema.json`).
pub const PACK_SCHEMA: &str = "bathysphere.l3-anchors/1";
/// Largest pack hostd reads.
pub const MAX_PACK_BYTES: u64 = 1024 * 1024;
/// The largest pack `version`.
pub const MAX_PACK_VERSION: u64 = 2_147_483_648;

/// What the envelope says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// Pack id.
    pub id: String,
    /// Pack version.
    pub version: u64,
    /// `webpack` or `vite`.
    pub bundler: String,
}

fn is_pack_id(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=64).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'.' || *c == b'-')
}

fn clstamp(v: &Value) -> Option<u64> {
    let s = v.as_str()?;
    (!s.is_empty() && s.len() <= 12 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

/// Check a pack's envelope as hostd's loader does (crates/bathys-hostd/src/steam/l3.rs
/// `parse_pack`).
pub fn check_envelope(bytes: &[u8]) -> Result<Envelope, String> {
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
        Some(b @ ("webpack" | "vite")) => b.to_owned(),
        _ => return Err("`appliesTo.bundler` must be webpack or vite".into()),
    };
    let bound = |k: &str| match at.get(k) {
        None => Ok(None),
        Some(v) => clstamp(v).map(Some).ok_or_else(|| format!("`appliesTo.{k}` must be a CLSTAMP")),
    };
    if let (Some(a), Some(b)) = (bound("minClstamp")?, bound("maxClstamp")?) {
        if b < a {
            return Err("`appliesTo.maxClstamp` is below minClstamp".into());
        }
    }
    Ok(Envelope { id: id.to_owned(), version, bundler })
}

/// Is developer mode on? hostd's answer while it runs, else `state.json` (absent: off).
fn developer_mode(paths: &Paths) -> Result<bool, Fail> {
    let rt = crate::cmd::runtime()?;
    let from_hostd = rt.block_on(async {
        let mut c =
            tokio::time::timeout(Duration::from_secs(3), Client::connect(&paths.socket_path())).await.ok()?.ok()?;
        let v = if c.trusted() { c.call(n::SETTINGS_GET, json!({})).await.ok() } else { None };
        c.close().await;
        v
    });
    if let Some(v) = from_hostd {
        return Ok(v["developerMode"] == true);
    }
    let f = paths.state_file();
    match std::fs::read(&f) {
        Ok(b) => serde_json::from_slice::<StateFile>(&b)
            .map(|s| s.settings.developer_mode)
            .map_err(|e| Fail::new(EXIT_FAILED, format!("{}: {e}", f.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Fail::new(EXIT_FAILED, format!("{}: {e}", f.display()))),
    }
}

fn write_atomic(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = target.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let r = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        // rename replaces whatever is at the target, a symlink as a link: it is never followed.
        std::fs::rename(&tmp, target)?;
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// `bathys l3 add <file>`.
pub fn run(a: &Args) -> Result<Done, Fail> {
    let w: Vec<&str> = a.words.iter().map(String::as_str).collect();
    let file = match w.as_slice() {
        ["l3", "add", f] => *f,
        _ => return Err(Fail::new(EXIT_USAGE, "usage: bathys l3 add <anchor-pack.json>")),
    };
    a.only(&[])?;
    let meta = std::fs::metadata(file).map_err(|e| Fail::new(EXIT_USAGE, format!("{}: {e}", esc(file))))?;
    if !meta.is_file() {
        return Err(Fail::new(EXIT_USAGE, format!("{} is not a file", esc(file))));
    }
    if meta.len() > MAX_PACK_BYTES {
        return Err(Fail::new(EXIT_FAILED, format!("{}: larger than 1 MiB, which hostd does not read", esc(file))));
    }
    let bytes = std::fs::read(file).map_err(|e| Fail::new(EXIT_FAILED, format!("{}: {e}", esc(file))))?;
    let env = check_envelope(&bytes)
        .map_err(|e| Fail::new(EXIT_FAILED, format!("{} is not an anchor pack hostd loads: {}", esc(file), esc(&e))))?;
    let paths = crate::cmd::paths()?;
    if !developer_mode(&paths)? {
        return Err(Fail::new(
            EXIT_REFUSED,
            "hostd reads developer anchor packs only while developer mode is on: `bathys settings set developerMode on`",
        ));
    }
    let target = paths
        .developer_l3_pack(&env.id)
        .ok_or_else(|| Fail::new(EXIT_FAILED, format!("`{}` cannot be a file name", esc(&env.id))))?;
    write_atomic(&target, &bytes).map_err(|e| Fail::new(EXIT_FAILED, format!("{}: {e}", target.display())))?;
    Ok(Done {
        text: format!(
            "Added the anchor pack {}@{} ({}) as {}.\nhostd uses it from Steam's next injection (for example after Steam restarts).\n",
            env.id,
            env.version,
            env.bundler,
            target.display()
        ),
        json: json!({"id": env.id, "version": env.version, "bundler": env.bundler, "path": target}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(f: impl FnOnce(&mut Value)) -> Vec<u8> {
        let mut v = json!({"schema": PACK_SCHEMA, "id": "steamui-webpack", "version": 3,
                           "appliesTo": {"bundler": "webpack", "minClstamp": "100", "maxClstamp": "200"}, "lookups": {}});
        f(&mut v);
        serde_json::to_vec(&v).unwrap()
    }

    #[test]
    fn envelope_rules_match_hostd() {
        assert_eq!(
            check_envelope(&pack(|_| {})).unwrap(),
            Envelope { id: "steamui-webpack".into(), version: 3, bundler: "webpack".into() }
        );
        assert!(check_envelope(&pack(|v| v["appliesTo"] = json!({"bundler": "vite"}))).is_ok());
        for (bad, why) in [
            (pack(|v| v["schema"] = "bathysphere.datapack/1".into()), "schema"),
            (pack(|v| v["id"] = "Steam UI".into()), "id"),
            (pack(|v| v["id"] = "-x".into()), "id"),
            (pack(|v| v["id"] = "a".repeat(65).into()), "id"),
            (pack(|v| v["version"] = 0.into()), "version"),
            (pack(|v| v["version"] = 1.5.into()), "version"),
            (pack(|v| v["version"] = (MAX_PACK_VERSION + 1).into()), "version"),
            (pack(|v| v["appliesTo"] = json!([])), "appliesTo"),
            (pack(|v| v["appliesTo"]["bundler"] = "rollup".into()), "bundler"),
            (pack(|v| v["appliesTo"]["minClstamp"] = 100.into()), "minClstamp"),
            (pack(|v| v["appliesTo"]["maxClstamp"] = "99".into()), "below"),
            (pack(|v| v["appliesTo"]["os"] = "linux".into()), "unknown field"),
            (b"[]".to_vec(), "object"),
            (b"{".to_vec(), "JSON"),
            (vec![b' '; MAX_PACK_BYTES as usize + 1], "1 MiB"),
        ] {
            let e = check_envelope(&bad).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
        }
    }
}
