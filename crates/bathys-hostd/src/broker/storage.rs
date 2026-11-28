// SPDX-License-Identifier: GPL-2.0-or-later
//! `storage.get/set/delete/keys` (§3.3, §5.3). Owner: M2.
//!
//! JSON values in `data/plugin-data/<id>/storage.json` (0600, written atomically: temp file,
//! fsync, rename, directory fsync); keys 1–256 bytes without control characters and one value
//! ≤ 512 KiB as compact JSON (checked by the params); quota 1 MiB of key bytes plus compact JSON
//! value bytes (`EQUOTA`, nothing written); `keys` sorted by code point.
//!
//! The file is read for every call (M4 may delete plugin data at any time: purge, source
//! switch), never through a symlink, and at most [`MAX_FILE_BYTES`]; a file that is not a JSON
//! object is `EINTERNAL` and is never overwritten (the plugin's data is not silently dropped).
//! Every call of a plugin runs under that plugin's lock, so a read-modify-write cannot lose a
//! concurrent change.

use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value};

use bathys_proto::rpc::broker::{self as b, limits::STORAGE_QUOTA_BYTES, methods, BrokerMethod};

use super::{blocking, lock, Shared};
use crate::types::{internal, rpc_err, CallCtx, ErrorCode, PluginId, RpcResult};
use crate::util;

/// The largest `storage.json` hostd reads: the quota plus JSON escaping and punctuation.
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// Serve one of this file's methods; `p` is already normalized and authorized.
pub(super) async fn handle(sh: &Arc<Shared>, call: &CallCtx, method: &str, p: Value) -> RpcResult<Value> {
    let sh = sh.clone();
    let id = call.plugin.id.clone();
    let method = method.to_owned();
    blocking(move || {
        let l = sh.storage_locks.get(&id);
        let _g = lock(&l);
        let path = sh.ctx.paths().plugin_storage_file(&id);
        match method.as_str() {
            methods::StorageGet::NAME => {
                let p = b::parse_params::<methods::StorageGet>(&p)?;
                let map = load(&path)?;
                b::result_value::<methods::StorageGet>(&map.get(&p.key).cloned().unwrap_or(Value::Null))
            }
            methods::StorageSet::NAME => {
                let p = b::parse_params::<methods::StorageSet>(&p)?;
                let mut map = load(&path)?;
                let others: u64 = map.iter().filter(|(k, _)| **k != p.key).map(|(k, v)| entry_bytes(k, v)).sum();
                if others + entry_bytes(&p.key, &p.value) > STORAGE_QUOTA_BYTES {
                    return Err(rpc_err(
                        ErrorCode::Equota,
                        "storage is at most 1 MiB per plugin (keys and values as compact JSON); nothing was written",
                    ));
                }
                map.insert(p.key, p.value);
                save(&sh, &id, &path, &map)?;
                b::result_value::<methods::StorageSet>(&b::Empty {})
            }
            methods::StorageDelete::NAME => {
                let p = b::parse_params::<methods::StorageDelete>(&p)?;
                let mut map = load(&path)?;
                if map.remove(&p.key).is_some() {
                    save(&sh, &id, &path, &map)?;
                }
                b::result_value::<methods::StorageDelete>(&b::Empty {})
            }
            methods::StorageKeys::NAME => {
                b::parse_params::<methods::StorageKeys>(&p)?;
                let mut keys: Vec<String> = load(&path)?.keys().cloned().collect();
                // `str` order is UTF-8 byte order, which is code-point order.
                keys.sort();
                b::result_value::<methods::StorageKeys>(&keys)
            }
            other => Err(rpc_err(ErrorCode::Einval, format!("unknown method `{other}`"))),
        }
    })
    .await
}

/// Key bytes plus compact JSON value bytes.
fn entry_bytes(key: &str, value: &Value) -> u64 {
    let v = serde_json::to_vec(value).map(|b| b.len()).unwrap_or(usize::MAX);
    (key.len() as u64).saturating_add(v as u64)
}

