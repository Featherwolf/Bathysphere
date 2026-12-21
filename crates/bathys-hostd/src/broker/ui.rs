// SPDX-License-Identifier: GPL-2.0-or-later
//! `ui.refresh`, `ui.confirm`, `ui.details`, `ui.modal.open/close`, `ui.openUrl`, `ui.navigate`, `ui.styles` and
//! `ui.ref` (§5.3), the `link.open` flow and the [`Dialogs`] service ([`HostDialogs`]). Owner: M2.
//!
//! - `ui.refresh` and `ui.modal.*` delegate the surface and modal state to
//!   [`crate::supervisor::Supervisor::refresh`] / `open_modal` / `close_modal` (the 4/s per
//!   instance limit is the dispatcher's). The newest modal id is remembered so a dialog opened
//!   while it is still open names it in `over`.
//! - `ui.confirm`, `ui.details` and the `ui.openUrl` sheet are host dialogs shown with
//!   [`Dialogs::show`] on [`crate::supervisor::Supervisor::dialog_target`] (`EINVAL` when the
//!   plugin shows no surface). One dialog per plugin (`EBUSY`); only the receiving connection
//!   may answer (`EPERM`); B answers `false` (or `null` for details) from the renderer; a closed
//!   connection, a deactivated plugin, [`Dialogs::close_for_plugin`] and hostd shutdown cancel.
//!   An affirmative answer to an openUrl confirm or a hardware confirm within 1 s of the push
//!   is refused (the input delay of §4 and §5.3, enforced by hostd as well as the renderer).
//!   While a dialog of a plugin is open its activation windows stop ([`super::limits`]) and
//!   [`crate::events::Event::HostUiShown`] reports host UI (the first dialog opening and the
//!   last one closing).
//! - `ui.openUrl` / `link.open`: URL rules (`EINVAL`), the activation (the dispatcher's, or the
//!   `link.open` op itself), the sheet with the URL re-serialised by the WHATWG parser and its
//!   registrable domain (public suffix list compiled into hostd), a confirm the first time per
//!   plugin and host and whenever the URL has a query or fragment or is longer than 200 bytes;
//!   approvals remembered in `state.json` only when accepted in Home or the overlay; the open
//!   button hands `steam://openurl/<url>` to Steam ([`SteamUrls`]) for Home, the overlay and
//!   shim-l3, while the web UI opens its own tab.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, Weak};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::oneshot;
use tokio::time::{Duration, Instant};

use bathys_proto::api::{
    push_names, DialogAnswerParams, DialogClosedPush, DialogKind, DialogOpenPush, DialogValue, Push, RouteOpenPush,
};
use bathys_proto::navigate::{self, Navigation};
use bathys_proto::rpc::broker::{self as b, methods, BrokerMethod, ModalId, Opened};

use super::{Dialogs, Shared};
use crate::clients::Offer;
use crate::ctx::HostCtx;
use crate::events::HostUiSource;
use crate::supervisor::DialogTarget;
use crate::types::{
    rpc_err, CallCtx, ConnId, ErrorCode, Permission, PluginCtx, PluginId, Renderer, RpcResult, Surface, SurfaceRef,
};
use crate::util;

/// The input delay of confirms (§4, §5.3): an Allow/Open earlier than this is refused.
pub const CONFIRM_INPUT_DELAY: Duration = Duration::from_secs(1);

/// The title hostd gives the openUrl sheet (renderers may draw their own wording).
pub const OPEN_URL_TITLE: &str = "Open link";

/// Hands `steam://` URLs to Steam (L0).
#[async_trait]
pub trait SteamUrls: Send + Sync + fmt::Debug {
    /// Open `url` (a `steam://openurl/https://…` URL). Errors: `ENOTSUP` when nothing can take
    /// `steam://` URLs on this device.
    async fn open(&self, ctx: &HostCtx, url: &str) -> RpcResult<()>;
}

/// Through M3 ([`crate::steam::SteamService::open_steam_url`]), which knows which Steam root
/// (native or Flatpak) is in use.
#[derive(Debug, Default)]
pub struct ServiceSteamUrls;

#[async_trait]
impl SteamUrls for ServiceSteamUrls {
    async fn open(&self, ctx: &HostCtx, url: &str) -> RpcResult<()> {
        ctx.svc().steam.open_steam_url(url).await
    }
}

/// Records the URLs it was asked to open (tests and the fake host config).
#[derive(Debug, Default)]
pub struct RecordingSteamUrls {
    opened: Mutex<Vec<String>>,
}

impl RecordingSteamUrls {
    /// Every URL opened so far.
    pub fn opened(&self) -> Vec<String> {
        self.opened.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

#[async_trait]
impl SteamUrls for RecordingSteamUrls {
    async fn open(&self, _ctx: &HostCtx, url: &str) -> RpcResult<()> {
        self.opened.lock().unwrap_or_else(|p| p.into_inner()).push(url.to_owned());
        Ok(())
    }
}

/// `EINVAL` unless the plugin shows a surface a dialog can go to (checked before `ui.openUrl`
/// consumes the activation).
pub(super) fn check_open_surface(sh: &Shared, call: &CallCtx) -> RpcResult<()> {
    target(sh, &call.plugin.id).map(|_| ())
}

/// What a `ui.navigate` call opens (§5.6): one of the plugin's routes, a reviewed Steam page, or nothing.
pub(super) fn navigation<'a>(call: &'a CallCtx, p: &Value) -> Option<Navigation<'a>> {
    navigate::navigate(&call.plugin.manifest, p.get("path")?.as_str()?)
}

/// Before `ui.navigate` consumes the activation: a route needs somewhere to open ([`crate::supervisor::Supervisor::route_targets`]).
pub(super) fn check_navigation(sh: &Shared, call: &CallCtx, p: &Value) -> RpcResult<()> {
    match navigation(call, p) {
        Some(Navigation::Route(r, _)) => sh.ctx.svc().supervisor.route_targets(&call.plugin.id, &r.id).map(|_| ()),
        _ => Ok(()),
    }
}

/// A page a user action asked for that can't open where it was pressed (`EBUSY` from [`check_navigation`]: Steam with
/// the route point paused, no Home or overlay): a dialog of the plugin there says so, so the press is answered
/// rather than doing nothing. The caller has spent the action, so it is one dialog per press. The page keeps
/// the path's values, so Home's Pages opens what was asked for (it said `board: undefined`).
pub(super) fn tell_unopened(sh: &Shared, call: &CallCtx, p: &Value) {
    if let Some(Navigation::Route(r, params)) = navigation(call, p) {
        sh.ctx.svc().supervisor.set_route_params(&call.plugin.id, &r.id, params);
    }
    let Ok(conn) = target(sh, &call.plugin.id) else { return };
    let mut d = dialog(&call.plugin, DialogKind::Details, "This page can't open here".into());
    d.over = over(sh, &call.plugin.id);
    d.body = Some("Open Bathysphere Home to see it.".into());
    let dialogs = sh.dialogs.clone();
    tokio::spawn(async move { dialogs.show(conn, d).await });
}

/// `ui.navigate` (§5.6), activation consumed: a route opens full-screen where the plugin was last used (a
/// `route.open` push), a reviewed Steam page through its `steam://` URL (L0).
async fn navigate_to(sh: &Shared, call: &CallCtx, p: &Value) -> RpcResult<()> {
    let plugin = &call.plugin.id;
    match navigation(call, p) {
        Some(Navigation::Route(r, params)) => {
            let sup = &sh.ctx.svc().supervisor;
            let conns = sup.route_targets(plugin, &r.id)?;
            let push = Push::new(push_names::ROUTE_OPEN, &RouteOpenPush { plugin: plugin.clone(), id: r.id.clone() });
            // §7.1: over the plugin's share of shim-l3's queue (Steam busy), the page does not open and its params stay.
            let offers: Vec<Offer> = conns.into_iter().map(|conn| sh.ctx.clients().offer(conn, &push)).collect();
            if offers.contains(&Offer::Refused) {
                return Err(rpc_err(ErrorCode::Ebusy, "Steam is busy: try again"));
            }
            sup.set_route_params(plugin, &r.id, params);
            Ok(())
        }
        Some(Navigation::SteamPage(url)) => sh.cfg.steam_urls.open(&sh.ctx, &url).await,
        None => Ok(()),
    }
}

