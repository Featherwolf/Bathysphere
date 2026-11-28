// SPDX-License-Identifier: GPL-2.0-or-later
//! `toasts.show` (`notifications`, §5.3). Owner: M2.
//!
//! 1/s and 10/min per plugin (the dispatcher's `caps::RATE_LIMITS`); pushes
//! `toast {plugin, pluginName, title, body?, durationMs}` to every renderer connection that said
//! `hello` (Home, the overlay and web clients; not the CLI) through `ctx.clients().broadcast_where`.
//! Renderers draw the plugin's name and icon with it. `durationMs` is the plugin's (1000–10000),
//! else `limits::TOAST_DEFAULT_MS`.

use std::sync::Arc;

use serde_json::Value;

use bathys_proto::api::{push_names, Push, ToastPush};
use bathys_proto::rpc::broker::{self as b, methods, BrokerMethod};

use super::Shared;
use crate::types::{rpc_err, CallCtx, ErrorCode, RpcResult};

/// Serve one of this file's methods; `p` is already normalized and authorized.
pub(super) async fn handle(sh: &Arc<Shared>, call: &CallCtx, method: &str, p: Value) -> RpcResult<Value> {
    if method != methods::ToastsShow::NAME {
        return Err(rpc_err(ErrorCode::Einval, format!("unknown method `{method}`")));
    }
    let p = b::parse_params::<methods::ToastsShow>(&p)?;
    let push = Push::new(
        push_names::TOAST,
        &ToastPush {
            plugin: call.plugin.id.clone(),
            plugin_name: call.plugin.name().to_owned(),
            title: p.title,
            body: p.body,
            duration_ms: p.duration_ms.unwrap_or(b::limits::TOAST_DEFAULT_MS),
        },
    );
    sh.ctx.clients().broadcast_where(&push, |c| c.renderer().is_some());
    b::result_value::<methods::ToastsShow>(&b::Empty {})
}

#[cfg(test)]
mod tests {
    use crate::broker::test_support::{call, Env};
    use crate::types::{ClientKind, ErrorCode, Permission};
    use serde_json::json;

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.toast.test","name":"Toaster","version":"1.0.0",
        "description":"d","api":"^1.1","permissions":["notifications"]}"#;

    #[tokio::test(start_paused = true)]
    async fn toasts_reach_renderers_with_the_plugin_name() {
        let env = Env::new();
        let home = env.connect(ClientKind::Home);
        let cli = env.connect(ClientKind::Cli);
        let web = env.connect(ClientKind::Web);
        let c = env.call_ctx(M, &[Permission::Notifications]);
        call(&env, &c, "toasts.show", json!({"title": "Saved", "body": "All notes saved.", "durationMs": 2000}))
            .await
            .unwrap();
        let want = json!({"plugin": "io.example.toast.test", "pluginName": "Toaster", "title": "Saved", "body": "All notes saved.",
            "durationMs": 2000});
        assert_eq!(home.pushes(), vec![("toast".to_owned(), want.clone())]);
        assert_eq!(web.pushes(), vec![("toast".to_owned(), want)]);
        assert!(cli.pushes().is_empty(), "the CLI draws no toasts");
        let e = call(&env, &c, "toasts.show", json!({"title": "Again"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Erate, "1 per second");
        let e = call(&env, &c, "toasts.show", json!({"title": "x", "durationMs": 500})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
        let e = call(&env, &c, "toasts.show", json!({"title": "x".repeat(65)})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
    }
}
