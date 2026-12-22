// SPDX-License-Identifier: GPL-2.0-or-later
//! Surface instances, modals and tree delivery (§5.2 "Surface instances", §5.3 modals and host
//! dialogs, §6.2 handler ids, §8.2 connection-bound ops).
//!
//! - One instance per (plugin, surface, id) for panels and Quick Access tabs and per (plugin,
//!   surface, id, appid) for game-page sections, with an `inst` that is never reused within a
//!   hostd run. `render` is sent when the first connection opens it; later openers join and get
//!   the latest tree; `surface.closed` is sent after the last connection closed it or went away.
//! - Each connection showing an instance (or the modal) has its own newest and previous delivered
//!   tree, which `ui.event` handlers, `ui.setting` keys and `link.open` hrefs are checked against.
//! - Trees are pushed at most 10 per second per instance to Home, the overlay and web clients and
//!   4 per second to shim-l3; a newer tree replaces one still queued (latest wins). A tree is
//!   converted for delivery only when it is about to be sent.
//! - Trees keep the order of their lines: a `tree` read after a `render` reply is newer than the
//!   reply's tree (after the first render it is the first tree instead), one read before is older.
//! - One modal per plugin (`m:<n>`), shown on the parent's most recent connection; closing the
//!   parent closes it.
//! - `setting` nodes show the setting's current value (§6.2): when a setting of the plugin
//!   changes (`ui.setting`, `plugin.settings.set`), the latest tree of every open instance and
//!   modal that shows that key is delivered again. A change that lands while a tree is being
//!   converted is not lost: the tree is converted again once it is stored (a first tree before
//!   it is sent, a pushed one right after).
//! - A connection shows at most [`MAX_INSTANCES_PER_CONN`] surface instances; opening one more
//!   is `EBUSY`.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::Value;
use tokio::sync::watch;
use tokio::time::{Duration, Instant};

use bathys_proto::api::{
    push_names, CommandRunParams, LinkOpenParams, MenuRunParams, ModalClosedPush, ModalOpenPush, Push,
    SurfaceCloseParams, SurfaceOpenParams, SurfaceOpenResult, SurfaceTreePush, UiEventParams, UiSettingParams,
};
use bathys_proto::manifest::Look;
use bathys_proto::rpc::broker::Opened;
use bathys_proto::rpc::broker::{methods, BrokerMethod};
use bathys_proto::rpc::{
    CommandParams, Invoke, LogLevel, MenuParams, RenderParams, RouteCtx, SurfaceClosedParams, TreeFormat,
    UiEventParams as InvokeUiEvent, SHIM_TREES_PER_SECOND, TREES_PER_SECOND,
};
use bathys_proto::ui::elements::{Elements, MAX_EVENT_VALUE_BYTES};
use bathys_proto::ui::NodeType;

use super::deliver::{deliver, status_card, DeliverCtx, Delivered, HandlerInfo};
use super::elements::{Checking, Doc, Held, ACTIVATION_MS};
use super::lifecycle::{Core, Slot, StartPolicy};
use super::run::InvokeFail;
use super::DialogTarget;
use crate::broker::UserActivation;
use crate::clients::Offer;
use crate::events::{Event, Received};
use crate::types::{
    rpc_err, AppId, ConnId, ErrorCode, FocusCtx, Permission, PluginCtx, PluginId, RenderCtx, RpcResult, RunId, Surface,
    SurfaceKey, SurfaceKind, SurfaceRef,
};

/// Surface instances one connection may show at once (across plugins; modals do not count).
pub const MAX_INSTANCES_PER_CONN: usize = 64;

/// Setting changes a target remembers until its newest tree shows them; more collapse into
/// "possibly any setting".
const MAX_MISSED_SETTINGS: usize = 16;

/// How often the first tree of an instance or modal is converted again because a setting it
/// shows changed meanwhile, or the plugin pushed a newer one, before it is sent as it is (a
/// re-delivery follows).
const FIRST_TREE_RECONVERTS: u32 = 2;

/// What a tree belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A surface instance.
    Inst(u64),
    /// The modal (by id).
    Modal(String),
}

/// Rate class of a connection (§5.2: 10 trees/s, 4 to shim-l3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Home, the overlay, web clients.
    Normal = 0,
    /// shim-l3.
    Shim = 1,
}

impl Class {
    fn per_second(self) -> usize {
        match self {
            Class::Normal => TREES_PER_SECOND as usize,
            Class::Shim => SHIM_TREES_PER_SECOND as usize,
        }
    }
}

/// What the supervisor keeps about a connection showing something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnMeta {
    /// Rate class and delivered form.
    pub class: Class,
    /// Home or the overlay (hardware confirms).
    pub home_or_overlay: bool,
    /// A game's store page (§7.4): never a dialog's place, and its presses are no user activation.
    pub store_page: bool,
}

impl ConnMeta {
    /// Does it draw element trees (shim-l3, a store page, §6.8, §7.4) where an instance has them?
    pub fn elements(self) -> bool {
        self.class == Class::Shim || self.store_page
    }
}

/// The newest and previous tree delivered to one connection.
#[derive(Debug, Clone, Default)]
pub struct View {
    /// Newest.
    pub newest: Option<Arc<Delivered>>,
    /// The one before.
    pub previous: Option<Arc<Delivered>>,
}

impl View {
    /// `d` is the newest; returns the tree that was the one before.
    fn push(&mut self, d: Arc<Delivered>) -> Option<Arc<Delivered>> {
        std::mem::replace(&mut self.previous, self.newest.replace(d))
    }

    fn both(&self) -> impl Iterator<Item = &Arc<Delivered>> {
        self.newest.iter().chain(self.previous.iter())
    }
}

/// A tree waiting to be delivered (converted once, on first use).
pub struct Pending {
    pub(super) seq: u64,
    raw: Option<Value>,
    plugin: Option<Arc<PluginCtx>>,
    locale: String,
    pub(super) delivered: OnceLock<Arc<Delivered>>,
    /// The target's [`Shown::settings_gen`] when the settings were read for the conversion (the
    /// lowest, if it was converted more than once at the same time); set before `delivered`.
    read_gen: AtomicU64,
    /// A user activation of the plugin was fresh when the tree came (§6.8 rule 4).
    pub(super) activated: bool,
}

impl Pending {
    /// A host-written tree (already delivered form).
    pub fn host(seq: u64, mut d: Delivered) -> Pending {
        let cell = OnceLock::new();
        d.rev = seq;
        let _ = cell.set(Arc::new(d));
        let read_gen = AtomicU64::new(0);
        Pending { seq, raw: None, plugin: None, locale: String::new(), delivered: cell, read_gen, activated: false }
    }

    /// A plugin tree.
    pub fn plugin(seq: u64, raw: Value, plugin: Arc<PluginCtx>, locale: String) -> Pending {
        Pending {
            seq,
            raw: Some(raw),
            plugin: Some(plugin),
            locale,
            delivered: OnceLock::new(),
            read_gen: AtomicU64::new(u64::MAX),
            activated: false,
        }
    }

    /// Note whether a user activation of the plugin was fresh when the tree came.
    pub(super) fn activated(mut self, fresh: bool) -> Pending {
        self.activated = fresh;
        self
    }

    /// The same plugin tree as `seq`, to be converted afresh (`None` for a host tree).
    fn again(&self, seq: u64) -> Option<Pending> {
        let (raw, plugin) = (self.raw.clone()?, self.plugin.clone()?);
        Some(Pending::plugin(seq, raw, plugin, self.locale.clone()).activated(self.activated))
    }
}

/// A task that is aborted when this is dropped.
pub(super) struct TaskGuard(pub(super) tokio::task::JoinHandle<()>);

impl Drop for TaskGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Connections showing an instance or a modal, and their trees.
#[derive(Default)]
pub struct Shown {
    /// Connections and what they are.
    pub conns: BTreeMap<ConnId, ConnMeta>,
    /// Their delivered trees.
    pub views: HashMap<ConnId, View>,
    /// The latest tree the plugin sent (for joiners).
    pub latest: Option<Arc<Pending>>,
    pushers: [Option<watch::Sender<Option<Arc<Pending>>>>; 2],
    /// Collapsible section open state by key (§6.2).
    pub sections: HashMap<String, bool>,
    /// Re-delivers the latest tree when a setting it shows changes; ends with the target.
    settings_watch: Option<TaskGuard>,
    /// Setting changes seen for this target, counted.
    settings_gen: u64,
    /// Changes the newest tree may not show yet: (`settings_gen` after the change, key;
    /// `None`: possibly any).
    settings_missed: Vec<(u64, Option<String>)>,
    /// An element-tree target (`format: "elements"`, §6.8): the document it is drawn in.
    pub elements: Option<Doc>,
    /// The element tree of its latest delivered tree, with its document, counted with the plugin's other trees there
    /// (§6.8 rule 3, §6.9 rule 4).
    pub checked: Option<(Doc, Arc<Elements>)>,
    /// Its `layout` reports held back, and their forwarder.
    pub(super) layouts: Option<(Arc<Held>, TaskGuard)>,
}

impl Shown {
    pub(super) fn with(conn: ConnId, meta: ConnMeta) -> Shown {
        let mut s = Shown::default();
        s.conns.insert(conn, meta);
        s
    }

    /// The handler `h` of a tree delivered to `conn`, and whether its event may be a user activation: in an
    /// element-tree target only when tree `rev`, which shim-l3 drew it from, holds it (§6.8 rule 6).
    pub(super) fn handler(&self, conn: ConnId, h: u64, rev: Option<u64>) -> Option<(HandlerInfo, bool)> {
        let view = self.views.get(&conn)?;
        if self.elements.is_some() {
            let drawn = rev.and_then(|r| view.both().find(|d| d.rev == r));
            if let Some(i) = drawn.and_then(|d| d.handlers.get(&h)) {
                return Some((i.clone(), true));
            }
        }
        let any = view.both().find_map(|d| d.handlers.get(&h))?;
        // A node tree's handler presses as on a §6 target: only an element tree's needs the tree it was drawn from
        // (rule 6). A Decky fork built with an older stand-in draws nodes under the element look (its
        // presses must count, or `ui.navigate` is EPERM). Only an event naming no tree: an element tree's always names its
        // own, which a §6 tree it is shown with must not turn into a press.
        let nodes = rev.is_none() && view.both().filter_map(|d| d.handlers.get(&h)).all(|i| i.node_type.is_some());
        Some((any.clone(), self.elements.is_none() || nodes))
    }

    /// Deliver `d`, converted from tree `seq`, to `conn`; when it is the latest tree, its element tree is the one
    /// counted ([`Shown::checked`]).
    /// Returns the tree that was the one before it on `conn`.
    fn show(&mut self, conn: ConnId, seq: u64, d: &Arc<Delivered>) -> Option<Arc<Delivered>> {
        let before = self.views.entry(conn).or_default().push(d.clone());
        if self.latest.as_ref().is_none_or(|l| l.seq == seq) {
            self.checked = d.elements.clone();
        }
        before
    }

    /// A setting of the plugin changed (`key`; `None`: possibly any).
    fn note_setting_change(&mut self, key: Option<&str>) {
        self.settings_gen += 1;
        if self.settings_missed.len() >= MAX_MISSED_SETTINGS {
            self.settings_missed.clear();
            self.settings_missed.push((self.settings_gen, None));
        } else {
            self.settings_missed.push((self.settings_gen, key.map(str::to_owned)));
        }
    }

    /// May `d`, converted from `p`, show the old value of a setting that changed after `p` read
    /// the settings?
    fn misses(&self, p: &Pending, d: &Delivered) -> bool {
        let read = p.read_gen.load(Ordering::Acquire);
        self.settings_missed.iter().any(|(g, key)| {
            *g > read
                && match key {
                    Some(k) => d.settings.contains(k),
                    None => !d.settings.is_empty(),
                }
        })
    }
}

