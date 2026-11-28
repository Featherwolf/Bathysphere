// SPDX-License-Identifier: GPL-2.0-or-later
//! `secrets.get/set/delete` (§3.3, §5.3). Owner: M2.
//!
//! Values are encrypted at rest with XChaCha20-Poly1305 under one 32-byte host key in
//! `state/secrets.key` (0600, created on first use from the OS CSPRNG, published with a hard
//! link so a concurrent creator can never see a partial key). An existing key file must be a
//! regular file of exactly 32 bytes, owned by hostd's uid, with no group or other permission
//! bits, and never a symlink; otherwise every secrets call fails closed (`EINTERNAL`).
//!
//! `data/plugin-data/<id>/secrets.bin` holds one sealed JSON object `{key: value}`:
//! `"BSEC" 0x01 | 24-byte random nonce | ciphertext+tag`, with the plugin id in the associated
//! data, so a file copied to another plugin does not decrypt. It is rewritten atomically
//! (0600) on every `set` and `delete`. Keys follow the storage rules, values are ≤ 64 KiB, all
//! values of a plugin ≤ 1 MiB (`EQUOTA`, nothing written). A file that does not decrypt is
//! `EINTERNAL` and is never overwritten. Values never reach a log or an error message; the
//! plaintext buffers are zeroed after use.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use serde_json::{Map, Value};
use zeroize::{Zeroize, Zeroizing};

use bathys_proto::rpc::broker::{self as b, limits::SECRETS_QUOTA_BYTES, methods, BrokerMethod};

use super::{blocking, lock, Shared};
use crate::types::{internal, rpc_err, CallCtx, ErrorCode, PluginId, RpcResult};
use crate::util;

const MAGIC: &[u8; 4] = b"BSEC";
const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;
const HEADER_LEN: usize = MAGIC.len() + 1 + NONCE_LEN;
const AAD_PREFIX: &[u8] = b"bathysphere secrets v1\0";
/// The largest `secrets.bin` hostd reads (1 MiB of values, keys, JSON and the tag).
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const KEY_LEN: usize = 32;

/// The host key, loaded (or created) once.
#[derive(Default)]
pub(crate) struct KeyCache {
    key: Mutex<Option<Zeroizing<[u8; KEY_LEN]>>>,
}

impl KeyCache {
    fn get(&self, path: &Path, uid: u32) -> RpcResult<Zeroizing<[u8; KEY_LEN]>> {
        let mut slot = self.key.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(k) = slot.as_ref() {
            return Ok(k.clone());
        }
        let k = load_or_create_key(path, uid)?;
        *slot = Some(k.clone());
        Ok(k)
    }
}

fn key_refused(path: &Path, why: &str) -> crate::types::RpcError {
    tracing::error!(file = %path.display(), why, "secrets key refused; secrets are unavailable");
    internal("the host's secrets key cannot be used")
}

/// Read the key file, or create it if it does not exist.
pub(crate) fn load_or_create_key(path: &Path, uid: u32) -> RpcResult<Zeroizing<[u8; KEY_LEN]>> {
    for _ in 0..2 {
        match read_key(path, uid) {
            Ok(Some(k)) => return Ok(k),
            Ok(None) => {}
            Err(e) => return Err(e),
        }
        match create_key(path) {
            Ok(()) => {}
            // Another creator won: read theirs.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(key_refused(path, &e.to_string())),
        }
    }
    Err(key_refused(path, "the key file keeps disappearing"))
}

fn read_key(path: &Path, uid: u32) -> RpcResult<Option<Zeroizing<[u8; KEY_LEN]>>> {
    let nofollow = rustix::fs::OFlags::NOFOLLOW.bits() as i32;
    let mut f = match OpenOptions::new().read(true).custom_flags(nofollow).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(key_refused(path, &e.to_string())),
    };
    let meta = f.metadata().map_err(|e| key_refused(path, &e.to_string()))?;
    if !meta.is_file() {
        return Err(key_refused(path, "not a regular file"));
    }
    if meta.uid() != uid {
        return Err(key_refused(path, "owned by another user"));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(key_refused(path, "readable or writable by group or others"));
    }
    if meta.len() != KEY_LEN as u64 {
        return Err(key_refused(path, "not 32 bytes long"));
    }
    let mut k = Zeroizing::new([0u8; KEY_LEN]);
    f.read_exact(&mut k[..]).map_err(|e| key_refused(path, &e.to_string()))?;
    Ok(Some(k))
}

