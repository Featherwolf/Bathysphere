// SPDX-License-Identifier: GPL-2.0-or-later
//! Drawing delivered UI trees (SPEC §6) with egui: every Phase A and B node natively, media in
//! the reduced egui form of §6.5 (video as its poster with a note; galleries with images and
//! video posters; rich text as text and images with clips as posters).
//!
//! The renderer never talks to hostd itself: it returns [`TreeAction`]s (a handler fired, a
//! setting changed, a link pressed, a host dialog to open) that the app turns into `ui.event`,
//! `ui.setting` and `link.open` requests. Changes the user makes show at once (optimistic
//! values) and give way to the plugin's next tree.

use std::collections::{HashMap, HashSet};

use bathys_proto::api::InstructionView;
use bathys_proto::manifest::{PluginId, SelectOption, SettingDef};
use bathys_proto::ui::{
    Actions, Align as NAlign, ButtonVariant, DeliveredSetting, Details, GalleryItem, HandlerId, ImageFit, ImageSize,
    ImageSrc, Node, NodeKind, RichTextBody, SettingControl, SkeletonShape, TextVariant,
};
use eframe::egui::{self, Align, CornerRadius, Layout, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use serde_json::{Map, Value};

use crate::focus::{FocusEngine, FocusKey, Legend};
use crate::input::Dir;
use crate::media::{Img, Media};
use crate::theme::{self, color, size};
use crate::widgets::{self, Editing, Hit, TextOutcome, Variant};

/// How long a value the user just set wins over the plugin's tree (unless the tree agrees).
pub const OPTIMISTIC_HOLD: f64 = 0.8;

/// The expanded `setting` nodes of one delivered tree by key (§6.2): hostd delivers each with its
/// label, control and current value. A key missing here is a bare `{type: "setting", key}` (an
/// older hostd), which is drawn as a host line.
pub type DeliveredSettings = HashMap<String, DeliveredSetting>;

/// The expanded settings of a valid delivered tree.
pub fn delivered_settings(tree: &Value) -> DeliveredSettings {
    bathys_proto::ui::delivered_settings(tree).into_iter().map(|s| (s.key.clone(), s)).collect()
}

/// A plugin page's settings form as delivered settings: each definition from `plugins.list`
/// `settings` with its value from `plugin.settings.get` (the default when there is none or it no
/// longer fits). Home may change `when` toggles, so none is `homeOnly`.
pub fn settings_form(defs: &[SettingDef], values: &Map<String, Value>) -> DeliveredSettings {
    defs.iter().map(|d| (d.key().to_owned(), DeliveredSetting::from_def(d, values.get(d.key()), false))).collect()
}

/// Where a select popup's choice goes.
#[derive(Debug, Clone, PartialEq)]
pub enum SelectTarget {
    /// `ui.event` with this handler.
    Handler(HandlerId),
    /// `ui.setting` for this key.
    Setting(String),
}

/// One image of the fullscreen viewer.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewerItem {
    /// Image.
    pub src: ImageSrc,
    /// Alt text.
    pub alt: String,
    /// Title for the hint bar.
    pub title: Option<String>,
    /// A video item (shown as its poster).
    pub video: bool,
}

/// What a drawn tree asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum TreeAction {
    /// `ui.event {handler, value?}`.
    Event {
        /// Handler.
        handler: HandlerId,
        /// Value.
        value: Option<Value>,
    },
    /// `ui.setting {key, value}`.
    Setting {
        /// Key.
        key: String,
        /// Value.
        value: Value,
    },
    /// `link.open {href}`.
    Link(String),
    /// A stop with several links: the host list of links.
    LinkList(Vec<(String, String)>),
    /// The Run-this-yourself card.
    Instructions {
        /// Instruction id.
        id: String,
        /// Steps to show (empty: all).
        steps: Vec<u32>,
    },
    /// The host details dialog of a `details` prop.
    Details(Details),
    /// The select popup.
    Select {
        /// Focus to return to.
        key: FocusKey,
        /// Title.
        label: String,
        /// Options.
        options: Vec<SelectOption>,
        /// Current value.
        value: String,
        /// Where the choice goes.
        target: SelectTarget,
    },
    /// The fullscreen viewer.
    Viewer {
        /// Images.
        items: Vec<ViewerItem>,
        /// Shown first.
        index: usize,
        /// The gallery it belongs to (its local key and `onIndexChange`).
        gallery: Option<(String, Option<HandlerId>)>,
    },
    /// A host Copy button (§6.2 `code`).
    Copy(String),
    /// A text field started editing (Home opens the on-screen keyboard).
    KeyboardWanted,
    /// A note for the user (toast).
    Note(String),
}

/// A gallery's selection.
#[derive(Debug, Clone, Copy, Default)]
pub struct GalleryState {
    /// Selected index.
    pub index: usize,
    /// When it was selected (seconds).
    pub since: f64,
    /// Initialised from `startIndex`.
    pub init: bool,
}

/// Renderer state of one surface instance that outlives a single tree.
#[derive(Debug, Default)]
pub struct LocalState {
    overrides: HashMap<String, (Value, f64)>,
    /// Section open states by node key (§6.2: `defaultOpen` only the first time a key is seen).
    pub sections: HashMap<String, bool>,
    /// Gallery selections by node key.
    pub galleries: HashMap<String, GalleryState>,
    /// Expanded rich texts ("Show more") by focus key.
    pub expanded: HashSet<String>,
}

impl LocalState {
    /// A new tree arrived: drop optimistic values it confirms or that are old.
    pub fn new_tree(&mut self, now: f64) {
        self.overrides.retain(|_, (_, t)| now - *t < OPTIMISTIC_HOLD);
    }

    fn get(&mut self, key: &str, tree: Value, now: f64) -> Value {
        match self.overrides.get(key) {
            Some((v, _)) if *v == tree => {
                self.overrides.remove(key);
                tree
            }
            Some((v, t)) if now - *t < OPTIMISTIC_HOLD => v.clone(),
            Some(_) => {
                self.overrides.remove(key);
                tree
            }
            None => tree,
        }
    }

    fn set(&mut self, key: &str, v: Value, now: f64) {
        self.overrides.insert(key.to_owned(), (v, now));
    }
}

/// Everything a tree draw needs.
pub struct Env<'a> {
    /// The plugin.
    pub plugin: &'a PluginId,
    /// Focus key prefix of this surface instance.
    pub scope: String,
    /// Focus engine.
    pub focus: &'a mut FocusEngine,
    /// Images.
    pub media: &'a mut Media,
    /// Instance state.
    pub local: &'a mut LocalState,
    /// The window-wide text edit.
    pub editing: &'a mut Option<Editing>,
    /// The tree's expanded `setting` nodes (`None`: none were delivered).
    pub settings: Option<&'a DeliveredSettings>,
    /// The plugin's instructions (with hostd's `runsCode`).
    pub instructions: &'a [InstructionView],
    /// The plugin holds `ui.openUrl` (rich-text links are activatable).
    pub links: bool,
    /// Actions for the app.
    pub out: &'a mut Vec<TreeAction>,
    /// Seconds since start.
    pub now: f64,
    /// Visible viewport size (lazy images, hero heights).
    pub viewport: Vec2,
}