/// Read a hostd file of the plugin without following a symlink; `None` when it does not exist.
pub(crate) fn read_private(path: &Path, max: u64) -> RpcResult<Option<Vec<u8>>> {
    let f = match std::fs::OpenOptions::new().read(true).custom_flags(libc_nofollow()).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            tracing::warn!(file = %path.display(), error = %e, "plugin data file refused");
            return Err(internal("the plugin's data file cannot be read"));
        }
    };
    let meta = f.metadata().map_err(|_| internal("the plugin's data file cannot be read"))?;
    if !meta.is_file() {
        return Err(internal("the plugin's data file is not a regular file"));
    }
    let mut buf = Vec::new();
    f.take(max + 1).read_to_end(&mut buf).map_err(|_| internal("the plugin's data file cannot be read"))?;
    if buf.len() as u64 > max {
        return Err(internal("the plugin's data file is larger than hostd accepts"));
    }
    Ok(Some(buf))
}

fn libc_nofollow() -> i32 {
    rustix::fs::OFlags::NOFOLLOW.bits() as i32
}

fn load(path: &Path) -> RpcResult<Map<String, Value>> {
    match read_private(path, MAX_FILE_BYTES)? {
        None => Ok(Map::new()),
        Some(bytes) => serde_json::from_slice::<Map<String, Value>>(&bytes).map_err(|_| {
            tracing::error!(file = %path.display(), "storage.json is not a JSON object; refusing to use or overwrite it");
            internal("the plugin's storage file is damaged")
        }),
    }
}

/// Create `data/plugin-data/<id>/` (0700) if needed.
pub(crate) fn ensure_plugin_dir(sh: &Shared, id: &PluginId) -> RpcResult<()> {
    let p = sh.ctx.paths();
    for dir in [p.plugin_data_root(), p.plugin_data_dir(id)] {
        util::fs::ensure_private_dir(&dir, sh.ctx.uid()).map_err(|e| {
            tracing::warn!(dir = %dir.display(), error = %e, "plugin data directory refused");
            internal("the plugin's data directory cannot be used")
        })?;
    }
    Ok(())
}

