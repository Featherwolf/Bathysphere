// SPDX-License-Identifier: GPL-2.0-or-later
//! §8.2 op dispatch. Owner: M4.
//!
//! Order for every request: `hello` first (any other op before it is `EPERM`, except on an
//! unpaired LAN connection, which may only use `remote.pair.complete` and needs no `hello`; a
//! second `hello` is `EINVAL`); `api::check_access` with the connection's class (unknown op
//! `EINVAL`, not allowed `EPERM`); strict params (`api::parse_params`, `EINVAL`); then the
//! handler. Handlers that belong to other modules call their service trait; connection-bound
//! checks (§8.2) are made by the service that tracks the connection (M1 surfaces, M2 dialogs).

use std::sync::Arc;
use std::time::Duration;

use bathys_proto::api::{
    self as api, check_access, op_names as n, ops, ClientKind, ContributesView, GamescopeHealth, Health, HelloResult,
    Op, PluginEntry, PluginState, Request, Response, SurfaceEntry, WebHealth,
};
use bathys_proto::layers::{LayerState, SurfaceStatus};
use bathys_proto::rpc::broker::Empty;

use super::server::ApiState;
use crate::ctx::{HostCtx, ShutdownReason};
use crate::types::{internal, rpc_err, ClientClass, ConnId, Endpoint, ErrorCode, Layer, RpcError, RpcResult};

fn respond<O: Op>(id: u64, r: RpcResult<O::Result>) -> Response {
    match r {
        Ok(v) => Response::result::<O>(id, &v),
        Err(e) => Response { id, outcome: bathys_proto::rpc::Outcome::Err(e) },
    }
}

fn failed(id: u64, e: RpcError) -> Response {
    Response { id, outcome: bathys_proto::rpc::Outcome::Err(e) }
}

/// The class a connection gets from `hello` (§8.1): `cli`, `overlay` and `home` on the unix
/// socket are trusted; `web` on the unix socket and every TCP client keep their transport class.
pub fn hello_class(endpoint: &Endpoint, kind: ClientKind, current: ClientClass) -> ClientClass {
    match endpoint {
        Endpoint::Unix { .. } if kind.can_be_trusted() => ClientClass::Trusted,
        _ => current,
    }
}

/// Answer one request from connection `conn`.
pub async fn dispatch(state: &Arc<ApiState>, conn: ConnId, req: Request) -> Response {
    let ctx = &state.ctx;
    let id = req.id;
    let Some(info) = ctx.clients().info(conn) else {
        return failed(id, rpc_err(ErrorCode::Einternal, "connection is gone"));
    };
    let class = info.class.unwrap_or(ClientClass::Unpaired);

    if req.op == n::HELLO {
        // check_access first: an unpaired LAN connection may not say hello at all.
        if let Err(e) = check_access(n::HELLO, class, &req.p) {
            if class == ClientClass::Unpaired {
                return failed(id, e);
            }
        }
        if info.kind.is_some() {
            return failed(id, RpcError::invalid("`hello` was already sent on this connection"));
        }
        let p = match api::parse_params::<ops::Hello>(&req.p) {
            Ok(p) => p,
            Err(e) => return failed(id, e),
        };
        let class = hello_class(&info.endpoint, p.client, class);
        if let Err(e) = check_access(n::HELLO, class, &req.p) {
            return failed(id, e);
        }
        ctx.clients().set_hello(conn, p.client, class, p.home_appid);
        if let Some(appid) = p.home_appid {
            ctx.svc().steam.note_home_appid(appid);
            record_home_appid(ctx, appid);
        }
        if p.client == ClientKind::Overlay && class == ClientClass::Trusted {
            state.overlay.greet(conn);
        }
        let r = HelloResult {
            host_version: ctx.host_version().to_owned(),
            api: bathys_proto::HOST_API_VERSION_STR.to_owned(),
            trusted: class == ClientClass::Trusted,
        };
        return respond::<ops::Hello>(id, Ok(r));
    }
    // An unpaired LAN connection can only complete pairing (check_access enforces that); every
    // other connection identifies itself first so pushes and trust follow its kind.
    if info.kind.is_none() && class != ClientClass::Unpaired {
        return failed(id, rpc_err(ErrorCode::Eperm, "send `hello` first"));
    }
    if let Err(e) = check_access(&req.op, class, &req.p) {
        return failed(id, e);
    }
    handle(state, conn, &req).await
}

