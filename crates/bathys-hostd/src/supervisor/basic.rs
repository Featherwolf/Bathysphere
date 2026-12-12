// SPDX-License-Identifier: GPL-2.0-or-later
//! M1's implementation of [`Supervisor`]: a thin wrapper over [`Core`], which holds the state
//! and lifecycle ([`super::lifecycle`]) and the surfaces ([`super::surfaces`]).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use bathys_proto::api::{
    CommandRunParams, IsolationReport, KernelHealth, LinkOpenParams, LogEntry, MenuRunParams, SurfaceCloseParams,
    SurfaceOpenParams, SurfaceOpenResult, UiEventParams, UiSettingParams,
};
use bathys_proto::rpc::broker::Opened;
use bathys_proto::rpc::HostEvent;

use super::lifecycle::Core;
use super::{DialogTarget, Supervisor, SupervisorConfig};
use crate::ctx::HostCtx;
use crate::types::{
    rpc_err, ConnId, DeactivateReason, ErrorCode, PluginCtx, PluginId, RpcResult, RuntimeStatus, SurfaceRef,
};
use crate::{Component, StartError};

/// The supervisor.
#[derive(Debug, Clone)]
pub struct BasicSupervisor {
    core: Arc<Core>,
}

impl BasicSupervisor {
    /// A supervisor over `ctx`.
    pub fn new(ctx: HostCtx, config: SupervisorConfig) -> BasicSupervisor {
        BasicSupervisor { core: Core::new(ctx, config) }
    }

    /// The core (tests).
    pub fn core(&self) -> &Arc<Core> {
        &self.core
    }
}

#[async_trait]
impl Component for BasicSupervisor {
    async fn start(&self) -> Result<(), StartError> {
        self.core.start();
        Ok(())
    }

    async fn shutdown(&self) {
        self.core.shutdown().await;
    }
}

#[async_trait]
impl Supervisor for BasicSupervisor {
    async fn open_surface(&self, conn: ConnId, p: &SurfaceOpenParams) -> RpcResult<SurfaceOpenResult> {
        self.core.open_surface(conn, p).await
    }

    async fn close_surface(&self, conn: ConnId, p: &SurfaceCloseParams) -> RpcResult<()> {
        self.core.close_surface(conn, p).await
    }

    async fn ui_event(&self, conn: ConnId, p: &UiEventParams) -> RpcResult<()> {
        self.core.ui_event(conn, p).await
    }

    async fn ui_setting(&self, conn: ConnId, p: &UiSettingParams) -> RpcResult<()> {
        self.core.ui_setting(conn, p).await
    }

    async fn link_open(&self, conn: ConnId, p: &LinkOpenParams) -> RpcResult<Opened> {
        self.core.link_open(conn, p).await
    }

    async fn run_command(&self, conn: ConnId, p: &CommandRunParams) -> RpcResult<()> {
        self.core.run_command(conn, p).await
    }

    async fn run_menu(&self, conn: ConnId, p: &MenuRunParams) -> RpcResult<()> {
        self.core.run_menu(conn, p).await
    }

    async fn deliver_event(&self, ev: &HostEvent) {
        self.core.deliver_event(ev).await;
    }

    fn is_open(&self, s: &SurfaceRef) -> bool {
        self.core.is_open(s)
    }

    fn has_open_surface(&self, plugin: &PluginId) -> bool {
        self.core.has_open_surface(plugin)
    }

    fn has_home_or_overlay_surface(&self, plugin: &PluginId) -> bool {
        self.core.has_home_or_overlay_surface(plugin)
    }

    fn dialog_target(&self, plugin: &PluginId, which: DialogTarget) -> Option<ConnId> {
        self.core.dialog_target(plugin, which)
    }

    fn route_targets(&self, plugin: &PluginId, id: &str) -> RpcResult<Vec<ConnId>> {
        self.core.route_targets(plugin, id)
    }

    fn route_pages(&self, plugin: &PluginId) -> Vec<(ConnId, String)> {
        self.core.route_pages(plugin)
    }

    fn set_route_params(&self, plugin: &PluginId, id: &str, params: std::collections::BTreeMap<String, String>) {
        self.core.set_route_params(plugin, id, params)
    }

    async fn refresh(&self, s: &SurfaceRef) -> RpcResult<()> {
        self.core.refresh(s)
    }

    async fn open_modal(&self, parent: &SurfaceRef, tree: Value) -> RpcResult<String> {
        self.core.open_modal(parent, tree).await
    }

    async fn set_styles(
        &self,
        plugin: &Arc<PluginCtx>,
        run: crate::types::RunId,
        sheets: Vec<String>,
    ) -> RpcResult<()> {
        self.core.set_styles(plugin, run, sheets).await
    }

    fn styles(&self, plugin: &PluginId) -> Vec<String> {
        self.core.styles(plugin)
    }

    fn ref_target(&self, plugin: &PluginId, p: &bathys_proto::rpc::broker::RefParams) -> RpcResult<(ConnId, bool)> {
        self.core.ref_target(plugin, p)
    }

    fn element_instances(&self, conn: ConnId) -> Vec<bathys_proto::api::SurfaceCloseParams> {
        self.core.element_instances(conn)
    }

    fn layout(&self, conn: ConnId, plugin: &PluginId, l: bathys_proto::rpc::LayoutParams) -> RpcResult<()> {
        self.core.layout(conn, plugin, l)
    }

    fn paint(&self, plugin: &PluginId, drops: &[bathys_proto::shim::PaintDrop], slow_ms: Option<u32>) {
        self.core.paint(plugin, drops, slow_ms)
    }

    async fn close_modal(&self, plugin: &PluginId, modal_id: &str) -> RpcResult<()> {
        self.core.close_modal(plugin, modal_id).await
    }

    fn set_subscriptions(&self, plugin: &PluginId, names: Vec<String>) -> RpcResult<()> {
        self.core.set_subscriptions(plugin, names)
    }

    fn status(&self, plugin: &PluginId) -> RuntimeStatus {
        self.core.status(plugin)
    }

    fn logs(&self, plugin: &PluginId, lines: Option<u32>) -> RpcResult<Vec<LogEntry>> {
        self.core
            .ctx
            .svc()
            .registry
            .get(plugin)
            .ok_or_else(|| rpc_err(ErrorCode::Enoent, format!("`{plugin}` is not installed")))?;
        Ok(self.core.logs.tail(plugin, lines, self.core.ctx.now_ms()))
    }

    fn remove_logs(&self, plugin: &PluginId) -> std::io::Result<()> {
        self.core.logs.remove(plugin)
    }

    fn last_isolation(&self) -> Option<IsolationReport> {
        self.core.isolation()
    }

    fn kernel(&self) -> KernelHealth {
        self.core.config.launcher.kernel()
    }

    fn steam_callback(
        &self,
        plugin: &PluginId,
        run: crate::types::RunId,
        p: bathys_proto::rpc::SteamCallbackParams,
    ) -> bool {
        self.core.steam_callback(plugin, run, p)
    }

    fn delivered_media(&self, plugin: &PluginId, reference: &str) -> bool {
        self.core.delivered_media(plugin, reference)
    }

    fn delivered_data_url(&self, plugin: &PluginId, sha256_hex: &str) -> Option<String> {
        self.core.delivered_data_url(plugin, sha256_hex)
    }

    async fn stop_plugin(&self, plugin: &PluginId, reason: DeactivateReason) {
        self.core.stop_plugin(plugin, reason).await;
    }

    async fn clear_suspension(&self, plugin: &PluginId) {
        self.core.clear_suspension(plugin).await;
    }
}