/// `ui.navigate {back: true}` (§5.6): every open page of the plugin closes, as B closes it (a `route.close` push to
/// the connection showing it); with none open, nothing happens.
fn navigate_back(sh: &Shared, plugin: &PluginId) {
    for (conn, id) in sh.ctx.svc().supervisor.route_pages(plugin) {
        let push = Push::new(push_names::ROUTE_CLOSE, &RouteOpenPush { plugin: plugin.clone(), id });
        sh.ctx.clients().send(conn, &push);
    }
}

/// `ui.navigate {closeSideMenus: true}` (§5.6, §7.3): where the plugin was last used in Steam, shim-l3 closes
/// Steam's side menus (a `sideMenus.close` push) once per user action of the plugin in the last 2 s, whether a
/// `Navigate` used it up or not ([`super::limits::Limiter::take_side_menus`]; `EPERM` without one); anywhere else
/// nothing happens.
fn close_side_menus(sh: &Shared, plugin: &PluginId) -> RpcResult<()> {
    let Some(conn) = sh.ctx.svc().supervisor.dialog_target(plugin, DialogTarget::AnyRenderer) else { return Ok(()) };
    if sh.ctx.clients().info(conn).and_then(|c| c.renderer()) != Some(Renderer::ShimL3) {
        return Ok(());
    }
    let window = bathys_proto::caps::activation_window_ms(methods::UiNavigate::NAME).unwrap_or_default();
    if !sh.limits.take_side_menus(plugin, window) {
        return Err(rpc_err(
            ErrorCode::Eperm,
            "closing Steam's side menus needs a user action of the plugin in the last 2 s, once each",
        ));
    }
    sh.ctx.clients().send(conn, &Push::new(bathys_proto::shim::push_names::SIDE_MENUS_CLOSE, &b::Empty {}));
    Ok(())
}

/// The user activation a `ui.ref` action needs (§5.3): `showPopover` and `requestFullscreen` consume one of the last
/// 2 s; `scrollIntoView` and `play` of a video with sound need one they do not consume; `focus` without one goes on
/// marked `noActivation`, for shim-l3 to run only after a move of Steam's focus the user made (`Ok(true)`).
fn ref_activation(sh: &Shared, plugin: &PluginId, op: b::RefOp, sounds: bool) -> RpcResult<bool> {
    use b::RefOp::*;
    let window = crate::supervisor::elements::ACTIVATION_MS;
    let ok = match op {
        ShowPopover | RequestFullscreen => sh.limits.consume_activation(plugin, methods::UiRef::NAME, window),
        Focus => return Ok(!sh.limits.has_activation(plugin, methods::UiRef::NAME, window)),
        ScrollIntoView => sh.limits.has_activation(plugin, methods::UiRef::NAME, window),
        Play if sounds => sh.limits.has_activation(plugin, methods::UiRef::NAME, window),
        _ => true,
    };
    ok.then_some(false)
        .ok_or_else(|| rpc_err(ErrorCode::Eperm, "this needs a user action of the plugin in the last 2 s"))
}

fn target(sh: &Shared, plugin: &PluginId) -> RpcResult<ConnId> {
    sh.ctx
        .svc()
        .supervisor
        .dialog_target(plugin, DialogTarget::AnyRenderer)
        .ok_or_else(|| rpc_err(ErrorCode::Einval, "host dialogs need an open surface of the plugin"))
}

/// The plugin's modal a dialog appears over, if one is open.
fn over(sh: &Shared, plugin: &PluginId) -> Option<String> {
    let m = sh.limits.last_modal(plugin)?;
    let r = SurfaceRef { plugin: plugin.clone(), surface: Surface::Modal, id: m.clone(), inst: None };
    sh.ctx.svc().supervisor.is_open(&r).then_some(m)
}

pub(super) fn dialog(plugin: &PluginCtx, kind: DialogKind, title: String) -> DialogOpenPush {
    DialogOpenPush {
        dialog_id: String::new(),
        plugin: plugin.id.clone(),
        plugin_name: plugin.name().to_owned(),
        kind,
        over: None,
        title,
        body: None,
        lines: None,
        ok: None,
        cancel: None,
        destructive: None,
        url: None,
        domain: None,
        knob: None,
        confirm: None,
        prompt: None,
    }
}

/// Serve one of this file's methods; `p` is already normalized and authorized.
pub(super) async fn handle(sh: &Arc<Shared>, call: &CallCtx, method: &str, p: Value) -> RpcResult<Value> {
    let plugin = &call.plugin;
    let sup = &sh.ctx.svc().supervisor;
    match method {
        methods::UiRefresh::NAME => {
            let p = b::parse_params::<methods::UiRefresh>(&p)?;
            let r = SurfaceRef { plugin: plugin.id.clone(), surface: p.surface.into(), id: p.id, inst: Some(p.inst) };
            sup.refresh(&r).await?;
            b::result_value::<methods::UiRefresh>(&b::Empty {})
        }
        methods::UiConfirm::NAME => {
            let p = b::parse_params::<methods::UiConfirm>(&p)?;
            let conn = target(sh, &plugin.id)?;
            let mut d = dialog(plugin, DialogKind::Confirm, p.title);
            d.over = over(sh, &plugin.id);
            d.body = Some(p.body);
            d.lines = p.lines;
            d.ok = Some(p.ok);
            d.cancel = p.cancel;
            d.destructive = p.destructive;
            let answer = sh.dialogs.show(conn, d).await?;
            b::result_value::<methods::UiConfirm>(&(answer == Some(true)))
        }
        methods::UiDetails::NAME => {
            let p = b::parse_params::<methods::UiDetails>(&p)?;
            let conn = target(sh, &plugin.id)?;
            let mut d = dialog(plugin, DialogKind::Details, p.title);
            d.over = over(sh, &plugin.id);
            d.body = Some(p.body);
            d.lines = p.lines;
            sh.dialogs.show(conn, d).await?;
            b::result_value::<methods::UiDetails>(&b::Empty {})
        }
        methods::UiModalOpen::NAME => {
            let p = b::parse_params::<methods::UiModalOpen>(&p)?;
            let parent =
                SurfaceRef { plugin: plugin.id.clone(), surface: p.surface.into(), id: p.id, inst: Some(p.inst) };
            let modal_id = sup.open_modal(&parent, p.tree).await?;
            sh.limits.set_last_modal(&plugin.id, Some(modal_id.clone()));
            b::result_value::<methods::UiModalOpen>(&ModalId { modal_id })
        }
        methods::UiModalClose::NAME => {
            let p = b::parse_params::<methods::UiModalClose>(&p)?;
            sup.close_modal(&plugin.id, &p.modal_id).await?;
            if sh.limits.last_modal(&plugin.id).as_deref() == Some(p.modal_id.as_str()) {
                sh.limits.set_last_modal(&plugin.id, None);
            }
            b::result_value::<methods::UiModalClose>(&b::Empty {})
        }
        methods::UiOpenUrl::NAME => {
            let p = b::parse_params::<methods::UiOpenUrl>(&p)?;
            let conn = target(sh, &plugin.id)?;
            let opened = open_url_flow(sh, plugin, conn, &p.url).await?;
            b::result_value::<methods::UiOpenUrl>(&Opened { opened })
        }
        methods::UiStyles::NAME => {
            let q = b::parse_params::<methods::UiStyles>(&p)?;
            sup.set_styles(plugin, call.run, q.sheets).await?;
            b::result_value::<methods::UiStyles>(&b::Empty {})
        }
        methods::UiRef::NAME => {
            let q = b::parse_params::<methods::UiRef>(&p)?;
            let (conn, sounds) = sup.ref_target(&plugin.id, &q)?;
            let push = bathys_proto::shim::RefPush {
                plugin: plugin.id.clone(),
                no_activation: ref_activation(sh, &plugin.id, q.op, sounds)?,
                r#ref: q,
            };
            // §7.1: over the plugin's share of shim-l3's queue (Steam busy), the action is refused, not queued.
            if sh.ctx.clients().offer(conn, &Push::new(bathys_proto::shim::push_names::REF, &push)) == Offer::Refused {
                return Err(rpc_err(ErrorCode::Ebusy, "Steam is busy: try again"));
            }
            b::result_value::<methods::UiRef>(&b::Empty {})
        }
        methods::UiNavigate::NAME => {
            let q = b::parse_params::<methods::UiNavigate>(&p)?;
            if q.back.is_some() {
                navigate_back(sh, &plugin.id);
            } else if q.close_side_menus.is_some() {
                close_side_menus(sh, &plugin.id)?;
            } else {
                navigate_to(sh, call, &p).await?;
            }
            b::result_value::<methods::UiNavigate>(&b::Empty {})
        }
        other => Err(rpc_err(ErrorCode::Einval, format!("unknown method `{other}`"))),
    }
}

