// SPDX-License-Identifier: GPL-2.0-or-later
//! Element trees and plugin CSS in Steam (§6.8, §6.9): what hostd adds to bathys-proto's checks.
//!
//! - An instance shim-l3 opens for a plugin with the element look while its `elements` point is healthy gets
//!   `format: "elements"` and is drawn in one of Steam's documents ([`Doc`]); its modal takes its format. Such a
//!   target's element trees come here; its §6 trees take the §6 path. When the point stops being healthy, these
//!   instances close.
//! - [`TreeHost`] gives the checks host media (a `data:` image becomes its `data-sha256:` reference, which
//!   `media.get` serves; `asset:` paths and remote URLs stay as they are, and are served only while delivered, §6.4)
//!   and rich text (an element's `html` sanitised to a `doc`, as `richText`'s is).
//! - A plugin's checks (trees and `ui.styles`) run one at a time on the blocking pool, within a quarter of a core
//!   on average after a second's burst ([`Budget`]); a tree that waited is skipped once a newer one replaced it.
//! - A checked tree is counted with the plugin's trees shown in its document (`count_document`) and its CSS with
//!   the plugin's other CSS (§6.9 rule 4); a refusal draws its error card. The check holds the plugin's turn until
//!   the tree is delivered or dropped, and only a delivered tree joins the count (`Shown::checked`), so the trees
//!   counted together are the trees shown together. A `video` is delivered `muted` unless a user activation was
//!   fresh when its tree came, or the target delivers it with sound already (the same `key` and source).
//! - What the checks drop goes to the plugin's log, the first of each kind per sandbox run.
//! - `ui.styles` sets the plugin's document stylesheets for its sandbox run, `ui.ref` resolves the node an action is
//!   for, and shim-l3's `ui.layout` reaches the plugin as `layout`, at most 30 a second per target, merged.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, OwnedMutexGuard};
use tokio::time::{Duration, Instant};

use bathys_proto::manifest::{Look, MediaGroups};
use bathys_proto::rpc::broker::RefParams;
use bathys_proto::rpc::{Invoke, LayoutParams, LogLevel, MAX_LAYOUT_BOXES};
use bathys_proto::ui::css::{check_css, Dropped, MAX_PLUGIN_CSS_BYTES, MAX_PLUGIN_CSS_RULES};
use bathys_proto::ui::elements::{check_elements, count_document, Elements, Host};
use bathys_proto::ui::{UiError, UiErrorKind, MAX_DELIVERED_TREE_BYTES};

use super::deliver::{error_delivered, Delivered, HandlerInfo};
use super::lifecycle::{Core, Slot};
use super::richtext::{Format, MediaRules};
use super::surfaces::{bound_target, not_open, shown, shown_mut, Pending, Target, TaskGuard};
use crate::types::{rpc_err, ConnId, ErrorCode, PluginCtx, PluginId, RpcResult, RunId, SurfaceKind};

/// A user activation counts for video sound and `ui.ref` this long (§6.8 rules 4 and 10, §5.3).
pub const ACTIVATION_MS: u64 = 2000;
/// Does the frame backstop turn a plugin's element look off (§6.8 rule 15)? Not until it is tuned on a
/// device: until then a slow frame is only logged.
pub const BACKSTOP_TURNS_OFF: bool = false;
/// A plugin's checks may use one core over this many times the time that passes, on average.
const SHARE: u32 = 4;
/// How much check time a plugin may use at once before [`SHARE`] applies.
const BURST: Duration = Duration::from_secs(1);
/// At most this many `layout` invokes a second per target (§5.2).
const LAYOUTS_PER_SECOND: u32 = 30;

/// Which of Steam's documents an element tree is counted in (§6.8 rule 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doc {
    /// Steam's main window: game-page sections, route pages and every modal or menu.
    Main,
    /// The Quick Access menu's: its tab.
    QuickAccess,
    /// Either: a Quick Access tab's tree with a slot, which Steam may draw in its main window (a dropdown's menu).
    Both,
    /// A game's store page: its sections (§7.4), drawn display only.
    Store,
}

impl Doc {
    /// The document an instance of `kind` is drawn in.
    pub fn of(kind: SurfaceKind) -> Doc {
        match kind {
            SurfaceKind::QuickAccessTab => Doc::QuickAccess,
            SurfaceKind::StorePageSection => Doc::Store,
            _ => Doc::Main,
        }
    }