macro_rules! typed {
    ($req:expr, $op:ty, |$p:ident| $body:expr) => {{
        match api::parse_params::<$op>(&$req.p) {
            Ok($p) => respond::<$op>($req.id, $body),
            Err(e) => failed($req.id, e),
        }
    }};
}

async fn handle(state: &Arc<ApiState>, conn: ConnId, req: &Request) -> Response {
    let ctx = &state.ctx;
    let svc = ctx.svc();
    let clock = ctx.clock();
    match req.op.as_str() {
        n::HEALTH => typed!(req, ops::HealthOp, |_p| Ok(health(state).await)),
        n::PLUGINS_LIST => typed!(req, ops::PluginsList, |_p| Ok(plugins_list(ctx))),
        n::PLUGIN_ENABLE => typed!(req, ops::PluginEnable, |p| svc.registry.enable(&p.id).await.map(|()| Empty {})),
        n::PLUGIN_DISABLE => typed!(req, ops::PluginDisable, |p| svc.registry.disable(&p.id).await.map(|()| Empty {})),
        n::PLUGIN_UNINSTALL => typed!(req, ops::PluginUninstall, |p| svc
            .registry
            .uninstall(&p.id, p.purge.unwrap_or(false))
            .await
            .map(|()| Empty {})),
        n::PLUGIN_ROLLBACK => typed!(req, ops::PluginRollback, |p| svc
            .registry
            .rollback(&p.id)
            .await
            .inspect(|m| note_origin(state, conn, m.consent.as_deref()))),
        n::PLUGIN_SETTINGS_GET => typed!(req, ops::PluginSettingsGet, |p| {
            svc.registry.get(&p.id).map(|r| ctx.plugin_settings(&r.ctx.manifest)).ok_or_else(|| not_installed(&p.id))
        }),
        n::PLUGIN_SETTINGS_SET => typed!(req, ops::PluginSettingsSet, |p| {
            match svc.registry.get(&p.id) {
                Some(r) => ctx.set_plugin_setting(&r.ctx.manifest, &p.key, &p.value).map(|_| Empty {}),
                None => Err(not_installed(&p.id)),
            }
        }),
        n::PLUGIN_LOGS => typed!(req, ops::PluginLogs, |p| svc.supervisor.logs(&p.id, p.lines)),
        n::INSTALL_START => typed!(req, ops::InstallStart, |p| svc
            .registry
            .install_start(&p)
            .await
            .inspect(|c| note_origin(state, conn, Some(c)))),
        n::CONSENT_ANSWER => {
            typed!(req, ops::ConsentAnswer, |p| svc.registry.consent_answer(&p).await.map(|()| Empty {}))
        }
        n::CONSENT_PENDING => typed!(req, ops::ConsentPending, |_p| Ok(svc.registry.consent_pending())),
        n::UPDATE_CHECK => typed!(req, ops::UpdateCheck, |_p| svc.registry.update_check().await),
        n::UPDATE_APPLY => typed!(req, ops::UpdateApply, |p| svc
            .registry
            .update_apply(&p.id)
            .await
            .inspect(|m| note_origin(state, conn, m.consent.as_deref()))),
        n::STORE_CATALOG => typed!(req, ops::StoreCatalog, |p| svc.registry.catalog(p.refresh.unwrap_or(false)).await),
        n::STORE_SEARCH => typed!(req, ops::StoreSearch, |p| svc.registry.search(&p.q, p.category.as_deref()).await),
        n::SURFACE_OPEN => typed!(req, ops::SurfaceOpen, |p| svc.supervisor.open_surface(conn, &p).await),
        n::SURFACE_CLOSE => {
            typed!(req, ops::SurfaceClose, |p| svc.supervisor.close_surface(conn, &p).await.map(|()| Empty {}))
        }
        n::UI_EVENT => typed!(req, ops::UiEvent, |p| svc.supervisor.ui_event(conn, &p).await.map(|()| Empty {})),
        n::UI_SETTING => typed!(req, ops::UiSetting, |p| svc.supervisor.ui_setting(conn, &p).await.map(|()| Empty {})),
        n::LINK_OPEN => typed!(req, ops::LinkOpen, |p| svc.supervisor.link_open(conn, &p).await),
        n::COPY_DONE => typed!(req, ops::CopyDone, |p| copy_done(state, conn, &p.plugin)),
        n::DIALOG_ANSWER => typed!(req, ops::DialogAnswer, |p| svc.dialogs.answer(conn, &p).map(|()| Empty {})),
        n::COMMAND_RUN => {
            typed!(req, ops::CommandRun, |p| svc.supervisor.run_command(conn, &p).await.map(|()| Empty {}))
        }
        n::MENU_RUN => typed!(req, ops::MenuRun, |p| svc.supervisor.run_menu(conn, &p).await.map(|()| Empty {})),
        n::SETTINGS_GET => typed!(req, ops::SettingsGet, |_p| Ok(ctx.settings().public_view())),
        n::SETTINGS_SET => typed!(req, ops::SettingsSet, |p| ctx.set_setting(&p.key, &p.value).map(|()| Empty {})),
        n::SAFEMODE_SET => typed!(req, ops::SafemodeSet, |p| safemode_set(ctx, p.on).map(|()| Empty {})),
        n::OVERLAY_TOGGLE => typed!(req, ops::OverlayToggle, |_p| state.overlay.toggle().map(|()| Empty {})),
        n::OVERLAY_SHOW => typed!(req, ops::OverlayShow, |_p| state.overlay.show().map(|()| Empty {})),
        n::OVERLAY_HIDE => typed!(req, ops::OverlayHide, |_p| state.overlay.hide().map(|()| Empty {})),
        n::STEAM_RESTART => typed!(req, ops::SteamRestart, |_p| svc.steam.restart_steam(conn).await.map(|()| Empty {})),
        n::REMOTE_PAIR_START => typed!(req, ops::RemotePairStartOp, |_p| pair_start(state)),
        n::REMOTE_PAIR_COMPLETE => typed!(req, ops::RemotePairCompleteOp, |p| state.pairing.complete(
            clock,
            tokio::time::Instant::now(),
            &p.code,
            &p.device_name
        )),
        n::REMOTE_DEVICES => typed!(req, ops::RemoteDevices, |_p| Ok(state.pairing.devices(clock))),
        n::REMOTE_REVOKE => typed!(req, ops::RemoteRevoke, |p| state.pairing.revoke(&p.device_id).map(|()| {
            state.drop_device(&p.device_id);
            Empty {}
        })),
        n::DOCTOR_RUN => typed!(req, ops::DoctorRun, |p| state.doctor.run(&p)),
        n::DOCTOR_STATUS => typed!(req, ops::DoctorStatusOp, |p| state.doctor.status(&p.run_id)),
        n::DOCTOR_ANSWER => typed!(req, ops::DoctorAnswer, |p| state.doctor.answer(&p).map(|()| Empty {})),
        n::HARDWARE_STATE => typed!(req, ops::HardwareState, |_p| svc.hardware.state().await),
        n::HARDWARE_RELEASE => {
            typed!(req, ops::HardwareRelease, |p| svc.hardware.release(p.knob).await.map(|()| Empty {}))
        }
        n::HARDWARE_TAKE_CONTROL => {
            typed!(req, ops::HardwareTakeControl, |p| svc.hardware.take_control(p.knob).await.map(|()| Empty {}))
        }
        n::HARDWARE_LEASE_MOVE => {
            typed!(req, ops::HardwareLeaseMove, |p| svc.hardware.move_lease(p.knob, &p.plugin).await.map(|()| Empty {}))
        }
        n::HARDWARE_CONFIRM_RESET => {
            typed!(req, ops::HardwareConfirmReset, |p| svc
                .hardware
                .reset_confirm(&p.plugin, p.knob)
                .await
                .map(|()| Empty {}))
        }
        n::ACTIONS_LIST => {
            typed!(req, ops::ActionsList, |p| crate::broker::actions::list(&state.ctx, p.plugin.as_ref()).await)
        }
        n::ACTIONS_FORGET => typed!(req, ops::ActionsForget, |p| svc
            .broker
            .forget_actions(&p.plugin, p.action.as_deref())
            .await
            .map(|()| Empty {})),
        // check_access refuses unknown ops before this point; keep the match total anyway.
        other => failed(req.id, rpc_err(ErrorCode::Einval, format!("unknown op `{other}`"))),
    }
}