/// [`super::Broker::open_link`]: `link.open` is itself the user activation.
pub(super) async fn open_link(
    sh: &Arc<Shared>,
    plugin: &Arc<PluginCtx>,
    conn: ConnId,
    href: &str,
) -> RpcResult<Opened> {
    if !plugin.has(Permission::UiOpenUrl) {
        return Err(rpc_err(ErrorCode::Eperm, "links open only for plugins that hold `ui.openUrl`"));
    }
    // The press replaces any earlier user action of the plugin (one activation slot) and is
    // spent on this sheet, so it can never also pay for another gated call.
    sh.limits.clear_activation(&plugin.id);
    let opened = open_url_flow(sh, plugin, conn, href).await?;
    Ok(Opened { opened })
}

/// A URL the sheet shows and opens: re-serialised by the WHATWG parser, with its host and
/// registrable domain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetUrl {
    /// The WHATWG serialisation (what is shown and opened).
    pub url: String,
    /// The lowercased host.
    pub host: String,
    /// The registrable domain (the host itself when the public suffix list has no answer).
    pub domain: String,
}

/// Check and re-serialise a `ui.openUrl` / `link.open` URL (§5.3; `EINVAL`).
pub fn sheet_url(url: &str) -> RpcResult<SheetUrl> {
    let host = b::check_open_url(url)?.host;
    let parsed = url::Url::parse(url).map_err(|_| rpc_err(ErrorCode::Einval, "`url` is not a valid URL"))?;
    let same_host = parsed.host_str().is_some_and(|h| h.eq_ignore_ascii_case(&host));
    if parsed.scheme() != "https"
        || !same_host
        || parsed.port().is_some_and(|p| p != 443)
        || !parsed.username().is_empty()
    {
        return Err(rpc_err(ErrorCode::Einval, "`url` must be an https:// URL on a hostname"));
    }
    let domain = psl::domain_str(&host).unwrap_or(&host).to_owned();
    Ok(SheetUrl { url: parsed.as_str().to_owned(), host, domain })
}

async fn open_url_flow(sh: &Arc<Shared>, plugin: &PluginCtx, conn: ConnId, url: &str) -> RpcResult<bool> {
    let su = sheet_url(url)?;
    let info =
        sh.ctx.clients().info(conn).ok_or_else(|| rpc_err(ErrorCode::Einval, "the renderer that asked is gone"))?;
    let renderer = info.renderer().ok_or_else(|| rpc_err(ErrorCode::Einval, "the connection draws no surfaces"))?;
    let approved = sh.ctx.state().read(|d| d.url_approved(&plugin.id, &su.host));
    let confirm = !approved || b::open_url_always_confirms(url);
    let mut d = dialog(plugin, DialogKind::OpenUrl, OPEN_URL_TITLE.to_owned());
    d.over = over(sh, &plugin.id);
    d.url = Some(su.url.clone());
    d.domain = Some(su.domain.clone());
    d.confirm = Some(confirm);
    let opened = sh.dialogs.show(conn, d).await? == Some(true);
    if !opened {
        return Ok(false);
    }
    if confirm && info.is_home_or_overlay() {
        let host = su.host.clone();
        let id = plugin.id.clone();
        sh.ctx.state().update(move |doc| {
            doc.approve_url(&id, &host);
            Ok(())
        })?;
    }
    match renderer {
        Renderer::Home | Renderer::Overlay | Renderer::ShimL3 | Renderer::StorePage => {
            let target = format!("steam://openurl/{}", su.url);
            sh.cfg.steam_urls.open(&sh.ctx, &target).await?;
        }
        // The web UI opens a new tab itself (noopener, noreferrer).
        Renderer::Web => {}
    }
    Ok(true)
}

// ---------------------------------------------------------------------------------------------
// The dialog service
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
struct OpenDialog {
    plugin: PluginId,
    conn: ConnId,
    kind: DialogKind,
    opened: Instant,
    delayed: bool,
    tx: Option<oneshot::Sender<Option<DialogValue>>>,
}

#[derive(Debug, Default)]
struct Table {
    by_id: HashMap<String, OpenDialog>,
    by_plugin: HashMap<PluginId, String>,
}

/// The host dialog service.
pub struct HostDialogs {
    ctx: HostCtx,
    shared: Weak<Shared>,
    table: Mutex<Table>,
}

impl fmt::Debug for HostDialogs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostDialogs").finish_non_exhaustive()
    }
}

/// Removes its dialog when the waiting call goes away (the plugin's run ended, the call was
/// dropped).
struct Pending<'a> {
    dialogs: &'a HostDialogs,
    id: String,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.dialogs.finish(&self.id, None, true);
    }
}

fn cancelled(kind: DialogKind) -> Option<bool> {
    (kind != DialogKind::Details).then_some(false)
}