impl Env<'_> {
    fn key(&self, n: &Node, path: &[usize]) -> FocusKey {
        let p = path.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(".");
        match (&n.key, &n.kind) {
            (Some(k), _) => FocusKey(format!("{}/k:{k}", self.scope)),
            (None, NodeKind::Setting { key }) => FocusKey(format!("{}/s:{key}@{p}", self.scope)),
            (None, _) => FocusKey(format!("{}/p:{p}", self.scope)),
        }
    }

    fn emit(&mut self, h: &HandlerId, value: Option<Value>) {
        self.out.push(TreeAction::Event { handler: *h, value });
    }
}

/// Draw `root` (a validated delivered tree).
pub fn render_tree(ui: &mut Ui, root: &Node, env: &mut Env<'_>) {
    let mut path = Vec::new();
    node(ui, root, &mut path, env);
}

fn children(ui: &mut Ui, n: &Node, path: &mut Vec<usize>, env: &mut Env<'_>) {
    for (i, c) in n.children.iter().enumerate() {
        path.push(i);
        node(ui, c, path, env);
        path.pop();
    }
}

fn horizontal(ui: &Ui) -> bool {
    ui.layout().main_dir().is_horizontal()
}

/// Width for a control that is full width in a column and fixed in a row.
fn control_width(ui: &Ui) -> f32 {
    if horizontal(ui) {
        ui.available_width().clamp(120.0, 420.0)
    } else {
        ui.available_width()
    }
}

fn with_width<R>(ui: &mut Ui, w: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(w);
        f(ui)
    })
    .inner
}

fn cross(a: Option<NAlign>) -> Align {
    match a {
        Some(NAlign::Center) => Align::Center,
        Some(NAlign::End) => Align::Max,
        _ => Align::Min,
    }
}

/// The footer legend for a node with these props (§6.6).
fn legend(a: Option<String>, actions: Option<&Actions>, details: bool) -> Legend {
    Legend {
        a,
        x: actions.and_then(|x| x.secondary.as_ref()).map(|s| s.label.clone()),
        y: actions
            .and_then(|x| x.options.as_ref())
            .map(|s| s.label.clone())
            .or_else(|| details.then(|| "Details".to_owned())),
    }
}

/// X and Y on a node with `actions` and `details`.
fn extras(h: &Hit, actions: Option<&Actions>, details: Option<&Details>, env: &mut Env<'_>) {
    if h.secondary {
        if let Some(s) = actions.and_then(|a| a.secondary.as_ref()) {
            env.emit(&s.handler, None);
        }
    }
    if h.options {
        if let Some(o) = actions.and_then(|a| a.options.as_ref()) {
            env.emit(&o.handler, None);
        } else if let Some(d) = details {
            env.out.push(TreeAction::Details(d.clone()));
        }
    }
}

