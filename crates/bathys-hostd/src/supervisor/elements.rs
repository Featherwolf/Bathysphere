// SPDX-License-Identifier: GPL-2.0-or-later
//! Element trees and plugin CSS in Steam (§6.8, §6.9): what hostd adds to bathys-proto's checks.
//!
//! - An instance shim-l3 opens for a plugin with the element look while its `elements` point is healthy gets
//!   `format: "elements"` and is drawn in one of Steam's documents ([`Doc`]); its modal takes its format. Such a
//!   target's element trees come here; its §6 trees take the §6 path.
//! - [`TreeHost`] gives the checks host media (a `data:` image becomes its `data-sha256:` reference, which
//!   `media.get` serves; `asset:` paths and remote URLs stay as they are, and are served only while delivered, §6.4)
//!   and rich text (an element's `html` sanitised to a `doc`, as `richText`'s is).
//! - A plugin's checks (trees and `ui.styles`) run one at a time on the blocking pool, within a quarter of a core
//!   on average after a second's burst ([`Budget`]); a tree that waited is skipped once a newer one replaced it.
//! - A checked tree is counted with the plugin's other trees in its document (`count_document`) and its CSS with
//!   the plugin's other CSS (§6.9 rule 4); a refusal draws its error card. A `video` is delivered `muted` until a
//!   tree without `muted` comes within 2 s of a user activation of the plugin, and stays unmuted while later trees
//!   leave `muted` out.
//! - What the checks drop goes to the plugin's log, the first of each kind per sandbox run.
//! - `ui.styles` sets the plugin's document stylesheets, `ui.ref` resolves the node an action is for, and
//!   shim-l3's `ui.layout` reaches the plugin as `layout`, at most 30 a second per target, merged.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio::time::{Duration, Instant};

use bathys_proto::api::Push;
use bathys_proto::manifest::MediaGroups;
use bathys_proto::rpc::broker::RefParams;
use bathys_proto::rpc::{Invoke, LayoutParams, MAX_LAYOUT_BOXES};
use bathys_proto::ui::css::{check_css, Dropped, MAX_PLUGIN_CSS_BYTES, MAX_PLUGIN_CSS_RULES};
use bathys_proto::ui::elements::{check_elements, count_document, Elements, Host};
use bathys_proto::ui::{data_ref, richtext, UiError, UiErrorKind, MAX_DELIVERED_TREE_BYTES};

use super::deliver::{error_delivered, Delivered, HandlerInfo};
use super::lifecycle::{Core, Slot};
use super::richtext::{sanitize, Format, MediaRules};
use super::surfaces::{bound_target, not_open, shown, shown_mut, Shown, Target, TaskGuard};
use crate::types::{rpc_err, ConnId, ErrorCode, PluginCtx, PluginId, RpcResult, SurfaceKind};
use bathys_proto::rpc::LogLevel;

/// A user activation counts for video sound and `ui.ref` this long (§6.8 rules 4 and 10, §5.3).
pub const ACTIVATION_MS: u64 = 2000;
/// A plugin's checks may use one core over this many times the time that passes, on average.
const SHARE: u32 = 4;
/// How much check time a plugin may use at once before [`SHARE`] applies.
const BURST: Duration = Duration::from_secs(1);
/// At most this many `layout` invokes a second per target (§5.2).
const LAYOUTS_PER_SECOND: u32 = 30;

/// Which of Steam's documents an element tree is drawn in (§6.8 rule 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doc {
    /// Steam's main window: game-page sections, route pages and modals.
    Main,
    /// The Quick Access menu's.
    QuickAccess,
}

