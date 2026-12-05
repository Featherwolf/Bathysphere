// SPDX-License-Identifier: GPL-2.0-or-later
//! `steam.call` and `steam.store.get` (§5.3, §7.2).
//!
//! hostd enforces the plugin-callable allowlist (compiled in, [`super::PLUGIN_CALLABLE_JSON`])
//! and each entry's permission itself; the shim's embedded copy is only a second check. A method
//! must also be in the L2 contract of the running build: compat-ci's contract
//! ([`super::L2_CONTRACT_JSON`]) minus the methods the shim's `hello` reported as missing or
//! with another arity on this Steam build (fail closed: a changed signature is not called). The
//! argument count is checked against the contract arity, and a write's or registration's arguments against its
//! entry's rules. A write runs only as the manifest's `steamWrites` allow: from an open surface of the plugin or
//! right after a user action of it, unless it may run in the background. Writes and registrations need a consent
//! this host asked (one given before 1.2.0 does not cover them). A plugin whose calls the crash breaker suspended
//! is refused until the user re-enables them (§4). The shim's serialised result gets hostd's second look
//! ([`bathys_proto::callable::scrub_result`]).

use std::time::Duration;

use serde_json::Value;

use bathys_proto::callable::{check_call, check_store_get, scrub_result, Entry, Kind, L2Contract, PluginCallable};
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

/// What hostd knows of a calling plugin beyond its context (§4, §7.2).
pub struct Standing<'a> {
    /// The crash breaker suspended its calls.
    pub suspended: bool,
    /// Its consent was asked by a host of API 1.2.0 or later.
    pub consented: bool,
    /// Has it an open surface, or a user action in the last 2 s? (Asked of a write only.)
    pub user_action: &'a dyn Fn() -> bool,
}

/// `steam.call`'s checks (§5.3, §7.2), in order: the crash breaker's suspension, a write's or registration's
/// consent and a write's manifest `steamWrites` (`EPERM`), [`check_call`], and a write's open surface or user action
/// unless it may run in the background (`EPERM`). Returns the entry.
pub fn check<'a>(
    list: &'a PluginCallable,
    contract: Option<&L2Contract>,
    plugin: &PluginCtx,
    s: Standing,
    p: &SteamCallParams,
) -> RpcResult<&'a Entry> {
    if s.suspended {
        return Err(suspended_err());
    }
    let declared = plugin.manifest.steam_writes.iter().find(|w| w.method == p.method);
    if let Some(e) = list.methods.get(&p.method).filter(|e| e.kind != Kind::Read) {
        if !s.consented {
            return Err(rpc_err(
                ErrorCode::Eperm,
                "Steam writes and registrations need the plugin's consent again (it was given before Bathysphere 1.2)",
            ));
        }
        if e.kind == Kind::Write && declared.is_none() {
            return Err(rpc_err(ErrorCode::Eperm, format!("`{}` is not in the manifest's steamWrites", p.method)));
        }
    }
    let entry = check_call(list, contract, |perm| plugin.has(perm), &p.method, p.args.as_deref().unwrap_or_default())?;
    if entry.kind == Kind::Write && !declared.is_some_and(|w| w.background) && !(s.user_action)() {
        return Err(rpc_err(
            ErrorCode::Eperm,
            "a Steam write runs while the plugin is open or right after you press one of its buttons",
        ));
    }
    Ok(entry)
}