/// One surface instance.
pub struct Instance {
    /// `inst`.
    pub inst: u64,
    /// Kind.
    pub kind: SurfaceKind,
    /// Contribution id.
    pub id: String,
    /// The app of a game-page section.
    pub appid: Option<AppId>,
    /// The ctx of its latest `render`.
    pub ctx: RenderCtx,
    /// Who shows it.
    pub shown: Shown,
    /// The first render is in progress: openers that join wait for this. The newest tree the
    /// plugin pushes meanwhile waits in `shown.latest`: it is the first tree if it was read after
    /// the render's reply, else it is dropped.
    pub opening: Option<watch::Sender<Option<RpcResult<()>>>>,
    /// The seq of the newest tree the plugin pushed (0: none); a `render` reply read before it
    /// is older.
    pub pushed: u64,
}

/// The plugin's modal.
pub struct Modal {
    /// `m:<n>`.
    pub id: String,
    /// The run that opened it.
    pub run: RunId,
    /// Parent instance.
    pub parent: u64,
    /// Parent kind.
    pub parent_kind: SurfaceKind,
    /// Parent contribution id.
    pub parent_id: String,
    /// The connection it is shown on.
    pub conn: ConnId,
    /// Its tree.
    pub shown: Shown,
}

pub(super) fn not_open() -> crate::types::RpcError {
    rpc_err(ErrorCode::Eperm, "this connection does not have that surface open")
}

pub(super) fn shown_mut<'a>(slot: &'a mut Slot, t: &Target) -> Option<&'a mut Shown> {
    match t {
        Target::Inst(i) => slot.instances.get_mut(i).map(|x| &mut x.shown),
        Target::Modal(id) => slot.modal.as_mut().filter(|m| m.id == *id).map(|m| &mut m.shown),
    }
}

/// Which instance or modal an op names, if `conn` shows it.
pub(super) fn bound_target(slot: &Slot, conn: ConnId, surface: Surface, id: &str, inst: Option<u64>) -> Option<Target> {
    if surface.is_modal() {
        return slot.modal.as_ref().filter(|m| m.id == id && m.conn == conn).map(|m| Target::Modal(m.id.clone()));
    }
    let i = slot.instances.get(&inst?)?;
    (Some(i.kind) == surface.kind() && i.id == id && i.opening.is_none() && i.shown.conns.contains_key(&conn))
        .then_some(Target::Inst(i.inst))
}

pub(super) fn shown<'a>(slot: &'a Slot, t: &Target) -> Option<&'a Shown> {
    match t {
        Target::Inst(i) => slot.instances.get(i).map(|x| &x.shown),
        Target::Modal(id) => slot.modal.as_ref().filter(|m| m.id == *id).map(|m| &m.shown),
    }
}

/// Was `id` one of the plugin's modal ids (`m:<n>`, n from 1 to `seq`)?
fn issued(id: &str, seq: u64) -> bool {
    id.strip_prefix("m:")
        .and_then(|d| d.parse().ok())
        .is_some_and(|n: u64| (1..=seq).contains(&n) && id == format!("m:{n}"))
}

/// Is `value` of the right type for the handler (§8.2: per node type; an element tree's event, §6.8 rule 6)?
fn value_fits(info: &HandlerInfo, v: Option<&Value>) -> bool {
    let Some(node_type) = info.node_type else {
        return v.is_none_or(|v| bathys_proto::strict::js_json_len(v) <= MAX_EVENT_VALUE_BYTES);
    };
    match (node_type, info.prop) {
        (_, "onClick" | "actions") => v.is_none(),
        (_, "onToggle") | (NodeType::Toggle, "onChange") => v.is_some_and(Value::is_boolean),
        (NodeType::Slider, "onChange") => v.and_then(Value::as_f64).is_some_and(f64::is_finite),
        (_, "onIndexChange") => v.is_some_and(|x| x.as_u64().is_some()),
        (_, "onChange" | "onSubmit") => v.is_some_and(Value::is_string),
        _ => false,
    }
}

/// Is an accepted `ui.event` for `info` with `value` a user activation? Of an element tree's events only a press is
/// (§6.8 rule 6), and only with a press's `type` when its value has one.
fn activates(info: &HandlerInfo, value: Option<&Value>) -> bool {
    let kind = value.and_then(|v| v.get("type")).and_then(Value::as_str);
    info.prop != "event" && kind.is_none_or(|t| matches!(t, "click" | "contextmenu" | "submit"))
}

impl Core {
    fn conn_meta(&self, conn: ConnId) -> Option<ConnMeta> {
        let info = self.ctx.clients().info(conn)?;
        Some(ConnMeta {
            class: if info.is_shim() { Class::Shim } else { Class::Normal },
            home_or_overlay: info.is_home_or_overlay(),
            store_page: info.renderer() == Some(crate::types::Renderer::StorePage),
        })
    }

    /// The plugin context to run with, or why not (safe mode, registry).
    fn runnable(&self, plugin: &PluginId) -> RpcResult<Arc<PluginCtx>> {
        if self.ctx.safe_mode().on() {
            return Err(rpc_err(ErrorCode::Eperm, "Bathysphere is in safe mode: plugins do not run"));
        }
        self.ctx.svc().registry.runnable(plugin)
    }

    /// Is a user activation of the plugin fresh for a video's sound (§6.8 rule 4)?
    pub(super) fn fresh(&self, plugin: &PluginCtx) -> bool {
        plugin.manifest.look() == Look::Elements
            && self.ctx.svc().broker.has_activation(&plugin.id, methods::UiRef::NAME, ACTIVATION_MS)
    }

    /// A tree `run` sent as tree `seq`.
    fn plugin_tree(&self, seq: u64, tree: Value, run: &super::run::RunShared) -> Pending {
        Pending::plugin(seq, tree, run.plugin.clone(), run.locale.bcp47.clone()).activated(self.fresh(&run.plugin))
    }

    /// `surface.tree` with `tree`, and an element target's `rev` (§6.8 rule 6).
    fn tree_push(
        plugin: &PluginId,
        target: &Target,
        kind: Option<SurfaceKind>,
        id: &str,
        tree: Value,
        rev: Option<u64>,
    ) -> Push {
        let (surface, id, inst) = match target {
            Target::Inst(i) => (kind.map(Surface::from).unwrap_or(Surface::Panel), id.to_owned(), Some(*i)),
            Target::Modal(m) => (Surface::Modal, m.clone(), None),
        };
        Push::new(push_names::SURFACE_TREE, &SurfaceTreePush { plugin: plugin.clone(), surface, id, inst, tree, rev })
    }

    fn target_names(slot: &Slot, t: &Target) -> Option<(Option<SurfaceKind>, String)> {
        match t {
            Target::Inst(i) => slot.instances.get(i).map(|x| (Some(x.kind), x.id.clone())),
            Target::Modal(m) => slot.modal.as_ref().filter(|x| x.id == *m).map(|x| (None, x.id.clone())),
        }
    }

    /// Make `pending` the target's latest tree and hand it to its pushers (spawned on demand).
    pub fn publish(
        self: &Arc<Self>,
        slot: &mut Slot,
        plugin: &PluginId,
        target: Target,
        pending: Arc<Pending>,
        _pushes: &mut Vec<(ConnId, Push)>,
    ) {
        let Some(sh) = shown_mut(slot, &target) else { return };
        sh.latest = Some(pending.clone());
        for class in [Class::Normal, Class::Shim] {
            if !sh.conns.values().any(|m| m.class == class) {
                continue;
            }
            let idx = class as usize;
            let alive = sh.pushers[idx].as_ref().is_some_and(|tx| !tx.is_closed());
            if !alive {
                let (tx, rx) = watch::channel(None);
                sh.pushers[idx] = Some(tx);
                tokio::spawn(self.clone().pusher(plugin.clone(), target.clone(), class, rx));
            }
            if let Some(tx) = &sh.pushers[idx] {
                tx.send_replace(Some(pending.clone()));
            }
        }
    }