impl Doc {
    /// The document an instance of `kind` is drawn in.
    pub fn of(kind: SurfaceKind) -> Doc {
        if kind == SurfaceKind::QuickAccessTab {
            Doc::QuickAccess
        } else {
            Doc::Main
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

    /// Run `f` on the blocking pool and charge its time (after [`Budget::admit`]).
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
        let r = if url.starts_with("data:") { data_ref(url) } else { url.to_owned() };
        if let Some(hex) = r.strip_prefix("data-sha256:") {
            self.d.data_urls.insert(hex.to_owned(), Arc::from(url));
        }
        self.d.media.insert(r.clone());
        Some(r)
    }

    fn doc(&mut self, html: &str) -> Result<Value, String> {
        let s = sanitize(html, Format::Html, &self.rules);
        let (_, links) = richtext::validate_doc_links(&s.doc).map_err(|e| e.to_string())?;
        self.d.links.extend(links);
        self.d.media.extend(s.images);
        Ok(s.doc)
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

/// The keys of the videos `tree` delivers with sound.
fn unmuted(tree: &Value) -> HashSet<String> {
    nodes(tree).into_iter().filter(|n| sounds(n)).filter_map(|n| n["key"].as_str().map(str::to_owned)).collect()
}

/// Deliver every video `muted` that may not sound yet: one not in `allowed`, without a fresh user activation.
fn mute(node: &mut Value, allowed: &HashSet<String>, activated: bool) {
    if sounds(node) && !activated && !node["key"].as_str().is_some_and(|k| allowed.contains(k)) {
        if let Some(o) = node.as_object_mut() {
            let props = o.entry("props").or_insert_with(|| Value::Object(Map::new()));
            props["muted"] = Value::Bool(true);
        }
    }
    for c in node.get_mut("children").and_then(Value::as_array_mut).into_iter().flatten() {
        mute(c, allowed, activated);
    }
}

fn tree_error(reason: String) -> UiError {
    UiError { pointer: String::new(), kind: UiErrorKind::InvalidTree(reason) }
}

/// What the plugin's other CSS takes of §6.9's limits: bytes and rules.
type CssUse = (usize, usize);

/// Check `tree`, an element tree of `plugin` (§6.8), and count it with `others`, the plugin's other accepted trees
/// in its document, and its CSS with `css`. `allowed` are the videos the target delivers with sound now.
fn check(
    plugin: &PluginCtx,
    groups: &MediaGroups,
    tree: &Value,
    others: &[Arc<Elements>],
    css: CssUse,
    allowed: &HashSet<String>,
    activated: bool,
) -> (Delivered, Option<Arc<Elements>>) {
    let mut host = TreeHost::new(plugin, groups);
    let r = check_elements(plugin.id.as_str(), tree, &mut host).and_then(|mut e| {
        mute(&mut e.tree, allowed, activated);
        let trees: Vec<&Elements> = others.iter().map(|o| &**o).chain([&e]).collect();
        count_document(&trees)?;
        if css.0 + e.css_bytes > MAX_PLUGIN_CSS_BYTES || css.1 + e.css_rules > MAX_PLUGIN_CSS_RULES {
            return Err(tree_error(format!(
                "the plugin's CSS goes over {} KiB or {MAX_PLUGIN_CSS_RULES} rules",
                MAX_PLUGIN_CSS_BYTES / 1024
            )));
        }
        let bytes = serde_json::to_vec(&e.tree).map_or(usize::MAX, |b| b.len());
        if bytes > MAX_DELIVERED_TREE_BYTES {
            return Err(UiError {
                pointer: String::new(),
                kind: UiErrorKind::TreeTooLarge { bytes, max: MAX_DELIVERED_TREE_BYTES },
            });
        }
        Ok(e)
    });
    match r {
        Ok(e) => {
            let mut d = host.d;
            for n in nodes(&e.tree) {
                if let (Some("a"), Some(href)) = (n["tag"].as_str(), n["props"]["href"].as_str()) {
                    d.links.insert(href.to_owned());
                }
            }
            d.handlers = e
                .handlers
                .iter()
                .map(|(h, press)| {
                    (
                        h.0,
                        HandlerInfo {
                            node_type: None,
                            prop: if *press { "press" } else { "event" },
                            section_key: None,
                        },
                    )
                })
                .collect();
            d.tree = e.tree.clone();
            (d, Some(Arc::new(e)))
        }
        Err(err) => (error_delivered(plugin.name(), err), None),
    }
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

/// The plugin's element targets with an accepted tree, but `except`.
fn accepted<'a>(
    slot: &'a Slot,
    except: Option<&'a Target>,
) -> impl Iterator<Item = (&'a Shown, &'a Arc<Elements>)> + 'a {
    let insts = slot.instances.values().map(|i| (Target::Inst(i.inst), &i.shown));
    let modal = slot.modal.iter().map(|m| (Target::Modal(m.id.clone()), &m.shown));
    insts
        .chain(modal)
        .filter(move |(t, _)| Some(t) != except)
        .filter_map(|(_, sh)| sh.checked.as_ref().map(|e| (sh, e)))
}

/// Layout reports held back for one target (§5.2: at most 30 a second, merged, latest wins).
#[derive(Default)]
pub struct Held {
    next: Mutex<Option<LayoutParams>>,
    wake: Notify,
}

impl Core {
    /// Deliver `raw`, an element tree of the target (§6.8). `None` when it was replaced while it waited, or the
    /// target is gone: it is never checked or delivered.
    pub(super) async fn check_tree(
        self: &Arc<Self>,
        plugin: &PluginId,
        target: &Target,
        seq: u64,
        raw: &Value,
        pctx: &Arc<PluginCtx>,
    ) -> Option<Delivered> {
        let budget = self.lock().slot(plugin).checks.clone();
        let mut budget = budget.lock().await;
        budget.admit().await;
        let (others, css, allowed) = {
            let st = self.lock();
            let slot = st.slots.get(plugin)?;
            let sh = shown(slot, target)?;
            if sh.latest.as_ref().is_some_and(|l| l.seq > seq) {
                return None;
            }
            let doc = sh.elements?;
            let mut css = styles_use(slot);
            let mut others = Vec::new();
            for (o, e) in accepted(slot, Some(target)) {
                css = (css.0 + e.css_bytes, css.1 + e.css_rules);
                if o.elements == Some(doc) {
                    others.push(e.clone());
                }
            }
            (others, css, sh.checked.as_ref().map(|e| unmuted(&e.tree)).unwrap_or_default())
        };
        let activated = self.ctx.svc().broker.has_activation(plugin, "ui.ref", ACTIVATION_MS);
        let (p, groups, raw) = (pctx.clone(), self.groups.clone(), raw.clone());
        let (d, elements) = budget.run(move || check(&p, &groups, &raw, &others, css, &allowed, activated)).await?;
        let dropped = elements.as_ref().map(|e| e.dropped.clone()).unwrap_or_default();
        {
            let mut st = self.lock();
            let slot = st.slots.get_mut(plugin)?;
            shown_mut(slot, target)?.checked = elements;
        }
        if let Some(e) = &d.error {
            self.host_log(plugin, LogLevel::Warn, &format!("invalid UI tree (error card shown): {e}"));
        }
        self.log_drops(plugin, dropped);
        Some(d)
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

    /// `ui.styles` (§5.3, §6.9): check `sheets` and, when the set changed, push it to shim-l3.
    pub async fn set_styles(self: &Arc<Self>, pctx: &Arc<PluginCtx>, sheets: Vec<String>) -> RpcResult<()> {
        let plugin = &pctx.id;
        let budget = self.lock().slot(plugin).checks.clone();
        let mut budget = budget.lock().await;
        budget.admit().await;
        let (old, trees) = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            let trees = accepted(slot, None).fold((0, 0), |(b, r), (_, e)| (b + e.css_bytes, r + e.css_rules));
            (slot.styles.clone(), trees)
        };
        let (p, groups) = (pctx.clone(), self.groups.clone());
        let checked = budget.run(move || check_sheets(&p, &groups, &sheets, &old, trees)).await;
        let (new, dropped) = checked.ok_or_else(|| rpc_err(ErrorCode::Einternal, "the stylesheet check failed"))??;
        let texts: Vec<String> = new.iter().map(|s| s.text.clone()).collect();
        let changed = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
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

    /// The run ended: its document stylesheets and logged drops go with it; shim-l3 is told when it had some.
    pub(super) fn styles_ended(&self, plugin: &PluginId) {
        let had = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            slot.drops_logged.clear();
            !std::mem::take(&mut slot.styles).is_empty()
        };
        if had {
            self.ctx.svc().steam.push_styles(plugin, Vec::new());
        }
    }

    /// `ui.ref` (§5.3): the connection that shows `p`'s open element tree, and whether `key` is a video with
    /// sound. `EINVAL` when there is no such tree or node.
    pub fn ref_target(&self, plugin: &PluginId, p: &RefParams) -> RpcResult<(ConnId, bool)> {
        let no =
            || rpc_err(ErrorCode::Einval, "that is not an open element tree of the plugin with a node of that key");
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
        let sh = target.as_ref().and_then(|t| shown(slot, t)).filter(|sh| sh.elements.is_some()).ok_or_else(no)?;
        sh.views
            .iter()
            .find_map(|(conn, v)| {
                let d = v.newest.as_ref()?;
                nodes(&d.tree)
                    .into_iter()
                    .find(|n| n["key"] == p.key.as_str() && n["tag"].is_string())
                    .map(|n| (*conn, sounds(n)))
            })
            .ok_or_else(no)
    }

    /// shim-l3's `ui.layout` for a target `conn` shows (§7.1): forwarded to the plugin as `layout`, at most 30 a
    /// second, merging those held back.
    pub fn layout(self: &Arc<Self>, conn: ConnId, plugin: &PluginId, l: LayoutParams) -> RpcResult<()> {
        let mut st = self.lock();
        let slot = st.slots.get_mut(plugin).ok_or_else(not_open)?;
        let target = bound_target(slot, conn, l.surface, &l.id, l.inst).ok_or_else(not_open)?;
        let sh = shown_mut(slot, &target).ok_or_else(not_open)?;
        if sh.elements.is_none() {
            return Err(rpc_err(ErrorCode::Einval, "layouts are for element trees"));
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
            let Some(l) = held.next.lock().unwrap_or_else(|p| p.into_inner()).take() else { continue };
            let Some(run) = self.lock().slots.get(&plugin).and_then(Slot::ready_run) else { continue };
            let next = Instant::now() + gap;
            // A plugin without a `layout` handler answers with an error: nothing to log.
            let _ = run.invoke(&Invoke::Layout(l), self.config.timing.handler_timeout, None).await;
            tokio::time::sleep_until(next).await;
        }
    }

    /// Push `ref` (§5.3 `ui.ref`) to `conn`.
    pub fn push_ref(&self, conn: ConnId, push: &Push) {
        self.ctx.clients().send(conn, push);
    }
}

#[cfg(test)]
mod tests;
