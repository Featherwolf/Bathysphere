// SPDX-License-Identifier: GPL-2.0-or-later
//! `plugin.asset.read` (§5.3; always allowed). Owner: M2.
//!
//! Files under `assets/` and `i18n/` plus `README.md`, `CHANGELOG.md`, `LICENSE` of the package
//! directory (`EPERM` otherwise), opened beneath the package directory without following
//! symlinks (§3.1 packages hold none; a planted one is `EPERM`); missing → `ENOENT`; not a
//! regular file → `EINVAL`; over 512 KiB → `EQUOTA`; `utf8` (lossy) or `base64`, and the encoded
//! result obeys the §5.2 inline rule (`EQUOTA`).

use std::fs::File;
use std::os::fd::AsFd;
use std::sync::Arc;

use rustix::fs::{Mode, OFlags};
use serde_json::Value;

use bathys_proto::rpc::broker::{self as b, limits::ASSET_READ_MAX_BYTES, methods, BrokerMethod};

use super::confine::{self, kind, map_io, Kind, Op};
use super::{blocking, Shared};
use crate::types::{rpc_err, CallCtx, ErrorCode, RpcResult};

/// Serve one of this file's methods; `p` is already normalized and authorized.
pub(super) async fn handle(_sh: &Arc<Shared>, call: &CallCtx, method: &str, p: Value) -> RpcResult<Value> {
    if method != methods::PluginAssetRead::NAME {
        return Err(rpc_err(ErrorCode::Einval, format!("unknown method `{method}`")));
    }
    let p = b::parse_params::<methods::PluginAssetRead>(&p)?;
    if !b::asset_readable(&p.path) {
        return Err(rpc_err(ErrorCode::Eperm, "only assets/, i18n/, README.md, CHANGELOG.md and LICENSE are readable"));
    }
    let dir = call.plugin.package_dir.clone();
    let enc = p.encoding.unwrap_or_default();
    let s = blocking(move || {
        let root = confine::open_dir(&dir).map_err(|e| {
            tracing::warn!(dir = %dir.display(), error = %e, "package directory cannot be opened");
            rpc_err(ErrorCode::Einternal, "the plugin's package cannot be read")
        })?;
        let fd = confine::open_beneath(root.as_fd(), &p.path, OFlags::RDONLY | OFlags::NONBLOCK, Mode::empty())
            .map_err(|e| map_io(e, Op::Read))?;
        let st = rustix::fs::fstat(&fd).map_err(|e| map_io(e.into(), Op::Read))?;
        let size = match kind(&st) {
            Kind::File(n) => n,
            _ => return Err(rpc_err(ErrorCode::Einval, "the path is not a regular file")),
        };
        if size > ASSET_READ_MAX_BYTES {
            return Err(rpc_err(ErrorCode::Equota, "assets over 512 KiB cannot be read inline"));
        }
        let bytes = super::fs::read_range(&File::from(fd), 0, size as usize).map_err(|e| map_io(e, Op::Read))?;
        super::fs::encode_inline(&bytes, enc)
    })
    .await?;
    b::result_value::<methods::PluginAssetRead>(&s)
}

#[cfg(test)]
mod tests {
    use crate::broker::test_support::{call, Env};
    use crate::types::ErrorCode;
    use serde_json::json;

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.assets.test","name":"A","version":"1.0.0",
        "description":"d","api":"^1.1","permissions":[]}"#;

    #[tokio::test]
    async fn reads_allowed_package_files_only() {
        let env = Env::new();
        let pkg = env.root().join("pkg");
        std::fs::create_dir_all(pkg.join("assets/img")).unwrap();
        std::fs::create_dir_all(pkg.join("i18n")).unwrap();
        std::fs::write(pkg.join("assets/img/a.txt"), "hello").unwrap();
        std::fs::write(pkg.join("i18n/en.json"), r#"{"k":"v"}"#).unwrap();
        std::fs::write(pkg.join("README.md"), "# Readme").unwrap();
        std::fs::write(pkg.join("main.js"), "export {}").unwrap();
        std::fs::write(pkg.join("manifest.json"), M).unwrap();
        std::fs::write(pkg.join("assets/big.bin"), vec![0u8; 512 * 1024 + 1]).unwrap();
        std::fs::write(pkg.join("assets/max.bin"), vec![0xffu8; 512 * 1024]).unwrap();
        let outside = env.root().join("outside.txt");
        std::fs::write(&outside, "secret").unwrap();
        std::os::unix::fs::symlink(&outside, pkg.join("assets/link.txt")).unwrap();
        let c = env.call_ctx_in(M, &[], &pkg);

        assert_eq!(
            call(&env, &c, "plugin.asset.read", json!({"path": "assets/img/a.txt"})).await.unwrap(),
            json!("hello")
        );
        assert_eq!(
            call(&env, &c, "plugin.asset.read", json!({"path": "assets/img/a.txt", "encoding": "base64"}))
                .await
                .unwrap(),
            json!("aGVsbG8=")
        );
        assert_eq!(
            call(&env, &c, "plugin.asset.read", json!({"path": "i18n/en.json"})).await.unwrap(),
            json!(r#"{"k":"v"}"#)
        );
        assert_eq!(call(&env, &c, "plugin.asset.read", json!({"path": "README.md"})).await.unwrap(), json!("# Readme"));
        for (path, code) in [
            ("main.js", ErrorCode::Eperm),
            ("manifest.json", ErrorCode::Eperm),
            ("assets", ErrorCode::Eperm),
            ("assets/img", ErrorCode::Einval),
            ("assets/missing.png", ErrorCode::Enoent),
            ("LICENSE", ErrorCode::Enoent),
            ("assets/link.txt", ErrorCode::Eperm),
            ("assets/big.bin", ErrorCode::Equota),
            ("../outside.txt", ErrorCode::Einval),
            ("assets/../main.js", ErrorCode::Einval),
            ("/etc/passwd", ErrorCode::Einval),
        ] {
            let e = call(&env, &c, "plugin.asset.read", json!({"path": path})).await.unwrap_err();
            assert_eq!(e.code, code, "{path}");
        }
        // 512 KiB is readable as base64 (683 KiB encoded) but not as lossy UTF-8 (1.5 MiB).
        call(&env, &c, "plugin.asset.read", json!({"path": "assets/max.bin", "encoding": "base64"})).await.unwrap();
        let e = call(&env, &c, "plugin.asset.read", json!({"path": "assets/max.bin"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
    }
}