/// `copy.done {plugin}` (§8.2, D-COPY-PATH): a renderer copied the text of a host Copy button
/// of an installed plugin. At most [`api::COPY_DONE_PER_SECOND`] per connection in any second
/// (`ERATE`); then every plugin's `clipboard.write` is refused for 60 s (§5.3), so none can
/// replace what the user is about to paste. An unknown plugin is `EINVAL` and counts nothing.
fn copy_done(state: &ApiState, conn: ConnId, plugin: &crate::types::PluginId) -> RpcResult<Empty> {
    if state.ctx.svc().registry.get(plugin).is_none() {
        return Err(RpcError::invalid(format!("`{plugin}` is not installed")));
    }
    state.take_copy_slot(conn, tokio::time::Instant::now())?;
    state.ctx.svc().broker.note_host_copy();
    Ok(Empty {})
}

/// The op of `conn` created consent request `c`: it gets `consent.resolved` too (§8.2).
fn note_origin(state: &ApiState, conn: ConnId, c: Option<&api::ConsentRequest>) {
    if let Some(c) = c {
        state.note_consent_origin(&c.consent_id, conn);
    }
}

fn not_installed(id: &crate::types::PluginId) -> RpcError {
    rpc_err(ErrorCode::Enoent, format!("`{id}` is not installed"))
}