#[allow(clippy::too_many_lines)]
fn node(ui: &mut Ui, n: &Node, path: &mut Vec<usize>, env: &mut Env<'_>) {
    match &n.kind {
        NodeKind::Panel { title } => {
            if let Some(t) = title {
                widgets::label(ui, t, theme::title(), color::TEXT);
            }
            ui.spacing_mut().item_spacing.y = 12.0;
            children(ui, n, path, env);
        }
        NodeKind::Section { title, subtitle, collapsible, default_open, on_toggle } => {
            let skey = n.key.clone().unwrap_or_else(|| path_str(path));
            let open = *env.local.sections.entry(skey.clone()).or_insert(default_open.unwrap_or(true));
            if *collapsible {
                let key = env.key(n, path);
                let w = ui.available_width();
                let t = format!("{}  {}", if open { "⏷" } else { "⏵" }, title.as_deref().unwrap_or("Section"));
                let tg = widgets::galley(ui, t, theme::heading(), color::TEXT, w - 24.0);
                let sg = subtitle.as_ref().map(|s| widgets::galley(ui, s, theme::small(), color::MUTED, w - 24.0));
                let h = tg.size().y + sg.as_ref().map_or(0.0, |g| g.size().y + 4.0) + 16.0;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
                let hit = widgets::hit(
                    ui,
                    env.focus,
                    &key,
                    rect,
                    &resp,
                    Legend::a(if open { "Collapse" } else { "Expand" }),
                    false,
                );
                let p = ui.painter();
                let th = tg.size().y;
                p.galley(rect.min + Vec2::new(8.0, 8.0), tg, color::TEXT);
                if let Some(sg) = sg {
                    p.galley(rect.min + Vec2::new(8.0, 12.0 + th), sg, color::MUTED);
                }
                if hit.focused {
                    widgets::ring(p, rect);
                }
                if hit.activated {
                    env.local.sections.insert(skey, !open);
                    if let Some(h) = on_toggle {
                        env.emit(h, Some(Value::Bool(!open)));
                    }
                }
            } else {
                if let Some(t) = title {
                    widgets::label(ui, t, theme::heading(), color::TEXT);
                }
                if let Some(s) = subtitle {
                    widgets::label(ui, s, theme::small(), color::MUTED);
                }
            }
            if open || !*collapsible {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    children(ui, n, path, env);
                });
            }
        }
        NodeKind::Row { gap, align, wrap } => {
            let layout = Layout::left_to_right(cross(*align)).with_main_wrap(wrap.unwrap_or(false));
            // Like `ui.horizontal`: one control high to start with, growing with the content (a
            // plain `with_layout` would centre the row in all the height left).
            let initial = Vec2::new(ui.available_width(), size::CONTROL);
            ui.allocate_ui_with_layout(initial, layout, |ui| {
                ui.spacing_mut().item_spacing.x = theme::gap(*gap);
                ui.spacing_mut().item_spacing.y = theme::gap(*gap);
                let spacer = n.children.iter().position(|c| matches!(c.kind, NodeKind::Spacer));
                match spacer {
                    Some(s) => {
                        for (i, c) in n.children[..s].iter().enumerate() {
                            path.push(i);
                            node(ui, c, path, env);
                            path.pop();
                        }
                        // Everything after the spacer is pushed to the end of the row.
                        let initial = Vec2::new(ui.available_width(), size::CONTROL);
                        ui.allocate_ui_with_layout(initial, Layout::right_to_left(cross(*align)), |ui| {
                            for (i, c) in n.children.iter().enumerate().skip(s + 1).rev() {
                                path.push(i);
                                node(ui, c, path, env);
                                path.pop();
                            }
                        });
                    }
                    None => children(ui, n, path, env),
                }
            });
        }
        NodeKind::Column { gap, align } => {
            ui.with_layout(Layout::top_down(cross(*align)), |ui| {
                ui.spacing_mut().item_spacing.y = theme::gap(*gap);
                children(ui, n, path, env);
            });
        }
        NodeKind::Text { text, variant, wrap, tone, focus_stop, icon, .. } => {
            let (font, mut col) = match variant {
                Some(TextVariant::Caption) => (theme::small(), color::MUTED),
                Some(TextVariant::Heading) => (theme::heading(), color::TEXT),
                Some(TextVariant::Mono) => (theme::mono(), color::TEXT),
                Some(TextVariant::Muted) => (theme::body(), color::MUTED),
                _ => (theme::body(), color::TEXT),
            };
            if tone.is_some() {
                col = theme::tone(*tone);
            }
            let mut s = text.clone().unwrap_or_default();
            if let Some(i) = icon {
                s = format!("{} {s}", icon_text(i));
            }
            let mut label = egui::Label::new(egui::RichText::new(s).font(font).color(col));
            label = if *wrap == Some(false) { label.truncate() } else { label.wrap() };
            let resp = ui.add(label.sense(if *focus_stop { Sense::click() } else { Sense::hover() }));
            if *focus_stop {
                let key = env.key(n, path);
                let hit = widgets::hit(ui, env.focus, &key, resp.rect, &resp, Legend::default(), false);
                if hit.focused {
                    widgets::ring(ui.painter(), resp.rect);
                }
            }
        }
        NodeKind::Image { src, alt, width, height, src_full, fit, aspect, size: sz, lazy, zoomable } => {
            let avail = ui.available_width().max(40.0);
            let img = image_state(ui, env, src, *lazy, avail);
            let natural = match &img {
                Img::Ready(_, s) => Some(*s),
                _ => None,
            };
            let ratio =
                aspect_ratio(aspect.as_deref()).or_else(|| natural.map(|s| s.x / s.y.max(1.0))).unwrap_or(16.0 / 9.0);
            let dims = match (sz, width, height) {
                (Some(ImageSize::Thumb), ..) => Vec2::new((96.0 * ratio).min(avail), 96.0),
                (Some(ImageSize::Inline), ..) => Vec2::new(avail, avail / ratio),
                (Some(ImageSize::Hero), ..) => Vec2::new(avail, (env.viewport.y * 0.34).clamp(190.0, 620.0)),
                (None, Some(w), Some(h)) => fit_width(Vec2::new(*w as f32, *h as f32), avail),
                (None, Some(w), None) => fit_width(Vec2::new(*w as f32, *w as f32 / ratio), avail),
                (None, None, Some(h)) => fit_width(Vec2::new(*h as f32 * ratio, *h as f32), avail),
                (None, None, None) => match natural {
                    Some(s) => fit_width(s, avail),
                    None => Vec2::new(avail.min(480.0), avail.min(480.0) / ratio),
                },
            };
            let (rect, resp) = ui.allocate_exact_size(dims, if *zoomable { Sense::click() } else { Sense::hover() });
            // Lazy images are asked for once their final rect is within a viewport of view.
            let img = if matches!(img, Img::Loading) && near_view(ui, rect, env) {
                env.media.image(env.plugin, src)
            } else {
                img
            };
            paint_image(ui.painter(), rect, &img, alt, fit.unwrap_or(ImageFit::Contain));
            if *zoomable {
                let key = env.key(n, path);
                let hit = widgets::hit(ui, env.focus, &key, rect, &resp, Legend::a("View"), false);
                if hit.focused {
                    widgets::ring(ui.painter(), rect);
                }
                if hit.activated {
                    let full = src_full.clone().unwrap_or_else(|| src.clone());
                    env.out.push(TreeAction::Viewer {
                        items: vec![ViewerItem { src: full, alt: alt.clone(), title: None, video: false }],
                        index: 0,
                        gallery: None,
                    });
                }
            }
        }
        NodeKind::Divider => {
            if horizontal(ui) {
                ui.separator();
            } else {
                let w = ui.available_width();
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 9.0), Sense::hover());
                ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.5_f32, color::SURFACE_HI));
            }
        }
        NodeKind::Spacer => {
            // In a row the spacer is handled by the row (pushes the rest to the end).
            if !horizontal(ui) {
                ui.add_space(24.0);
            }
        }
        NodeKind::Progress { value, label, tone } => {
            let w = control_width(ui);
            with_width(ui, w, |ui| {
                if let Some(l) = label {
                    widgets::label(ui, l, theme::small(), color::MUTED);
                }
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 14.0), Sense::hover());
                let p = ui.painter();
                p.rect_filled(rect, CornerRadius::same(7), color::SURFACE_HI);
                let c = if tone.is_some() { theme::tone(*tone) } else { color::ACCENT };
                match value {
                    Some(v) => {
                        let mut r = rect;
                        r.set_width(rect.width() * (*v as f32).clamp(0.0, 1.0));
                        p.rect_filled(r, CornerRadius::same(7), c);
                    }
                    None => {
                        // Busy: a moving block.
                        let t = (env.now * 0.6).fract() as f32;
                        let bw = rect.width() * 0.3;
                        let x = rect.min.x + (rect.width() + bw) * t - bw;
                        let r = Rect::from_min_max(
                            egui::pos2(x.max(rect.min.x), rect.min.y),
                            egui::pos2((x + bw).min(rect.max.x), rect.max.y),
                        );
                        p.rect_filled(r, CornerRadius::same(7), c);
                        // 20 fps is smooth enough for a moving bar and halves the cost under software GL.
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                    }
                }
            });
        }
        NodeKind::Badge { text, tone, icon } => {
            let t = match icon {
                Some(i) => format!("{} {text}", icon_text(i)),
                None => text.clone(),
            };
            widgets::pill(ui, &t, theme::tone(*tone).max_brighten(), theme::tone_fill(*tone));
        }
        NodeKind::Button { label, icon, variant, disabled, on_click, details, action_label, actions } => {
            let key = env.key(n, path);
            let v = match variant {
                Some(ButtonVariant::Primary) => Variant::Primary,
                Some(ButtonVariant::Danger) => Variant::Danger,
                _ => Variant::Secondary,
            };
            let lg = legend(
                Some(action_label.clone().unwrap_or_else(|| "Select".into())),
                actions.as_ref(),
                details.is_some(),
            );
            let icon = icon.as_deref().filter(|i| !i.starts_with("asset:"));
            let hit = widgets::button(ui, env.focus, &key, label, icon, v, !*disabled, lg, false);
            if hit.activated && !*disabled {
                env.emit(on_click, None);
            }
            extras(&hit, actions.as_ref(), details.as_ref(), env);
        }
        NodeKind::Toggle { label, description, value, disabled, on_change, details, action_label, actions } => {
            let key = env.key(n, path);
            let on = env.local.get(&key.0, Value::Bool(*value), env.now).as_bool().unwrap_or(*value);
            let lg = legend(
                Some(action_label.clone().unwrap_or_else(|| if on { "Turn off".into() } else { "Turn on".into() })),
                actions.as_ref(),
                details.is_some(),
            );
            let w = control_width(ui);
            let hit = with_width(ui, w, |ui| {
                widgets::toggle_row(ui, env.focus, &key, label, description.as_deref(), on, !*disabled, lg)
            });
            if hit.activated && !*disabled {
                env.local.set(&key.0, Value::Bool(!on), env.now);
                env.emit(on_change, Some(Value::Bool(!on)));
            }
            extras(&hit, actions.as_ref(), details.as_ref(), env);
        }
        NodeKind::Slider { label, min, max, step, value, value_label, notches, on_change, details, actions } => {
            let key = env.key(n, path);
            let cur = env.local.get(&key.0, number(*value), env.now).as_f64().unwrap_or(*value);
            let shown_label = if (cur - *value).abs() < f64::EPSILON { value_label.clone() } else { None };
            let w = control_width(ui);
            let res = with_width(ui, w, |ui| {
                slider(
                    ui,
                    env.focus,
                    &key,
                    label,
                    *min,
                    *max,
                    *step,
                    cur,
                    shown_label.as_deref(),
                    notches,
                    legend(None, actions.as_ref(), details.is_some()),
                )
            });
            if let Some(v) = res.1 {
                env.local.set(&key.0, number(v), env.now);
                env.emit(on_change, Some(number(v)));
            }
            extras(&res.0, actions.as_ref(), details.as_ref(), env);
        }
        NodeKind::Select { label, options, value, on_change, details, action_label, actions } => {
            let key = env.key(n, path);
            let cur = env.local.get(&key.0, Value::String(value.clone()), env.now).as_str().unwrap_or(value).to_owned();
            let shown = options.iter().find(|o| o.value == cur).map_or(cur.as_str(), |o| o.label.as_str()).to_owned();
            let w = control_width(ui);
            let lg = legend(
                Some(action_label.clone().unwrap_or_else(|| "Choose".into())),
                actions.as_ref(),
                details.is_some(),
            );
            let hit = with_width(ui, w, |ui| {
                widgets::row(ui, env.focus, Some(&key), None, label, None, Some(&format!("{shown}  ⏷")), None, lg)
            });
            if hit.activated {
                env.out.push(TreeAction::Select {
                    key: key.clone(),
                    label: label.clone(),
                    options: options.clone(),
                    value: cur,
                    target: SelectTarget::Handler(*on_change),
                });
            }
            extras(&hit, actions.as_ref(), details.as_ref(), env);
        }
        NodeKind::TextField { label, value, placeholder, on_change, on_submit, secret } => {
            let key = env.key(n, path);
            let w = control_width(ui);
            let out = with_width(ui, w, |ui| {
                widgets::text_field(
                    ui,
                    env.focus,
                    env.editing,
                    &key,
                    label,
                    value,
                    placeholder.as_deref(),
                    *secret,
                    env.now,
                )
            });
            match out {
                TextOutcome::Started => env.out.push(TreeAction::KeyboardWanted),
                TextOutcome::Changed(s) => {
                    if let Some(h) = on_change {
                        env.emit(h, Some(Value::String(s)));
                    }
                }
                TextOutcome::Submitted(s) => {
                    if let Some(h) = on_change {
                        env.emit(h, Some(Value::String(s.clone())));
                    }
                    if let Some(h) = on_submit {
                        env.emit(h, Some(Value::String(s)));
                    }
                }
                TextOutcome::Finished(s) => {
                    if let Some(h) = on_change {
                        if s != *value {
                            env.emit(h, Some(Value::String(s)));
                        }
                    }
                }
                TextOutcome::None => {}
            }
        }
        NodeKind::List => {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                children(ui, n, path, env);
            });
        }
        NodeKind::ListItem {
            label,
            description,
            icon,
            trailing,
            on_click,
            tone,
            details,
            action_label,
            actions,
            ..
        } => {
            let focusable = on_click.is_some() || details.is_some() || actions.is_some();
            let key = env.key(n, path);
            let a = on_click.as_ref().map(|_| action_label.clone().unwrap_or_else(|| "Open".into()));
            let lg = legend(a, actions.as_ref(), details.is_some());
            let lead = icon.as_deref().map(icon_text);
            let tone_c = tone.map(|t| theme::tone(Some(t)));
            let w = control_width(ui);
            let hit = with_width(ui, w, |ui| {
                widgets::row(
                    ui,
                    env.focus,
                    focusable.then_some(&key),
                    lead.as_deref(),
                    label,
                    description.as_deref(),
                    trailing.as_deref(),
                    tone_c,
                    lg,
                )
            });
            if hit.activated {
                if let Some(h) = on_click {
                    env.emit(h, None);
                }
            }
            extras(&hit, actions.as_ref(), details.as_ref(), env);
        }
        NodeKind::Tabs { tabs, value, on_change } => {
            let key = env.key(n, path);
            let cur = env.local.get(&key.0, Value::String(value.clone()), env.now).as_str().unwrap_or(value).to_owned();
            env.focus.begin_group(key.0.clone());
            let idx = tabs.iter().position(|t| t.id == cur).unwrap_or(0);
            let mut new_idx = None;
            if let Some(d) = env.focus.take_tab_switch(&key.0) {
                new_idx = Some(step_index(idx, tabs.len(), d));
            }
            let labels: Vec<&str> = tabs.iter().map(|t| t.label.as_str()).collect();
            let hit = tab_strip(ui, env.focus, &key, &labels, idx, &mut new_idx);
            if let Some(d) = hit.adjust {
                new_idx = Some(step_index(idx, tabs.len(), if d == Dir::Left { -1 } else { 1 }));
            }
            if let Some(i) = new_idx.filter(|i| *i != idx) {
                let id = tabs[i].id.clone();
                env.local.set(&key.0, Value::String(id.clone()), env.now);
                env.emit(on_change, Some(Value::String(id)));
            }
            ui.add_space(4.0);
            ui.vertical(|ui| children(ui, n, path, env));
            env.focus.end_group();
        }
        NodeKind::Code { text, copy } => {
            code_block(ui, n, path, env, text, *copy);
        }
        NodeKind::Callout { title, text, tone, focus_stop } => {
            let w = control_width(ui);
            let resp = egui::Frame::new()
                .fill(theme::tone_fill(*tone))
                .stroke(Stroke::new(2.0_f32, theme::tone(*tone)))
                .corner_radius(CornerRadius::same(size::RADIUS))
                .inner_margin(egui::Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(w - 28.0);
                    if let Some(t) = title {
                        widgets::label(ui, t, theme::strong(), color::TEXT);
                    }
                    widgets::label(ui, text, theme::body(), color::TEXT);
                })
                .response;
            if *focus_stop {
                let key = env.key(n, path);
                let resp = ui.interact(resp.rect, egui::Id::new(&key.0), Sense::click());
                let hit = widgets::hit(ui, env.focus, &key, resp.rect, &resp, Legend::default(), false);
                if hit.focused {
                    widgets::ring(ui.painter(), resp.rect);
                }
            }
        }
        NodeKind::Instructions { id, steps } => {
            let key = env.key(n, path);
            match env.instructions.iter().find(|i| &i.id == id) {
                Some(ins) => {
                    let label = if ins.admin { format!("{}  (Administrator)", ins.title) } else { ins.title.clone() };
                    let hit = widgets::button(
                        ui,
                        env.focus,
                        &key,
                        &label,
                        Some("terminal"),
                        Variant::Secondary,
                        true,
                        Legend::a("Show steps"),
                        false,
                    );
                    if hit.activated {
                        env.out.push(TreeAction::Instructions { id: id.clone(), steps: steps.clone() });
                    }
                }
                None => {
                    widgets::label(ui, "Not available here", theme::small(), color::MUTED);
                }
            }
        }
        NodeKind::Setting { key: skey } => {
            let key = env.key(n, path);
            setting(ui, env, &key, skey);
        }
        NodeKind::Video { title, poster, .. } => {
            let key = env.key(n, path);
            let w = ui.available_width();
            let dims = Vec2::new(w, w * 9.0 / 16.0).min(Vec2::new(w, env.viewport.y * 0.5));
            let dims = Vec2::new(dims.y * 16.0 / 9.0, dims.y);
            let img = image_state(ui, env, poster, Some(true), w);
            let (rect, resp) = ui.allocate_exact_size(dims, Sense::click());
            let img = if matches!(img, Img::Loading) && near_view(ui, rect, env) {
                env.media.image(env.plugin, poster)
            } else {
                img
            };
            paint_image(ui.painter(), rect, &img, title.as_deref().unwrap_or("Video"), ImageFit::Cover);
            play_glyph(ui.painter(), rect);
            let hit = widgets::hit(ui, env.focus, &key, rect, &resp, Legend::a("View poster"), false);
            if hit.focused {
                widgets::ring(ui.painter(), rect);
            }
            widgets::label(
                ui,
                &format!(
                    "{}Video plays in Steam and in the web UI; here it shows its poster.",
                    title.as_ref().map(|t| format!("{t}. ")).unwrap_or_default()
                ),
                theme::small(),
                color::MUTED,
            );
            if hit.activated {
                env.out.push(TreeAction::Viewer {
                    items: vec![ViewerItem {
                        src: poster.clone(),
                        alt: title.clone().unwrap_or_default(),
                        title: title.clone(),
                        video: true,
                    }],
                    index: 0,
                    gallery: None,
                });
            }
        }
        NodeKind::RichText { body, chunk, clamp } => {
            let key = env.key(n, path);
            match body {
                RichTextBody::Doc(doc) => {
                    crate::richtext::render(ui, doc, chunk.unwrap_or(1100) as usize, *clamp, &key, env)
                }
                RichTextBody::Source { .. } => {
                    widgets::label(ui, "Not available here", theme::small(), color::MUTED);
                }
            }
        }
        NodeKind::MediaGallery { items, dwell_ms, start_index, on_index_change } => {
            gallery(
                ui,
                n,
                path,
                env,
                items,
                dwell_ms.unwrap_or(5000),
                start_index.unwrap_or(0) as usize,
                on_index_change.as_ref(),
            );
        }
        NodeKind::Card { tone, on_click, action_label, actions, details, clamp_lines } => {
            let interactive = on_click.is_some() || actions.is_some() || details.is_some();
            let key = env.key(n, path);
            let w = control_width(ui);
            let inner = egui::Frame::new()
                .fill(theme::tone_fill(*tone))
                .stroke(Stroke::new(if tone.is_some() { 2.0_f32 } else { 0.0 }, theme::tone(*tone)))
                .corner_radius(CornerRadius::same(size::RADIUS))
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    ui.set_width(w - 32.0);
                    match clamp_lines {
                        Some(lines) => {
                            let max_h = *lines as f32 * size::BODY * 1.4;
                            let out = egui::ScrollArea::vertical()
                                .id_salt(&key.0)
                                .max_height(max_h)
                                .scroll_source(egui::scroll_area::ScrollSource::NONE)
                                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                                .show(ui, |ui| {
                                    ui.vertical(|ui| children(ui, n, path, env));
                                });
                            if out.content_size.y > max_h + 1.0 {
                                // Fade over the last line.
                                let r = out.inner_rect;
                                for i in 0..6 {
                                    let y0 = r.max.y - (6 - i) as f32 * 5.0;
                                    let band =
                                        Rect::from_min_max(egui::pos2(r.min.x, y0), egui::pos2(r.max.x, y0 + 5.0));
                                    ui.painter().rect_filled(
                                        band,
                                        0.0,
                                        theme::tone_fill(*tone).gamma_multiply(0.15 * (i + 1) as f32),
                                    );
                                }
                            }
                        }
                        None => {
                            ui.vertical(|ui| children(ui, n, path, env));
                        }
                    }
                });
            if interactive {
                let rect = inner.response.rect;
                let resp = ui.interact(rect, egui::Id::new(&key.0), Sense::click());
                let a = on_click.as_ref().map(|_| action_label.clone().unwrap_or_else(|| "Open".into()));
                let hit = widgets::hit(
                    ui,
                    env.focus,
                    &key,
                    rect,
                    &resp,
                    legend(a, actions.as_ref(), details.is_some()),
                    false,
                );
                if hit.focused {
                    widgets::ring(ui.painter(), rect);
                }
                if hit.activated {
                    if let Some(h) = on_click {
                        env.emit(h, None);
                    }
                }
                extras(&hit, actions.as_ref(), details.as_ref(), env);
            }
        }
        NodeKind::Chips { value, options, on_change } => {
            let key = env.key(n, path);
            let cur = env.local.get(&key.0, Value::String(value.clone()), env.now).as_str().unwrap_or(value).to_owned();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                for o in options {
                    let ck = FocusKey(format!("{}#chip:{}", key.0, o.value));
                    let selected = o.value == cur;
                    let g = widgets::galley(
                        ui,
                        o.label.clone(),
                        theme::body(),
                        if selected { color::ON_ACCENT } else { color::TEXT },
                        400.0,
                    );
                    let sz = Vec2::new(g.size().x + 32.0, size::CONTROL - 6.0);
                    let (rect, resp) = ui.allocate_exact_size(sz, Sense::click());
                    let hit = widgets::hit(
                        ui,
                        env.focus,
                        &ck,
                        rect,
                        &resp,
                        Legend::a(if selected { "Selected" } else { "Choose" }),
                        false,
                    );
                    let p = ui.painter();
                    p.rect_filled(
                        rect,
                        CornerRadius::same((sz.y * 0.5) as u8),
                        if selected { color::ACCENT } else { color::SURFACE },
                    );
                    p.galley(rect.center() - g.size() * 0.5, g, color::TEXT);
                    if hit.focused {
                        widgets::ring(p, rect);
                    }
                    if hit.activated && !selected {
                        env.local.set(&key.0, Value::String(o.value.clone()), env.now);
                        env.emit(on_change, Some(Value::String(o.value.clone())));
                    }
                }
            });
        }
        NodeKind::Skeleton { shape, count } => skeleton(ui, *shape, count.unwrap_or(3) as usize, env.now),
        NodeKind::Tags { items } => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                for t in items {
                    widgets::pill(ui, t, color::TEXT, color::SURFACE_HI);
                }
            });
        }
        NodeKind::Field { label, value, .. } => {
            let w = control_width(ui);
            with_width(ui, w, |ui| {
                ui.horizontal_wrapped(|ui| {
                    widgets::label(ui, label, theme::body(), color::MUTED);
                    widgets::label(ui, value.as_deref().unwrap_or(""), theme::strong(), color::TEXT);
                });
            });
        }
    }
}