    /// The documents a tree counted in `self` is counted with.
    fn counts(self) -> &'static [Doc] {
        match self {
            Doc::Both => &[Doc::Main, Doc::QuickAccess],
            Doc::Main => &[Doc::Main],
            Doc::QuickAccess => &[Doc::QuickAccess],
            Doc::Store => &[Doc::Store],
        }
    }
}

/// A plugin's check time not yet paid back: each check adds its time, which drains at a [`SHARE`]th of the time
/// passing; a check waits while more than [`BURST`] is owed.
#[derive(Debug, Default)]
pub struct Budget {
    owed: Duration,
    at: Option<Instant>,
}

/// A plugin's turn to check, held until the checked tree is delivered or dropped.
pub type Checking = OwnedMutexGuard<Budget>;

impl Budget {
    fn settle(&mut self) -> Duration {
        let now = Instant::now();
        if let Some(at) = self.at {
            self.owed = self.owed.saturating_sub(now.saturating_duration_since(at) / SHARE);
        }
        self.at = Some(now);
        self.owed.saturating_sub(BURST) * SHARE
    }

    /// Wait until the plugin may check again.
    async fn admit(&mut self) {
        let wait = self.settle();
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
            self.settle();
        }
    }

    /// Run `f` on the blocking pool and charge its time (after [`Budget::admit`]); `None` if it panicked.
    async fn run<T: Send + 'static>(&mut self, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let t0 = Instant::now();
        let r = tokio::task::spawn_blocking(f).await.ok();
        self.owed += t0.elapsed();
        r
    }
}

/// One checked `ui.styles` sheet.
#[derive(Debug)]
pub struct StyleSheet {
    hash: [u8; 32],
    /// The checked text.
    pub text: String,
    rules: usize,
    /// `data-sha256` hex → the data URL it replaced.
    pub data_urls: HashMap<String, Arc<str>>,
}

/// What the checks need of hostd: host media and rich text, recorded in a [`Delivered`].
pub struct TreeHost<'a> {
    rules: MediaRules<'a>,
    d: Delivered,
}

impl Host for TreeHost<'_> {
    fn media(&mut self, url: &str) -> Option<String> {
        Some(self.d.media_ref(url))
    }

    fn doc(&mut self, html: &str) -> Result<Value, String> {
        self.d.doc(html, Format::Html, &self.rules)
    }
}

impl<'a> TreeHost<'a> {
    fn new(plugin: &'a PluginCtx, groups: &'a MediaGroups) -> TreeHost<'a> {
        TreeHost { rules: MediaRules { media: &plugin.manifest.media, groups }, d: Delivered::host(Value::Null) }
    }
}

/// The nodes of an element tree, in document order.
fn nodes(tree: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    let mut stack = vec![tree];
    while let Some(n) = stack.pop() {
        out.push(n);
        stack.extend(n.get("children").and_then(Value::as_array).into_iter().flatten().rev());
    }
    out
}

/// A `video` the plugin left `muted` out of.
fn sounds(node: &Value) -> bool {
    node["tag"] == "video" && !matches!(node["props"]["muted"], Value::Bool(true) | Value::String(_))
}

/// A video's sound allowance: its `key` and its sources (`src`, and its `source` children's).
fn sound(node: &Value) -> (String, String) {
    let kids = node["children"].as_array().into_iter().flatten();
    let srcs: Vec<&str> = std::iter::once(node).chain(kids).filter_map(|n| n["props"]["src"].as_str()).collect();
    (node["key"].as_str().unwrap_or_default().to_owned(), srcs.join(" "))
}

/// The videos `tree` delivers with sound.
fn unmuted(tree: &Value) -> HashSet<(String, String)> {
    nodes(tree).into_iter().filter(|n| sounds(n)).map(sound).collect()
}

/// Deliver every video `muted` that may not sound: one not in `allowed`, when no user activation was fresh.
fn mute(node: &mut Value, allowed: &HashSet<(String, String)>, activated: bool) {
    if sounds(node) && !activated && !allowed.contains(&sound(node)) {
        if let Some(o) = node.as_object_mut() {
            let props = o.entry("props").or_insert_with(|| Value::Object(Map::new()));
            props["muted"] = Value::Bool(true);
        }
    }
    for c in node.get_mut("children").and_then(Value::as_array_mut).into_iter().flatten() {
        mute(c, allowed, activated);
    }
}