fn save(sh: &Shared, id: &PluginId, path: &Path, map: &Map<String, Value>) -> RpcResult<()> {
    ensure_plugin_dir(sh, id)?;
    let bytes = serde_json::to_vec(map).map_err(|e| internal(format!("storage could not be serialised: {e}")))?;
    util::fs::write_atomic(path, &bytes, 0o600).map_err(|e| {
        tracing::warn!(file = %path.display(), error = %e, "storage.json write failed");
        if e.kind() == std::io::ErrorKind::StorageFull {
            rpc_err(ErrorCode::Equota, "the disk is full")
        } else {
            internal("the plugin's storage file cannot be written")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::test_support::{call, Env};
    use crate::types::Permission;
    use serde_json::json;

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.storage.test","name":"S","version":"1.0.0",
        "description":"d","api":"^1.1","permissions":["storage"]}"#;

    #[tokio::test]
    async fn get_set_delete_keys() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::Storage]);
        assert_eq!(call(&env, &c, "storage.get", json!({"key": "a"})).await.unwrap(), Value::Null);
        assert_eq!(call(&env, &c, "storage.keys", json!({})).await.unwrap(), json!([]));
        call(&env, &c, "storage.set", json!({"key": "b", "value": {"n": [1, 2.5, null], "s": "x"}})).await.unwrap();
        call(&env, &c, "storage.set", json!({"key": "a", "value": null})).await.unwrap();
        call(&env, &c, "storage.set", json!({"key": "é", "value": true})).await.unwrap();
        call(&env, &c, "storage.set", json!({"key": "Z", "value": 1})).await.unwrap();
        assert_eq!(
            call(&env, &c, "storage.get", json!({"key": "b"})).await.unwrap(),
            json!({"n": [1, 2.5, null], "s": "x"})
        );
        assert_eq!(call(&env, &c, "storage.keys", json!({})).await.unwrap(), json!(["Z", "a", "b", "é"]));
        call(&env, &c, "storage.delete", json!({"key": "b"})).await.unwrap();
        call(&env, &c, "storage.delete", json!({"key": "missing"})).await.unwrap();
        assert_eq!(call(&env, &c, "storage.keys", json!({})).await.unwrap(), json!(["Z", "a", "é"]));
        let file = env.ctx.paths().plugin_storage_file(&c.plugin.id);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        // Another plugin sees nothing.
        let other = env.call_ctx(&M.replace("storage.test", "storage.other"), &[Permission::Storage]);
        assert_eq!(call(&env, &other, "storage.keys", json!({})).await.unwrap(), json!([]));
    }

    #[tokio::test]
    async fn quota_is_one_mib_of_keys_and_values_and_nothing_is_written_over_it() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::Storage]);
        // Two values of 500 KiB of string content: "...." is 2 bytes more as JSON.
        let v = "x".repeat(500 * 1024);
        call(&env, &c, "storage.set", json!({"key": "a", "value": v})).await.unwrap();
        call(&env, &c, "storage.set", json!({"key": "b", "value": v})).await.unwrap();
        let used = 2 * (1 + 500 * 1024 + 2) as u64;
        let room = STORAGE_QUOTA_BYTES - used;
        // Exactly filling the quota is allowed: key "c" (1 byte) + a string of room - 3 chars.
        let fits = "y".repeat(room as usize - 3);
        call(&env, &c, "storage.set", json!({"key": "c", "value": fits})).await.unwrap();
        let e = call(&env, &c, "storage.set", json!({"key": "d", "value": 1})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        assert_eq!(call(&env, &c, "storage.get", json!({"key": "d"})).await.unwrap(), Value::Null);
        // Replacing a value counts the new value instead of the old one.
        call(&env, &c, "storage.set", json!({"key": "a", "value": 0})).await.unwrap();
        call(&env, &c, "storage.set", json!({"key": "d", "value": 1})).await.unwrap();
        // One value over 512 KiB is refused by the params.
        let e =
            call(&env, &c, "storage.set", json!({"key": "big", "value": "z".repeat(512 * 1024)})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
    }

    #[tokio::test]
    async fn bad_keys_are_refused() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::Storage]);
        for key in [String::new(), "k".repeat(257), "a\u{0}b".into(), "a\u{200b}b".into(), "line\nbreak".into()] {
            let e = call(&env, &c, "storage.set", json!({"key": key, "value": 1})).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::Einval, "{key:?}");
        }
        call(&env, &c, "storage.set", json!({"key": "k".repeat(256), "value": 1})).await.unwrap();
    }

    #[tokio::test]
    async fn a_damaged_file_is_reported_and_kept() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::Storage]);
        call(&env, &c, "storage.set", json!({"key": "a", "value": 1})).await.unwrap();
        let file = env.ctx.paths().plugin_storage_file(&c.plugin.id);
        std::fs::write(&file, b"[1, 2]").unwrap();
        let e = call(&env, &c, "storage.set", json!({"key": "b", "value": 1})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einternal);
        assert_eq!(std::fs::read(&file).unwrap(), b"[1, 2]");
        // A symlink is never followed.
        std::fs::remove_file(&file).unwrap();
        let target = env.root().join("elsewhere.json");
        std::fs::write(&target, br#"{"stolen": 1}"#).unwrap();
        std::os::unix::fs::symlink(&target, &file).unwrap();
        let e = call(&env, &c, "storage.get", json!({"key": "stolen"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einternal);
    }

    #[tokio::test]
    async fn concurrent_sets_lose_nothing() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::Storage]);
        let mut tasks = Vec::new();
        for i in 0..40 {
            let ctx = env.ctx.clone();
            let c = c.clone();
            tasks.push(tokio::spawn(async move {
                ctx.svc().broker.call(&c, "storage.set", &json!({"key": format!("k{i:02}"), "value": i})).await
            }));
        }
        for t in tasks {
            t.await.unwrap().unwrap();
        }
        let keys = call(&env, &c, "storage.keys", json!({})).await.unwrap();
        assert_eq!(keys.as_array().unwrap().len(), 40);
    }
}