fn path_str(path: &[usize]) -> String {
    path.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(".")
}

/// A number as JSON, integral values as JSON integers (as hostd writes setting values).
fn number(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 9.007_199_254_740_992e15 {
        Value::from(v as i64)
    } else {
        serde_json::Number::from_f64(v).map(Value::Number).unwrap_or(Value::Null)
    }
}

/// Text for an icon prop: a §6.7 name, or (for `asset:` icons, which need an image) a dot.
pub fn icon_text(i: &str) -> String {
    if i.starts_with("asset:") {
        "◆".to_owned()
    } else {
        theme::icon_glyph(i).to_owned()
    }
}

fn step_index(i: usize, len: usize, d: i32) -> usize {
    if len == 0 {
        return 0;
    }
    ((i as i64 + d as i64).rem_euclid(len as i64)) as usize
}

fn fit_width(s: Vec2, avail: f32) -> Vec2 {
    if s.x > avail {
        Vec2::new(avail, s.y * avail / s.x)
    } else {
        s
    }
}

/// `aspect` `"w:h"` as w/h.
pub fn aspect_ratio(a: Option<&str>) -> Option<f32> {
    let (w, h) = a?.split_once(':')?;
    let (w, h): (f32, f32) = (w.parse().ok()?, h.parse().ok()?);
    (w > 0.0 && h > 0.0).then_some(w / h)
}

