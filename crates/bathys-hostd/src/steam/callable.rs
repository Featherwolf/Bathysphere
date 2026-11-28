// SPDX-License-Identifier: GPL-2.0-or-later
//! `steam.call` and `steam.store.get` (§5.3, §7.2).
//!
//! hostd enforces the plugin-callable allowlist (compiled in, [`super::PLUGIN_CALLABLE_JSON`])
//! and each entry's permission itself; the shim's embedded copy is only a second check. A method
//! must also be in the L2 contract of the running build: compat-ci's contract
//! ([`super::L2_CONTRACT_JSON`]) minus the methods the shim's `hello` reported as missing or
//! with another arity on this Steam build (fail closed: a changed signature is not called). The
//! argument count is checked against the contract arity. A plugin whose calls the crash breaker
//! suspended is refused until the user re-enables them (§4). The shim's serialised result gets
//! hostd's second look ([`bathys_proto::callable::scrub_result`]).

use std::time::Duration;

use serde_json::Value;

use bathys_proto::callable::{check_call, check_store_get, scrub_result, L2Contract, PluginCallable};
use bathys_proto::rpc::broker::{SteamCallParams, SteamStoreGetParams};
use bathys_proto::shim::ShimContract;

use crate::steam::shim::{ShimLink, ShimRequest};
use crate::types::{not_supported, rpc_err, ErrorCode, PluginCtx, RpcResult};

/// The contract of the running build: `base` without what `hello` reported missing or changed.
pub fn effective_contract(base: &L2Contract, hello: &ShimContract) -> L2Contract {
    let mut c = base.clone();
    for m in &hello.missing {
        c.methods.remove(m);
    }
    for a in &hello.arity {
        c.methods.remove(&a.method);
    }
    c
}

fn suspended_err() -> crate::types::RpcError {
    rpc_err(
        ErrorCode::Eperm,
        "steam.call is suspended for this plugin after Steam's UI reloaded; re-enable it on the plugin's page",
    )
}

/// `steam.call`.
pub async fn steam_call(
    list: &PluginCallable,
    contract: Option<&L2Contract>,
    link: &dyn ShimLink,
    plugin: &PluginCtx,
    suspended: bool,
    p: SteamCallParams,
    timeout: Duration,
) -> RpcResult<Value> {
    if suspended {
        return Err(suspended_err());
    }
    let args = p.args.unwrap_or_default();
    check_call(list, contract, |perm| plugin.has(perm), &p.method, args.len())?;
    if !link.connected() {
        return Err(not_supported("steam.call (the shim is not connected)"));
    }
    let mut v = link.request(ShimRequest::Call { method: p.method, args }, timeout).await?;
    scrub_result(&mut v)?;
    Ok(v)
}