fn tree_error(reason: &str) -> UiError {
    UiError { pointer: String::new(), kind: UiErrorKind::InvalidTree(reason.into()) }
}

/// What the plugin's other CSS takes of §6.9's limits: bytes and rules.
type CssUse = (usize, usize);

/// What a check needs to know of the plugin's other trees and of the target.
struct Context {
    /// The target's document.
    doc: Doc,
    /// The plugin's trees shown elsewhere, with their documents.
    others: Vec<(Doc, Arc<Elements>)>,
    /// What the plugin's other CSS takes.
    css: CssUse,
    /// The videos the target delivers with sound.
    allowed: HashSet<(String, String)>,
    /// A user activation was fresh when the tree came.
    activated: bool,
}

/// Check `tree`, an element tree of `plugin` (§6.8), and count it with the plugin's trees in its documents and its
/// CSS with the plugin's other CSS.
fn check(plugin: &PluginCtx, groups: &MediaGroups, tree: &Value, cx: &Context) -> Delivered {
    #[cfg(test)]
    tests::fault(tree);
    let mut host = TreeHost::new(plugin, groups);
    let r = check_elements(plugin.id.as_str(), tree, &mut host).and_then(|mut e| {
        mute(&mut e.tree, &cx.allowed, cx.activated);
        let slots = nodes(&e.tree).iter().any(|n| n.get("slot").is_some());
        let doc = if cx.doc == Doc::QuickAccess && slots { Doc::Both } else { cx.doc };
        for d in doc.counts() {
            let others = cx.others.iter().filter(|(o, _)| o == d || *o == Doc::Both).map(|(_, o)| &**o);
            count_document(&others.chain([&e]).collect::<Vec<_>>())?;
        }
        if cx.css.0 + e.css_bytes > MAX_PLUGIN_CSS_BYTES || cx.css.1 + e.css_rules > MAX_PLUGIN_CSS_RULES {
            return Err(tree_error("the plugin's CSS goes over 512 KiB or 10,000 rules"));
        }
        let bytes = serde_json::to_vec(&e.tree).map_or(usize::MAX, |b| b.len());
        if bytes > MAX_DELIVERED_TREE_BYTES {
            let kind = UiErrorKind::TreeTooLarge { bytes, max: MAX_DELIVERED_TREE_BYTES };
            return Err(UiError { pointer: String::new(), kind });
        }
        Ok((doc, e))
    });
    let (doc, e) = match r {
        Ok(x) => x,
        Err(err) => return error_delivered(plugin.name(), err),
    };
    let mut d = host.d;
    for n in nodes(&e.tree) {
        if let (Some("a"), Some(href)) = (n["tag"].as_str(), n["props"]["href"].as_str()) {
            d.links.insert(href.to_owned());
        }
    }
    // §6.8 rule 6: a handler id is a press only when every prop that uses it is a press prop.
    for (h, press) in &e.handlers {
        let press = *press && d.handlers.get(&h.0).is_none_or(|i| i.prop == "press");
        let prop = if press { "press" } else { "event" };
        d.handlers.insert(h.0, HandlerInfo { node_type: None, prop, section_key: None });
    }
    d.keys = nodes(&e.tree).into_iter().filter_map(|n| n["key"].as_str().map(str::to_owned)).collect();
    d.tree = e.tree.clone();
    d.elements = Some((doc, Arc::new(e)));
    d
}

/// Check `sheets`, the plugin's document stylesheets (§6.9), reusing `old`'s checks of the same text; `trees` is
/// what its trees' CSS takes. `EQUOTA` over the limits.
fn check_sheets(
    plugin: &PluginCtx,
    groups: &MediaGroups,
    sheets: &[String],
    old: &[Arc<StyleSheet>],
    trees: CssUse,
) -> RpcResult<(Vec<Arc<StyleSheet>>, Dropped)> {
    let over = || rpc_err(ErrorCode::Equota, "the plugin's CSS goes over 512 KiB or 10,000 rules");
    let (mut out, mut dropped, mut used) = (Vec::<Arc<StyleSheet>>::new(), Dropped::default(), trees);
    for css in sheets {
        let hash: [u8; 32] = Sha256::digest(css.as_bytes()).into();
        let sheet = match old.iter().chain(&out).find(|s| s.hash == hash) {
            Some(s) => s.clone(),
            None => {
                let mut host = TreeHost::new(plugin, groups);
                let s = check_css(plugin.id.as_str(), css, &mut host).ok_or_else(over)?;
                dropped.0.extend(s.dropped.0);
                Arc::new(StyleSheet { hash, text: s.text, rules: s.rules, data_urls: host.d.data_urls })
            }
        };
        used = (used.0 + sheet.text.len(), used.1 + sheet.rules);
        out.push(sheet);
    }
    if used.0 > MAX_PLUGIN_CSS_BYTES || used.1 > MAX_PLUGIN_CSS_RULES {
        return Err(over());
    }
    Ok((out, dropped))
}