fn near_view(ui: &Ui, rect: Rect, env: &Env<'_>) -> bool {
    ui.clip_rect().expand2(Vec2::new(0.0, env.viewport.y)).intersects(rect)
}

/// The image if already known; `Loading` means "ask once the rect is known". Non-lazy images
/// are asked for at once.
fn image_state(_ui: &Ui, env: &mut Env<'_>, src: &ImageSrc, lazy: Option<bool>, _w: f32) -> Img {
    if lazy == Some(false) {
        return env.media.image(env.plugin, src);
    }
    Img::Loading
}

/// Paint `img` into `rect` with `fit`, or the placeholder.
pub fn paint_image(p: &egui::Painter, rect: Rect, img: &Img, alt: &str, fit: ImageFit) {
    match img {
        Img::Ready(tex, size) => {
            let (r, uv) = fit_rect(rect, *size, fit);
            p.rect_filled(rect, CornerRadius::same(size::RADIUS), color::PLACEHOLDER);
            p.with_clip_rect(rect).image(*tex, r, uv, egui::Color32::WHITE);
        }
        _ => widgets::placeholder(p, rect, alt),
    }
}

/// Rect and UV for drawing an image of `size` into `rect` (contain: letterbox; cover: crop).
pub fn fit_rect(rect: Rect, size: Vec2, fit: ImageFit) -> (Rect, Rect) {
    let full_uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    if size.x <= 0.0 || size.y <= 0.0 {
        return (rect, full_uv);
    }
    let ir = size.x / size.y;
    let rr = rect.width() / rect.height().max(1.0);
    match fit {
        ImageFit::Contain => {
            let s = if ir > rr {
                Vec2::new(rect.width(), rect.width() / ir)
            } else {
                Vec2::new(rect.height() * ir, rect.height())
            };
            (Rect::from_center_size(rect.center(), s), full_uv)
        }
        ImageFit::Cover => {
            let uv = if ir > rr {
                let f = rr / ir;
                Rect::from_min_max(egui::pos2((1.0 - f) * 0.5, 0.0), egui::pos2((1.0 + f) * 0.5, 1.0))
            } else {
                let f = ir / rr;
                Rect::from_min_max(egui::pos2(0.0, (1.0 - f) * 0.5), egui::pos2(1.0, (1.0 + f) * 0.5))
            };
            (rect, uv)
        }
    }
}