/// Write 32 random bytes to a private temp file and hard-link it into place: the key file
/// appears complete or not at all, and an existing key is never replaced.
fn create_key(path: &Path) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let tmp = dir.join(format!(".secrets.key.tmp-{}", util::random::try_hex(8)?));
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    util::random::try_fill(&mut key[..])?;
    let r = (|| {
        let nofollow = rustix::fs::OFlags::NOFOLLOW.bits() as i32;
        let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(nofollow).open(&tmp)?;
        f.write_all(&key[..])?;
        f.sync_all()?;
        drop(f);
        std::fs::hard_link(&tmp, path)?;
        std::fs::File::open(dir)?.sync_all()
    })();
    let _ = std::fs::remove_file(&tmp);
    r
}

fn aad(id: &PluginId) -> Vec<u8> {
    let mut a = AAD_PREFIX.to_vec();
    a.extend_from_slice(id.as_str().as_bytes());
    a
}

/// Seal `plain` for plugin `id`.
pub(crate) fn seal(key: &[u8; KEY_LEN], id: &PluginId, plain: &[u8]) -> RpcResult<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new(&Key::from(*key));
    let nonce_bytes: [u8; NONCE_LEN] =
        util::random::try_bytes().map_err(|_| internal("the OS random source is unavailable"))?;
    let aad = aad(id);
    let ct = cipher
        .encrypt(&XNonce::from(nonce_bytes), Payload { msg: plain, aad: &aad })
        .map_err(|_| internal("secrets could not be encrypted"))?;
    let mut out = Vec::with_capacity(HEADER_LEN + ct.len());
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Open a sealed file of plugin `id`.
pub(crate) fn open(key: &[u8; KEY_LEN], id: &PluginId, sealed: &[u8]) -> RpcResult<Zeroizing<Vec<u8>>> {
    let damaged = || internal("the plugin's secrets file cannot be decrypted");
    if sealed.len() < HEADER_LEN || &sealed[..4] != MAGIC || sealed[4] != VERSION {
        return Err(damaged());
    }
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&sealed[5..HEADER_LEN]);
    let cipher = XChaCha20Poly1305::new(&Key::from(*key));
    let aad = aad(id);
    cipher
        .decrypt(&XNonce::from(nonce), Payload { msg: &sealed[HEADER_LEN..], aad: &aad })
        .map(Zeroizing::new)
        .map_err(|_| damaged())
}

/// The plugin's secrets (empty when it has none).
fn load(sh: &Shared, id: &PluginId, key: &[u8; KEY_LEN]) -> RpcResult<Map<String, Value>> {
    let path = sh.ctx.paths().plugin_secrets_file(id);
    let Some(sealed) = super::storage::read_private(&path, MAX_FILE_BYTES)? else { return Ok(Map::new()) };
    let plain = open(key, id, &sealed).inspect_err(|_| {
        tracing::error!(plugin = %id, "secrets.bin does not decrypt; refusing to use or overwrite it");
    })?;
    match serde_json::from_slice::<Map<String, Value>>(&plain) {
        Ok(m) if m.values().all(Value::is_string) => Ok(m),
        _ => Err(internal("the plugin's secrets file is damaged")),
    }
}

fn save(sh: &Shared, id: &PluginId, key: &[u8; KEY_LEN], map: &Map<String, Value>) -> RpcResult<()> {
    super::storage::ensure_plugin_dir(sh, id)?;
    let mut plain = serde_json::to_vec(map).map_err(|_| internal("secrets could not be serialised"))?;
    let sealed = seal(key, id, &plain);
    plain.zeroize();
    let path = sh.ctx.paths().plugin_secrets_file(id);
    util::fs::write_atomic(&path, &sealed?, 0o600).map_err(|e| {
        tracing::warn!(plugin = %id, error = %e, "secrets.bin write failed");
        internal("the plugin's secrets file cannot be written")
    })
}

fn wipe(map: Map<String, Value>) {
    for (_, v) in map {
        if let Value::String(mut s) = v {
            s.zeroize();
        }
    }
}