    /// One pusher per (target, class): latest wins, at most `class.per_second()` per second.
    async fn pusher(
        self: Arc<Self>,
        plugin: PluginId,
        target: Target,
        class: Class,
        mut rx: watch::Receiver<Option<Arc<Pending>>>,
    ) {
        let max = class.per_second();
        let mut sent: VecDeque<Instant> = VecDeque::new();
        loop {
            if rx.changed().await.is_err() {
                return;
            }
            let now = Instant::now();
            while sent.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(1)) {
                sent.pop_front();
            }
            if sent.len() >= max {
                if let Some(first) = sent.front() {
                    tokio::time::sleep_until(*first + Duration::from_secs(1)).await;
                }
            }
            let Some(pending) = rx.borrow_and_update().clone() else { continue };
            if !self.deliver_class(&plugin, &target, class, &pending).await {
                return;
            }
            sent.push_back(Instant::now());
            while sent.len() > max {
                sent.pop_front();
            }
        }
    }

    /// Convert `pending` (once) with the target's section state; an element tree of an element target is checked
    /// instead ([`Core::check_tree`], §6.8), and the plugin's turn to check is held until the caller has stored it.
    async fn materialize(
        self: &Arc<Self>,
        plugin: &PluginId,
        target: &Target,
        pending: &Pending,
    ) -> (Arc<Delivered>, Option<Checking>) {
        if let Some(d) = pending.delivered.get() {
            return (d.clone(), None);
        }
        let (Some(raw), Some(pctx)) = (&pending.raw, &pending.plugin) else {
            return (Arc::new(Delivered::host(Value::Null)), None);
        };
        let elements =
            self.lock().slots.get(plugin).and_then(|s| shown(s, target)).is_some_and(|s| s.elements.is_some());
        if elements && raw.get("type").and_then(Value::as_str) == Some("elements") {
            return match self.check_tree(plugin, target, pending, raw, pctx).await {
                Some((d, turn)) => (d, Some(turn)),
                // Replaced while it waited (the newer tree follows), or the target is gone.
                None => (Arc::new(status_card(pctx.name(), "neutral", &format!("{} is loading.", pctx.name()))), None),
            };
        }
        // The change count is taken before the settings are read: a change after the read
        // counts after it, and `Shown::misses` sees it.
        let (mut sections, read_gen) = {
            let mut st = self.lock();
            st.slots
                .get_mut(plugin)
                .and_then(|s| shown_mut(s, target))
                .map(|s| (s.sections.clone(), s.settings_gen))
                .unwrap_or_default()
        };
        let formatter = self.formatters.get(&pending.locale);
        let tree_ctx = pctx.manifest.tree_context();
        let settings = if pctx.manifest.settings.is_empty() {
            Default::default()
        } else {
            self.ctx.plugin_settings(&pctx.manifest)
        };
        #[cfg(test)]
        tests::during_conversion();
        let cx = DeliverCtx {
            plugin_name: pctx.name(),
            manifest: &pctx.manifest,
            settings: &settings,
            tree_ctx: &tree_ctx,
            formatter: &formatter,
            groups: &self.groups,
        };
        let mut d = deliver(raw, &cx, &mut sections);
        if let Some(e) = &d.error {
            self.host_log(plugin, LogLevel::Warn, &format!("invalid UI tree (error card shown): {e}"));
        }
        {
            let mut st = self.lock();
            if let Some(sh) = st.slots.get_mut(plugin).and_then(|s| shown_mut(s, target)) {
                for (k, v) in sections {
                    sh.sections.entry(k).or_insert(v);
                }
            }
        }
        pending.read_gen.fetch_min(read_gen, Ordering::AcqRel);
        d.rev = pending.seq;
        let _ = pending.delivered.set(Arc::new(d));
        (pending.delivered.get().cloned().unwrap_or_else(|| Arc::new(Delivered::host(Value::Null))), None)
    }

    /// Convert the first tree of a new instance or modal and make it the newest tree of the
    /// target and of `conn` (an instance stops `opening`). A tree that may show the old value of
    /// a setting that changed while it was converted is converted again first, and a tree the
    /// plugin pushed after an instance's `render` reply (`pending`) was read is sent instead.
    async fn first_tree(
        self: &Arc<Self>,
        plugin: &PluginId,
        target: &Target,
        conn: ConnId,
        mut pending: Arc<Pending>,
    ) -> RpcResult<Arc<Delivered>> {
        let gone = || match target {
            Target::Inst(_) => rpc_err(ErrorCode::Ebusy, "the surface was closed while opening"),
            Target::Modal(_) => rpc_err(ErrorCode::Einval, "the modal was closed while opening"),
        };
        let mut reconverts = 0;
        loop {
            let (d, _turn) = self.materialize(plugin, target, &pending).await;
            let mut pushes = Vec::new();
            let mut st = self.lock();
            let Some(slot) = st.slots.get_mut(plugin) else {
                return Err(match target {
                    Target::Inst(_) => rpc_err(ErrorCode::Ebusy, "the plugin stopped"),
                    Target::Modal(_) => gone(),
                });
            };
            let pushed = match target {
                Target::Inst(n) => slot.instances.get(n).map_or(0, |i| i.pushed),
                Target::Modal(_) => 0,
            };
            let Some(sh) = shown_mut(slot, target) else { return Err(gone()) };
            // A tree pushed after the reply was read waits in `latest` (see `opening`): newer. (A
            // tree converted again gets its new seq under this lock, after this check.)
            let newer = sh.latest.clone().filter(|l| l.seq == pushed && l.seq > pending.seq);
            if let Some(l) = newer.clone().filter(|_| reconverts < FIRST_TREE_RECONVERTS) {
                reconverts += 1;
                pending = l;
                continue;
            }
            if reconverts < FIRST_TREE_RECONVERTS && sh.misses(&pending, &d) {
                if let Some(again) = pending.again(self.next_tree_seq()) {
                    reconverts += 1;
                    pending = Arc::new(again);
                    continue;
                }
            }
            let seq = pending.seq;
            sh.latest = Some(pending);
            sh.show(conn, seq, &d);
            if let Target::Inst(n) = target {
                if let Some(tx) = slot.instances.get_mut(n).and_then(|i| i.opening.take()) {
                    let _ = tx.send(Some(Ok(())));
                }
            }
            // Newer trees kept coming: send this one, and the newest after it.
            if let Some(l) = newer {
                self.publish(slot, plugin, target.clone(), l, &mut pushes);
            }
            // Changes kept coming: send this one and deliver it again.
            self.settle_settings(slot, plugin, target, &mut pushes);
            drop(st);
            self.send_pushes(pushes);
            return Ok(d);
        }
    }

    /// Deliver `pending` to every connection of `class` showing the target; `false` when the
    /// target is gone.
    async fn deliver_class(
        self: &Arc<Self>,
        plugin: &PluginId,
        target: &Target,
        class: Class,
        pending: &Arc<Pending>,
    ) -> bool {
        let (d, _turn) = self.materialize(plugin, target, pending).await;
        let pushes = {
            let mut st = self.lock();
            let Some(slot) = st.slots.get_mut(plugin) else { return false };
            let Some((kind, id)) = Self::target_names(slot, target) else { return false };
            let Some(sh) = shown_mut(slot, target) else { return false };
            if sh.latest.as_ref().is_some_and(|l| l.seq > pending.seq) {
                // Superseded while it was converted: the newer tree follows.
                return true;
            }
            let mut pushes = Vec::new();
            let conns: Vec<(ConnId, ConnMeta)> =
                sh.conns.iter().filter(|(_, m)| m.class == class).map(|(c, m)| (*c, *m)).collect();
            let rev = sh.elements.map(|_| d.rev);
            for (conn, meta) in conns {
                let before = sh.show(conn, pending.seq, &d);
                let tree = d.tree_for(meta.elements()).clone();
                pushes.push((conn, Self::tree_push(plugin, target, kind, &id, tree, rev), before));
            }
            // A setting it shows changed while it was converted: it is delivered again.
            self.settle_settings(slot, plugin, target, &mut Vec::new());
            pushes
        };
        for (conn, push, before) in pushes {
            // It took the place of a tree still queued for the connection, which never reached it: that one does not
            // keep a place in the view, the tree before it does (§6.8 rule 6).
            if self.ctx.clients().offer(conn, &push) != Offer::Replaced {
                continue;
            }
            let mut st = self.lock();
            let view =
                st.slots.get_mut(plugin).and_then(|s| shown_mut(s, target)).and_then(|sh| sh.views.get_mut(&conn));
            if let Some(v) = view.filter(|v| v.newest.as_ref().is_some_and(|n| Arc::ptr_eq(n, &d))) {
                v.previous = before;
            }
        }
        true
    }

    /// Watch the plugin's setting changes for a new instance or modal (`target`), when its
    /// manifest has settings: [`Core::setting_changed`] for each change while the target exists.
    /// Subscribed before the first tree is converted, so no change after that is missed.
    fn watch_settings(self: &Arc<Self>, pctx: &PluginCtx, target: &Target, sh: &mut Shown) {
        if pctx.manifest.settings.is_empty() || sh.settings_watch.is_some() {
            return;
        }
        let mut sub = self.ctx.subscribe("surface settings");
        let core = Arc::downgrade(self);
        let (plugin, target) = (pctx.id.clone(), target.clone());
        sh.settings_watch = Some(TaskGuard(tokio::spawn(async move {
            loop {
                let key = match sub.recv().await {
                    None => return,
                    // Changes were missed: deliver again if the tree shows any setting.
                    Some(Received::Lagged { .. }) => None,
                    Some(Received::Event(Event::PluginSettingChanged { plugin: p, key, .. })) if p == plugin => {
                        Some(key)
                    }
                    Some(Received::Event(_)) => continue,
                };
                let Some(core) = core.upgrade() else { return };
                core.setting_changed(&plugin, &target, key.as_deref());
            }
        })));
    }

    /// A setting of `plugin` changed (`key`; `None`: possibly any): deliver the target's latest
    /// tree again, converted with the current values, if it shows that setting. A tree still
    /// being converted (or an instance still opening) is checked when it is stored.
    pub fn setting_changed(self: &Arc<Self>, plugin: &PluginId, target: &Target, key: Option<&str>) {
        let mut pushes = Vec::new();
        let mut st = self.lock();
        let Some(slot) = st.slots.get_mut(plugin) else { return };
        let Some(sh) = shown_mut(slot, target) else { return };
        sh.note_setting_change(key);
        self.settle_settings(slot, plugin, target, &mut pushes);
        drop(st);
        self.send_pushes(pushes);
    }

    /// If the target's newest tree is converted (and its instance open) but may show the old
    /// value of a setting that changed since its settings were read: publish it again, to be
    /// converted with the current values. Returns whether it did.
    fn settle_settings(
        self: &Arc<Self>,
        slot: &mut Slot,
        plugin: &PluginId,
        target: &Target,
        pushes: &mut Vec<(ConnId, Push)>,
    ) -> bool {
        if let Target::Inst(n) = target {
            if slot.instances.get(n).is_none_or(|i| i.opening.is_some()) {
                return false;
            }
        }
        let Some(sh) = shown_mut(slot, target) else { return false };
        let Some(latest) = sh.latest.clone() else { return false };
        let Some(d) = latest.delivered.get() else { return false };
        // Changes counted before the newest tree read the settings are in it.
        let read = latest.read_gen.load(Ordering::Acquire);
        sh.settings_missed.retain(|(g, _)| *g > read);
        if !sh.misses(&latest, d) {
            return false;
        }
        let Some(again) = latest.again(self.next_tree_seq()) else { return false };
        self.publish(slot, plugin, target.clone(), Arc::new(again), pushes);
        true
    }

    /// May `conn` show one more surface instance (§8.2: at most [`MAX_INSTANCES_PER_CONN`] per
    /// connection, across plugins)? Joining or reopening an instance it shows already is fine.
    fn room_for_instance(st: &super::lifecycle::State, conn: ConnId, key: &SurfaceKey) -> RpcResult<()> {
        let shows = |i: &Instance| i.shown.conns.contains_key(&conn);
        let slot = st.slots.get(&key.plugin);
        if slot.and_then(|s| s.by_key.get(key).and_then(|n| s.instances.get(n))).is_some_and(shows) {
            return Ok(());
        }
        let n = st.slots.values().flat_map(|s| s.instances.values()).filter(|i| shows(i)).count();
        if n >= MAX_INSTANCES_PER_CONN {
            return Err(rpc_err(
                ErrorCode::Ebusy,
                format!("this connection already shows {MAX_INSTANCES_PER_CONN} surfaces; close one first"),
            ));
        }
        Ok(())
    }

    /// Push `pending` (a host card) to every connection showing an instance, then close every
    /// instance without `surface.closed` (the sandbox is gone or going).
    pub fn final_tree_and_close(
        &self,
        slot: &mut Slot,
        plugin: &PluginId,
        pending: &Arc<Pending>,
        pushes: &mut Vec<(ConnId, Push)>,
    ) {
        let d = pending.delivered.get().cloned();
        if let Some(d) = d {
            for i in slot.instances.values() {
                let t = Target::Inst(i.inst);
                for (conn, meta) in &i.shown.conns {
                    let tree = d.tree_for(meta.elements()).clone();
                    let rev = i.shown.elements.map(|_| d.rev);
                    pushes.push((*conn, Self::tree_push(plugin, &t, Some(i.kind), &i.id, tree, rev)));
                }
            }
        }
        for (_, i) in std::mem::take(&mut slot.instances) {
            if let Some(tx) = i.opening {
                let _ = tx.send(Some(Err(rpc_err(ErrorCode::Ebusy, "the plugin stopped"))));
            }
        }
        slot.by_key.clear();
    }

    /// Close the modal without telling the plugin; returns the `modal.closed` push.
    pub fn take_modal(&self, slot: &mut Slot, plugin: &PluginId) -> Vec<(ConnId, Push)> {
        slot.modal.take().map(|m| self.modal_closed(plugin, &m)).into_iter().collect()
    }

    /// The `modal.closed` push for `m`, which closed (shim-l3's queue drops what it still holds for the modal, §7.1).
    fn modal_closed(&self, plugin: &PluginId, m: &Modal) -> (ConnId, Push) {
        let push = ModalClosedPush { plugin: plugin.clone(), modal_id: m.id.clone() };
        (m.conn, Push::new(push_names::MODAL_CLOSED, &push))
    }

    /// Send `surface.closed` (no reply awaited beyond its timeout; failures logged).
    fn surface_closed(self: &Arc<Self>, plugin: &PluginId, surface: Surface, id: String, inst: Option<u64>) {
        let Some(run) = self.lock().slots.get(plugin).and_then(Slot::ready_run) else { return };
        let inv = Invoke::SurfaceClosed(SurfaceClosedParams { surface, id, inst });
        if let Ok(p) = run.send_invoke(&inv) {
            let core = self.clone();
            let plugin = plugin.clone();
            let pause = self.pause_check(&plugin);
            let t = self.config.timing.handler_timeout;
            tokio::spawn(async move {
                if let Err(InvokeFail::Rpc(e)) = p.wait(t, Some(pause)).await {
                    core.host_log(
                        &plugin,
                        LogLevel::Warn,
                        &format!("surface.closed failed: {}: {}", e.code, e.message),
                    );
                }
            });
        }
    }

    /// Remove an instance nobody shows any more; returns what to tell the plugin and renderers.
    fn close_instance(
        &self,
        slot: &mut Slot,
        plugin: &PluginId,
        inst: u64,
        closed: &mut Vec<(Surface, String, Option<u64>)>,
        pushes: &mut Vec<(ConnId, Push)>,
    ) {
        let Some(i) = slot.instances.remove(&inst) else { return };
        slot.by_key.retain(|_, v| *v != inst);
        if let Some(tx) = i.opening {
            let _ = tx.send(Some(Err(rpc_err(ErrorCode::Ebusy, "the surface was closed while opening"))));
        }
        closed.push((Surface::from(i.kind), i.id.clone(), Some(inst)));
        if slot.modal.as_ref().is_some_and(|m| m.parent == inst) {
            if let Some(m) = slot.modal.take() {
                pushes.push(self.modal_closed(plugin, &m));
                closed.push((Surface::Modal, m.id, None));
            }
        }
    }

    fn after_close(
        self: &Arc<Self>,
        plugin: &PluginId,
        closed: Vec<(Surface, String, Option<u64>)>,
        pushes: Vec<(ConnId, Push)>,
        nothing_left: bool,
    ) {
        self.send_pushes(pushes);
        // Modals first: the plugin learns about the modal before its parent.
        let mut closed = closed;
        closed.sort_by_key(|(s, _, _)| !s.is_modal());
        for (s, id, inst) in closed {
            self.surface_closed(plugin, s, id, inst);
        }
        if nothing_left {
            self.ctx.svc().dialogs.surfaces_closed(plugin);
        }
    }

    /// A connection went away: it shows nothing any more.
    pub fn conn_closed(self: &Arc<Self>, conn: ConnId) {
        let mut work = Vec::new();
        {
            let mut st = self.lock();
            for (plugin, slot) in st.slots.iter_mut() {
                slot.recent.retain(|c| *c != conn);
                let mut closed = Vec::new();
                let mut pushes = Vec::new();
                let showed = slot.conn_shows(conn);
                if !showed {
                    continue;
                }
                if slot.modal.as_ref().is_some_and(|m| m.conn == conn) {
                    if let Some(m) = slot.modal.take() {
                        closed.push((Surface::Modal, m.id, None));
                    }
                }
                let insts: Vec<u64> = slot.instances.keys().copied().collect();
                for inst in insts {
                    let empty = match slot.instances.get_mut(&inst) {
                        Some(i) => {
                            let removed = i.shown.conns.remove(&conn).is_some();
                            i.shown.views.remove(&conn);
                            removed && i.shown.conns.is_empty()
                        }
                        None => false,
                    };
                    if empty {
                        self.close_instance(slot, plugin, inst, &mut closed, &mut pushes);
                    }
                }
                // §5.3: the modal went with the user's connection.
                if closed.iter().any(|c| c.0.is_modal()) {
                    self.ctx.svc().broker.dismiss(plugin);
                }
                work.push((plugin.clone(), closed, pushes, !slot.shows_anything()));
            }
        }
        for (plugin, closed, pushes, nothing_left) in work {
            self.after_close(&plugin, closed, pushes, nothing_left);
        }
    }

    /// The focus ctx changed (after the debounce): re-render panels and Quick Access tabs whose
    /// ctx differs.
    pub fn focus_changed(self: &Arc<Self>, ctx: FocusCtx) {
        let mut todo = Vec::new();
        {
            let mut st = self.lock();
            for (plugin, slot) in st.slots.iter_mut() {
                for i in slot.instances.values_mut() {
                    let next = match &i.ctx {
                        RenderCtx::Route(r) => {
                            RenderCtx::Route(RouteCtx { appid: ctx.appid, params: r.params.clone() })
                        }
                        _ => RenderCtx::Focus(ctx),
                    };
                    if i.kind.has_app_ctx() || i.opening.is_some() || i.ctx == next {
                        continue;
                    }
                    i.ctx = next;
                    todo.push((plugin.clone(), i.inst));
                }
            }
        }
        for (plugin, inst) in todo {
            let core = self.clone();
            tokio::spawn(async move { core.rerender(&plugin, Target::Inst(inst), false).await });
        }
    }

    /// `render` an open instance again and publish the tree (`ui.refresh`, ctx changes, a
    /// restart after a crash), unless the plugin pushed a tree after the reply.
    pub async fn rerender(self: &Arc<Self>, plugin: &PluginId, target: Target, after_restart: bool) {
        let Target::Inst(inst) = target else { return };
        let job = {
            let st = self.lock();
            st.slots.get(plugin).and_then(|slot| {
                let run = slot.ready_run()?;
                let i = slot.instances.get(&inst).filter(|i| i.opening.is_none())?;
                Some((run, i.kind, i.id.clone(), i.ctx.clone(), i.shown.elements.map(|_| TreeFormat::Elements)))
            })
        };
        let Some((run, kind, id, ctx, format)) = job else { return };
        let inv = Invoke::Render(RenderParams { surface: kind, id, inst, ctx, format });
        let pending = match run.invoke(&inv, self.config.timing.render_timeout, None).await {
            Ok((tree, seq)) => self.plugin_tree(seq, tree, &run),
            Err(e) => {
                let e = e.into_rpc();
                self.host_log(plugin, LogLevel::Warn, &format!("render failed: {}: {}", e.code, e.message));
                if !after_restart {
                    return;
                }
                let name = run.plugin.name().to_owned();
                Pending::host(
                    self.next_tree_seq(),
                    status_card(&name, "bad", &format!("{name} could not show this page: {}", e.message)),
                )
            }
        };
        let mut pushes = Vec::new();
        let mut st = self.lock();
        if let Some(slot) = st.slots.get_mut(plugin) {
            if slot.instances.get(&inst).is_some_and(|i| i.pushed < pending.seq) {
                self.publish(slot, plugin, Target::Inst(inst), Arc::new(pending), &mut pushes);
            }
        }
        drop(st);
        self.send_pushes(pushes);
    }

    /// A `tree` message from `run` (§5.2): dropped unless the instance or modal is open.
    pub fn on_tree(
        self: &Arc<Self>,
        run: &Arc<super::run::RunShared>,
        surface: Surface,
        id: String,
        inst: Option<u64>,
        tree: Value,
    ) {
        let plugin = &run.plugin.id;
        let fresh = self.fresh(&run.plugin);
        let mut pushes = Vec::new();
        let mut st = self.lock();
        let Some(slot) = st.slots.get_mut(plugin) else { return };
        if !slot.run.as_ref().is_some_and(|r| Arc::ptr_eq(r, run)) {
            return;
        }
        let target = if surface.is_modal() {
            match &slot.modal {
                Some(m) if m.id == id && m.run == run.id => Target::Modal(id),
                _ => return,
            }
        } else {
            match inst.and_then(|n| slot.instances.get(&n)) {
                Some(i) if Some(i.kind) == surface.kind() && i.id == id => Target::Inst(i.inst),
                _ => return,
            }
        };
        let pending = Pending::plugin(self.next_tree_seq(), tree, run.plugin.clone(), run.locale.bcp47.clone());
        let pending = Arc::new(pending.activated(fresh));
        if let Target::Inst(n) = &target {
            if let Some(i) = slot.instances.get_mut(n) {
                i.pushed = pending.seq;
                if i.opening.is_some() {
                    // The first render decides whether it is newer than the reply's tree.
                    i.shown.latest = Some(pending);
                    return;
                }
            }
        }
        self.publish(slot, plugin, target, pending, &mut pushes);
        drop(st);
        self.send_pushes(pushes);
    }

    // --- renderer ops ------------------------------------------------------------------------

    /// `surface.open` (§8.2).
    pub async fn open_surface(self: &Arc<Self>, conn: ConnId, p: &SurfaceOpenParams) -> RpcResult<SurfaceOpenResult> {
        let pctx = self.runnable(&p.plugin)?;
        if !pctx.manifest.has_surface(p.surface, &p.id) {
            return Err(rpc_err(ErrorCode::Enoent, format!("`{}` has no {} `{}`", p.plugin, p.surface.as_str(), p.id)));
        }
        let meta = self.conn_meta(conn).ok_or_else(|| rpc_err(ErrorCode::Einval, "connection is gone"))?;
        let steam = self.ctx.svc().steam.clone();
        let (ctx, appid) = match p.surface {
            SurfaceKind::GamePageSection | SurfaceKind::StorePageSection => {
                let appid = p.ctx.appid.ok_or_else(|| rpc_err(ErrorCode::Einval, "a section needs `ctx.appid`"))?;
                (RenderCtx::App(steam.app_ctx(appid).await?), Some(appid))
            }
            SurfaceKind::Route => {
                let params = self.lock().slots.get(&p.plugin).and_then(|s| s.route_params.get(&p.id).cloned());
                (
                    RenderCtx::Route(RouteCtx { appid: steam.focus_ctx().appid, params: params.unwrap_or_default() }),
                    None,
                )
            }
            _ => (RenderCtx::Focus(steam.focus_ctx()), None),
        };
        let shim = meta.class == Class::Shim;
        // §5.2, §6.8: shim-l3's instances of a plugin with the element look, while its `elements` point is healthy, and
        // its store-page sections (§7.4), drawn display only; not once the frame backstop turned its look off (rule 15).
        let elements = (pctx.manifest.look() == Look::Elements
            && !steam.look_off(&p.plugin)
            && ((shim && steam.elements_ok()) || meta.store_page))
            .then(|| Doc::of(p.surface));
        let key = SurfaceKey {
            plugin: p.plugin.clone(),
            surface: p.surface,
            id: p.id.clone(),
            appid,
            elements: elements.is_some(),
        };
        // Refused before a sandbox starts; checked again below when the instance is taken.
        Self::room_for_instance(&self.lock(), conn, &key)?;
        for _ in 0..4 {
            let run = self.ensure_running(&p.plugin, StartPolicy::Interactive).await?;
            enum Step {
                Join(u64, Option<Arc<Pending>>),
                Wait(watch::Receiver<Option<RpcResult<()>>>),
                Render(u64),
            }
            let step = {
                let mut st = self.lock();
                Self::room_for_instance(&st, conn, &key)?;
                let slot = st.slot(&p.plugin);
                match slot.by_key.get(&key).copied() {
                    Some(inst) => match slot.instances.get_mut(&inst) {
                        Some(i) if i.opening.is_some() => {
                            Step::Wait(i.opening.as_ref().map(|tx| tx.subscribe()).expect("opening"))
                        }
                        Some(i) => {
                            i.shown.conns.insert(conn, meta);
                            let latest = i.shown.latest.clone();
                            slot.touch(conn);
                            Step::Join(inst, latest)
                        }
                        None => {
                            slot.by_key.remove(&key);
                            continue;
                        }
                    },
                    None => {
                        slot.next_inst += 1;
                        let inst = slot.next_inst;
                        let (tx, _rx) = watch::channel(None);
                        let mut shown = Shown::with(conn, meta);
                        shown.elements = elements;
                        self.watch_settings(&pctx, &Target::Inst(inst), &mut shown);
                        slot.instances.insert(
                            inst,
                            Instance {
                                inst,
                                kind: p.surface,
                                id: p.id.clone(),
                                appid,
                                ctx: ctx.clone(),
                                shown,
                                opening: Some(tx),
                                pushed: 0,
                            },
                        );
                        slot.by_key.insert(key.clone(), inst);
                        slot.touch(conn);
                        Step::Render(inst)
                    }
                }
            };
            match step {
                Step::Join(inst, latest) => {
                    let latest = latest.unwrap_or_else(|| {
                        let name = pctx.name().to_owned();
                        Arc::new(Pending::host(
                            self.next_tree_seq(),
                            status_card(&name, "neutral", &format!("{name} is loading.")),
                        ))
                    });
                    let target = Target::Inst(inst);
                    let (d, _turn) = self.materialize(&p.plugin, &target, &latest).await;
                    let mut pushes = Vec::new();
                    if let Some(slot) = self.lock().slots.get_mut(&p.plugin) {
                        if let Some(i) = slot.instances.get_mut(&inst) {
                            i.shown.show(conn, latest.seq, &d);
                        }
                        self.settle_settings(slot, &p.plugin, &target, &mut pushes);
                    }
                    self.send_pushes(pushes);
                    let rev = elements.map(|_| d.rev);
                    return self
                        .opened(conn, p, SurfaceOpenResult { inst, tree: d.tree_for(meta.elements()).clone(), rev })
                        .await;
                }
                Step::Wait(mut rx) => {
                    while rx.borrow_and_update().is_none() {
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                }
                Step::Render(inst) => {
                    let format = elements.map(|_| TreeFormat::Elements);
                    let inv = Invoke::Render(RenderParams {
                        surface: p.surface,
                        id: p.id.clone(),
                        inst,
                        ctx: ctx.clone(),
                        format,
                    });
                    match run.invoke(&inv, self.config.timing.render_timeout, None).await {
                        Ok((tree, seq)) => {
                            let pending = Arc::new(self.plugin_tree(seq, tree, &run));
                            let d = self.first_tree(&p.plugin, &Target::Inst(inst), conn, pending).await?;
                            let rev = elements.map(|_| d.rev);
                            let r = SurfaceOpenResult { inst, tree: d.tree_for(meta.elements()).clone(), rev };
                            return self.opened(conn, p, r).await;
                        }
                        Err(fail) => {
                            let e = fail.clone().into_rpc();
                            {
                                let mut st = self.lock();
                                let slot = st.slot(&p.plugin);
                                if let Some(i) = slot.instances.remove(&inst) {
                                    if let Some(tx) = i.opening {
                                        let _ = tx.send(Some(Err(e.clone())));
                                    }
                                }
                                slot.by_key.retain(|_, v| *v != inst);
                            }
                            match fail {
                                InvokeFail::Gone { expected: true } => continue,
                                InvokeFail::Gone { expected: false } => return Err(e),
                                InvokeFail::Rpc(_) => {
                                    self.host_log(
                                        &p.plugin,
                                        LogLevel::Warn,
                                        &format!("render failed: {}: {}", e.code, e.message),
                                    );
                                    self.surface_closed(&p.plugin, Surface::from(p.surface), p.id.clone(), Some(inst));
                                    return Err(e);
                                }
                            }
                        }
                    }
                }
            }
        }
        Err(rpc_err(ErrorCode::Ebusy, "the surface could not be opened; try again"))
    }

    /// The answer to an open: an element-tree instance (`r.rev`) of shim-l3's that opened after its `elements` point
    /// stopped being healthy is closed again, as the point's loss closes the others (§5.2), and the open is `EBUSY`. A
    /// store page draws element trees without that point (§7.4).
    async fn opened(
        self: &Arc<Self>,
        conn: ConnId,
        p: &SurfaceOpenParams,
        r: SurfaceOpenResult,
    ) -> RpcResult<SurfaceOpenResult> {
        let store_page = self.conn_meta(conn).is_some_and(|m| m.store_page);
        if r.rev.is_none() || store_page || self.ctx.svc().steam.elements_ok() {
            return Ok(r);
        }
        let close = SurfaceCloseParams {
            plugin: p.plugin.clone(),
            surface: p.surface.into(),
            id: p.id.clone(),
            inst: Some(r.inst),
        };
        let _ = self.close_surface(conn, &close).await;
        Err(rpc_err(ErrorCode::Ebusy, "Steam stopped drawing element trees while this opened: open it again"))
    }

    /// `surface.close` (also `surface: "modal"`, §8.2).
    pub async fn close_surface(self: &Arc<Self>, conn: ConnId, p: &SurfaceCloseParams) -> RpcResult<()> {
        let (closed, pushes, nothing_left) = {
            let mut st = self.lock();
            let slot = st.slots.get_mut(&p.plugin).ok_or_else(not_open)?;
            // §5.3: a client's close of the plugin's modal, even one the plugin closed a moment before, dismisses it.
            if p.surface.is_modal() && issued(&p.id, slot.modal_seq) {
                self.ctx.svc().broker.dismiss(&p.plugin);
            }
            let target = bound_target(slot, conn, p.surface, &p.id, p.inst).ok_or_else(not_open)?;
            let mut closed = Vec::new();
            let mut pushes = Vec::new();
            match target {
                Target::Modal(_) => {
                    if let Some(m) = slot.modal.take() {
                        pushes.push(self.modal_closed(&p.plugin, &m));
                        closed.push((Surface::Modal, m.id, None));
                    }
                }
                Target::Inst(inst) => {
                    // What is still queued for it on this connection goes (§7.1).
                    self.ctx.clients().forget(conn, &p.plugin, p.surface, &p.id, Some(inst));
                    let empty = slot.instances.get_mut(&inst).is_some_and(|i| {
                        i.shown.conns.remove(&conn);
                        i.shown.views.remove(&conn);
                        i.shown.conns.is_empty()
                    });
                    if empty {
                        self.close_instance(slot, &p.plugin, inst, &mut closed, &mut pushes);
                    } else if slot.modal.as_ref().is_some_and(|m| m.parent == inst && m.conn == conn) {
                        // The modal's connection closed its parent: the modal goes too.
                        if let Some(m) = slot.modal.take() {
                            pushes.push(self.modal_closed(&p.plugin, &m));
                            closed.push((Surface::Modal, m.id, None));
                        }
                    }
                }
            }
            // So does its close of the modal's parent (§5.3).
            if closed.iter().any(|c| c.0.is_modal()) {
                self.ctx.svc().broker.dismiss(&p.plugin);
            }
            (closed, pushes, !slot.shows_anything())
        };
        self.after_close(&p.plugin, closed, pushes, nothing_left);
        Ok(())
    }

    /// `ui.event` (§8.2, §6.2).
    pub async fn ui_event(self: &Arc<Self>, conn: ConnId, p: &UiEventParams) -> RpcResult<()> {
        // §7.4: a press on a store page may have been aimed by the page's own scripts: it is no user activation.
        let store_page = self.conn_meta(conn).is_some_and(|m| m.store_page);
        {
            let mut st = self.lock();
            let slot = st.slots.get_mut(&p.plugin).ok_or_else(not_open)?;
            let target = bound_target(slot, conn, p.surface, &p.id, p.inst).ok_or_else(not_open)?;
            let sh = shown(slot, &target).ok_or_else(not_open)?;
            // §7.4: an element-look store-page section is display only: none of its handlers is pressed there.
            if sh.elements == Some(Doc::Store) {
                return Err(rpc_err(ErrorCode::Einval, "a store-page section with the element look takes no events"));
            }
            let (info, may_press) = sh.handler(conn, p.handler.0, p.rev).ok_or_else(|| {
                rpc_err(ErrorCode::Einval, "that handler is not in a tree delivered for this surface")
            })?;
            if !value_fits(&info, p.value.as_ref()) {
                let node = info.node_type.map_or("element tree", NodeType::as_str);
                return Err(rpc_err(
                    ErrorCode::Einval,
                    format!("`value` does not fit a {node} `{}` handler", info.prop),
                ));
            }
            if let (Some(k), Some(Value::Bool(open))) = (&info.section_key, &p.value) {
                if let Some(sh) = shown_mut(slot, &target) {
                    sh.sections.insert(k.clone(), *open);
                }
            }
            slot.touch(conn);
            // Under the lock, before the run is awaited: a close that came after this press stays a dismissal (§5.3).
            if may_press && !store_page && activates(&info, p.value.as_ref()) {
                let node_type = info.node_type.map_or("elements", NodeType::as_str).to_owned();
                self.ctx
                    .svc()
                    .broker
                    .record_activation(&p.plugin, UserActivation::UiEvent { node_type, prop: info.prop.to_owned() });
            }
        }
        let run = self.ensure_running(&p.plugin, StartPolicy::Interactive).await?;
        let inv = Invoke::UiEvent(InvokeUiEvent {
            surface: p.surface,
            id: p.id.clone(),
            inst: p.inst,
            handler: p.handler,
            value: p.value.clone(),
        });
        let pause = self.pause_check(&p.plugin);
        run.invoke(&inv, self.config.timing.handler_timeout, Some(pause))
            .await
            .map(|_| ())
            .map_err(InvokeFail::into_rpc)
    }

    /// `ui.setting` (§8.2, §6.2).
    pub async fn ui_setting(self: &Arc<Self>, conn: ConnId, p: &UiSettingParams) -> RpcResult<()> {
        let shim = {
            let st = self.lock();
            let slot = st.slots.get(&p.plugin).ok_or_else(not_open)?;
            let target = bound_target(slot, conn, p.surface, &p.id, p.inst).ok_or_else(not_open)?;
            let sh = shown(slot, &target).ok_or_else(not_open)?;
            let known = sh.views.get(&conn).is_some_and(|v| v.both().any(|d| d.settings.contains(&p.key)));
            if !known {
                return Err(rpc_err(ErrorCode::Einval, "that setting is not in a tree delivered for this surface"));
            }
            sh.conns.get(&conn).is_some_and(|m| m.class == Class::Shim)
        };
        let rec = self
            .ctx
            .svc()
            .registry
            .get(&p.plugin)
            .ok_or_else(|| rpc_err(ErrorCode::Enoent, "the plugin is not installed"))?;
        if shim && rec.ctx.manifest.is_when_toggle(&p.key) {
            return Err(rpc_err(ErrorCode::Eperm, "change this in Bathysphere Home"));
        }
        self.ctx.set_plugin_setting(&rec.ctx.manifest, &p.key, &p.value).map(|_| ())
    }

    /// `link.open` (§8.2, §6.4).
    pub async fn link_open(self: &Arc<Self>, conn: ConnId, p: &LinkOpenParams) -> RpcResult<Opened> {
        {
            let st = self.lock();
            let slot = st.slots.get(&p.plugin).ok_or_else(not_open)?;
            let target = bound_target(slot, conn, p.surface, &p.id, p.inst).ok_or_else(not_open)?;
            let sh = shown(slot, &target).ok_or_else(not_open)?;
            let known = sh.views.get(&conn).is_some_and(|v| v.both().any(|d| d.links.contains(&p.href)));
            if !known {
                return Err(rpc_err(ErrorCode::Einval, "that link is not in a document delivered for this surface"));
            }
        }
        let run = self.ensure_running(&p.plugin, StartPolicy::Interactive).await?;
        if !run.plugin.has(Permission::UiOpenUrl) {
            return Err(rpc_err(ErrorCode::Eperm, "links open only for plugins with the ui.openUrl permission"));
        }
        // The press is the activation of the ui.openUrl flow it starts (§8.2) and is spent on
        // it: the broker does not record it for any other call.
        self.ctx.svc().broker.open_link(&run.plugin, conn, &p.href).await
    }

    /// `command.run` (§8.2).
    pub async fn run_command(self: &Arc<Self>, conn: ConnId, p: &CommandRunParams) -> RpcResult<()> {
        let pctx = self.runnable(&p.plugin)?;
        if !pctx.manifest.contributes.commands.iter().any(|c| c.id == p.id) {
            return Err(rpc_err(ErrorCode::Enoent, format!("`{}` has no command `{}`", p.plugin, p.id)));
        }
        let steam = self.ctx.svc().steam.clone();
        let ctx = match p.ctx {
            Some(c) => {
                if let Some(appid) = c.appid {
                    steam.app_ctx(appid).await?;
                }
                c
            }
            None => steam.focus_ctx(),
        };
        let run = self.ensure_running(&p.plugin, StartPolicy::Interactive).await?;
        self.lock().slot(&p.plugin).touch(conn);
        self.ctx.svc().broker.record_activation(&p.plugin, UserActivation::CommandOrMenu);
        let inv = Invoke::Command(CommandParams { id: p.id.clone(), ctx });
        let pause = self.pause_check(&p.plugin);
        run.invoke(&inv, self.config.timing.handler_timeout, Some(pause))
            .await
            .map(|_| ())
            .map_err(InvokeFail::into_rpc)
    }

    /// `menu.run` (§8.2).
    pub async fn run_menu(self: &Arc<Self>, conn: ConnId, p: &MenuRunParams) -> RpcResult<()> {
        let pctx = self.runnable(&p.plugin)?;
        if !pctx.manifest.contributes.library_context_menu.iter().any(|c| c.id == p.id) {
            return Err(rpc_err(ErrorCode::Enoent, format!("`{}` has no menu entry `{}`", p.plugin, p.id)));
        }
        let appid = p.ctx.appid.ok_or_else(|| rpc_err(ErrorCode::Einval, "`menu.run` needs `ctx.appid`"))?;
        let ctx = self.ctx.svc().steam.app_ctx(appid).await?;
        let run = self.ensure_running(&p.plugin, StartPolicy::Interactive).await?;
        self.lock().slot(&p.plugin).touch(conn);
        self.ctx.svc().broker.record_activation(&p.plugin, UserActivation::CommandOrMenu);
        let inv = Invoke::Menu(MenuParams { id: p.id.clone(), ctx });
        let pause = self.pause_check(&p.plugin);
        run.invoke(&inv, self.config.timing.handler_timeout, Some(pause))
            .await
            .map(|_| ())
            .map_err(InvokeFail::into_rpc)
    }

    // --- queries ---------------------------------------------------------------------------

    /// Is this instance (or modal) open on some connection?
    pub fn is_open(&self, s: &SurfaceRef) -> bool {
        let st = self.lock();
        let Some(slot) = st.slots.get(&s.plugin) else { return false };
        if s.surface.is_modal() {
            return slot.modal.as_ref().is_some_and(|m| m.id == s.id);
        }
        s.inst.and_then(|n| slot.instances.get(&n)).is_some_and(|i| {
            Some(i.kind) == s.surface.kind() && i.id == s.id && i.opening.is_none() && !i.shown.conns.is_empty()
        })
    }

    /// [`super::Supervisor::element_instances`].
    pub fn element_instances(&self, conn: ConnId) -> Vec<SurfaceCloseParams> {
        let st = self.lock();
        let insts = st.slots.iter().flat_map(|(plugin, s)| s.instances.values().map(move |i| (plugin, i)));
        insts
            .filter(|(_, i)| i.shown.elements.is_some() && i.shown.conns.contains_key(&conn))
            .map(|(plugin, i)| SurfaceCloseParams {
                plugin: plugin.clone(),
                surface: i.kind.into(),
                id: i.id.clone(),
                inst: Some(i.inst),
            })
            .collect()
    }

    /// Has the plugin any open surface?
    pub fn has_open_surface(&self, plugin: &PluginId) -> bool {
        self.lock().slots.get(plugin).is_some_and(Slot::shows_anything)
    }

    /// Has the plugin a surface open in Home or the overlay?
    pub fn has_home_or_overlay_surface(&self, plugin: &PluginId) -> bool {
        let st = self.lock();
        let Some(slot) = st.slots.get(plugin) else { return false };
        slot.modal.as_ref().is_some_and(|m| m.shown.conns.values().any(|c| c.home_or_overlay))
            || slot.instances.values().any(|i| i.shown.conns.values().any(|c| c.home_or_overlay))
    }

    /// The connection a host dialog of the plugin goes to (§5.3).
    pub fn dialog_target(&self, plugin: &PluginId, which: DialogTarget) -> Option<ConnId> {
        let st = self.lock();
        let slot = st.slots.get(plugin)?;
        let meta = |conn: ConnId| -> Option<ConnMeta> {
            slot.modal
                .as_ref()
                .and_then(|m| m.shown.conns.get(&conn).copied())
                .or_else(|| slot.instances.values().find_map(|i| i.shown.conns.get(&conn).copied()))
        };
        // §7.4: the store page's own scripts can hide or cover what is drawn there, so no dialog goes to it.
        let fits = |m: ConnMeta| !m.store_page && (which == DialogTarget::AnyRenderer || m.home_or_overlay);
        if let Some(m) = &slot.modal {
            if meta(m.conn).is_some_and(fits) {
                return Some(m.conn);
            }
        }
        for conn in &slot.recent {
            if meta(*conn).is_some_and(fits) {
                return Some(*conn);
            }
        }
        if which == DialogTarget::HomeOrOverlay {
            return slot
                .instances
                .values()
                .flat_map(|i| i.shown.conns.iter())
                .find(|(_, m)| m.home_or_overlay)
                .map(|(c, _)| *c);
        }
        None
    }

    /// [`super::Supervisor::route_targets`].
    pub fn route_targets(&self, plugin: &PluginId, id: &str) -> RpcResult<Vec<ConnId>> {
        use crate::types::Renderer::{Home, Overlay};
        // Where the plugin was last used, also with none of it open there (a menu entry), if that draws pages.
        let last = self.lock().slots.get(plugin).and_then(|s| s.recent.front().copied());
        let conn = last
            .filter(|c| self.conn_meta(*c).is_some_and(|m| m.class == Class::Shim || m.home_or_overlay))
            .or_else(|| self.dialog_target(plugin, DialogTarget::AnyRenderer))
            .ok_or_else(|| rpc_err(ErrorCode::Einval, "a page opens where the plugin is shown: none of it is open"))?;
        let clients = self.ctx.clients().list();
        let windows: Vec<ConnId> =
            clients.iter().filter(|c| matches!(c.renderer(), Some(Home | Overlay))).map(|c| c.conn).collect();
        let shim = self.conn_meta(conn).is_some_and(|m| m.class == Class::Shim);
        if windows.contains(&conn) || (shim && self.ctx.svc().steam.route_mounted(plugin, id)) {
            return Ok(vec![conn]);
        }
        match windows.is_empty() {
            true => Err(rpc_err(ErrorCode::Ebusy, "this page can't open here now: open Bathysphere Home to see it")),
            false => Ok(windows),
        }
    }

    /// [`super::Supervisor::route_pages`].
    pub fn route_pages(&self, plugin: &PluginId) -> Vec<(ConnId, String)> {
        let st = self.lock();
        let pages = st
            .slots
            .get(plugin)
            .into_iter()
            .flat_map(|s| s.instances.values())
            .filter(|i| i.kind == SurfaceKind::Route);
        pages.flat_map(|i| i.shown.conns.keys().map(|c| (*c, i.id.clone()))).collect()
    }

    /// [`super::Supervisor::set_route_params`].
    pub fn set_route_params(self: &Arc<Self>, plugin: &PluginId, id: &str, params: BTreeMap<String, String>) {
        let mut todo = None;
        {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            slot.route_params.insert(id.to_owned(), params.clone());
            for i in slot.instances.values_mut().filter(|i| i.kind == SurfaceKind::Route && i.id == id) {
                if let RenderCtx::Route(r) = &mut i.ctx {
                    if r.params != params && i.opening.is_none() {
                        r.params = params.clone();
                        todo = Some(i.inst);
                    }
                }
            }
        }
        if let Some(inst) = todo {
            let core = self.clone();
            let plugin = plugin.clone();
            tokio::spawn(async move { core.rerender(&plugin, Target::Inst(inst), false).await });
        }
    }

    /// `ui.refresh`.
    pub fn refresh(self: &Arc<Self>, s: &SurfaceRef) -> RpcResult<()> {
        if !self.is_open(s) || s.surface.is_modal() {
            return Err(rpc_err(ErrorCode::Einval, "that surface instance is not open"));
        }
        let Some(inst) = s.inst else { return Err(rpc_err(ErrorCode::Einval, "missing `inst`")) };
        let core = self.clone();
        let plugin = s.plugin.clone();
        tokio::spawn(async move { core.rerender(&plugin, Target::Inst(inst), false).await });
        Ok(())
    }

    /// `ui.modal.open`.
    pub async fn open_modal(self: &Arc<Self>, parent: &SurfaceRef, tree: Value) -> RpcResult<String> {
        let plugin = parent.plugin.clone();
        let not_parent = || rpc_err(ErrorCode::Einval, "the parent surface instance is not open");
        let fresh = self.runnable(&plugin).is_ok_and(|p| self.fresh(&p));
        // §5.3: a host dialog of the plugin stays on top until it is answered; no modal opens over it.
        if self.ctx.svc().dialogs.has_open(&plugin) {
            return Err(rpc_err(ErrorCode::Ebusy, "a host dialog of the plugin is open"));
        }
        let (id, conn, meta, kind, parent_id, inst, pending, elements) = {
            let mut st = self.lock();
            let slot = st.slots.get_mut(&plugin).ok_or_else(not_parent)?;
            let run = slot.ready_run().ok_or_else(not_parent)?;
            let inst = parent.inst.filter(|_| !parent.surface.is_modal()).ok_or_else(not_parent)?;
            let i = slot.instances.get(&inst).ok_or_else(not_parent)?;
            if Some(i.kind) != parent.surface.kind()
                || i.id != parent.id
                || i.opening.is_some()
                || i.shown.conns.is_empty()
            {
                return Err(not_parent());
            }
            // §7.4: an element-look store-page section is display only.
            if i.shown.elements == Some(Doc::Store) {
                return Err(rpc_err(ErrorCode::Einval, "a store-page section with the element look opens no modal"));
            }
            if slot.modal.is_some() {
                return Err(rpc_err(ErrorCode::Ebusy, "the plugin already has a modal open"));
            }
            if self.ctx.svc().broker.dismissed(&plugin) {
                return Err(rpc_err(
                    ErrorCode::Eperm,
                    "the user closed its modal or dialog: it opens again after a press",
                ));
            }
            let conn = slot
                .recent
                .iter()
                .find(|c| i.shown.conns.contains_key(c))
                .copied()
                .or_else(|| i.shown.conns.keys().next_back().copied())
                .ok_or_else(not_parent)?;
            let meta = i.shown.conns[&conn];
            let (kind, parent_id) = (i.kind, i.id.clone());
            slot.modal_seq += 1;
            let id = format!("m:{}", slot.modal_seq);
            let mut shown = Shown::with(conn, meta);
            // §6.8 rules 1 and 3: the modal of an element-tree instance takes its format, in Steam's main window.
            shown.elements = i.shown.elements.map(|_| Doc::Main);
            self.watch_settings(&run.plugin, &Target::Modal(id.clone()), &mut shown);
            slot.modal = Some(Modal {
                id: id.clone(),
                run: run.id,
                parent: inst,
                parent_kind: kind,
                parent_id: parent_id.clone(),
                conn,
                shown,
            });
            let elements = slot.modal.as_ref().is_some_and(|m| m.shown.elements.is_some());
            let pending = Pending::plugin(self.next_tree_seq(), tree, run.plugin.clone(), run.locale.bcp47.clone());
            (id, conn, meta, kind, parent_id, inst, Arc::new(pending.activated(fresh)), elements)
        };
        let d = self.first_tree(&plugin, &Target::Modal(id.clone()), conn, pending).await?;
        let push = ModalOpenPush {
            plugin: plugin.clone(),
            plugin_name: self.plugin_name(&plugin),
            modal_id: id.clone(),
            surface: kind,
            id: parent_id,
            inst,
            tree: d.tree_for(meta.elements()).clone(),
            rev: elements.then_some(d.rev),
        };
        // §7.1: over the plugin's share of shim-l3's queue (Steam busy), no modal opens.
        if self.ctx.clients().offer(conn, &Push::new(push_names::MODAL_OPEN, &push)) == Offer::Refused {
            let mut st = self.lock();
            let slot = st.slot(&plugin);
            if slot.modal.as_ref().is_some_and(|m| m.id == id) {
                slot.modal = None;
            }
            return Err(rpc_err(ErrorCode::Ebusy, "Steam is busy: try again"));
        }
        Ok(id)
    }

    /// `ui.modal.close`.
    pub async fn close_modal(self: &Arc<Self>, plugin: &PluginId, modal_id: &str) -> RpcResult<()> {
        let (closed, pushes) = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            if !issued(modal_id, slot.modal_seq) {
                return Err(rpc_err(ErrorCode::Einval, "no such modal"));
            }
            match slot.modal.take() {
                Some(m) if m.id == modal_id => {
                    let push = self.modal_closed(plugin, &m);
                    (vec![(Surface::Modal, m.id, None)], vec![push])
                }
                other => {
                    slot.modal = other;
                    (Vec::new(), Vec::new())
                }
            }
        };
        let nothing_left = !self.has_open_surface(plugin);
        self.after_close(plugin, closed, pushes, nothing_left);
        Ok(())
    }

    /// Is `reference` in a tree of the plugin currently delivered to some renderer (§6.4)?
    pub fn delivered_media(&self, plugin: &PluginId, reference: &str) -> bool {
        let st = self.lock();
        let Some(slot) = st.slots.get(plugin) else { return false };
        let in_shown =
            |s: &Shown| s.views.values().filter_map(|v| v.newest.as_ref()).any(|d| d.media.contains(reference));
        // §6.4: a `data-sha256:` reference also while it is in the plugin's checked CSS (§6.9).
        let in_css = reference
            .strip_prefix("data-sha256:")
            .is_some_and(|h| slot.styles.iter().any(|s| s.data_urls.contains_key(h)));
        in_css
            || slot.modal.as_ref().is_some_and(|m| in_shown(&m.shown))
            || slot.instances.values().any(|i| in_shown(&i.shown))
    }

    /// The data URL behind a delivered `data-sha256:<hex>` reference.
    pub fn delivered_data_url(&self, plugin: &PluginId, sha256_hex: &str) -> Option<String> {
        let st = self.lock();
        let slot = st.slots.get(plugin)?;
        let find = |s: &Shown| {
            s.views
                .values()
                .filter_map(|v| v.newest.as_ref())
                .find_map(|d| d.data_urls.get(sha256_hex).map(|u| u.to_string()))
        };
        slot.modal
            .as_ref()
            .and_then(|m| find(&m.shown))
            .or_else(|| slot.instances.values().find_map(|i| find(&i.shown)))
            .or_else(|| slot.styles.iter().find_map(|s| s.data_urls.get(sha256_hex).map(|u| u.to_string())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::ClientSink;
    use crate::supervisor::SupervisorConfig;
    use crate::types::{ClientClass, ClientKind, Endpoint, PluginCtx};
    use serde_json::json;

    const MANIFEST: &str = r#"{"manifestVersion":1,"id":"io.example.surfaces.t","name":"Surfaces","version":"1.0.0",
        "description":"d","api":"^1.1","permissions":["network"],"network":[{"host":"api.example.com","when":"sync"}],
        "contributes":{"panels":[{"id":"main","title":"Main"}]},
        "settings":[{"key":"sync","type":"toggle","label":"Sync","default":false},
                    {"key":"size","type":"slider","label":"Size","min":10,"max":24,"step":1,"default":14}]}"#;

    /// A connection that records its pushes.
    #[derive(Debug, Default)]
    struct Rec(std::sync::Mutex<Vec<Push>>);

    impl ClientSink for Rec {
        fn send(&self, push: &Push) -> bool {
            self.0.lock().unwrap().push(push.clone());
            true
        }
    }

    impl Rec {
        fn trees(&self, inst: u64) -> Vec<Value> {
            let got = self.0.lock().unwrap();
            got.iter()
                .filter(|p| p.ev == push_names::SURFACE_TREE && p.p["inst"] == json!(inst))
                .map(|p| p.p["tree"].clone())
                .collect()
        }
    }

    fn connect(ctx: &crate::HostCtx) -> (ConnId, Arc<Rec>) {
        let rec = Arc::new(Rec::default());
        let conn = ctx.clients().register(
            Endpoint::Unix { uid: ctx.uid(), pid: None },
            Some(ClientClass::Trusted),
            rec.clone(),
        );
        ctx.clients().set_hello(conn, ClientKind::Home, ClientClass::Trusted, None);
        (conn, rec)
    }

    /// An open panel instance showing `tree`, as `open_surface` leaves it after the first render.
    async fn open(core: &Arc<Core>, pctx: &Arc<PluginCtx>, conn: ConnId, inst: u64, tree: Value) -> Arc<Delivered> {
        let meta = ConnMeta { class: Class::Normal, home_or_overlay: true, store_page: false };
        let pending = Arc::new(Pending::plugin(core.next_tree_seq(), tree, pctx.clone(), "en".into()));
        {
            let mut st = core.lock();
            let mut shown = Shown::with(conn, meta);
            core.watch_settings(pctx, &Target::Inst(inst), &mut shown);
            st.slot(&pctx.id).instances.insert(
                inst,
                Instance {
                    inst,
                    kind: SurfaceKind::Panel,
                    id: "main".into(),
                    appid: None,
                    ctx: RenderCtx::Focus(FocusCtx::default()),
                    shown,
                    opening: None,
                    pushed: 0,
                },
            );
        }
        let (d, _) = core.materialize(&pctx.id, &Target::Inst(inst), &pending).await;
        let mut st = core.lock();
        let i = st.slot(&pctx.id).instances.get_mut(&inst).unwrap();
        i.shown.views.entry(conn).or_default().push(d.clone());
        i.shown.latest = Some(pending);
        d
    }

    thread_local! {
        static DURING_CONVERSION: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    }

    /// Called by `materialize` after it read the settings and before it converts the tree.
    pub(super) fn during_conversion() {
        if let Some(f) = DURING_CONVERSION.with(|h| h.borrow_mut().take()) {
            f();
        }
    }

    /// Run `f` in the next conversion on this thread, after the settings were read.
    fn on_next_conversion(f: impl FnOnce() + 'static) {
        DURING_CONVERSION.with(|h| *h.borrow_mut() = Some(Box::new(f)));
    }

    /// Home changes `size` to `value` and the target's settings watcher sees it, both while a
    /// tree is being converted (after it read the settings).
    fn change_size_during_conversion(ctx: &crate::HostCtx, core: &Arc<Core>, pctx: &Arc<PluginCtx>, target: Target) {
        let (ctx, core, pctx) = (ctx.clone(), core.clone(), pctx.clone());
        on_next_conversion(move || {
            ctx.set_plugin_setting(&pctx.manifest, "size", &json!(20)).unwrap();
            core.setting_changed(&pctx.id, &target, Some("size"));
        });
    }

    /// Stop instance `inst`'s own settings watcher, so that only the calls a test makes act.
    fn unwatch(core: &Arc<Core>, pctx: &PluginCtx, inst: u64) {
        core.lock().slot(&pctx.id).instances.get_mut(&inst).unwrap().shown.settings_watch = None;
    }

    async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let t0 = Instant::now();
        while !f() {
            assert!(t0.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn a_setting_change_delivers_again_the_trees_that_show_it() {
        let d = tempfile::tempdir().unwrap();
        let ctx = crate::testing::ctx(d.path());
        let core = Core::new(ctx.clone(), SupervisorConfig::fake(ctx.paths()));
        let pctx = crate::testing::plugin_ctx(MANIFEST, &[Permission::Network]);
        let (conn, rec) = connect(&ctx);
        let first = open(
            &core,
            &pctx,
            conn,
            1,
            json!({"type": "panel", "children": [{"type": "setting", "key": "size"}, {"type": "setting", "key": "sync"}]}),
        ).await;
        assert_eq!(first.tree["children"][0]["value"], json!(14), "the default before any change");
        assert_eq!(first.tree["children"][1]["homeOnly"], json!(true));
        open(&core, &pctx, conn, 2, json!({"type": "panel", "children": [{"type": "text", "text": "no settings"}]}))
            .await;
        open(&core, &pctx, conn, 3, json!({"type": "panel", "children": [{"type": "setting", "key": "sync"}]})).await;

        // Home changes a setting (plugin.settings.set and ui.setting both end here).
        ctx.set_plugin_setting(&pctx.manifest, "size", &json!(20)).unwrap();
        wait_for("the re-delivered tree", || !rec.trees(1).is_empty()).await;
        let t = rec.trees(1).pop().unwrap();
        assert_eq!(
            t["children"][0],
            json!({"type": "setting", "key": "size", "label": "Size", "control": "slider", "value": 20, "min": 10, "max": 24, "step": 1})
        );
        {
            let st = core.lock();
            let v = &st.slots[&pctx.id].instances[&1].shown.views[&conn];
            assert_eq!(v.newest.as_ref().unwrap().tree, t, "the connection's newest tree is the one pushed");
            assert_eq!(v.previous.as_ref().unwrap().tree, first.tree, "the one before stays valid for its handlers");
        }
        // Then the toggle shown in two instances.
        ctx.set_plugin_setting(&pctx.manifest, "sync", &json!(true)).unwrap();
        wait_for("both trees with sync", || {
            rec.trees(1).last().is_some_and(|t| t["children"][1]["value"] == json!(true))
                && rec.trees(3).last().is_some_and(|t| t["children"][0]["value"] == json!(true))
        })
        .await;
        assert_eq!(rec.trees(3).len(), 1, "instance 3 does not show `size`: only the `sync` change reached it");
        assert!(rec.trees(2).is_empty(), "a tree without setting nodes is not delivered again");

        // A closed instance no longer watches.
        let watching =
            |n: u64| core.lock().slots[&pctx.id].instances.get(&n).is_some_and(|i| i.shown.settings_watch.is_some());
        assert!(watching(1) && watching(2) && watching(3));
        let pushes_before = rec.0.lock().unwrap().len();
        core.lock().slot(&pctx.id).instances.remove(&3);
        ctx.set_plugin_setting(&pctx.manifest, "sync", &json!(false)).unwrap();
        wait_for("instance 1 with sync off", || {
            rec.trees(1).last().is_some_and(|t| t["children"][1]["value"] == json!(false))
        })
        .await;
        assert_eq!(rec.trees(3).len(), 1);
        assert_eq!(rec.0.lock().unwrap().len(), pushes_before + 1);
    }

    #[tokio::test]
    async fn a_setting_changed_while_a_pushed_tree_is_converted_is_delivered_again() {
        let d = tempfile::tempdir().unwrap();
        let ctx = crate::testing::ctx(d.path());
        let core = Core::new(ctx.clone(), SupervisorConfig::fake(ctx.paths()));
        let pctx = crate::testing::plugin_ctx(MANIFEST, &[Permission::Network]);
        let (conn, rec) = connect(&ctx);
        let tree = |n: u32| json!({"type": "panel", "children": [{"type": "setting", "key": "size"}, {"type": "text", "text": format!("tick {n}")}]});
        open(&core, &pctx, conn, 1, tree(0)).await;
        unwatch(&core, &pctx, 1);

        // The plugin pushes a tree; `size` changes while it is converted.
        change_size_during_conversion(&ctx, &core, &pctx, Target::Inst(1));
        let pending = Arc::new(Pending::plugin(core.next_tree_seq(), tree(1), pctx.clone(), "en".into()));
        {
            let mut st = core.lock();
            core.publish(st.slot(&pctx.id), &pctx.id, Target::Inst(1), pending, &mut Vec::new());
        }
        wait_for("the tree with the new value", || {
            rec.trees(1).last().is_some_and(|t| t["children"][0]["value"] == json!(20))
        })
        .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let values: Vec<Value> = rec.trees(1).iter().map(|t| t["children"][0]["value"].clone()).collect();
        assert_eq!(values, [json!(14), json!(20)], "the tree read before the change, then once more");
        assert_eq!(rec.trees(1)[1]["children"][1]["text"], json!("tick 1"), "the same plugin tree, converted again");
        assert!(core.lock().slots[&pctx.id].instances[&1].shown.settings_missed.is_empty());
    }

    #[tokio::test]
    async fn a_setting_changed_while_the_first_tree_is_converted_is_in_the_reply() {
        let d = tempfile::tempdir().unwrap();
        let ctx = crate::testing::ctx(d.path());
        let core = Core::new(ctx.clone(), SupervisorConfig::fake(ctx.paths()));
        let pctx = crate::testing::plugin_ctx(MANIFEST, &[Permission::Network]);
        let (conn, rec) = connect(&ctx);
        let opening = |core: &Arc<Core>, inst: u64| {
            let (tx, rx) = watch::channel(None);
            let shown = Shown::with(conn, ConnMeta { class: Class::Normal, home_or_overlay: true, store_page: false });
            core.lock().slot(&pctx.id).instances.insert(
                inst,
                Instance {
                    inst,
                    kind: SurfaceKind::Panel,
                    id: "main".into(),
                    appid: None,
                    ctx: RenderCtx::Focus(FocusCtx::default()),
                    shown,
                    opening: Some(tx),
                    pushed: 0,
                },
            );
            rx
        };
        let tree = json!({"type": "panel", "children": [{"type": "setting", "key": "size"}]});

        // While `render`'s reply is converted, `size` changes: the reply shows the new value.
        let rx = opening(&core, 1);
        change_size_during_conversion(&ctx, &core, &pctx, Target::Inst(1));
        let pending = Arc::new(Pending::plugin(core.next_tree_seq(), tree.clone(), pctx.clone(), "en".into()));
        let first = core.first_tree(&pctx.id, &Target::Inst(1), conn, pending).await.unwrap();
        assert_eq!(first.tree["children"][0]["value"], json!(20));
        assert!(matches!(*rx.borrow(), Some(Ok(()))), "the instance is open");
        {
            let st = core.lock();
            let i = &st.slots[&pctx.id].instances[&1];
            assert!(i.opening.is_none());
            assert_eq!(i.shown.views[&conn].newest.as_ref().unwrap().tree, first.tree);
            assert!(i.shown.settings_missed.is_empty());
        }

        // A change seen while the plugin renders (before the reply is converted) is read by the
        // conversion: nothing is converted or delivered again.
        let _rx = opening(&core, 2);
        ctx.set_plugin_setting(&pctx.manifest, "size", &json!(22)).unwrap();
        core.setting_changed(&pctx.id, &Target::Inst(2), Some("size"));
        let pending = Arc::new(Pending::plugin(core.next_tree_seq(), tree, pctx.clone(), "en".into()));
        let seq = pending.seq;
        let second = core.first_tree(&pctx.id, &Target::Inst(2), conn, pending).await.unwrap();
        assert_eq!(second.tree["children"][0]["value"], json!(22));
        assert_eq!(core.lock().slots[&pctx.id].instances[&2].shown.latest.as_ref().unwrap().seq, seq);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(rec.trees(1).is_empty() && rec.trees(2).is_empty(), "no re-delivery");
    }

    #[test]
    fn missed_setting_changes_are_bounded() {
        let mut sh = Shown::default();
        for _ in 0..MAX_MISSED_SETTINGS + 4 {
            sh.note_setting_change(Some("size"));
        }
        assert!(sh.settings_missed.len() <= MAX_MISSED_SETTINGS);
        assert_eq!(sh.settings_missed[0], (MAX_MISSED_SETTINGS as u64 + 1, None), "collapsed into possibly any");
        let pctx = crate::testing::plugin_ctx(MANIFEST, &[Permission::Network]);
        let p = Pending::plugin(1, json!({}), pctx, "en".into());
        p.read_gen.store(MAX_MISSED_SETTINGS as u64, Ordering::Release);
        let mut d = Delivered::host(Value::Null);
        assert!(!sh.misses(&p, &d), "a tree without settings misses nothing");
        d.settings.insert("sync".into());
        assert!(sh.misses(&p, &d), "`sync` may have changed in the collapsed ones");
        p.read_gen.store(MAX_MISSED_SETTINGS as u64 + 1, Ordering::Release);
        assert!(!sh.misses(&p, &d), "only `size` changed after that");
        p.read_gen.store(sh.settings_gen, Ordering::Release);
        assert!(!sh.misses(&p, &d), "read after the last change");
    }

    #[tokio::test]
    async fn plugins_without_settings_are_not_watched() {
        let d = tempfile::tempdir().unwrap();
        let ctx = crate::testing::ctx(d.path());
        let core = Core::new(ctx.clone(), SupervisorConfig::fake(ctx.paths()));
        let m = r#"{"manifestVersion":1,"id":"io.example.surfaces.n","name":"N","version":"1.0.0","description":"d","api":"^1.1",
            "contributes":{"panels":[{"id":"main","title":"Main"}]}}"#;
        let pctx = crate::testing::plugin_ctx(m, &[]);
        let (conn, _) = connect(&ctx);
        open(&core, &pctx, conn, 1, json!({"type": "panel"})).await;
        assert!(core.lock().slots[&pctx.id].instances[&1].shown.settings_watch.is_none());
    }

    #[tokio::test]
    async fn a_connection_shows_at_most_64_instances() {
        let d = tempfile::tempdir().unwrap();
        let ctx = crate::testing::ctx(d.path());
        let core = Core::new(ctx.clone(), SupervisorConfig::fake(ctx.paths()));
        let pctx = crate::testing::plugin_ctx(MANIFEST, &[Permission::Network]);
        let (conn, _) = connect(&ctx);
        let (other, _) = connect(&ctx);
        let key = |appid: u32| SurfaceKey {
            plugin: pctx.id.clone(),
            surface: SurfaceKind::GamePageSection,
            id: "s".into(),
            appid: Some(AppId(appid)),
            elements: false,
        };
        for n in 1..=MAX_INSTANCES_PER_CONN as u64 {
            assert!(Core::room_for_instance(&core.lock(), conn, &key(n as u32)).is_ok(), "{n}");
            open(&core, &pctx, conn, n, json!({"type": "panel"})).await;
            core.lock().slot(&pctx.id).by_key.insert(key(n as u32), n);
        }
        let e = Core::room_for_instance(&core.lock(), conn, &key(999)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Ebusy);
        // Reopening one it shows is fine, and other connections are not affected.
        assert!(Core::room_for_instance(&core.lock(), conn, &key(7)).is_ok());
        assert!(Core::room_for_instance(&core.lock(), other, &key(999)).is_ok());
        // Closing one makes room.
        core.lock().slot(&pctx.id).instances.get_mut(&7).unwrap().shown.conns.remove(&conn);
        assert!(Core::room_for_instance(&core.lock(), conn, &key(999)).is_ok());
    }

    fn info(t: NodeType, prop: &'static str) -> HandlerInfo {
        HandlerInfo { node_type: Some(t), prop, section_key: None }
    }

    #[test]
    fn values_per_handler() {
        use serde_json::json;
        assert!(value_fits(&info(NodeType::Button, "onClick"), None));
        assert!(!value_fits(&info(NodeType::Button, "onClick"), Some(&json!(1))));
        assert!(value_fits(&info(NodeType::Toggle, "onChange"), Some(&json!(true))));
        assert!(!value_fits(&info(NodeType::Toggle, "onChange"), Some(&json!("x"))));
        assert!(value_fits(&info(NodeType::Slider, "onChange"), Some(&json!(0.5))));
        assert!(value_fits(&info(NodeType::Select, "onChange"), Some(&json!("a"))));
        assert!(value_fits(&info(NodeType::TextField, "onSubmit"), Some(&json!("t"))));
        assert!(value_fits(&info(NodeType::MediaGallery, "onIndexChange"), Some(&json!(3))));
        assert!(!value_fits(&info(NodeType::MediaGallery, "onIndexChange"), Some(&json!(-1))));
        assert!(value_fits(&info(NodeType::Section, "onToggle"), Some(&json!(false))));
        assert!(value_fits(&info(NodeType::ListItem, "actions"), None));
    }

    /// §6.8 rule 6: an element tree's event takes any JSON value of at most 1 KiB, and only a press is a user
    /// activation: one the tree it was drawn from (`rev`) holds as a press, with a press's `type` when its value has
    /// one. Without that tree (none named, or no longer held), the event still goes to the plugin, as no press.
    #[test]
    fn element_events_and_presses() {
        use serde_json::json;
        let el = |prop| HandlerInfo { node_type: None, prop, section_key: None };
        assert!(value_fits(&el("event"), None));
        assert!(value_fits(&el("press"), Some(&json!({"type": "click", "button": 0}))));
        let text = |n| Value::String("x".repeat(n));
        assert!(value_fits(&el("event"), Some(&text(MAX_EVENT_VALUE_BYTES - 2))), "1 KiB with its quotes");
        assert!(!value_fits(&el("event"), Some(&text(MAX_EVENT_VALUE_BYTES - 1))));
        for kind in ["click", "contextmenu", "submit"] {
            assert!(activates(&el("press"), Some(&json!({ "type": kind }))), "{kind}");
        }
        assert!(activates(&el("press"), Some(&json!({"detail": {"button": 1}}))), "a component's press");
        assert!(!activates(&el("press"), Some(&json!({"type": "timeupdate", "currentTime": 1.5}))));
        assert!(!activates(&el("press"), Some(&json!({"type": "dblclick"}))));
        assert!(!activates(&el("event"), Some(&json!({"type": "click"}))));
        assert!(activates(&info(NodeType::Button, "onClick"), None));
        assert!(activates(&info(NodeType::TextField, "onSubmit"), Some(&json!("t"))));
        let tree = |rev, prop| {
            let mut d = Delivered::host(Value::Null);
            d.handlers.insert(5, el(prop));
            d.rev = rev;
            Arc::new(d)
        };
        let (mut sh, conn) = (Shown::default(), ConnId(1));
        sh.elements = Some(Doc::QuickAccess);
        let press = |sh: &Shown, rev| sh.handler(conn, 5, rev).map(|(i, ok)| ok && i.prop == "press");
        for (rev, prop) in [(1, "event"), (2, "press"), (3, "press")] {
            sh.show(conn, rev, &tree(rev, prop));
        }
        assert_eq!(press(&sh, Some(3)), Some(true));
        assert_eq!(press(&sh, Some(2)), Some(true));
        assert_eq!(press(&sh, Some(1)), Some(false), "a tree no longer held, though both held say press");
        assert_eq!(press(&sh, None), Some(false), "no tree named");
        assert_eq!(press(&sh, Some(9)), Some(false));
        sh.show(conn, 4, &tree(4, "event"));
        assert_eq!(press(&sh, Some(4)), Some(false), "the tree it was drawn from holds an event");
        assert_eq!(sh.handler(conn, 6, Some(4)), None, "a handler no tree holds");
        // A node tree under the element look (a fork built with an older Decky stand-in): its
        // button presses as on a §6 target, no tree named; a handler an element tree also holds still needs one.
        let mut nodes = Delivered::host(Value::Null);
        nodes.handlers.extend([(7, info(NodeType::Button, "onClick")), (5, info(NodeType::Button, "onClick"))]);
        nodes.rev = 5;
        sh.show(conn, 5, &Arc::new(nodes));
        let node_press = |h, rev| sh.handler(conn, h, rev).map(|(i, ok)| ok && activates(&i, None));
        assert_eq!(node_press(7, None), Some(true));
        assert_eq!(node_press(5, None), Some(false), "tree 4 holds it as an element event");
        // An element tree's event names its tree: one no longer held is no press, whatever §6 trees hold the id (a
        // plugin pushing §6 trees to an element modal that is still drawn).
        assert_eq!(node_press(7, Some(3)), Some(false));
        // A §6 target keeps its rule: the newest tree that holds the handler, named or not.
        sh.elements = None;
        sh.show(conn, 6, &tree(6, "press"));
        assert_eq!(press(&sh, None), Some(true));
    }

    #[tokio::test]
    async fn no_dialog_goes_to_a_store_page() {
        let d = tempfile::tempdir().unwrap();
        let ctx = crate::testing::ctx(d.path());
        let core = Core::new(ctx.clone(), SupervisorConfig::fake(ctx.paths()));
        let pctx = crate::testing::plugin_ctx(MANIFEST, &[Permission::Network]);
        let (web, _) = connect(&ctx);
        let store =
            ctx.clients().register(crate::types::Endpoint::StorePage { injection: 1 }, None, Arc::new(Rec::default()));
        let show = |conn: ConnId, inst: u64| {
            let meta = core.conn_meta(conn).unwrap();
            let shown = Shown::with(conn, meta);
            let mut st = core.lock();
            let slot = st.slot(&pctx.id);
            slot.instances.insert(
                inst,
                Instance {
                    inst,
                    kind: SurfaceKind::Panel,
                    id: "main".into(),
                    appid: None,
                    ctx: RenderCtx::Focus(FocusCtx::default()),
                    shown,
                    opening: None,
                    pushed: 0,
                },
            );
            slot.touch(conn);
        };
        show(store, 1);
        assert!(core.conn_meta(store).unwrap().store_page);
        assert_eq!(core.dialog_target(&pctx.id, DialogTarget::AnyRenderer), None, "only a store page shows the plugin");
        show(web, 2);
        show(store, 3);
        assert_eq!(core.dialog_target(&pctx.id, DialogTarget::AnyRenderer), Some(web), "the store page was used last");
    }
}