fn play_glyph(p: &egui::Painter, rect: Rect) {
    let c = rect.center();
    let r = (rect.height() * 0.12).clamp(16.0, 48.0);
    p.circle_filled(c, r, egui::Color32::from_black_alpha(160));
    let tri = vec![c + Vec2::new(-r * 0.35, -r * 0.5), c + Vec2::new(-r * 0.35, r * 0.5), c + Vec2::new(r * 0.55, 0.0)];
    p.add(egui::Shape::convex_polygon(tri, color::TEXT, Stroke::NONE));
}

fn tab_strip(
    ui: &mut Ui,
    focus: &mut FocusEngine,
    key: &FocusKey,
    labels: &[&str],
    idx: usize,
    clicked: &mut Option<usize>,
) -> Hit {
    let w = ui.available_width();
    let h = size::CONTROL;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let hit = widgets::hit(ui, focus, key, rect, &resp, Legend { a: None, x: None, y: None }, true);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(size::RADIUS), color::SURFACE);
    let mut x = rect.min.x + 6.0;
    let click_pos = if resp.clicked() { resp.interact_pointer_pos() } else { None };
    let (font, pad) = widgets::tab_font(ui, labels, w - 100.0);
    for (i, l) in labels.iter().enumerate() {
        let g = widgets::galley(ui, *l, font.clone(), if i == idx { color::ON_ACCENT } else { color::TEXT }, 300.0);
        let tw = g.size().x + pad;
        let tr = Rect::from_min_size(egui::pos2(x, rect.min.y + 5.0), Vec2::new(tw, h - 10.0));
        if i == idx {
            p.rect_filled(tr, CornerRadius::same(size::RADIUS - 2), color::ACCENT);
        }
        p.galley(tr.center() - g.size() * 0.5, g, color::TEXT);
        if click_pos.is_some_and(|c| tr.contains(c)) {
            *clicked = Some(i);
        }
        x += tw + 6.0;
    }
    if labels.len() > 1 {
        p.text(
            egui::pos2(rect.max.x - 12.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            "LB / RB",
            theme::small(),
            color::MUTED,
        );
    }
    if hit.focused {
        widgets::ring(p, rect);
    }
    hit
}

/// A slider row. Returns the hit and a new value when the user changed it.
#[allow(clippy::too_many_arguments)]
fn slider(
    ui: &mut Ui,
    focus: &mut FocusEngine,
    key: &FocusKey,
    label: &str,
    min: f64,
    max: f64,
    step: f64,
    value: f64,
    value_label: Option<&str>,
    notches: &[bathys_proto::ui::Notch],
    lg: Legend,
) -> (Hit, Option<f64>) {
    let w = ui.available_width().max(160.0);
    let h = if notches.is_empty() { 92.0 } else { 116.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click_and_drag());
    let lg = Legend { a: None, ..lg };
    let hit = widgets::hit(ui, focus, key, rect, &resp, lg, true);
    let mut new = None;
    if let Some(d) = hit.adjust {
        let v = if d == Dir::Left { value - step } else { value + step };
        new = Some(snap(v, min, max, step));
    }
    let track = Rect::from_min_max(
        egui::pos2(rect.min.x + 24.0, rect.min.y + 58.0),
        egui::pos2(rect.max.x - 24.0, rect.min.y + 66.0),
    );
    if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        let t = ((pos.x - track.min.x) / track.width()).clamp(0.0, 1.0) as f64;
        let v = snap(min + t * (max - min), min, max, step);
        if (v - value).abs() > step * 0.5 {
            new = Some(v);
        }
        focus.focus(key.clone());
    }
    let shown = new.unwrap_or(value);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(size::RADIUS), if hit.hovered { color::SURFACE_HI } else { color::SURFACE });
    p.text(rect.min + Vec2::new(16.0, 12.0), egui::Align2::LEFT_TOP, label, theme::body(), color::TEXT);
    let vl = value_label.map(str::to_owned).unwrap_or_else(|| format_number(shown));
    // Focused: the value carries left/right arrows (the D-pad changes it).
    let vl = if hit.focused { format!("\u{25C0}  {vl}  \u{25B6}") } else { vl };
    p.text(
        egui::pos2(rect.max.x - 16.0, rect.min.y + 12.0),
        egui::Align2::RIGHT_TOP,
        vl,
        theme::strong(),
        color::ACCENT,
    );
    p.rect_filled(track, CornerRadius::same(4), color::SURFACE_HI);
    let t = if max > min { ((shown - min) / (max - min)).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let mut filled = track;
    filled.set_width(track.width() * t);
    p.rect_filled(filled, CornerRadius::same(4), color::ACCENT);
    p.circle_filled(egui::pos2(track.min.x + track.width() * t, track.center().y), 13.0, color::TEXT);
    for nt in notches {
        let nt_t = if max > min { ((nt.value - min) / (max - min)).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let x = track.min.x + track.width() * nt_t;
        p.line_segment(
            [egui::pos2(x, track.max.y + 4.0), egui::pos2(x, track.max.y + 14.0)],
            Stroke::new(2.0_f32, color::MUTED),
        );
        p.text(egui::pos2(x, track.max.y + 16.0), egui::Align2::CENTER_TOP, &nt.label, theme::small(), color::MUTED);
    }
    if hit.focused {
        widgets::ring(p, rect);
    }
    (hit, new.filter(|v| (*v - value).abs() > f64::EPSILON))
}

/// Round `v` to the step grid from `min` and clamp it into range.
pub fn snap(v: f64, min: f64, max: f64, step: f64) -> f64 {
    if step <= 0.0 || !v.is_finite() {
        return v.clamp(min, max);
    }
    let n = ((v - min) / step).round();
    let s = min + n * step;
    // Undo binary noise such as 0.30000000000000004.
    let s = (s * 1e9).round() / 1e9;
    s.clamp(min, max)
}

/// A number as the host shows slider values: at most two fraction digits, no trailing zeros.
pub fn format_number(v: f64) -> String {
    let s = format!("{:.2}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".to_owned()
    } else {
        s.to_owned()
    }
}

fn code_block(ui: &mut Ui, n: &Node, path: &[usize], env: &mut Env<'_>, text: &str, copy: bool) {
    // The administrator and "Downloads or runs code" banners when the text would trigger them (§6.2).
    let mut admin = false;
    let mut runs = false;
    for line in text.lines() {
        admin |= matches!(bathys_proto::manifest::admin_reason(line), Ok(Some(_)));
        runs |= bathys_proto::manifest::runs_code(line);
    }
    if admin {
        widgets::banner(ui, "Administrator command", color::BAD);
    }
    if runs {
        widgets::banner(ui, "Downloads or runs code", color::BAD);
    }
    let w = control_width(ui);
    egui::Frame::new()
        .fill(color::EXTREME)
        .corner_radius(CornerRadius::same(size::RADIUS))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(w - 28.0);
            ui.add(egui::Label::new(egui::RichText::new(text).font(theme::mono()).color(color::TEXT)).wrap());
        });
    if copy {
        let key = env.key(n, path);
        let hit = widgets::button(
            ui,
            env.focus,
            &key,
            "Copy",
            Some("copy"),
            Variant::Secondary,
            true,
            Legend::a("Copy"),
            false,
        );
        if hit.activated {
            env.out.push(TreeAction::Copy(text.to_owned()));
        }
    }
}