/// `steam.call` of a read or write after [`check`].
pub async fn steam_call(link: &dyn ShimLink, p: SteamCallParams, timeout: Duration) -> RpcResult<Value> {
    let args = p.args.unwrap_or_default();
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
        "methods": {"Apps.GetPlaytime": {"reason": "Playtime next to plugin content.", "since": "1.1", "permission": "steam.apps.read", "kind": "read", "plugins": ["a"]},
                    "System.GetSystemInfo": {"reason": "Diagnostics plugins.", "since": "1.1", "permission": "system.info", "kind": "read", "plugins": ["a"]},
                    "Apps.SetAppResolutionOverride": {"reason": "Change the resolution a game runs at", "since": "1.2", "permission": "steam.apps.read",
                        "kind": "write", "plugins": ["moondeck"],
                        "args": [{"type": "integer", "min": 1, "max": 4294967295}, {"type": "string", "pattern": "^(Default|Native|[1-9][0-9]{2,4}x[1-9][0-9]{2,4})$"}]},
                    "Apps.ToggleOverrideResolutionForInternalDisplay": {"reason": "Switch a game's resolution on the built-in screen", "since": "1.2",
                        "permission": "steam.apps.read", "kind": "write", "plugins": ["moondeck"], "args": [{"type": "integer", "min": 1, "max": 4294967295}]},
                    "GameSessions.RegisterForAppLifetimeNotifications": {"reason": "Games starting and stopping.", "since": "1.2",
                        "permission": "steam.apps.read", "kind": "register", "plugins": ["a"], "args": []}},
        "stores": {"appStore": {"m_mapApps": {"reason": "App names.", "since": "1.1", "permission": "steam.apps.read", "kind": "read", "plugins": ["a"]}}}}"#;

    fn contract() -> L2Contract {
        L2Contract::parse(crate::steam::L2_CONTRACT_JSON).unwrap()
    }

    fn plugin(perms: &[Permission]) -> std::sync::Arc<PluginCtx> {
        crate::testing::plugin_ctx(
            r#"{"manifestVersion":1,"id":"io.example.calls.test","name":"Calls","version":"1.0.0","description":"d",
                "api":"^1.2","permissions":["steam.shim","steam.apps.read","system.info"],
                "steamWrites":[{"method":"Apps.SetAppResolutionOverride"},{"method":"Apps.ToggleOverrideResolutionForInternalDisplay","background":true}]}"#,
            perms,
        )
    }

    const NO: &dyn Fn() -> bool = &|| false;
    const YES: &dyn Fn() -> bool = &|| true;

    fn standing(suspended: bool) -> Standing<'static> {
        Standing { suspended, consented: true, user_action: NO }
    }

    async fn call(
        list: &PluginCallable,
        contract: Option<&L2Contract>,
        link: &FakeShimLink,
        plugin: &PluginCtx,
        s: Standing<'_>,
        method: &str,
        args: Vec<Value>,
    ) -> RpcResult<Value> {
        let p = SteamCallParams { method: method.into(), args: Some(args) };
        check(list, contract, plugin, s, &p)?;
        steam_call(link, p, Duration::from_secs(5)).await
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
        let c = |p, s, m, a| call(&list, Some(&base), &link, p, s, m, a);
        let ok = c(&all, standing(false), "Apps.GetPlaytime", args.clone()).await.unwrap();
        assert_eq!(ok, json!({"minutes": 5}), "never-list keys are scrubbed");
        // Not on the list, or host-internal: EPERM.
        let e = c(&all, standing(false), "Apps.SetAppLaunchOptions", vec![]).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        // The entry's permission is missing: EPERM.
        let e = c(&all, standing(false), "System.GetSystemInfo", vec![]).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        // steam.shim missing: EPERM.
        let only_read = plugin(&[Permission::SteamAppsRead]);
        let e = c(&only_read, standing(false), "Apps.GetPlaytime", args.clone()).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        // Wrong arity: EINVAL.
        let e = c(&all, standing(false), "Apps.GetPlaytime", vec![json!(1); 15]).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
        // Missing on this build (hello): ENOTSUP.
        let hello = ShimContract { ok: false, missing: vec!["Apps.GetPlaytime".into()], arity: vec![] };
        let eff = effective_contract(&base, &hello);
        let e =
            call(&list, Some(&eff), &link, &all, standing(false), "Apps.GetPlaytime", args.clone()).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Enotsup);
        // Suspended by the crash breaker: EPERM before anything else.
        let e = c(&all, standing(true), "Apps.GetPlaytime", args.clone()).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        // Not connected: ENOTSUP.
        *link.connected.lock().unwrap() = false;
        let e = c(&all, standing(false), "Apps.GetPlaytime", args).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Enotsup);
    }

    /// §7.2: a write runs only when the manifest's `steamWrites` lists it, from an open surface or right after a
    /// user action (unless it may run in the background), with each argument within its rule, and only for a consent
    /// this host asked; a registration needs that consent too. Each refusal happens before anything reaches Steam.
    #[tokio::test]
    async fn writes_keep_to_steam_writes_the_user_action_and_their_args() {
        let list = PluginCallable::parse(LIST).unwrap();
        let base = contract();
        let link = FakeShimLink::connected();
        link.respond(|_| Ok(Value::Null));
        let p = plugin(&[Permission::SteamShim, Permission::SteamAppsRead]);
        let s = |consented, user_action| Standing { suspended: false, consented, user_action };
        let c = |s, m: &'static str, a: Value| {
            call(&list, Some(&base), &link, &p, s, m, serde_json::from_value(a).unwrap())
        };
        let res = "Apps.SetAppResolutionOverride";
        assert_eq!(c(s(true, YES), res, json!([570, "1280x800"])).await.unwrap(), Value::Null);
        assert_eq!(
            c(s(true, NO), res, json!([570, "1280x800"])).await.unwrap_err().code,
            ErrorCode::Eperm,
            "no user action"
        );
        assert_eq!(
            c(s(false, YES), res, json!([570, "1280x800"])).await.unwrap_err().code,
            ErrorCode::Eperm,
            "consent before 1.2.0"
        );
        for args in [json!([570, "1280x800; reboot"]), json!([0, "Native"]), json!([570]), json!(["570", "Native"])] {
            assert_eq!(c(s(true, YES), res, args.clone()).await.unwrap_err().code, ErrorCode::Einval, "{args}");
        }
        // A background write needs no user action; it still keeps to its rules.
        let toggle = "Apps.ToggleOverrideResolutionForInternalDisplay";
        c(s(true, NO), toggle, json!([570])).await.unwrap();
        assert_eq!(c(s(true, NO), toggle, json!([570.5])).await.unwrap_err().code, ErrorCode::Einval);
        // A reviewed write the manifest does not list.
        let other = crate::testing::plugin_ctx(
            r#"{"manifestVersion":1,"id":"io.example.calls.other","name":"Other","version":"1.0.0","description":"d",
                "api":"^1.2","permissions":["steam.shim","steam.apps.read"]}"#,
            &[Permission::SteamShim, Permission::SteamAppsRead],
        );
        let e = call(&list, Some(&base), &link, &other, s(true, YES), res, vec![json!(570), json!("Native")])
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        assert!(e.message.contains("steamWrites"), "{e:?}");
        // A registration: a consent this host asked; reads do not need it.
        let reg = SteamCallParams { method: "GameSessions.RegisterForAppLifetimeNotifications".into(), args: None };
        assert_eq!(check(&list, Some(&base), &p, s(false, YES), &reg).unwrap_err().code, ErrorCode::Eperm);
        assert_eq!(check(&list, Some(&base), &p, s(true, NO), &reg).unwrap().kind, Kind::Register);
        let read = SteamCallParams { method: "Apps.GetPlaytime".into(), args: Some(vec![json!(620)]) };
        assert_eq!(check(&list, Some(&base), &p, s(false, NO), &read).unwrap().kind, Kind::Read);
        let calls = link.requests().into_iter().filter(|r| matches!(r, ShimRequest::Call { .. })).count();
        assert_eq!(calls, 2, "only the two allowed writes reached the shim");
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
    use bathys_proto::callable::{L2Contract, PluginCallable};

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
        // The reviewed entries (§7.2) load, and keep to the compiled contract.
        let list = PluginCallable::parse(crate::steam::PLUGIN_CALLABLE_JSON).unwrap();
        let contract = L2Contract::parse(crate::steam::L2_CONTRACT_JSON).unwrap();
        assert!(list.check_against(&contract).is_empty(), "{:?}", list.check_against(&contract));
        assert_eq!(crate::steam::compiled_callable().methods.len(), list.methods.len());
    }
}
