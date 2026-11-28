// SPDX-License-Identifier: GPL-2.0-or-later
//! `plugin.info`, `settings.get`, `events.subscribe` (§5.3; always allowed). Owner: M2.

use serde_json::Value;

use bathys_proto::caps;
use bathys_proto::rpc::broker::{self as b, methods, BrokerMethod};

use crate::ctx::HostCtx;
use crate::types::{rpc_err, CallCtx, ErrorCode, RpcResult};

/// Serve one of this file's methods; `p` is already normalized.
pub(super) async fn handle(ctx: &HostCtx, call: &CallCtx, method: &str, p: Value) -> RpcResult<Value> {
    let plugin = &call.plugin;
    match method {
        methods::PluginInfo::NAME => b::result_value::<methods::PluginInfo>(&b::PluginInfo {
            id: plugin.id.clone(),
            version: plugin.version().to_string(),
            data_dir: b::VIRTUAL_DATA_DIR.to_owned(),
            layers: ctx.layers_for(plugin.declared),
        }),
        methods::SettingsGet::NAME => b::result_value::<methods::SettingsGet>(&ctx.plugin_settings(&plugin.manifest)),
        methods::EventsSubscribe::NAME => {
            let params = b::parse_params::<methods::EventsSubscribe>(&p)?;
            // §5.3: unknown → EINVAL, permission or gamePage.opened without L2 → EPERM; on any
            // error the set is unchanged.
            caps::check_subscribe(&params.names, &plugin.granted, plugin.declared)
                .map_err(|d| rpc_err(d.code(), d.to_string()))?;
            ctx.svc().supervisor.set_subscriptions(&plugin.id, params.names)?;
            b::result_value::<methods::EventsSubscribe>(&b::Empty {})
        }
        other => Err(rpc_err(ErrorCode::Einval, format!("unknown method `{other}`"))),
    }
}