fn setting(ui: &mut Ui, env: &mut Env<'_>, key: &FocusKey, skey: &str) {
    // A bare node (no expanded form was delivered) is a host line (§6.2); the plugin's Settings
    // tab has the control.
    let Some(ds) = env.settings.and_then(|s| s.get(skey)).cloned() else {
        widgets::label(
            ui,
            &format!("Setting “{}”: change it on the plugin's Settings tab.", widgets::untrusted(skey)),
            theme::small(),
            color::MUTED,
        );
        return;
    };
    // `homeOnly` (a `when` toggle) restricts only shim-l3 inside Steam (§7.3): host windows
    // change it like any other setting.
    let cur = env.local.get(&key.0, ds.control.value(), env.now);
    let w = control_width(ui);
    let label = &ds.label;
    match &ds.control {
        SettingControl::Toggle { .. } => {
            let on = cur.as_bool().unwrap_or(false);
            let hit = with_width(ui, w, |ui| {
                widgets::toggle_row(
                    ui,
                    env.focus,
                    key,
                    label,
                    None,
                    on,
                    true,
                    Legend::a(if on { "Turn off" } else { "Turn on" }),
                )
            });
            if hit.activated {
                env.local.set(&key.0, Value::Bool(!on), env.now);
                env.out.push(TreeAction::Setting { key: skey.to_owned(), value: Value::Bool(!on) });
            }
        }
        SettingControl::Slider { min, max, step, .. } => {
            let v = cur.as_f64().unwrap_or(*min);
            let (_, new) = with_width(ui, w, |ui| {
                slider(ui, env.focus, key, label, *min, *max, *step, v, None, &[], Legend::default())
            });
            if let Some(v) = new {
                env.local.set(&key.0, number(v), env.now);
                env.out.push(TreeAction::Setting { key: skey.to_owned(), value: number(v) });
            }
        }
        SettingControl::Select { options, .. } => {
            let v = cur.as_str().unwrap_or_default().to_owned();
            let shown = options.iter().find(|o| o.value == v).map_or(v.clone(), |o| o.label.clone());
            let hit = with_width(ui, w, |ui| {
                widgets::row(
                    ui,
                    env.focus,
                    Some(key),
                    None,
                    label,
                    None,
                    Some(&format!("{shown}  ⏷")),
                    None,
                    Legend::a("Choose"),
                )
            });
            if hit.activated {
                env.out.push(TreeAction::Select {
                    key: key.clone(),
                    label: label.clone(),
                    options: options.clone(),
                    value: v,
                    target: SelectTarget::Setting(skey.to_owned()),
                });
            }
        }
        SettingControl::Text { .. } => {
            let v = cur.as_str().unwrap_or_default().to_owned();
            let out = with_width(ui, w, |ui| {
                widgets::text_field(ui, env.focus, env.editing, key, label, &v, None, false, env.now)
            });
            match out {
                TextOutcome::Started => env.out.push(TreeAction::KeyboardWanted),
                TextOutcome::Submitted(s) | TextOutcome::Finished(s) if s != v => {
                    env.local.set(&key.0, Value::String(s.clone()), env.now);
                    env.out.push(TreeAction::Setting { key: skey.to_owned(), value: Value::String(s) });
                }
                _ => {}
            }
        }
    }
}

fn gallery_item_src(it: &GalleryItem, full: bool) -> (&ImageSrc, Option<&String>, bool) {
    match it {
        GalleryItem::Image { thumb, full: f, title, .. } => (if full { f } else { thumb }, title.as_ref(), false),
        GalleryItem::Video { thumb, poster, title, .. } => (if full { poster } else { thumb }, title.as_ref(), true),
    }
}

