// SPDX-License-Identifier: GPL-2.0-or-later
//! Unit-test support for module code (architect-owned). Integration tests use
//! `tests/harness` instead (a whole running host).
//!
//! ```ignore
//! let dir = tempfile::tempdir().unwrap();
//! // A context with every service built from `HostConfig::fake` (nothing started), with the
//! // Steam service replaced by a test double:
//! let ctx = testing::ctx_with(dir.path(), |_ctx, svc| svc.steam = Arc::new(MySteamFake::default()));
//! let call = testing::call_ctx(&manifest_json, &[Permission::Storage]);
//! let v = ctx.svc().broker.call(&call, "storage.get", &json!({"key": "k"})).await;
//! ```
//!
//! Nothing here is used by production code paths.

use std::path::Path;
use std::sync::Arc;

use bathys_proto::paths::Paths;

use crate::config::HostConfig;
use crate::ctx::{CtxOptions, FakeClock, HostCtx};
use crate::runs::{SafeMode, SafeModeReason};
use crate::types::{CallCtx, Manifest, PackageSource, Permission, PluginCtx, RunId};
use crate::Services;

/// The wall-clock time test contexts start at (2023-11-14T22:13:20Z).
pub const TEST_NOW_MS: u64 = 1_700_000_000_000;

/// A context under `root` (`BATHYS_HOME` layout) with a [`FakeClock`] at [`TEST_NOW_MS`], every
/// service built from [`HostConfig::fake`] and wired, none started.
pub fn ctx(root: &Path) -> HostCtx {
    ctx_with(root, |_, _| {})
}

/// [`ctx`], letting `edit` replace services before they are wired.
pub fn ctx_with(root: &Path, edit: impl FnOnce(&HostCtx, &mut Services)) -> HostCtx {
    ctx_full(root, false, edit)
}

/// [`ctx`] for a host in safe mode (§4: no plugin runs, no hardware writes, L2/L3 off).
pub fn safe_ctx(root: &Path) -> HostCtx {
    ctx_full(root, true, |_, _| {})
}

/// [`ctx_with`] with the safe-mode decision given.
pub fn ctx_full(root: &Path, safe: bool, edit: impl FnOnce(&HostCtx, &mut Services)) -> HostCtx {
    let ctx = bare_ctx(root, safe);
    let mut services = Services::build(&ctx, HostConfig::fake(ctx.paths().clone()));
    edit(&ctx, &mut services);
    ctx.set_services(services);
    ctx
}

/// A context under `root` with no services wired: for code that builds and wires its own
/// (a module's service under test plus its own fakes). Calling `ctx.svc()` before
/// [`HostCtx::set_services`] panics.
pub fn bare_ctx(root: &Path, safe: bool) -> HostCtx {
    use std::os::unix::fs::MetadataExt;
    let paths = Paths::under(root);
    let uid = std::fs::metadata(root).map(|m| m.uid()).unwrap_or_else(|_| crate::config::current_uid());
    let gamescope_env_file = crate::config::gamescope_env_file(&paths);
    HostCtx::open(CtxOptions {
        paths,
        uid,
        clock: Arc::new(FakeClock::new(TEST_NOW_MS)),
        safe_mode: SafeMode { reason: safe.then_some(SafeModeReason::Flag) },
        gamescope_env_file,
    })
    .expect("test context")
}

/// A plugin context from a manifest JSON text, with `granted` (intersected with what the
/// manifest requests) and a package directory that does not exist.
pub fn plugin_ctx(manifest_json: &str, granted: &[Permission]) -> Arc<PluginCtx> {
    let m = Manifest::parse(manifest_json).expect("test manifest");
    Arc::new(PluginCtx::new(Arc::new(m), granted, "/nonexistent/package".into(), PackageSource::File))
}

/// A broker call context for [`plugin_ctx`] (run 1, call id 1).
pub fn call_ctx(manifest_json: &str, granted: &[Permission]) -> CallCtx {
    CallCtx { plugin: plugin_ctx(manifest_json, granted), run: RunId(1), call_id: 1 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ErrorCode;
    use serde_json::json;

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.testing.m","name":"M","version":"2.0.0","description":"d",
        "api":"^1.1","permissions":["storage"],"settings":[{"key":"on","type":"toggle","label":"On","default":true}]}"#;

    #[tokio::test]
    async fn safe_context_runs_nothing() {
        let d = tempfile::tempdir().unwrap();
        let ctx = safe_ctx(d.path());
        assert!(ctx.safe_mode().on());
        assert!(!ctx.layer_switched_on(crate::types::Layer::L2));
        assert_eq!(ctx.paths().state_dir, d.path().join("state"));
    }

    #[tokio::test]
    async fn broker_dispatch_through_a_test_context() {
        let d = tempfile::tempdir().unwrap();
        let ctx = ctx(d.path());
        let granted = call_ctx(M, &[Permission::Storage]);
        // Always-allowed methods answer from ctx.
        let info = ctx.svc().broker.call(&granted, "plugin.info", &json!({})).await.unwrap();
        assert_eq!(info["version"], json!("2.0.0"));
        assert_eq!(info["dataDir"], json!("(virtual)"));
        assert_eq!(info["layers"], json!({"l0": false, "l1": true, "l2": false, "l3": false}));
        assert_eq!(ctx.svc().broker.call(&granted, "settings.get", &json!({})).await.unwrap(), json!({"on": true}));
        // Fail closed before any handler: unknown method, missing grant, bad params.
        let e = ctx.svc().broker.call(&granted, "storage.nope", &json!({})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
        let ungranted = call_ctx(M, &[]);
        let e = ctx.svc().broker.call(&ungranted, "storage.get", &json!({"key": "k"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        let e = ctx.svc().broker.call(&granted, "storage.get", &json!({"key": "k", "x": 1})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
        let e = ctx
            .svc()
            .broker
            .call(&granted, "events.subscribe", &json!({"names": ["battery.changed"]}))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm, "battery.changed needs system.info");
    }
}