/// What the plugin's `ui.styles` set takes.
fn styles_use(slot: &Slot) -> CssUse {
    slot.styles.iter().fold((0, 0), |(b, r), s| (b + s.text.len(), r + s.rules))
}

/// The element trees the plugin shows, with their documents, but `except`'s.
fn counted<'a>(slot: &'a Slot, except: Option<&'a Target>) -> impl Iterator<Item = &'a (Doc, Arc<Elements>)> + 'a {
    let insts = slot.instances.values().map(|i| (Target::Inst(i.inst), &i.shown));
    let modal = slot.modal.iter().map(|m| (Target::Modal(m.id.clone()), &m.shown));
    insts.chain(modal).filter(move |(t, _)| Some(t) != except).filter_map(|(_, sh)| sh.checked.as_ref())
}

/// Layout reports held back for one target (§5.2: at most 30 a second, merged, latest wins).
#[derive(Default)]
pub struct Held {
    next: Mutex<Option<LayoutParams>>,
    wake: Notify,
}

impl Core {
    /// Check `raw`, an element tree of the target from `pending` (§6.8), and hold the plugin's turn until the caller
    /// delivers or drops it. `None` when a newer tree replaced it while it waited, or the target is gone: it is never
    /// checked or delivered.
    pub(super) async fn check_tree(
        self: &Arc<Self>,
        plugin: &PluginId,
        target: &Target,
        pending: &Pending,
        raw: &Value,
        pctx: &Arc<PluginCtx>,
    ) -> Option<(Arc<Delivered>, Checking)> {
        let budget = self.lock().slot(plugin).checks.clone();
        let mut budget = budget.lock_owned().await;
        // Checked while this waited for its turn (the same tree for another class of connection).
        if let Some(d) = pending.delivered.get() {
            return Some((d.clone(), budget));
        }
        budget.admit().await;
        let cx = {
            let st = self.lock();
            let slot = st.slots.get(plugin)?;
            let sh = shown(slot, target)?;
            if sh.latest.as_ref().is_some_and(|l| l.seq > pending.seq) {
                return None;
            }
            let others: Vec<(Doc, Arc<Elements>)> = counted(slot, Some(target)).cloned().collect();
            let css = others.iter().fold(styles_use(slot), |(b, r), (_, e)| (b + e.css_bytes, r + e.css_rules));
            let allowed = sh.checked.as_ref().map(|(_, e)| unmuted(&e.tree)).unwrap_or_default();
            Context { doc: sh.elements?, others, css, allowed, activated: pending.activated }
        };
        let (p, groups, raw) = (pctx.clone(), self.groups.clone(), raw.clone());
        let mut d = match budget.run(move || check(&p, &groups, &raw, &cx)).await {
            Some(d) => d,
            None => error_delivered(pctx.name(), tree_error("the check failed")),
        };
        d.rev = pending.seq;
        if let Some(e) = &d.error {
            self.host_log(plugin, LogLevel::Warn, &format!("invalid UI tree (error card shown): {e}"));
        }
        self.log_drops(plugin, d.elements.as_ref().map(|(_, e)| e.dropped.clone()).unwrap_or_default());
        Some((pending.delivered.get_or_init(|| Arc::new(d)).clone(), budget))
    }