#[allow(clippy::too_many_arguments)]
fn gallery(
    ui: &mut Ui,
    n: &Node,
    path: &[usize],
    env: &mut Env<'_>,
    items: &[GalleryItem],
    dwell_ms: u32,
    start: usize,
    on_index: Option<&HandlerId>,
) {
    if items.is_empty() {
        return;
    }
    let gkey = n.key.clone().unwrap_or_else(|| path_str(path));
    let base = env.key(n, path);
    let now = env.now;
    let st = env.local.galleries.entry(gkey.clone()).or_default();
    if !st.init {
        st.init = true;
        st.index = start.min(items.len() - 1);
        st.since = now;
    }
    st.index = st.index.min(items.len() - 1);
    let mut index = st.index;
    let mut changed = false;
    // Stills advance after dwellMs; a video item does not (it would advance when it ends, and
    // egui shows only its poster); a single item loops (nothing to do).
    let dwell = f64::from(dwell_ms) / 1000.0;
    let is_video = matches!(items[index], GalleryItem::Video { .. });
    if items.len() > 1 && !is_video {
        if now - st.since >= dwell {
            index = (index + 1) % items.len();
            changed = true;
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((dwell - (now - st.since)).max(0.05)));
        }
    }
    let w = ui.available_width();
    let hero_h = (w * 9.0 / 16.0).min(env.viewport.y * 0.5).max(120.0);
    let (src, title, video) = gallery_item_src(&items[index], true);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, hero_h), Sense::click());
    let hero_key = FocusKey(format!("{}#hero", base.0));
    let hit = widgets::hit(
        ui,
        env.focus,
        &hero_key,
        rect,
        &resp,
        Legend {
            a: Some(if video { "View poster".into() } else { "View".into() }),
            x: None,
            y: Some("Fullscreen".into()),
        },
        true,
    );
    let img = if near_view(ui, rect, env) { env.media.image(env.plugin, src) } else { Img::Loading };
    paint_image(ui.painter(), rect, &img, title.map_or("", |s| s.as_str()), ImageFit::Contain);
    if video {
        play_glyph(ui.painter(), rect);
    }
    let pos_text = format!("{} / {}", index + 1, items.len());
    ui.painter().text(
        rect.right_bottom() + Vec2::new(-12.0, -10.0),
        egui::Align2::RIGHT_BOTTOM,
        pos_text,
        theme::small(),
        color::TEXT,
    );
    if hit.focused {
        widgets::ring(ui.painter(), rect);
    }
    if let Some(d) = hit.adjust {
        index = step_index(index, items.len(), if d == Dir::Left { -1 } else { 1 });
        changed = true;
    }
    if hit.activated || hit.options {
        let vitems = items
            .iter()
            .map(|it| {
                let (s, t, v) = gallery_item_src(it, true);
                ViewerItem { src: s.clone(), alt: t.cloned().unwrap_or_default(), title: t.cloned(), video: v }
            })
            .collect();
        env.out.push(TreeAction::Viewer { items: vitems, index, gallery: Some((gkey.clone(), on_index.copied())) });
    }
    if let Some(t) = title {
        widgets::label(ui, t, theme::small(), color::MUTED);
    }
    if items.len() > 1 {
        egui::ScrollArea::horizontal().id_salt(format!("{}#strip", base.0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                for (i, it) in items.iter().enumerate() {
                    let (s, t, v) = gallery_item_src(it, false);
                    let tk = FocusKey(format!("{}#t{i}", base.0));
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(128.0, 72.0), Sense::click());
                    let th = widgets::hit(ui, env.focus, &tk, r, &resp, Legend::a("Show"), false);
                    let img = if ui.is_rect_visible(r) { env.media.image(env.plugin, s) } else { Img::Loading };
                    paint_image(ui.painter(), r, &img, t.map_or("", |s| s.as_str()), ImageFit::Cover);
                    if v {
                        play_glyph(ui.painter(), r);
                    }
                    if i == index {
                        ui.painter().rect_stroke(
                            r,
                            CornerRadius::same(size::RADIUS),
                            Stroke::new(3.0_f32, color::TEXT),
                            StrokeKind::Inside,
                        );
                    }
                    if th.focused {
                        widgets::ring(ui.painter(), r);
                    }
                    if th.focused && changed {
                        // keep the selected thumb centred while stepping
                    }
                    if th.activated && i != index {
                        index = i;
                        changed = true;
                    }
                }
            });
        });
    }
    if changed {
        if let Some(st) = env.local.galleries.get_mut(&gkey) {
            st.index = index;
            st.since = now;
        }
        if let Some(h) = on_index {
            env.emit(h, Some(Value::from(index as u64)));
        }
        ui.ctx().request_repaint();
    }
}

fn skeleton(ui: &mut Ui, shape: SkeletonShape, count: usize, now: f64) {
    let w = control_width(ui);
    let pulse = (((now * 2.0).sin() * 0.5 + 0.5) * 0.35 + 0.65) as f32;
    let c = color::SURFACE_HI.gamma_multiply(pulse);
    // A slow pulse: 10 fps.
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    let count = count.clamp(1, 12);
    match shape {
        SkeletonShape::Lines => {
            for i in 0..count {
                let lw = if i + 1 == count { w * 0.6 } else { w };
                let (r, _) = ui.allocate_exact_size(Vec2::new(lw, 18.0), Sense::hover());
                ui.painter().rect_filled(r, CornerRadius::same(6), c);
            }
        }
        SkeletonShape::Hero => {
            let (r, _) = ui.allocate_exact_size(Vec2::new(w, (w * 9.0 / 16.0).min(320.0)), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(size::RADIUS), c);
        }
        SkeletonShape::Strip => {
            ui.horizontal(|ui| {
                for _ in 0..count {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(128.0, 72.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(size::RADIUS), c);
                }
            });
        }
        SkeletonShape::Bars => {
            for i in 0..count {
                let frac = [0.9, 0.7, 0.8, 0.5, 0.65, 0.75][i % 6];
                let (r, _) = ui.allocate_exact_size(Vec2::new(w * frac, 28.0), Sense::hover());
                ui.painter().rect_filled(r, CornerRadius::same(6), c);
            }
        }
    }
}

trait Brighten {
    fn max_brighten(self) -> Self;
}

impl Brighten for egui::Color32 {
    fn max_brighten(self) -> Self {
        if self == color::MUTED {
            color::TEXT
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapping_and_number_format() {
        assert_eq!(snap(14.4, 10.0, 24.0, 1.0), 14.0);
        assert_eq!(snap(0.1 + 0.2, 0.0, 1.0, 0.1), 0.3);
        assert_eq!(snap(99.0, 0.0, 10.0, 1.0), 10.0);
        assert_eq!(snap(-5.0, 0.0, 10.0, 0.5), 0.0);
        assert_eq!(snap(2.6, 1.0, 5.0, 0.5), 2.5);
        assert_eq!(format_number(14.0), "14");
        assert_eq!(format_number(0.30000000000000004), "0.3");
        assert_eq!(format_number(-0.001), "0");
        assert_eq!(format_number(1.256), "1.26");
    }

    #[test]
    fn aspect_and_fit() {
        assert_eq!(aspect_ratio(Some("16:9")), Some(16.0 / 9.0));
        assert_eq!(aspect_ratio(Some("x")), None);
        let r = Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(200.0, 100.0));
        let (dst, uv) = fit_rect(r, Vec2::new(100.0, 100.0), ImageFit::Contain);
        assert_eq!(dst.size(), Vec2::new(100.0, 100.0));
        assert_eq!(uv.size(), Vec2::new(1.0, 1.0));
        let (dst, uv) = fit_rect(r, Vec2::new(100.0, 100.0), ImageFit::Cover);
        assert_eq!(dst, r);
        assert!((uv.height() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn optimistic_values_give_way() {
        let mut l = LocalState::default();
        l.set("k", Value::Bool(true), 1.0);
        assert_eq!(l.get("k", Value::Bool(false), 1.2), Value::Bool(true), "held while the plugin catches up");
        assert_eq!(l.get("k", Value::Bool(false), 2.0), Value::Bool(false), "the tree wins after the hold");
        l.set("k", Value::Bool(true), 3.0);
        assert_eq!(l.get("k", Value::Bool(true), 3.1), Value::Bool(true));
        assert!(l.overrides.is_empty(), "a confirming tree clears the override");
    }

    #[test]
    fn tab_index_wraps() {
        assert_eq!(step_index(0, 3, -1), 2);
        assert_eq!(step_index(2, 3, 1), 0);
        assert_eq!(step_index(0, 0, 1), 0);
    }
}
