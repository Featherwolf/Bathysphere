// SPDX-License-Identifier: GPL-2.0-or-later
//! The store-page point (SPEC §7.4): `shim-store.js` in an isolated world of a game's store page draws the
//! `storePageSections` of enabled plugins. hostd says which sections to draw (`store.sections`) for the page's app,
//! which it reads from the URL of the frame it injects into, and answers only `surface.open`, `surface.close` and
//! `ui.event`. Everything the page sends is untrusted: the page's own scripts can cover or hide what is drawn, so no
//! dialog is shown there and no press there is a user activation (`supervisor::surfaces`).

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bathys_proto::api::{Push, SurfaceCloseParams, SurfaceOpenParams, UiEventParams};
use bathys_proto::manifest::{StorePosition, SurfaceKind};
use bathys_proto::shim::{op_names, push_names, HelloParams, StoreSection, StoreSections};
use bathys_proto::Layer;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::ctx::HostCtx;
use crate::steam::cdp::{CdpLink, CdpLinkConfig, InjectionInfo, LinkEvents, LostReason};
use crate::steam::shim::ShimLink;
use crate::types::{rpc_err, ErrorCode, PluginId, RpcResult};

/// The store-page point: its CDP link and the sections it draws.
#[derive(Clone)]
pub struct StorePage {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for StorePage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StorePage").finish_non_exhaustive()
    }
}

struct Inner {
    ctx: HostCtx,
    link: CdpLink,
    st: Mutex<State>,
}

#[derive(Default)]
struct State {
    inj: Option<InjectionInfo>,
    sections: Vec<StoreSection>,
}

fn de<T: DeserializeOwned>(p: Value) -> RpcResult<T> {
    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))
}

fn to_value<T: serde::Serialize>(v: &T) -> RpcResult<Value> {
    serde_json::to_value(v).map_err(|e| rpc_err(ErrorCode::Einternal, e.to_string()))
}

impl StorePage {
    /// The point over `cfg` (a [`crate::steam::cdp::LinkKind::StorePage`] link).
    pub fn new(ctx: HostCtx, cfg: CdpLinkConfig) -> StorePage {
        let inner = Arc::new(Inner { link: CdpLink::new(ctx.clone(), cfg), ctx, st: Mutex::default() });
        let events: Arc<dyn LinkEvents> = inner.clone();
        inner.link.set_events(Arc::downgrade(&events));
        StorePage { inner }
    }

    /// Start watching for store pages.
    pub fn start(&self) {
        self.inner.link.start();
    }

    /// Stop, ending any injection.
    pub async fn stop(&self) {
        self.inner.link.stop().await;
    }

    /// Plugins or layers changed: tell the page which sections to draw now.
    pub fn refresh(&self) {
        self.inner.push_sections();
    }

    /// A plugin's checked stylesheets (§6.9), to the store page while one of its sections is drawn there.
    pub fn push_styles(&self, plugin: &PluginId, sheets: &[String]) {
        if self.inner.st().sections.iter().any(|s| &s.plugin == plugin) {
            self.inner.push_styles(plugin, sheets.to_vec());
        }
    }
}

impl Inner {
    fn st(&self) -> std::sync::MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The store-page sections of enabled, runnable plugins (none while L3 is off).
    fn sections(&self) -> Vec<StoreSection> {
        if !self.ctx.layer_switched_on(Layer::L3) {
            return Vec::new();
        }
        let reg = self.ctx.svc().registry.clone();
        let mut out = Vec::new();
        for r in reg.list() {
            if !(r.enabled && r.revoked.is_none() && reg.runnable(&r.ctx.id).is_ok()) {
                continue;
            }
            out.extend(r.ctx.manifest.contributes.store_page_sections.iter().map(|s| StoreSection {
                plugin: r.ctx.id.clone(),
                plugin_name: r.ctx.name().to_owned(),
                id: s.id.clone(),
                title: s.title.clone(),
                position: s.position.unwrap_or(StorePosition::BottomCenter),
            }));
        }
        out
    }

    fn push_sections(&self) {
        let Some(appid) = self.st().inj.and_then(|i| i.appid) else { return };
        let sections = self.sections();
        self.st().sections.clone_from(&sections);
        let _ = ShimLink::push(
            &self.link,
            &Push::new(push_names::STORE_SECTIONS, &StoreSections { appid, sections: sections.clone() }),
        );
        // The stylesheets the plugins with sections here have set already (a running plugin sets them once).
        let mut plugins: Vec<&PluginId> = sections.iter().map(|s| &s.plugin).collect();
        plugins.dedup();
        for p in plugins {
            let sheets = self.ctx.svc().supervisor.styles(p);
            if !sheets.is_empty() {
                self.push_styles(p, sheets);
            }
        }
    }

    fn push_styles(&self, plugin: &PluginId, sheets: Vec<String>) {
        let p = bathys_proto::shim::StylesPush { plugin: plugin.clone(), sheets };
        let _ = ShimLink::push(&self.link, &Push::new(push_names::STYLES, &p));
    }

    fn drawn(&self, plugin: &PluginId, id: &str) -> bool {
        self.st().sections.iter().any(|s| &s.plugin == plugin && s.id == id)
    }
}

#[async_trait]
impl LinkEvents for Inner {
    async fn on_request(&self, inj: InjectionInfo, op: &str, p: Value) -> RpcResult<Value> {
        if self.st().inj != Some(inj) {
            return Err(rpc_err(ErrorCode::Eperm, "not the current injection"));
        }
        let svc = self.ctx.svc();
        match op {
            op_names::SURFACE_OPEN => {
                let sp: SurfaceOpenParams = de(p)?;
                if sp.surface != SurfaceKind::StorePageSection || !self.drawn(&sp.plugin, &sp.id) {
                    return Err(rpc_err(ErrorCode::Eperm, "not a section of the latest store.sections"));
                }
                if sp.ctx.appid.map(|a| a.0) != inj.appid {
                    return Err(rpc_err(ErrorCode::Eperm, "not the app of this store page"));
                }
                to_value(&svc.supervisor.open_surface(inj.conn, &sp).await?)
            }
            op_names::SURFACE_CLOSE => {
                svc.supervisor.close_surface(inj.conn, &de::<SurfaceCloseParams>(p)?).await?;
                Ok(json!({}))
            }
            op_names::UI_EVENT => svc.supervisor.ui_event(inj.conn, &de::<UiEventParams>(p)?).await.map(|()| json!({})),
            other => Err(rpc_err(ErrorCode::Einval, format!("`{other}` is not a store-page op"))),
        }
    }

    async fn on_hello(&self, inj: InjectionInfo, _hello: Option<HelloParams>) {
        self.st().inj = Some(inj);
        self.push_sections();
    }

    async fn on_lost(&self, inj: InjectionInfo, _counted: bool, _reason: LostReason) {
        let mut st = self.st();
        if st.inj == Some(inj) {
            *st = State::default();
        }
    }

    async fn on_unanswered(&self, inj: InjectionInfo, p: Value, v: Value) {
        let (Ok(sp), Some(inst)) = (serde_json::from_value::<SurfaceOpenParams>(p), v["inst"].as_u64()) else { return };
        let cp = SurfaceCloseParams { plugin: sp.plugin, surface: sp.surface.into(), id: sp.id, inst: Some(inst) };
        let _ = self.ctx.svc().supervisor.close_surface(inj.conn, &cp).await;
    }

    fn on_status(&self) {}
}