/// Serve one of this file's methods; `p` is already normalized and authorized.
pub(super) async fn handle(sh: &Arc<Shared>, call: &CallCtx, method: &str, p: Value) -> RpcResult<Value> {
    let sh = sh.clone();
    let id = call.plugin.id.clone();
    let method = method.to_owned();
    blocking(move || {
        let l = sh.secrets_locks.get(&id);
        let _g = lock(&l);
        let key = sh.secrets_key.get(&sh.ctx.paths().secrets_key_file(), sh.ctx.uid())?;
        match method.as_str() {
            methods::SecretsGet::NAME => {
                let p = b::parse_params::<methods::SecretsGet>(&p)?;
                let mut map = load(&sh, &id, &key)?;
                let v = map.remove(&p.key).and_then(|v| v.as_str().map(str::to_owned));
                wipe(map);
                b::result_value::<methods::SecretsGet>(&v)
            }
            methods::SecretsSet::NAME => {
                let mut p = b::parse_params::<methods::SecretsSet>(&p)?;
                let mut map = load(&sh, &id, &key)?;
                let others: u64 =
                    map.iter().filter(|(k, _)| **k != p.key).map(|(_, v)| v.as_str().map_or(0, str::len) as u64).sum();
                if others + p.value.len() as u64 > SECRETS_QUOTA_BYTES {
                    p.value.zeroize();
                    wipe(map);
                    return Err(rpc_err(
                        ErrorCode::Equota,
                        "secrets are at most 1 MiB per plugin; nothing was written",
                    ));
                }
                map.insert(p.key, Value::String(std::mem::take(&mut p.value)));
                let r = save(&sh, &id, &key, &map);
                wipe(map);
                r?;
                b::result_value::<methods::SecretsSet>(&b::Empty {})
            }
            methods::SecretsDelete::NAME => {
                let p = b::parse_params::<methods::SecretsDelete>(&p)?;
                let mut map = load(&sh, &id, &key)?;
                let r = if map.remove(&p.key).is_some() { save(&sh, &id, &key, &map) } else { Ok(()) };
                wipe(map);
                r?;
                b::result_value::<methods::SecretsDelete>(&b::Empty {})
            }
            other => Err(rpc_err(ErrorCode::Einval, format!("unknown method `{other}`"))),
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::test_support::{call, Env};
    use crate::types::Permission;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.secrets.test","name":"S","version":"1.0.0",
        "description":"d","api":"^1.1","permissions":["secrets"]}"#;

    #[tokio::test]
    async fn round_trip_and_files_are_private_and_sealed() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::Secrets]);
        assert_eq!(call(&env, &c, "secrets.get", json!({"key": "token"})).await.unwrap(), Value::Null);
        call(&env, &c, "secrets.set", json!({"key": "token", "value": "hunter2-very-secret"})).await.unwrap();
        call(&env, &c, "secrets.set", json!({"key": "other", "value": ""})).await.unwrap();
        assert_eq!(call(&env, &c, "secrets.get", json!({"key": "token"})).await.unwrap(), json!("hunter2-very-secret"));
        assert_eq!(call(&env, &c, "secrets.get", json!({"key": "other"})).await.unwrap(), json!(""));

        let key = env.ctx.paths().secrets_key_file();
        let meta = std::fs::metadata(&key).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(meta.len(), 32);
        let bin = env.ctx.paths().plugin_secrets_file(&c.plugin.id);
        assert_eq!(std::fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o600);
        let raw = std::fs::read(&bin).unwrap();
        assert_eq!(&raw[..5], b"BSEC\x01");
        assert!(!raw.windows(7).any(|w| w == b"hunter2"), "the value is not stored in the clear");
        assert!(!raw.windows(5).any(|w| w == b"token"), "keys are sealed too");

        call(&env, &c, "secrets.delete", json!({"key": "token"})).await.unwrap();
        call(&env, &c, "secrets.delete", json!({"key": "token"})).await.unwrap();
        assert_eq!(call(&env, &c, "secrets.get", json!({"key": "token"})).await.unwrap(), Value::Null);
        // The key survives a host restart: a new broker reads the same file.
        let env2 = Env::reuse(env);
        let c2 = env2.call_ctx(M, &[Permission::Secrets]);
        assert_eq!(call(&env2, &c2, "secrets.get", json!({"key": "other"})).await.unwrap(), json!(""));
    }

    #[tokio::test]
    async fn quota_counts_values_and_writes_nothing_over_it() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::Secrets]);
        let v = "v".repeat(64 * 1024);
        for i in 0..16 {
            call(&env, &c, "secrets.set", json!({"key": format!("k{i}"), "value": v})).await.unwrap();
        }
        let e = call(&env, &c, "secrets.set", json!({"key": "x", "value": "1"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        assert_eq!(call(&env, &c, "secrets.get", json!({"key": "x"})).await.unwrap(), Value::Null);
        // Replacing counts the new value only.
        call(&env, &c, "secrets.set", json!({"key": "k0", "value": "short"})).await.unwrap();
        call(&env, &c, "secrets.set", json!({"key": "x", "value": "1"})).await.unwrap();
        let e =
            call(&env, &c, "secrets.set", json!({"key": "y", "value": "v".repeat(64 * 1024 + 1)})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota, "one value is at most 64 KiB");
    }

    #[tokio::test]
    async fn a_file_from_another_plugin_or_a_damaged_file_does_not_decrypt() {
        let env = Env::new();
        let a = env.call_ctx(M, &[Permission::Secrets]);
        let b2 = env.call_ctx(&M.replace("secrets.test", "secrets.thief"), &[Permission::Secrets]);
        call(&env, &a, "secrets.set", json!({"key": "token", "value": "s3cret"})).await.unwrap();
        call(&env, &b2, "secrets.set", json!({"key": "mine", "value": "x"})).await.unwrap();
        let fa = env.ctx.paths().plugin_secrets_file(&a.plugin.id);
        let fb = env.ctx.paths().plugin_secrets_file(&b2.plugin.id);
        std::fs::copy(&fa, &fb).unwrap();
        let e = call(&env, &b2, "secrets.get", json!({"key": "token"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einternal, "bound to the plugin id");
        assert!(!e.message.contains("s3cret"));
        let e = call(&env, &b2, "secrets.set", json!({"key": "mine", "value": "y"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einternal, "never overwritten");
        let mut raw = std::fs::read(&fa).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 1;
        std::fs::write(&fa, &raw).unwrap();
        let e = call(&env, &a, "secrets.get", json!({"key": "token"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einternal);
    }

    #[tokio::test]
    async fn an_unsafe_key_file_fails_closed() {
        for case in ["mode", "size", "symlink"] {
            let env = Env::new();
            let c = env.call_ctx(M, &[Permission::Secrets]);
            let key = env.ctx.paths().secrets_key_file();
            match case {
                "mode" => {
                    std::fs::write(&key, [7u8; 32]).unwrap();
                    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
                }
                "size" => {
                    std::fs::write(&key, [7u8; 16]).unwrap();
                    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
                }
                _ => {
                    let real = env.root().join("planted.key");
                    std::fs::write(&real, [7u8; 32]).unwrap();
                    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
                    std::os::unix::fs::symlink(&real, &key).unwrap();
                }
            }
            let e = call(&env, &c, "secrets.set", json!({"key": "k", "value": "v"})).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::Einternal, "{case}");
            assert!(!env.ctx.paths().plugin_secrets_file(&c.plugin.id).exists(), "{case}");
        }
    }

    #[test]
    fn seal_and_open() {
        let id: PluginId = "io.example.seal.test".parse().unwrap();
        let k = [3u8; 32];
        let s1 = seal(&k, &id, b"{}").unwrap();
        let s2 = seal(&k, &id, b"{}").unwrap();
        assert_ne!(s1, s2, "fresh nonces");
        assert_eq!(&open(&k, &id, &s1).unwrap()[..], b"{}");
        assert!(open(&[4u8; 32], &id, &s1).is_err(), "wrong key");
        assert!(open(&k, &id, &s1[..10]).is_err(), "truncated");
    }

    #[test]
    fn concurrent_creators_agree_on_one_key() {
        let d = tempfile::tempdir().unwrap();
        let uid = std::fs::metadata(d.path()).unwrap().uid();
        let path = d.path().join("secrets.key");
        let keys: Vec<[u8; 32]> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8).map(|_| s.spawn(|| *load_or_create_key(&path, uid).unwrap())).collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(keys.windows(2).all(|w| w[0] == w[1]));
        let leftovers = std::fs::read_dir(d.path()).unwrap().count();
        assert_eq!(leftovers, 1, "no temp files left");
    }
}