/// `steam.store.get`.
pub async fn store_get(
    list: &PluginCallable,
    link: &dyn ShimLink,
    plugin: &PluginCtx,
    suspended: bool,
    p: SteamStoreGetParams,
    timeout: Duration,
) -> RpcResult<Value> {
    if suspended {
        return Err(suspended_err());
    }
    check_store_get(list, |perm| plugin.has(perm), &p.store, &p.path)?;
    if !link.connected() {
        return Err(not_supported("steam.store.get (the shim is not connected)"));
    }
    let mut v = link.request(ShimRequest::Store { store: p.store, path: p.path }, timeout).await?;
    scrub_result(&mut v)?;
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steam::shim::FakeShimLink;
    use crate::types::Permission;
    use serde_json::json;

    const LIST: &str = r#"{"schema": "bathysphere.plugin-callable/1",
        "methods": {"Apps.GetPlaytime": {"reason": "Playtime next to plugin content.", "since": "1.1", "permission": "steam.apps.read"},
                    "System.GetSystemInfo": {"reason": "Diagnostics plugins.", "since": "1.1", "permission": "system.info"}},
        "stores": {"appStore": {"m_mapApps": {"reason": "App names.", "since": "1.1", "permission": "steam.apps.read"}}}}"#;

    fn contract() -> L2Contract {
        L2Contract::parse(crate::steam::L2_CONTRACT_JSON).unwrap()
    }

    fn plugin(perms: &[Permission]) -> std::sync::Arc<PluginCtx> {
        crate::testing::plugin_ctx(
            r#"{"manifestVersion":1,"id":"io.example.calls.test","name":"Calls","version":"1.0.0","description":"d",
                "api":"^1.1","permissions":["steam.shim","steam.apps.read","system.info"]}"#,
            perms,
        )
    }

    #[tokio::test]
    async fn allowlist_permission_contract_and_arity() {
        let list = PluginCallable::parse(LIST).unwrap();
        let base = contract();
        assert!(base.methods.contains_key("Apps.GetPlaytime"), "the test allowlist uses contract methods");
        let arity = base.methods["Apps.GetPlaytime"].arity_range().unwrap();
        let link = FakeShimLink::connected();
        link.respond(|r| match r {
            ShimRequest::Call { .. } => Ok(json!({"minutes": 5, "secretToken": "x"})),
            ShimRequest::Store { .. } => Ok(json!({"name": "Portal 2"})),
            _ => Err(rpc_err(ErrorCode::Einternal, "no")),
        });
        let all = plugin(&[Permission::SteamShim, Permission::SteamAppsRead]);
        let args = vec![json!(620); arity.0 as usize];
        let call = |method: &str, args: Vec<Value>| SteamCallParams { method: method.into(), args: Some(args) };
        let ok = steam_call(
            &list,
            Some(&base),
            &*link,
            &all,
            false,
            call("Apps.GetPlaytime", args.clone()),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(ok, json!({"minutes": 5}), "never-list keys are scrubbed");
        // Not on the list, or host-internal: EPERM.
        let e = steam_call(
            &list,
            Some(&base),
            &*link,
            &all,
            false,
            call("Apps.SetAppLaunchOptions", vec![]),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        // The entry's permission is missing: EPERM.
        let e = steam_call(
            &list,
            Some(&base),
            &*link,
            &all,
            false,
            call("System.GetSystemInfo", vec![]),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        // steam.shim missing: EPERM.
        let only_read = plugin(&[Permission::SteamAppsRead]);
        let e = steam_call(
            &list,
            Some(&base),
            &*link,
            &only_read,
            false,
            call("Apps.GetPlaytime", args.clone()),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        // Wrong arity: EINVAL.
        let e = steam_call(
            &list,
            Some(&base),
            &*link,
            &all,
            false,
            call("Apps.GetPlaytime", vec![json!(1); 15]),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
        // Missing on this build (hello): ENOTSUP.
        let hello = ShimContract { ok: false, missing: vec!["Apps.GetPlaytime".into()], arity: vec![] };
        let eff = effective_contract(&base, &hello);
        let e = steam_call(
            &list,
            Some(&eff),
            &*link,
            &all,
            false,
            call("Apps.GetPlaytime", args.clone()),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::Enotsup);
        // Suspended by the crash breaker: EPERM before anything else.
        let e = steam_call(
            &list,
            Some(&base),
            &*link,
            &all,
            true,
            call("Apps.GetPlaytime", args.clone()),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        // Not connected: ENOTSUP.
        *link.connected.lock().unwrap() = false;
        let e =
            steam_call(&list, Some(&base), &*link, &all, false, call("Apps.GetPlaytime", args), Duration::from_secs(5))
                .await
                .unwrap_err();
        assert_eq!(e.code, ErrorCode::Enotsup);
    }

    #[tokio::test]
    async fn store_get_rules() {
        let list = PluginCallable::parse(LIST).unwrap();
        let link = FakeShimLink::connected();
        link.respond(|_| Ok(json!({"name": "Portal 2", "Password": "x"})));
        let all = plugin(&[Permission::SteamShim, Permission::SteamAppsRead]);
        let get = |store: &str, path: &str| SteamStoreGetParams { store: store.into(), path: path.into() };
        let v = store_get(&list, &*link, &all, false, get("appStore", "m_mapApps.x"), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(v, json!({"name": "Portal 2"}));
        let e =
            store_get(&list, &*link, &all, false, get("appStore", "other"), Duration::from_secs(5)).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        let e =
            store_get(&list, &*link, &all, false, get("securitystore", "x"), Duration::from_secs(5)).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        let e = store_get(&list, &*link, &all, false, get("appStore", "m_mapApps.__proto__"), Duration::from_secs(5))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
    }
}

#[cfg(test)]
mod compiled {
    use bathys_proto::callable::PluginCallable;

    #[test]
    fn the_compiled_list_is_the_crate_file_and_the_shim_copy_equals_it() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let crate_file = std::fs::read_to_string(dir.join("../bathys-steam/plugin-callable.json")).unwrap();
        assert_eq!(crate::steam::PLUGIN_CALLABLE_JSON, crate_file, "compiled in from crates/bathys-steam");
        let shim_copy = std::fs::read_to_string(dir.join("../../packages/shim/src/plugin-callable.json")).unwrap();
        assert_eq!(
            shim_copy, crate_file,
            "packages/shim/src/plugin-callable.json must equal the crate's file byte for byte"
        );
        // Goal 1 ships an empty list (D-PLUGIN-CALLABLE): every steam.call / steam.store.get is EPERM.
        let list = PluginCallable::parse(crate::steam::PLUGIN_CALLABLE_JSON).unwrap();
        assert!(list.methods.is_empty() && list.stores.is_empty(), "{list:?}");
        assert!(crate::steam::compiled_callable().methods.is_empty());
    }
}