/// Home reported its shortcut's appid (§8.3): keep it in `state.json` and record the shortcut
/// in the install manifest (§9.4, `{shortcut: <appid>}`), so uninstall removes it.
fn record_home_appid(ctx: &HostCtx, appid: crate::types::AppId) {
    if ctx.state().read(|d| d.file.home_appid) != Some(appid) {
        let r = ctx.state().update(|d| {
            d.file.home_appid = Some(appid);
            Ok(())
        });
        if let Err(e) = r {
            tracing::warn!(error = %e, "cannot record Home's appid in state.json");
        }
    }
    let entry = bathys_doctor::install_manifest::shortcut_entry(appid.0);
    if let Err(e) = bathys_doctor::install_manifest::append(&ctx.paths().install_manifest_file(), entry) {
        tracing::warn!(error = %e, "cannot record Home's shortcut in the install manifest");
    }
}

/// How long `safemode.set` waits before restarting, so its answer reaches the client.
const RESTART_DELAY: Duration = Duration::from_millis(200);

/// `safemode.set {on}` (§4): write or remove `state/safe-mode`, then restart hostd when the
/// mode of this run differs from what was asked.
fn safemode_set(ctx: &HostCtx, on: bool) -> RpcResult<()> {
    let file = ctx.paths().safe_mode_file();
    let r = if on {
        crate::runs::write_safe_mode_file(&file, "turned on by a trusted client (safemode.set)")
    } else {
        crate::runs::clear_safe_mode_file(&file)
    };
    r.map_err(|e| internal(format!("cannot update state/safe-mode: {e}")))?;
    tracing::warn!(on, "safe mode changed by a trusted client");
    if ctx.safe_mode().on() != on {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(RESTART_DELAY).await;
            ctx.request_shutdown(ShutdownReason::Restart);
        });
    }
    Ok(())
}

/// `remote.pair.start` (§8.5): needs remote access on (the LAN port must be reachable).
fn pair_start(state: &ApiState) -> RpcResult<api::RemotePairStart> {
    if !state.ctx.settings().remote.enabled {
        return Err(rpc_err(ErrorCode::Ebusy, "turn on remote access first (settings: remote.enabled)"));
    }
    let cert = state.lan_cert().map_err(|e| internal(format!("no LAN certificate: {e}")))?;
    state.pairing.start(state.ctx.clock(), cert.fingerprint)
}

/// The hostd path that serves an installed plugin's re-encoded manifest `icon` (§8.2
/// `plugins.list` `icon`; as `ConsentRequest.plugin.icon` without the consent id).
pub fn installed_icon_path(m: &bathys_proto::manifest::Manifest) -> Option<String> {
    m.icon.as_ref().map(|icon| format!("/plugin-assets/{}/{icon}", m.id))
}