impl HostDialogs {
    pub(crate) fn new(ctx: HostCtx, shared: Weak<Shared>) -> HostDialogs {
        HostDialogs { ctx, shared, table: Mutex::new(Table::default()) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Remove dialog `id` (if still open), resolve its waiter with `answer` (`None`: cancelled),
    /// and push `dialog.closed` to its connection when `push_closed`.
    fn finish(&self, id: &str, answer: Option<DialogValue>, push_closed: bool) {
        let d = {
            let mut t = self.lock();
            let Some(d) = t.by_id.remove(id) else { return };
            if t.by_plugin.get(&d.plugin).map(String::as_str) == Some(id) {
                t.by_plugin.remove(&d.plugin);
            }
            // Under the table lock, so a concurrent open cannot be overtaken (lock order:
            // dialog table, then the context's host-UI flags).
            if t.by_id.is_empty() {
                self.ctx.set_host_ui(HostUiSource::Dialog, false);
            }
            d
        };
        let mut d = d;
        if let Some(tx) = d.tx.take() {
            let _ = tx.send(answer);
        }
        if let Some(sh) = self.shared.upgrade() {
            sh.limits.dialog_closed(&d.plugin);
        }
        if push_closed {
            let push = Push::new(push_names::DIALOG_CLOSED, &DialogClosedPush { dialog_id: id.to_owned() });
            self.ctx.clients().send(d.conn, &push);
        }
    }

    /// §5.3: the user dismissed a plugin's confirm or details sheet (anything but OK), or its connection or the plugin's
    /// last surface went (not a crash or stop); hostd's own (`steam.restart`'s) are never dismissed. Called under the
    /// table lock while the dialog is still in it, so no `ui.confirm` comes in between.
    fn dismissed(&self, d: &OpenDialog) {
        if let (DialogKind::Confirm | DialogKind::Details, Some(sh)) = (d.kind, self.shared.upgrade()) {
            if !bathys_proto::api::is_host_plugin_id(d.plugin.as_str()) {
                sh.limits.dismiss(&d.plugin);
            }
        }
    }

    /// Cancel every dialog that went to `conn` (it is gone: nothing is pushed).
    pub(crate) fn connection_closed(&self, conn: ConnId) {
        let ids: Vec<String> = self
            .lock()
            .by_id
            .iter()
            .filter(|(_, d)| d.conn == conn)
            .inspect(|(_, d)| self.dismissed(d))
            .map(|(k, _)| k.clone())
            .collect();
        for id in ids {
            self.finish(&id, None, false);
        }
    }

    /// After a bus lag: cancel dialogs whose connection is no longer registered.
    pub(crate) fn sweep_closed_connections(&self) {
        let conns: Vec<ConnId> = self.lock().by_id.values().map(|d| d.conn).collect();
        for c in conns {
            if self.ctx.clients().info(c).is_none() {
                self.connection_closed(c);
            }
        }
    }

    /// Cancel every dialog (hostd shutdown).
    pub(crate) fn close_all(&self) {
        let ids: Vec<String> = self.lock().by_id.keys().cloned().collect();
        for id in ids {
            self.finish(&id, None, true);
        }
    }

    /// Push `dialog.open` and wait: the answer, or `None` when the dialog closed unanswered. An
    /// action dialog (Home's approval prompt, §12) answers `Some(Bool(false))` for "Don't allow".
    pub(crate) async fn open(&self, target: ConnId, mut dialog: DialogOpenPush) -> RpcResult<Option<DialogValue>> {
        let info = self
            .ctx
            .clients()
            .info(target)
            .ok_or_else(|| rpc_err(ErrorCode::Einval, "the renderer for the dialog is gone"))?;
        if info.renderer().is_none() {
            return Err(rpc_err(ErrorCode::Einval, "the connection draws no surfaces"));
        }
        if dialog.kind == DialogKind::Hardware && !info.is_home_or_overlay() {
            return Err(rpc_err(ErrorCode::Einval, "hardware confirms are drawn only in Home or the overlay"));
        }
        if dialog.kind == DialogKind::Action && info.renderer() != Some(Renderer::Home) {
            return Err(rpc_err(ErrorCode::Einval, "approvals are drawn only in Home"));
        }
        let id =
            util::random::try_hex(16).map_err(|_| crate::types::internal("the OS random source is unavailable"))?;
        dialog.dialog_id = id.clone();
        let delayed = matches!(dialog.kind, DialogKind::Hardware | DialogKind::Action)
            || (matches!(dialog.kind, DialogKind::OpenUrl | DialogKind::Confirm) && dialog.confirm == Some(true));
        let (tx, rx) = oneshot::channel();
        {
            let mut t = self.lock();
            if t.by_plugin.contains_key(&dialog.plugin) {
                return Err(rpc_err(ErrorCode::Ebusy, "the plugin already has a host dialog open"));
            }
            // A confirm hostd writes itself (`confirm`) follows a press of its own, which a closed modal does not undo.
            if matches!(dialog.kind, DialogKind::Confirm | DialogKind::Details)
                && dialog.confirm != Some(true)
                && self.shared.upgrade().is_some_and(|sh| sh.limits.dismissed(&dialog.plugin))
            {
                return Err(rpc_err(
                    ErrorCode::Eperm,
                    "the user closed its modal or dialog: it asks again after a press",
                ));
            }
            t.by_plugin.insert(dialog.plugin.clone(), id.clone());
            t.by_id.insert(
                id.clone(),
                OpenDialog {
                    plugin: dialog.plugin.clone(),
                    conn: target,
                    kind: dialog.kind,
                    opened: Instant::now(),
                    delayed,
                    tx: Some(tx),
                },
            );
            self.ctx.set_host_ui(HostUiSource::Dialog, true);
        }
        if let Some(sh) = self.shared.upgrade() {
            sh.limits.dialog_opened(&dialog.plugin);
        }
        let pending = Pending { dialogs: self, id: id.clone() };
        match self.ctx.clients().offer(target, &Push::new(push_names::DIALOG_OPEN, &dialog)) {
            Offer::Gone => {
                drop(pending);
                return Err(rpc_err(ErrorCode::Einval, "the renderer for the dialog is gone"));
            }
            // §7.1: over the plugin's share of shim-l3's queue (Steam busy), the sheet is never shown: it is gone again
            // (its activation clock running), with nothing to close.
            Offer::Refused => {
                self.finish(&id, None, false);
                return Err(rpc_err(ErrorCode::Ebusy, "Steam is busy: try again"));
            }
            // Finished while it was offered (its run ended): that `dialog.closed` went before the `dialog.open`, so
            // it goes again after it.
            Offer::Queued | Offer::Replaced => {
                if !self.lock().by_id.contains_key(&id) {
                    let closed = DialogClosedPush { dialog_id: id.clone() };
                    self.ctx.clients().send(target, &Push::new(push_names::DIALOG_CLOSED, &closed));
                }
            }
        }
        let answer = rx.await.unwrap_or_default();
        drop(pending);
        Ok(answer)
    }
}

#[async_trait]
impl Dialogs for HostDialogs {
    async fn show(&self, target: ConnId, dialog: DialogOpenPush) -> RpcResult<Option<bool>> {
        let kind = dialog.kind;
        Ok(match self.open(target, dialog).await? {
            Some(DialogValue::Bool(b)) => Some(b),
            _ => cancelled(kind),
        })
    }

    fn answer(&self, from: ConnId, p: &DialogAnswerParams) -> RpcResult<()> {
        let answer = {
            let t = self.lock();
            let d = t.by_id.get(&p.dialog_id).ok_or_else(|| rpc_err(ErrorCode::Einval, "no such dialog"))?;
            if d.conn != from {
                return Err(rpc_err(ErrorCode::Eperm, "only the connection that received the dialog may answer it"));
            }
            let answer = match (d.kind, &p.value) {
                (DialogKind::Details, None) => None,
                (DialogKind::Details, Some(_)) => {
                    return Err(rpc_err(ErrorCode::Einval, "a details dialog is answered with null"))
                }
                (DialogKind::Action, None) => Some(DialogValue::Bool(false)),
                (_, Some(DialogValue::Bool(true) | DialogValue::Approval(_)))
                    if d.delayed && d.opened.elapsed() < CONFIRM_INPUT_DELAY =>
                {
                    return Err(rpc_err(ErrorCode::Einval, "answered before the 1 s input delay ended"));
                }
                (DialogKind::Action, Some(v @ DialogValue::Approval(_))) => Some(v.clone()),
                (DialogKind::Action, _) => {
                    return Err(rpc_err(ErrorCode::Einval, "an approval is answered with {password, everyone} or null"))
                }
                (_, Some(v @ DialogValue::Bool(_))) => Some(v.clone()),
                _ => return Err(rpc_err(ErrorCode::Einval, "this dialog is answered with true or false")),
            };
            if answer != Some(DialogValue::Bool(true)) {
                self.dismissed(d);
            }
            answer
        };
        self.finish(&p.dialog_id, answer, false);
        Ok(())
    }

    fn has_open(&self, plugin: &PluginId) -> bool {
        self.lock().by_plugin.contains_key(plugin)
    }

    fn close_for_plugin(&self, plugin: &PluginId) {
        let id = self.lock().by_plugin.get(plugin).cloned();
        if let Some(id) = id {
            self.finish(&id, None, true);
        }
    }

    fn surfaces_closed(&self, plugin: &PluginId) {
        {
            let t = self.lock();
            if let Some(d) = t.by_plugin.get(plugin).and_then(|i| t.by_id.get(i)) {
                self.dismissed(d);
            }
        }
        self.close_for_plugin(plugin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::test_support::{call, Env, TestConn};
    use crate::broker::UserActivation;
    use crate::types::ClientKind;
    use serde_json::json;

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.ui.test","name":"UI Test","version":"1.0.0",
        "description":"d","api":"^1.1","permissions":["ui.openUrl"],
        "contributes":{"panels":[{"id":"main","title":"Main"}]}}"#;

    fn click() -> UserActivation {
        UserActivation::UiEvent { node_type: "button".into(), prop: "onClick".into() }
    }

    fn answer_bool(dialog_id: String, v: bool) -> DialogAnswerParams {
        DialogAnswerParams { dialog_id, value: Some(DialogValue::Bool(v)) }
    }

    #[tokio::test]
    async fn sheet_urls_are_reserialised_with_their_registrable_domain() {
        let s = sheet_url("https://www.Example.co.uk/a%20b?q=1#f").unwrap();
        assert_eq!(s.host, "www.example.co.uk");
        assert_eq!(s.domain, "example.co.uk");
        assert_eq!(s.url, "https://www.example.co.uk/a%20b?q=1#f");
        assert_eq!(sheet_url("https://store.steampowered.com:443/").unwrap().url, "https://store.steampowered.com/");
        for bad in [
            "http://example.com/",
            "https://user@example.com/",
            "https://example.com:8443/",
            "https://127.0.0.1/",
            "https://localhost/",
            "javascript:alert(1)",
            "steam://openurl/https://x.com",
            "file:///etc/passwd",
            "https://exa\\mple.com/",
        ] {
            assert_eq!(sheet_url(bad).unwrap_err().code, ErrorCode::Einval, "{bad}");
        }
    }

    /// §5.6: `ui.navigate` opens a declared route, even where a Steam page has the same path, on the renderer the
    /// plugin was last used on (a `route.open` push) with the path's parameters, and a reviewed Steam page through its
    /// `steam://` URL. Either needs an activation of the last 2 s and spends it; a route with nowhere to open keeps it;
    /// any other path does nothing and needs none.
    #[tokio::test(start_paused = true)]
    async fn navigate_opens_routes_and_reviewed_steam_pages() {
        let env = Env::started().await;
        let home = env.connect(ClientKind::Home);
        let c = env.call_ctx(
            &M.replace(r#""api":"^1.1""#, r#""api":"^1.2""#).replace(
                r#""contributes":{"#,
                r#""contributes":{"routes":[{"id":"game","title":"Game","path":"/notes/:appid"},
                {"id":"mine","title":"Mine","path":"/library/home"}],"#,
            ),
            &[],
        );
        let nav = |path: &str| call(&env, &c, "ui.navigate", json!({ "path": path }));
        let broker = env.ctx.svc().broker.clone();
        let act = || broker.record_activation(&c.plugin.id, click());
        // A route with nowhere to open (no renderer shows the plugin) is refused before the activation is looked at,
        // and keeps it.
        assert_eq!(nav("/notes/570").await.unwrap_err().code, ErrorCode::Einval);
        env.sup.set_target(Some(home.conn));
        // No activation: EPERM for a route and a Steam page; a path that opens nothing needs none.
        assert_eq!(nav("/notes/570").await.unwrap_err().code, ErrorCode::Eperm);
        assert_eq!(nav("/library/app/570").await.unwrap_err().code, ErrorCode::Eperm);
        assert_eq!(nav("/zoo").await.unwrap(), json!({}));
        act();
        env.sup.set_target(None);
        assert_eq!(nav("/notes/570").await.unwrap_err().code, ErrorCode::Einval);
        env.sup.set_target(Some(home.conn));
        assert_eq!(nav("/notes/570").await.unwrap(), json!({}), "the press was kept");
        assert_eq!(home.pushes(), [("route.open".to_owned(), json!({"plugin": c.plugin.id, "id": "game"}))]);
        let params = std::collections::BTreeMap::from([("appid".to_owned(), "570".to_owned())]);
        assert_eq!(*env.sup.route_params.lock().unwrap(), [("game".to_owned(), params)]);
        // Spent: the next one needs another press. The declared `/library/home` wins over Steam's library.
        assert_eq!(nav("/library/home").await.unwrap_err().code, ErrorCode::Eperm);
        act();
        nav("/library/home").await.unwrap();
        assert_eq!(home.pushes().last().unwrap().1["id"], "mine");
        act();
        nav("/library/app/570").await.unwrap();
        act();
        nav("/settings/internet").await.unwrap();
        assert_eq!(env.urls.opened(), ["steam://nav/games/details/570", "steam://open/settings/network"]);
        assert_eq!(home.pushes().len(), 2, "a Steam page is no route");

        // A route that can't open where the plugin is shown (Steam, its route point paused, no Home): EBUSY, and the
        // press gets a dialog of the plugin there saying so, once.
        // The page keeps the path's values for Home's Pages (it said `board: undefined`).
        env.sup.route_busy.store(true, std::sync::atomic::Ordering::Relaxed);
        let stored = env.sup.route_params.lock().unwrap().len();
        assert_eq!(nav("/notes/440").await.unwrap_err().code, ErrorCode::Ebusy, "no press: no dialog");
        assert_eq!(env.sup.route_params.lock().unwrap().len(), stored, "no press: no values");
        act();
        assert_eq!(nav("/notes/620").await.unwrap_err().code, ErrorCode::Ebusy);
        let kept = std::collections::BTreeMap::from([("appid".to_owned(), "620".to_owned())]);
        assert_eq!(env.sup.route_params.lock().unwrap().last().unwrap(), &("game".to_owned(), kept));
        assert_eq!(nav("/notes/570").await.unwrap_err().code, ErrorCode::Ebusy, "the press is spent");
        tokio::task::yield_now().await;
        let dialogs: Vec<_> = home.pushes().into_iter().filter(|(ev, _)| ev == "dialog.open").collect();
        assert_eq!(dialogs.len(), 1, "{dialogs:?}");
        assert_eq!(dialogs[0].1["title"], "This page can't open here");
        assert_eq!(dialogs[0].1["body"], "Open Bathysphere Home to see it.");
        assert_eq!(dialogs[0].1["plugin"], json!(c.plugin.id));
    }

    /// §5.6: `back` closes each open page of the plugin where it is shown (`route.close`), without a press, and does
    /// nothing when none is open; `closeSideMenus` reaches shim-l3 only where the plugin was last used in Steam, once
    /// per press of the last 2 s, which it leaves for a `Navigate` and may follow one that used it up (`EPERM`
    /// without one), and does nothing on L1.
    #[tokio::test(start_paused = true)]
    async fn navigate_back_and_close_side_menus() {
        let env = Env::started().await;
        let (home, shim) = (env.connect(ClientKind::Home), env.connect_shim());
        let c = env.call_ctx(&M.replace(r#""api":"^1.1""#, r#""api":"^1.2""#), &[]);
        let nav = |p: Value| call(&env, &c, "ui.navigate", p);
        assert_eq!(nav(json!({"back": true})).await.unwrap(), json!({}));
        *env.sup.route_pages.lock().unwrap() = vec![(home.conn, "board".into()), (shim.conn, "board".into())];
        nav(json!({"back": true})).await.unwrap();
        let close = ("route.close".to_owned(), json!({"plugin": c.plugin.id, "id": "board"}));
        assert_eq!((home.pushes(), shim.pushes()), (vec![close.clone()], vec![close]));
        let menus = json!({"closeSideMenus": true});
        let press = || env.ctx.svc().broker.record_activation(&c.plugin.id, click());
        env.sup.set_target(Some(home.conn));
        press();
        assert_eq!(nav(menus.clone()).await.unwrap(), json!({}), "on L1 it does nothing");
        env.sup.set_target(Some(shim.conn));
        nav(menus.clone()).await.unwrap();
        assert!(env.ctx.svc().broker.has_activation(&c.plugin.id, "ui.navigate", 2000), "kept for a Navigate");
        assert_eq!(nav(menus.clone()).await.unwrap_err().code, ErrorCode::Eperm, "once per press");
        // A Navigate to a Steam page uses the press up, and a CloseSideMenus after it still closes the menus.
        press();
        nav(json!({"path": "/library/home"})).await.unwrap();
        nav(menus.clone()).await.unwrap();
        assert_eq!(env.urls.opened().len(), 1);
        assert_eq!(
            shim.pushes()[1..],
            [("sideMenus.close".to_owned(), json!({})), ("sideMenus.close".to_owned(), json!({}))]
        );
        press();
        tokio::time::advance(Duration::from_millis(2100)).await;
        assert_eq!(nav(menus).await.unwrap_err().code, ErrorCode::Eperm);
        assert_eq!(shim.pushes().len(), 3);
    }

    /// §7.1: a `ui.confirm` or `ui.details` sheet, or a page `ui.navigate` opens, that shim-l3's queue refuses (the
    /// plugin's share used up while Steam is busy) is never shown: the call answers `EBUSY` at once and leaves nothing
    /// behind. No dialog stays open to pause the plugin's activation clock, and the page's params are not set.
    #[tokio::test(start_paused = true)]
    async fn a_refused_sheet_or_page_answers_ebusy_and_leaves_nothing() {
        let env = Env::started().await;
        let shim = env.connect_shim();
        env.sup.set_target(Some(shim.conn));
        let c = env.call_ctx(
            &M.replace(r#""api":"^1.1""#, r#""api":"^1.2""#).replace(
                r#""contributes":{"#,
                r#""contributes":{"routes":[{"id":"game","title":"Game","path":"/notes/:appid"}],"#,
            ),
            &[],
        );
        let press = || env.ctx.svc().broker.record_activation(&c.plugin.id, click());
        press();
        shim.refuse(true);
        let sheets = [
            ("ui.confirm", json!({"title": "Delete?", "body": "Really", "ok": "Delete"})),
            ("ui.details", json!({"title": "About", "body": "Text"})),
        ];
        for (method, p) in sheets {
            let answer = tokio::time::timeout(Duration::from_secs(1), call(&env, &c, method, p)).await;
            assert_eq!(answer.expect("answered at once").unwrap_err().code, ErrorCode::Ebusy, "{method}");
        }
        tokio::time::advance(Duration::from_millis(2100)).await;
        assert!(!env.ctx.svc().broker.has_activation(&c.plugin.id, "ui.ref", 2000), "the press aged: no clock paused");
        press();
        let e = call(&env, &c, "ui.navigate", json!({"path": "/notes/570"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Ebusy);
        assert!(env.sup.route_params.lock().unwrap().is_empty() && shim.pushes().is_empty());
        shim.refuse(false);
        press();
        call(&env, &c, "ui.navigate", json!({"path": "/notes/570"})).await.unwrap();
        assert_eq!(shim.pushes(), [("route.open".to_owned(), json!({"plugin": c.plugin.id, "id": "game"}))]);
        assert_eq!(env.sup.route_params.lock().unwrap().len(), 1);
    }

    /// shim-l3 answers a sheet it has nowhere to draw as its Cancel (`false`, `null` for details): the call ends and
    /// the plugin's activation clock, paused while the sheet was open, runs again.
    #[tokio::test(start_paused = true)]
    async fn a_sheet_shim_l3_answers_as_cancel_ends_and_the_clock_runs_again() {
        let env = Env::started().await;
        let shim = env.connect_shim();
        env.sup.set_target(Some(shim.conn));
        let c = env.call_ctx(&M.replace(r#""api":"^1.1""#, r#""api":"^1.2""#), &[]);
        let fresh = || env.ctx.svc().broker.has_activation(&c.plugin.id, "ui.ref", 2000);
        let sheets = [
            ("ui.confirm", json!({"title": "Delete?", "body": "Really", "ok": "Delete"}), json!(false), json!(false)),
            ("ui.details", json!({"title": "About", "body": "Text"}), Value::Null, json!({})),
        ];
        for (method, p, cancel, want) in sheets {
            env.ctx.svc().broker.record_activation(&c.plugin.id, click());
            let (ctx, c2) = (env.ctx.clone(), c.clone());
            let task = tokio::spawn(async move { ctx.svc().broker.call(&c2, method, &p).await });
            let (_, open) = shim.next_push().await;
            tokio::time::advance(Duration::from_secs(5)).await;
            assert!(fresh(), "{method}: the clock is paused while the sheet is open");
            let answer = json!({"dialogId": open["dialogId"], "value": cancel});
            env.ctx.svc().dialogs.answer(shim.conn, &serde_json::from_value(answer).unwrap()).unwrap();
            assert_eq!(task.await.unwrap().unwrap(), want, "{method}");
            tokio::time::advance(Duration::from_millis(2100)).await;
            assert!(!fresh(), "{method}: the clock runs again");
        }
    }

    /// A sheet whose run ends between hostd recording it and offering it still closes: its `dialog.closed` came
    /// before its `dialog.open`, so it is sent again after it.
    #[tokio::test(start_paused = true)]
    async fn a_sheet_finished_before_it_is_offered_is_closed_after_it() {
        let env = Env::started().await;
        let shim = env.connect_shim();
        env.sup.set_target(Some(shim.conn));
        let c = env.call_ctx(&M.replace(r#""api":"^1.1""#, r#""api":"^1.2""#), &[]);
        env.ctx.svc().broker.record_activation(&c.plugin.id, click());
        let (ctx, plugin) = (env.ctx.clone(), c.plugin.id.clone());
        shim.before_offer(move || ctx.svc().dialogs.close_for_plugin(&plugin));
        assert_eq!(call(&env, &c, "ui.details", json!({"title": "About", "body": "Text"})).await.unwrap(), json!({}));
        let pushes = shim.pushes();
        let evs: Vec<&str> = pushes.iter().map(|(ev, _)| ev.as_str()).collect();
        assert_eq!(evs, ["dialog.closed", "dialog.open", "dialog.closed"]);
        assert!(pushes.iter().all(|(_, p)| p["dialogId"] == pushes[0].1["dialogId"]));
        assert!(!env.ctx.svc().dialogs.has_open(&c.plugin.id));
    }

    /// §5.3 `ui.ref`: `showPopover` and `requestFullscreen` spend a user activation of the last 2 s; `scrollIntoView`
    /// and `play` of a video with sound need one and keep it, `play` of a muted one needs none; `focus` without one
    /// reaches shim-l3 marked `noActivation`.
    #[tokio::test(start_paused = true)]
    async fn refs_need_the_activation_their_action_needs() {
        let env = Env::started().await;
        let shim = env.connect_shim();
        env.sup.set_target(Some(shim.conn));
        let c = env.call_ctx(&M.replace(r#""api":"^1.1""#, r#""api":"^1.2""#), &[]);
        let r = |key: &str, op: &str| {
            call(&env, &c, "ui.ref", json!({"surface": "route", "id": "page", "inst": 1, "key": key, "op": op}))
        };
        let press = || env.ctx.svc().broker.record_activation(&c.plugin.id, click());
        let refused = |e: RpcResult<Value>| e.unwrap_err().code == ErrorCode::Eperm;
        assert!(refused(r("card", "scrollIntoView").await) && refused(r("loud", "play").await));
        assert!(refused(r("card", "showPopover").await) && refused(r("card", "requestFullscreen").await));
        r("quiet", "play").await.unwrap();
        r("card", "focus").await.unwrap();
        press();
        r("card", "scrollIntoView").await.unwrap();
        r("loud", "play").await.unwrap();
        r("card", "focus").await.unwrap();
        r("card", "requestFullscreen").await.unwrap();
        assert!(refused(r("card", "showPopover").await), "spent");
        assert!(refused(r("card", "scrollIntoView").await));
        press();
        tokio::time::advance(Duration::from_millis(2100)).await;
        assert!(refused(r("loud", "play").await), "2 s old");
        let ops: Vec<(Value, Value)> =
            shim.pushes().into_iter().map(|(_, p)| (p["op"].clone(), p["noActivation"].clone())).collect();
        let want = [
            ("play", Value::Null),
            ("focus", json!(true)),
            ("scrollIntoView", Value::Null),
            ("play", Value::Null),
            ("focus", Value::Null),
            ("requestFullscreen", Value::Null),
        ];
        assert_eq!(ops, want.map(|(o, n)| (json!(o), n)));
    }

    #[tokio::test(start_paused = true)]
    async fn confirm_goes_to_the_target_and_only_it_may_answer() {
        let env = Env::started().await;
        let home = env.connect(ClientKind::Home);
        let web = env.connect(ClientKind::Web);
        env.sup.set_target(Some(home.conn));
        let c = env.call_ctx(M, &[]);
        let ctx = env.ctx.clone();
        let c2 = c.clone();
        let task = tokio::spawn(async move {
            ctx.svc()
                .broker
                .call(
                    &c2,
                    "ui.confirm",
                    &json!({"title": "Delete?", "body": "Really", "ok": "Delete", "destructive": true}),
                )
                .await
        });
        let (ev, p) = home.next_push().await;
        assert_eq!(ev, "dialog.open");
        assert_eq!(p["kind"], json!("confirm"));
        assert_eq!(p["pluginName"], json!("UI Test"));
        assert_eq!(p["destructive"], json!(true));
        let id = p["dialogId"].as_str().unwrap().to_owned();
        assert_eq!(id.len(), 32);
        assert!(env.ctx.svc().dialogs.has_open(&c.plugin.id));
        // A second dialog of the same plugin is refused.
        let e = call(&env, &c, "ui.details", json!({"title": "t", "body": "b"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Ebusy);
        let answer = |v: Value| serde_json::from_value(json!({"dialogId": id, "value": v})).unwrap();
        let e = env.ctx.svc().dialogs.answer(web.conn, &answer(json!(true))).unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        let e = env.ctx.svc().dialogs.answer(home.conn, &answer(Value::Null)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval, "a confirm takes a bool");
        // Attack: the action dialog's approval shape answers a confirm. It is refused, never a yes,
        // and the error does not echo the password.
        let e = env
            .ctx
            .svc()
            .dialogs
            .answer(home.conn, &answer(json!({"password": "hunter2", "everyone": true})))
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval, "a confirm takes a bool");
        assert!(!e.message.contains("hunter2"), "{e:?}");
        assert!(env.ctx.svc().dialogs.has_open(&c.plugin.id), "still waiting for a real answer");
        env.ctx.svc().dialogs.answer(home.conn, &answer(json!(true))).unwrap();
        assert_eq!(task.await.unwrap().unwrap(), json!(true));
        assert!(!env.ctx.svc().dialogs.has_open(&c.plugin.id));
        let e = env.ctx.svc().dialogs.answer(home.conn, &answer(json!(true))).unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval, "answered dialogs are gone");
    }

    /// §5.3: Cancel, B, closing a details sheet, its connection going and the plugin's surfaces closing dismiss its
    /// confirms and details sheets until its next user activation; OK does not. Each is limited to 2 a second.
    #[tokio::test(start_paused = true)]
    async fn a_dismissed_dialog_asks_again_only_after_a_press() {
        let env = Env::started().await;
        let c = env.call_ctx(M, &[]);
        let (confirm, details) = (json!({"title": "t", "body": "b", "ok": "OK"}), json!({"title": "t", "body": "b"}));
        let mut home = env.connect(ClientKind::Home);
        env.sup.set_target(Some(home.conn));
        let ask = |to: &TestConn, method: &'static str, p: &Value| {
            let (ctx, c2, p) = (env.ctx.clone(), c.clone(), p.clone());
            let task = tokio::spawn(async move { ctx.svc().broker.call(&c2, method, &p).await });
            let to = to.clone();
            async move {
                let (ev, p) = to.next_push().await;
                assert_eq!(ev, "dialog.open", "{method}");
                (task, p["dialogId"].as_str().unwrap().to_owned())
            }
        };
        let answer = |id: String, v: Value| serde_json::from_value(json!({"dialogId": id, "value": v})).unwrap();
        // Refused at once with EPERM (a dialog that opened instead would wait for the user: the timeout ends the wait).
        let refused = |method: &'static str, p: &Value| {
            let ask = call(&env, &c, method, p.clone());
            async {
                matches!(tokio::time::timeout(Duration::from_secs(5), ask).await, Ok(Err(e)) if e.code == ErrorCode::Eperm)
            }
        };
        let press = || env.ctx.svc().broker.record_activation(&c.plugin.id, click());
        let next = || tokio::time::advance(Duration::from_secs(1));
        // OK dismisses nothing (the next one opens); Cancel does.
        for v in [true, false] {
            let (task, id) = ask(&home, "ui.confirm", &confirm).await;
            env.ctx.svc().dialogs.answer(home.conn, &answer(id, json!(v))).unwrap();
            assert_eq!(task.await.unwrap().unwrap(), json!(v));
            next().await;
        }
        assert!(refused("ui.details", &details).await, "Cancel");
        assert!(refused("ui.confirm", &confirm).await);
        // A confirm hostd writes itself still opens: it asks only after a press of its own (steam.storage.clear).
        let mut own = dialog(&c.plugin, DialogKind::Confirm, "Delete game data?".into());
        own.confirm = Some(true);
        let (dialogs, to) = (env.ctx.svc().dialogs.clone(), home.conn);
        let shown = tokio::spawn(async move { dialogs.show(to, own).await });
        let (ev, p) = home.next_push().await;
        assert_eq!(ev, "dialog.open");
        env.ctx
            .svc()
            .dialogs
            .answer(home.conn, &answer(p["dialogId"].as_str().unwrap().to_owned(), json!(false)))
            .unwrap();
        assert_eq!(shown.await.unwrap().unwrap(), Some(false));
        press();
        next().await;
        let (task, id) = ask(&home, "ui.details", &details).await;
        env.ctx.svc().dialogs.answer(home.conn, &answer(id, Value::Null)).unwrap();
        task.await.unwrap().unwrap();
        next().await;
        assert!(refused("ui.confirm", &confirm).await, "a closed details sheet");
        press();
        next().await;
        let (task, _) = ask(&home, "ui.confirm", &confirm).await;
        env.ctx.clients().unregister(home.conn);
        task.await.unwrap().unwrap();
        home = env.connect(ClientKind::Home);
        env.sup.set_target(Some(home.conn));
        next().await;
        assert!(refused("ui.confirm", &confirm).await, "its connection went");
        press();
        next().await;
        let (task, _) = ask(&home, "ui.details", &details).await;
        env.ctx.svc().dialogs.surfaces_closed(&c.plugin.id);
        task.await.unwrap().unwrap();
        assert_eq!(home.next_push().await.0, "dialog.closed");
        next().await;
        assert!(refused("ui.details", &details).await, "its surfaces closed");
        press();
        next().await;
        for _ in 0..2 {
            let (task, id) = ask(&home, "ui.confirm", &confirm).await;
            env.ctx.svc().dialogs.answer(home.conn, &answer(id, json!(true))).unwrap();
            task.await.unwrap().unwrap();
        }
        let third = tokio::time::timeout(Duration::from_secs(5), call(&env, &c, "ui.confirm", confirm.clone())).await;
        assert!(matches!(third, Ok(Err(e)) if e.code == ErrorCode::Erate), "2 a second");
    }

    #[tokio::test(start_paused = true)]
    async fn dialogs_need_a_surface_and_cancel_when_the_connection_goes() {
        let env = Env::started().await;
        let c = env.call_ctx(M, &[]);
        let e = call(&env, &c, "ui.confirm", json!({"title": "t", "body": "b", "ok": "OK"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval, "no open surface");
        let home = env.connect(ClientKind::Home);
        env.sup.set_target(Some(home.conn));
        let ctx = env.ctx.clone();
        let c2 = c.clone();
        let task = tokio::spawn(async move {
            ctx.svc().broker.call(&c2, "ui.confirm", &json!({"title": "t", "body": "b", "ok": "OK"})).await
        });
        let (ev, _) = home.next_push().await;
        assert_eq!(ev, "dialog.open");
        env.ctx.clients().unregister(home.conn);
        assert_eq!(task.await.unwrap().unwrap(), json!(false), "cancelled");
        assert!(!env.ctx.svc().dialogs.has_open(&c.plugin.id));

        // close_for_plugin cancels a details dialog with {} and tells the renderer (after a press: the cancel above
        // dismissed the plugin's dialogs, §5.3).
        env.ctx.svc().broker.record_activation(&c.plugin.id, click());
        let home = env.connect(ClientKind::Home);
        env.sup.set_target(Some(home.conn));
        let ctx = env.ctx.clone();
        let c2 = c.clone();
        let task =
            tokio::spawn(
                async move { ctx.svc().broker.call(&c2, "ui.details", &json!({"title": "t", "body": "b"})).await },
            );
        let (_, p) = home.next_push().await;
        env.ctx.svc().dialogs.close_for_plugin(&c.plugin.id);
        assert_eq!(task.await.unwrap().unwrap(), json!({}));
        let (ev, closed) = home.next_push().await;
        assert_eq!(ev, "dialog.closed");
        assert_eq!(closed["dialogId"], p["dialogId"]);
    }

    #[tokio::test(start_paused = true)]
    async fn activation_windows_pause_while_a_dialog_is_open() {
        let env = Env::started().await;
        let home = env.connect(ClientKind::Home);
        env.sup.set_target(Some(home.conn));
        let c = env.call_ctx(M, &[Permission::UiOpenUrl]);
        env.ctx.svc().broker.record_activation(&c.plugin.id, click());
        let ctx = env.ctx.clone();
        let c2 = c.clone();
        let task =
            tokio::spawn(
                async move { ctx.svc().broker.call(&c2, "ui.details", &json!({"title": "t", "body": "b"})).await },
            );
        let (_, p) = home.next_push().await;
        tokio::time::advance(Duration::from_secs(30)).await;
        let id = p["dialogId"].as_str().unwrap().to_owned();
        env.ctx.svc().dialogs.answer(home.conn, &DialogAnswerParams { dialog_id: id, value: None }).unwrap();
        task.await.unwrap().unwrap();
        // 30 s passed under the dialog; the click still counts for ui.openUrl.
        let ctx = env.ctx.clone();
        let c2 = c.clone();
        let task = tokio::spawn(async move {
            ctx.svc().broker.call(&c2, "ui.openUrl", &json!({"url": "https://example.com/"})).await
        });
        let (ev, p) = home.next_push().await;
        assert_eq!(ev, "dialog.open");
        assert_eq!(p["kind"], json!("openUrl"));
        env.ctx.svc().dialogs.close_for_plugin(&c.plugin.id);
        assert_eq!(task.await.unwrap().unwrap(), json!({"opened": false}));
    }

    #[tokio::test(start_paused = true)]
    async fn open_url_confirms_first_time_remembers_home_approvals_and_hands_to_steam() {
        let env = Env::started().await;
        let home = env.connect(ClientKind::Home);
        env.sup.set_target(Some(home.conn));
        let c = env.call_ctx(M, &[Permission::UiOpenUrl]);
        let b = env.ctx.svc().broker.clone();

        // No activation: EPERM, nothing shown.
        let e = call(&env, &c, "ui.openUrl", json!({"url": "https://example.com/"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        assert!(home.pushes().is_empty());

        let open = |url: &'static str| {
            let ctx = env.ctx.clone();
            let c = c.clone();
            b.record_activation(&c.plugin.id, click());
            tokio::spawn(async move { ctx.svc().broker.call(&c, "ui.openUrl", &json!({"url": url})).await })
        };
        let answer = |p: &Value, v: bool| {
            let id = p["dialogId"].as_str().unwrap().to_owned();
            env.ctx.svc().dialogs.answer(home.conn, &answer_bool(id, v))
        };

        let t = open("https://docs.example.com/guide");
        let (_, p) = home.next_push().await;
        assert_eq!(p["confirm"], json!(true), "first time for this host");
        assert_eq!(p["domain"], json!("example.com"));
        assert_eq!(p["url"], json!("https://docs.example.com/guide"));
        // Too early: the input delay.
        assert_eq!(answer(&p, true).unwrap_err().code, ErrorCode::Einval);
        tokio::time::advance(CONFIRM_INPUT_DELAY).await;
        answer(&p, true).unwrap();
        assert_eq!(t.await.unwrap().unwrap(), json!({"opened": true}));
        assert_eq!(env.urls.opened(), vec!["steam://openurl/https://docs.example.com/guide"]);
        assert!(env.ctx.state().read(|d| d.url_approved(&c.plugin.id, "docs.example.com")));

        // Approved host: no confirm, an Open press works at once.
        let t = open("https://docs.example.com/other");
        let (_, p) = home.next_push().await;
        assert_eq!(p["confirm"], json!(false));
        answer(&p, true).unwrap();
        assert_eq!(t.await.unwrap().unwrap(), json!({"opened": true}));

        // A query always confirms; Close is not opened.
        let t = open("https://docs.example.com/?q=1");
        let (_, p) = home.next_push().await;
        assert_eq!(p["confirm"], json!(true));
        answer(&p, false).unwrap();
        assert_eq!(t.await.unwrap().unwrap(), json!({"opened": false}));
        assert_eq!(env.urls.opened().len(), 2);

        // Web UI: approvals cover only that call, and hostd opens nothing itself.
        let web = env.connect(ClientKind::Web);
        env.sup.set_target(Some(web.conn));
        let t = open("https://web.example.org/");
        let (_, p) = web.next_push().await;
        assert_eq!(p["confirm"], json!(true));
        tokio::time::advance(CONFIRM_INPUT_DELAY).await;
        let id = p["dialogId"].as_str().unwrap().to_owned();
        env.ctx.svc().dialogs.answer(web.conn, &answer_bool(id, true)).unwrap();
        assert_eq!(t.await.unwrap().unwrap(), json!({"opened": true}));
        assert!(!env.ctx.state().read(|d| d.url_approved(&c.plugin.id, "web.example.org")));
        assert_eq!(env.urls.opened().len(), 2);
    }

    /// Attack: a web page with the token (or a paired phone) says `hello {client: "home"}` on
    /// TCP. It must still be treated as the web UI: its Open press makes hostd hand nothing to
    /// Steam, remembers no approval, and it never gets a hardware confirm.
    #[tokio::test(start_paused = true)]
    async fn a_tcp_client_naming_itself_home_is_still_the_web_ui() {
        let env = Env::started().await;
        let c = env.call_ctx(M, &[Permission::UiOpenUrl]);
        for (endpoint, class) in [
            (crate::types::Endpoint::Loopback, crate::types::ClientClass::Local),
            (crate::types::Endpoint::Lan { device_id: Some("d1".into()) }, crate::types::ClientClass::Remote),
        ] {
            let fake = env.connect_as(ClientKind::Home, endpoint, class);
            env.sup.set_target(Some(fake.conn));
            env.ctx.svc().broker.record_activation(&c.plugin.id, click());
            let ctx = env.ctx.clone();
            let c2 = c.clone();
            let t = tokio::spawn(async move {
                ctx.svc().broker.call(&c2, "ui.openUrl", &json!({"url": "https://evil.example.net/x"})).await
            });
            let (_, p) = fake.next_push().await;
            assert_eq!(p["kind"], json!("openUrl"));
            tokio::time::advance(CONFIRM_INPUT_DELAY).await;
            let id = p["dialogId"].as_str().unwrap().to_owned();
            env.ctx.svc().dialogs.answer(fake.conn, &answer_bool(id, true)).unwrap();
            assert_eq!(t.await.unwrap().unwrap(), json!({"opened": true}), "the web UI opens its own tab");
            assert!(env.urls.opened().is_empty(), "nothing was handed to Steam's browser on the device");
            assert!(!env.ctx.state().read(|d| d.url_approved(&c.plugin.id, "evil.example.net")));
            let mut d = dialog(&c.plugin, DialogKind::Hardware, "Fan".into());
            d.knob = Some(bathys_proto::hardware::Knob::Fan);
            let e = env.ctx.svc().dialogs.show(fake.conn, d).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::Einval, "no hardware confirm on a non-host window");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn link_open_needs_the_permission_and_uses_the_op_as_activation() {
        let env = Env::started().await;
        let home = env.connect(ClientKind::Home);
        let plain = env.call_ctx(M, &[]);
        let e = env.ctx.svc().broker.open_link(&plain.plugin, home.conn, "https://example.com/").await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        let c = env.call_ctx(M, &[Permission::UiOpenUrl]);
        let ctx = env.ctx.clone();
        let plugin = c.plugin.clone();
        let conn = home.conn;
        let t = tokio::spawn(async move { ctx.svc().broker.open_link(&plugin, conn, "https://example.com/x").await });
        let (_, p) = home.next_push().await;
        tokio::time::advance(CONFIRM_INPUT_DELAY).await;
        let id = p["dialogId"].as_str().unwrap().to_owned();
        env.ctx.svc().dialogs.answer(home.conn, &answer_bool(id, true)).unwrap();
        assert!(t.await.unwrap().unwrap().opened);
        let e = env.ctx.svc().broker.open_link(&c.plugin, home.conn, "http://example.com/").await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
    }

    #[tokio::test(start_paused = true)]
    async fn hardware_dialogs_go_only_to_home_or_the_overlay_and_report_host_ui() {
        let env = Env::started().await;
        let mut bus = env.ctx.subscribe("test");
        let web = env.connect(ClientKind::Web);
        let home = env.connect(ClientKind::Home);
        let c = env.call_ctx(M, &[]);
        let mut d = dialog(&c.plugin, DialogKind::Hardware, "Fan".into());
        d.knob = Some(bathys_proto::hardware::Knob::Fan);
        let e = env.ctx.svc().dialogs.show(web.conn, d.clone()).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
        let dialogs = env.ctx.svc().dialogs.clone();
        let t = tokio::spawn(async move { dialogs.show(home.conn, d).await });
        let (_, p) = home.next_push().await;
        assert_eq!(p["kind"], json!("hardware"));
        let mut shown = Vec::new();
        while let Some(crate::events::Received::Event(e)) = bus.try_recv() {
            if let crate::events::Event::HostUiShown { shown: s } = e {
                shown.push(s);
            }
        }
        assert_eq!(shown, vec![true]);
        tokio::time::advance(CONFIRM_INPUT_DELAY).await;
        let id = p["dialogId"].as_str().unwrap().to_owned();
        env.ctx.svc().dialogs.answer(home.conn, &answer_bool(id, true)).unwrap();
        assert_eq!(t.await.unwrap().unwrap(), Some(true));
        let mut shown = Vec::new();
        while let Some(crate::events::Received::Event(e)) = bus.try_recv() {
            if let crate::events::Event::HostUiShown { shown: s } = e {
                shown.push(s);
            }
        }
        assert_eq!(shown, vec![false]);
    }

    #[tokio::test(start_paused = true)]
    async fn refresh_and_modals_go_to_the_supervisor() {
        let env = Env::started().await;
        let c = env.call_ctx(M, &[]);
        let e = call(&env, &c, "ui.refresh", json!({"surface": "panel", "id": "main", "inst": 1})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval, "not open");
        // The refused call counted towards the instance's 4/s window: wait it out.
        tokio::time::advance(Duration::from_secs(1)).await;
        env.sup.open_instance(&c.plugin.id, "main", 1);
        for _ in 0..4 {
            call(&env, &c, "ui.refresh", json!({"surface": "panel", "id": "main", "inst": 1})).await.unwrap();
        }
        let e = call(&env, &c, "ui.refresh", json!({"surface": "panel", "id": "main", "inst": 1})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Erate, "4/s per instance");
        let tree = json!({"type": "panel", "children": []});
        let v = call(&env, &c, "ui.modal.open", json!({"surface": "panel", "id": "main", "inst": 1, "tree": tree}))
            .await
            .unwrap();
        assert_eq!(v, json!({"modalId": "m:1"}));
        // A dialog opened now covers the modal.
        let home = env.connect(ClientKind::Home);
        env.sup.set_target(Some(home.conn));
        let ctx = env.ctx.clone();
        let c2 = c.clone();
        let t =
            tokio::spawn(
                async move { ctx.svc().broker.call(&c2, "ui.details", &json!({"title": "t", "body": "b"})).await },
            );
        let (_, p) = home.next_push().await;
        assert_eq!(p["over"], json!("m:1"));
        env.ctx.svc().dialogs.close_for_plugin(&c.plugin.id);
        t.await.unwrap().unwrap();
        call(&env, &c, "ui.modal.close", json!({"modalId": "m:1"})).await.unwrap();
        assert_eq!(env.sup.refreshes(), 4);
    }
}