    /// Log what the checks dropped: the first of each kind per sandbox run (§6.8 rule 3).
    fn log_drops(&self, plugin: &PluginId, dropped: Dropped) {
        let new: Vec<(&str, String)> = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            dropped.0.into_iter().filter(|(k, _)| slot.drops_logged.insert(k)).collect()
        };
        for (kind, at) in new {
            self.host_log(plugin, LogLevel::Info, &format!("dropped from its element trees or CSS: {kind} at {at}"));
        }
    }

    /// `ui.paint` (§6.8 rule 15): log what a mount's paint budget turned off, as the checks' drops (the first of each
    /// kind per sandbox run), and, with `slow_ms`, that the frame backstop turned the plugin's element look off.
    /// Only for a target `conn` shows with an element tree, as `ui.layout` (`EPERM`, else `EINVAL`).
    pub fn paint(&self, conn: ConnId, p: &bathys_proto::shim::UiPaint, slow_ms: Option<u32>) -> RpcResult<()> {
        let plugin = &p.plugin;
        let new: Vec<(&str, u32)> = {
            let mut st = self.lock();
            let slot = st.slots.get_mut(plugin).ok_or_else(not_open)?;
            let target = bound_target(slot, conn, p.surface, &p.id, p.inst).ok_or_else(not_open)?;
            if shown_mut(slot, &target).ok_or_else(not_open)?.elements.is_none() {
                return Err(rpc_err(ErrorCode::Einval, "paint reports are for element trees"));
            }
            let kinds = bathys_proto::shim::PAINT_KINDS.iter().copied();
            p.drops
                .iter()
                .filter_map(|d| kinds.clone().find(|k| *k == d.kind).map(|k| (k, d.n)))
                .filter(|(k, _)| slot.drops_logged.insert(k))
                .collect()
        };
        for (kind, n) in new {
            self.host_log(plugin, LogLevel::Info, &format!("turned off in Steam by the paint budget: {kind} ({n})"));
        }
        if let Some(ms) = slow_ms {
            let msg = if BACKSTOP_TURNS_OFF {
                format!("a frame took {ms} ms after its element tree was drawn in Steam: its element look is off until Bathysphere restarts")
            } else {
                format!(
                    "frames took {ms} ms while its element tree was shown in Steam (the frame backstop only reports until it is tuned on a device)"
                )
            };
            self.host_log(plugin, LogLevel::Warn, &msg);
        }
        Ok(())
    }

    /// `ui.styles` (§5.3, §6.9) from sandbox run `run`: check `sheets` and, when the set changed, push it to shim-l3.
    /// `EPERM` for a plugin without the element look, and once `run` ended.
    pub async fn set_styles(self: &Arc<Self>, pctx: &Arc<PluginCtx>, run: RunId, sheets: Vec<String>) -> RpcResult<()> {
        let plugin = &pctx.id;
        if pctx.manifest.look() != Look::Elements {
            return Err(rpc_err(ErrorCode::Eperm, "stylesheets are for plugins with the element look"));
        }
        let ended = || rpc_err(ErrorCode::Eperm, "the sandbox run that set these stylesheets ended");
        let budget = self.lock().slot(plugin).checks.clone();
        let mut budget = budget.lock().await;
        budget.admit().await;
        let (old, trees) = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            if run.0 <= slot.ended_run {
                return Err(ended());
            }
            let trees = counted(slot, None).fold((0, 0), |(b, r), (_, e)| (b + e.css_bytes, r + e.css_rules));
            (slot.styles.clone(), trees)
        };
        let (p, groups) = (pctx.clone(), self.groups.clone());
        let checked = budget.run(move || check_sheets(&p, &groups, &sheets, &old, trees)).await;
        let (new, dropped) = checked.ok_or_else(|| rpc_err(ErrorCode::Einternal, "the stylesheet check failed"))??;
        let texts: Vec<String> = new.iter().map(|s| s.text.clone()).collect();
        let changed = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            if run.0 <= slot.ended_run {
                return Err(ended());
            }
            let changed = !slot.styles.iter().map(|s| &s.text).eq(&texts);
            slot.styles = new;
            changed
        };
        drop(budget);
        self.log_drops(plugin, dropped);
        if changed {
            self.ctx.svc().steam.push_styles(plugin, texts);
        }
        Ok(())
    }

    /// The plugin's checked `ui.styles` set.
    pub fn styles(&self, plugin: &PluginId) -> Vec<String> {
        self.lock().slots.get(plugin).map(|s| s.styles.iter().map(|s| s.text.clone()).collect()).unwrap_or_default()
    }

    /// Sandbox run `run` ended: its document stylesheets and logged drops go with it, its `ui.styles` calls still
    /// waiting are refused, and shim-l3 is told when it had some.
    pub(super) fn styles_ended(&self, plugin: &PluginId, run: RunId) {
        let had = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            slot.drops_logged.clear();
            slot.ended_run = slot.ended_run.max(run.0);
            !std::mem::take(&mut slot.styles).is_empty()
        };
        if had {
            self.ctx.svc().steam.push_styles(plugin, Vec::new());
        }
    }

    /// `ui.ref` (§5.3): the connection that shows `p`'s open element tree, and whether its node `key`, which a ref
    /// holds, is a video with sound. `EINVAL` when there is no such tree or node.
    pub fn ref_target(&self, plugin: &PluginId, p: &RefParams) -> RpcResult<(ConnId, bool)> {
        let no = || rpc_err(ErrorCode::Einval, "that is not a node a ref holds in an open element tree of the plugin");
        let st = self.lock();
        let slot = st.slots.get(plugin).ok_or_else(no)?;
        let target = if p.surface.is_modal() {
            slot.modal.as_ref().filter(|m| m.id == p.id).map(|m| Target::Modal(m.id.clone()))
        } else {
            p.inst
                .and_then(|n| slot.instances.get(&n))
                .filter(|i| Some(i.kind) == p.surface.kind() && i.id == p.id && i.opening.is_none())
                .map(|i| Target::Inst(i.inst))
        };
        // §7.4: an element-look store-page section's elements are never a ref's.
        let sh = target
            .as_ref()
            .and_then(|t| shown(slot, t))
            .filter(|sh| sh.elements.is_some_and(|d| d != Doc::Store))
            .ok_or_else(no)?;
        sh.views
            .iter()
            .find_map(|(conn, v)| {
                let d = v.newest.as_ref()?;
                let mut n = nodes(&d.tree).into_iter();
                n.find(|n| n["key"] == p.key.as_str() && n["ref"] == true).map(|n| (*conn, sounds(n)))
            })
            .ok_or_else(no)
    }

    /// shim-l3's `ui.layout` for a target `conn` shows (§7.1): its boxes of nodes the target's tree holds are
    /// forwarded to the plugin as `layout`, one at a time, at most 30 a second, merging those held back.
    pub fn layout(self: &Arc<Self>, conn: ConnId, plugin: &PluginId, mut l: LayoutParams) -> RpcResult<()> {
        let mut st = self.lock();
        let slot = st.slots.get_mut(plugin).ok_or_else(not_open)?;
        let target = bound_target(slot, conn, l.surface, &l.id, l.inst).ok_or_else(not_open)?;
        let sh = shown_mut(slot, &target).ok_or_else(not_open)?;
        if sh.elements.is_none() {
            return Err(rpc_err(ErrorCode::Einval, "layouts are for element trees"));
        }
        if let Some(d) = sh.views.get(&conn).and_then(|v| v.newest.as_ref()) {
            l.boxes.retain(|k, _| d.keys.contains(k));
        }
        let held = match &sh.layouts {
            Some((held, _)) => held.clone(),
            None => {
                let held = Arc::new(Held::default());
                let task = tokio::spawn(self.clone().forward_layouts(plugin.clone(), held.clone()));
                sh.layouts = Some((held.clone(), TaskGuard(task)));
                held
            }
        };
        let mut next = held.next.lock().unwrap_or_else(|p| p.into_inner());
        // At most 2,000 boxes of keys of 64 bytes keep a report inside a line (about half of one).
        match next.as_mut() {
            Some(old) if old.boxes.len() + l.boxes.len() <= MAX_LAYOUT_BOXES => {
                old.boxes.extend(l.boxes);
                (old.view, old.layer) = (l.view, l.layer);
            }
            _ => *next = Some(l),
        }
        held.wake.notify_one();
        Ok(())
    }

    async fn forward_layouts(self: Arc<Self>, plugin: PluginId, held: Arc<Held>) {
        let gap = Duration::from_secs(1) / LAYOUTS_PER_SECOND;
        loop {
            held.wake.notified().await;
            let Some(run) = self.lock().slots.get(&plugin).and_then(Slot::ready_run) else { continue };
            let Some(l) = held.next.lock().unwrap_or_else(|p| p.into_inner()).take() else { continue };
            let next = Instant::now() + gap;
            // A plugin without a `layout` handler answers with an error: nothing to log.
            let _ = run.invoke(&Invoke::Layout(l), self.config.timing.handler_timeout, None).await;
            tokio::time::sleep_until(next).await;
        }
    }
}

#[cfg(test)]
mod tests;