/// `plugins.list` from the registry and the supervisor (§8.2): the installed manifest's
/// `settings` (the settings form), its icon path, and the crash breaker's `steam.call`
/// suspension (`shimCallsSuspended`, lifted by `plugin.enable`).
pub fn plugins_list(ctx: &HostCtx) -> Vec<PluginEntry> {
    let svc = ctx.svc();
    let health = ctx.layer_health();
    let layer_state = |l: Layer| match l {
        Layer::L0 => health.l0.state,
        Layer::L1 => health.l1.state,
        Layer::L2 => health.l2.state,
        Layer::L3 => health.l3.state,
    };
    // An L3 surface works while its own point does, whatever another point did (the VM device test: every chip said
    // "Paused" for a failed pages point); others follow their layer.
    let paused = svc.steam.paused_points();
    let status = |kind: bathys_proto::manifest::SurfaceKind| match (
        layer_state(kind.layer()),
        crate::steam::l3::mount_point(kind),
    ) {
        (LayerState::Ok | LayerState::Degraded, Some(p)) if paused.contains(&p) => SurfaceStatus::Paused,
        (LayerState::Ok | LayerState::Degraded, Some(_)) => SurfaceStatus::Works,
        (s, _) => SurfaceStatus::from_layer_state(s),
    };
    // Read now, not at the registry's last reload: the crash breaker suspends without one.
    let shim_suspended = ctx.state().read(|d| d.file.shim_calls_suspended.clone());
    svc.registry
        .list()
        .into_iter()
        .map(|r| {
            let m = &r.ctx.manifest;
            let rt = svc.supervisor.status(&r.ctx.id);
            PluginEntry {
                id: r.ctx.id.clone(),
                name: m.name.clone(),
                version: m.version.to_string(),
                enabled: r.enabled,
                state: if r.revoked.is_some() { PluginState::Revoked } else { rt.state },
                robustness: m.robustness(),
                source: r.ctx.source,
                contributes: ContributesView::from(&m.contributes),
                permissions: m.permissions.clone(),
                granted: r.ctx.granted.to_vec(),
                surfaces: m
                    .surfaces()
                    .into_iter()
                    .map(|s| SurfaceEntry {
                        surface: s.kind,
                        id: s.id.to_owned(),
                        title: s.title.to_owned(),
                        status: status(s.kind),
                    })
                    .collect(),
                late_replies: rt.late_replies,
                settings: m.settings.clone(),
                icon: installed_icon_path(m),
                shim_calls_suspended: shim_suspended.contains(&r.ctx.id),
            }
        })
        .collect()
}

/// `health` (§8.2), assembled from every module.
pub async fn health(state: &ApiState) -> Health {
    let ctx = &state.ctx;
    let svc = ctx.svc();
    let steam = svc.steam.health().await;
    Health {
        layers: ctx.layer_health(),
        isolation: svc.supervisor.last_isolation(),
        kernel: svc.supervisor.kernel(),
        steam: steam.steam,
        gamescope: GamescopeHealth {
            present: !ctx.gamescope_env().is_empty(),
            action_binding: state.overlay.action_binding(),
        },
        hardware: svc.hardware.health().await,
        debug_flag: steam.debug_flag,
        cdp: steam.cdp,
        restart_tracker: steam.restart_tracker,
        web: WebHealth { bound: state.tcp.loopback().is_some() },
        l3: steam.l3,
        safe_mode: ctx.safe_mode().on(),
        focus_appid: svc.steam.focus_ctx().appid,
        media: Some(svc.media.health()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unix_cli_overlay_home_become_trusted() {
        let unix = Endpoint::Unix { uid: 1000, pid: None };
        for k in [ClientKind::Cli, ClientKind::Overlay, ClientKind::Home] {
            assert_eq!(hello_class(&unix, k, ClientClass::Local), ClientClass::Trusted);
            assert_eq!(hello_class(&Endpoint::Loopback, k, ClientClass::Local), ClientClass::Local);
        }
        assert_eq!(hello_class(&unix, ClientKind::Web, ClientClass::Local), ClientClass::Local);
        assert_eq!(
            hello_class(&Endpoint::Lan { device_id: None }, ClientKind::Home, ClientClass::Unpaired),
            ClientClass::Unpaired
        );
        assert_eq!(
            hello_class(&Endpoint::Lan { device_id: Some("d".into()) }, ClientKind::Home, ClientClass::Remote),
            ClientClass::Remote
        );
    }
}
