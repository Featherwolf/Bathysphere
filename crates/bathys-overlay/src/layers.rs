// SPDX-License-Identifier: GPL-2.0-or-later
//! Everything drawn above the screens, bottom to top (SPEC §4, §5.3, §6.6, §8.3): the plugin's
//! modal, host dialogs (`ui.confirm`, details, the openUrl sheet, hardware confirms, the host's
//! own confirms and the Run-this-yourself card), popups (select options, link lists, the game
//! picker), the fullscreen viewer, consent prompts (above everything, never covered), toasts.
//!
//! Only the top layer takes focus; prompts and confirms that need it ignore input for their
//! first second, and the consent prompt's "Allow" acts only once focus has been moved to it.

use bathys_proto::api::{ConsentRequest, DialogKind};
use bathys_proto::manifest::{Permission, Surface};
use eframe::egui::{self, Color32, CornerRadius, Id, Order, Rect, Sense, Stroke, Ui, Vec2};
use serde_json::{json, Value};

use crate::app::{needs_delay, App, LocalAction, Popup, Refresh, INPUT_DELAY};
use crate::focus::{layer, FocusKey, Legend};
use crate::media::Img;
use crate::theme::{self, color, size};
use crate::tree::{Env, SelectTarget, TreeAction};
use crate::widgets::{self, Variant};

fn k(s: impl Into<String>) -> FocusKey {
    FocusKey::new(s)
}

/// Which part of a layer panel a closure is asked to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The scrolling body.
    Body,
    /// The fixed footer (buttons).
    Footer,
}

/// A full-window layer drawn into the host-layers area: a scrim that takes the pointer, and a
/// panel `frac` of the width, centred (with last frame's height), with a scrolling body and a
/// fixed footer (`add` is called once for each part). Everything host-drawn shares one egui
/// area, so the order of the calls is the stacking order.
fn overlay(ui: &mut Ui, id: &str, frac: f32, max_h: f32, mut add: impl FnMut(&mut Ui, Part)) {
    // The footer legend says what A and B do in this layer: it stays above the scrim, and the
    // panel stays above the footer.
    let full = ui.ctx().screen_rect();
    let screen =
        Rect::from_min_max(full.min, egui::pos2(full.max.x, (full.max.y - size::FOOTER).max(full.min.y + 200.0)));
    ui.painter().rect_filled(screen, 0.0, color::SCRIM);
    let _ = ui.interact(screen, Id::new(format!("{id}#scrim")), Sense::click());
    let w = (screen.width() * frac).max(320.0).min(screen.width() - 32.0);
    let h = (screen.height() * max_h).min(screen.height() - 24.0);
    let hid = Id::new(format!("{id}#height"));
    let last_h: f32 = ui.ctx().memory(|m| m.data.get_temp(hid)).unwrap_or(h * 0.5).min(h);
    let top = (screen.center().y - last_h * 0.5).max(screen.min.y + 12.0);
    let rect = Rect::from_min_size(egui::pos2(screen.center().x - w * 0.5, top), Vec2::new(w, h));
    let mut child =
        ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
    let resp = egui::Frame::new()
        .fill(color::SURFACE)
        .stroke(Stroke::new(2.0_f32, color::SURFACE_HI))
        .corner_radius(CornerRadius::same(size::RADIUS + 4))
        .inner_margin(egui::Margin::same(22))
        .show(&mut child, |ui| {
            ui.set_width(w - 44.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            egui::ScrollArea::vertical()
                .id_salt(format!("{id}#scroll"))
                .auto_shrink([false, true])
                .max_height((h - 140.0).max(120.0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    add(ui, Part::Body);
                });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| add(ui, Part::Footer));
        })
        .response;
    let used = resp.rect.height();
    if (used - last_h).abs() > 1.0 {
        ui.ctx().memory_mut(|m| m.data.insert_temp(hid, used));
        ui.ctx().request_repaint();
    }
}

/// Draw a QR code of `text` with modules of `cell` points.
pub fn qr(ui: &mut Ui, text: &str, max: f32) {
    let Ok(code) = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium) else { return };
    let n = code.size();
    let quiet = 2;
    let cells = (n + 2 * quiet) as f32;
    let cell = (max / cells).floor().max(2.0);
    let side = cell * cells;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 0.0, Color32::WHITE);
    for y in 0..n {
        for x in 0..n {
            if code.get_module(x, y) {
                let r = Rect::from_min_size(
                    rect.min + Vec2::new((x + quiet) as f32 * cell, (y + quiet) as f32 * cell),
                    Vec2::splat(cell),
                );
                p.rect_filled(r, 0.0, Color32::BLACK);
            }
        }
    }
}

fn bullet(ui: &mut Ui, t: &str) {
    let warn = t.starts_with('⚠');
    widgets::label(ui, &format!("•  {t}"), theme::body(), if warn { color::WARN } else { color::TEXT });
}

impl App {
    pub(crate) fn layers(&mut self, ctx: &egui::Context) {
        // Toasts are plugin content: under every host layer (consent prompts are never covered).
        self.toast_layer(ctx);
        let dialog_open =
            self.local_dialog.is_some() || self.details.is_some() || self.card.is_some() || !self.dialogs.is_empty();
        let any = !self.modals.is_empty()
            || dialog_open
            || self.popup.is_some()
            || self.viewer.is_some()
            || !self.prompts.is_empty()
            || !self.consents.is_empty();
        if !any {
            return;
        }
        let screen = ctx.screen_rect();
        egui::Area::new(Id::new("host-layers")).order(Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            ui.set_min_size(screen.size());
            if !self.modals.is_empty() {
                self.modal_layer(ui);
            }
            if dialog_open {
                self.focus.set_layer(layer::DIALOG);
                if self.local_dialog.is_some() {
                    self.local_dialog_layer(ui);
                } else if self.details.is_some() {
                    self.details_layer(ui);
                } else if self.card.is_some() {
                    self.card_layer(ui);
                } else {
                    self.dialog_layer(ui);
                }
            }
            if self.popup.is_some() {
                self.focus.set_layer(layer::POPUP);
                self.popup_layer(ui);
            }
            if self.viewer.is_some() {
                self.focus.set_layer(layer::VIEWER);
                self.viewer_layer(ui);
            }
            if !self.prompts.is_empty() {
                self.focus.set_layer(layer::APPROVAL);
                self.prompt_layer(ui);
            }
            if !self.consents.is_empty() {
                self.focus.set_layer(layer::CONSENT);
                self.consent_layer(ui);
            }
        });
        self.focus.set_layer(layer::BASE);
    }

    fn modal_layer(&mut self, ui: &mut Ui) {
        self.focus.set_layer(layer::MODAL);
        let now = self.now;
        let viewport = ui.ctx().screen_rect().size();
        let Some(m) = self.modals.last_mut() else { return };
        let plugin = m.plugin.clone();
        let settings = m.settings.clone();
        let instructions = self
            .plugins
            .iter()
            .find(|p| p.id == plugin)
            .map(|p| p.contributes.instructions.clone())
            .unwrap_or_default();
        let links =
            self.plugins.iter().find(|p| p.id == plugin).is_some_and(|p| p.granted.contains(&Permission::UiOpenUrl));
        let mut out = Vec::new();
        let modal_id = m.modal_id.clone();
        let name = m.plugin_name.clone();
        let tree = m.tree.clone();
        let focus = &mut self.focus;
        let media = &mut self.media;
        let editing = &mut self.editing;
        let local = &mut m.local;
        let mut close = false;
        overlay(ui, "modal", 0.8, 0.86, |ui, part| {
            if part == Part::Footer {
                close = widgets::button(
                    ui,
                    focus,
                    &k(format!("modal:{modal_id}:close")),
                    "Close",
                    Some("close"),
                    Variant::Secondary,
                    true,
                    Legend::a("Close"),
                    false,
                )
                .activated;
                return;
            }
            widgets::label(ui, &name, theme::small(), color::MUTED);
            let mut env = Env {
                plugin: &plugin,
                scope: format!("{plugin}/modal/{modal_id}"),
                focus,
                media,
                local,
                editing,
                settings: Some(&settings),
                instructions: &instructions,
                links,
                out: &mut out,
                now,
                viewport,
            };
            crate::tree::render_tree(ui, &tree, &mut env);
        });
        let sref = crate::app::SurfaceRef { plugin, surface: Surface::Modal, id: modal_id, inst: None, sid: None };
        self.tree_actions.extend(out.into_iter().map(|a| (sref.clone(), a)));
        if close {
            if let Some(m) = self.modals.pop() {
                self.act(
                    "surface.close",
                    json!({ "plugin": m.plugin, "surface": "modal", "id": m.modal_id }),
                    "Closing",
                    Refresh::None,
                );
            }
        }
    }

    fn dialog_layer(&mut self, ui: &mut Ui) {
        let Some(d) = self.dialogs.last().cloned() else { return };
        let dd = &d.d;
        let id = dd.dialog_id.clone();
        let waiting = needs_delay(dd) && self.now - d.opened < INPUT_DELAY;
        let prefer = match dd.kind {
            DialogKind::Confirm if dd.destructive == Some(true) => "cancel",
            DialogKind::Confirm => "ok",
            DialogKind::Details => "cancel",
            DialogKind::OpenUrl | DialogKind::Hardware | DialogKind::Action => "cancel",
        };
        self.focus.prefer(k(format!("dlg:{id}:{prefer}")));
        let mut answer: Option<Value> = None;
        let focus = &mut self.focus;
        overlay(ui, "dialog", 0.62, 0.86, |ui, part| {
            if part == Part::Footer {
                let ok_label = match dd.kind {
                    DialogKind::OpenUrl => "Open in Steam browser".to_owned(),
                    DialogKind::Details => String::new(),
                    _ => dd.ok.clone().unwrap_or_else(|| "OK".into()),
                };
                let cancel_label = match dd.kind {
                    DialogKind::Details | DialogKind::OpenUrl => "Close".to_owned(),
                    _ => dd.cancel.clone().unwrap_or_else(|| "Cancel".into()),
                };
                let c = widgets::button(
                    ui,
                    focus,
                    &k(format!("dlg:{id}:cancel")),
                    &cancel_label,
                    None,
                    Variant::Secondary,
                    true,
                    Legend::a(cancel_label.clone()),
                    false,
                );
                if c.activated {
                    answer = Some(if dd.kind == DialogKind::Details { Value::Null } else { Value::Bool(false) });
                }
                if dd.kind != DialogKind::Details {
                    let danger = dd.destructive == Some(true) || dd.kind == DialogKind::Hardware;
                    let o = widgets::button(
                        ui,
                        focus,
                        &k(format!("dlg:{id}:ok")),
                        &ok_label,
                        None,
                        if danger { Variant::Danger } else { Variant::Primary },
                        true,
                        Legend::a(ok_label.clone()),
                        false,
                    );
                    if o.activated {
                        answer = Some(Value::Bool(true));
                    }
                }
                return;
            }
            widgets::label(ui, &format!("From {}", dd.plugin_name), theme::small(), color::MUTED);
            widgets::label(ui, &dd.title, theme::heading(), color::TEXT);
            if let Some(b) = &dd.body {
                widgets::label(ui, b, theme::body(), color::TEXT);
            }
            for l in dd.lines.iter().flatten() {
                bullet(ui, l);
            }
            if dd.kind == DialogKind::OpenUrl {
                if dd.confirm == Some(true) {
                    widgets::banner(
                        ui,
                        "This opens a web page outside Bathysphere. Check the address before you open it.",
                        color::WARN,
                    );
                }
                if let Some(domain) = &dd.domain {
                    ui.horizontal_wrapped(|ui| {
                        widgets::label(ui, "Site:", theme::body(), color::MUTED);
                        widgets::label(ui, domain, egui::FontId::new(size::HEADING, theme::bold_family()), color::TEXT);
                    });
                }
                if let Some(url) = &dd.url {
                    widgets::label(ui, url, theme::mono(), color::TEXT);
                    ui.horizontal(|ui| {
                        qr(ui, url, 200.0);
                        widgets::label(ui, "Scan to open it on your phone instead.", theme::small(), color::MUTED);
                    });
                }
            }
            if dd.kind == DialogKind::Hardware {
                widgets::label(ui, "This is written by Bathysphere, not by the plugin.", theme::small(), color::MUTED);
            }
            if waiting {
                widgets::label(ui, "Read this first…", theme::small(), color::MUTED);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
        });
        if let Some(v) = answer {
            if !waiting {
                self.answer_dialog(&id, v);
            }
        }
    }

    fn local_dialog_layer(&mut self, ui: &mut Ui) {
        let Some(d) = self.local_dialog.clone() else { return };
        self.focus.prefer(k(if d.destructive || d.ok.is_none() { "ldlg:cancel" } else { "ldlg:ok" }));
        let waiting = d.delay && self.now - d.opened < INPUT_DELAY;
        let mut result: Option<bool> = None;
        let focus = &mut self.focus;
        overlay(ui, "local-dialog", 0.6, 0.8, |ui, part| {
            if part == Part::Body {
                widgets::label(ui, &d.title, theme::heading(), color::TEXT);
                widgets::label(ui, &d.body, theme::body(), color::TEXT);
                for l in &d.lines {
                    bullet(ui, l);
                }
                if waiting {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                return;
            }
            {
                let c = widgets::button(
                    ui,
                    focus,
                    &k("ldlg:cancel"),
                    &d.cancel,
                    None,
                    Variant::Secondary,
                    true,
                    Legend::a(d.cancel.clone()),
                    false,
                );
                if c.activated {
                    result = Some(false);
                }
                if let Some(ok) = &d.ok {
                    let o = widgets::button(
                        ui,
                        focus,
                        &k("ldlg:ok"),
                        ok,
                        None,
                        if d.destructive { Variant::Danger } else { Variant::Primary },
                        true,
                        Legend::a(ok.clone()),
                        false,
                    );
                    if o.activated {
                        result = Some(true);
                    }
                }
            }
        });
        match result {
            Some(true) if !waiting => {
                self.local_dialog = None;
                self.run_local(d.action);
            }
            Some(false) if !waiting => self.local_dialog = None,
            _ => {}
        }
    }

    fn run_local(&mut self, a: LocalAction) {
        match a {
            LocalAction::None => {}
            LocalAction::Uninstall(id, purge) => {
                let mut p = json!({ "id": id });
                if purge {
                    p["purge"] = json!(true);
                }
                self.act("plugin.uninstall", p, "Uninstalling", Refresh::Plugins);
                self.stack.truncate(1);
                self.stack_focus.clear();
            }
            LocalAction::EnableL2 => {
                self.settings.insert("layers.l2".into(), Value::Bool(true));
                self.act(
                    "settings.set",
                    json!({ "key": "layers.l2", "value": true }),
                    "Turning on Steam's stable API",
                    Refresh::Settings,
                );
            }
            LocalAction::SafeModeOn => {
                self.act("safemode.set", json!({ "on": true }), "Restarting in safe mode", Refresh::Settings)
            }
            LocalAction::RestartSteam => self.act("steam.restart", json!({}), "Restarting Steam", Refresh::Settings),
        }
    }

    fn details_layer(&mut self, ui: &mut Ui) {
        let Some((from, d)) = self.details.clone() else { return };
        self.focus.prefer(k("details:close"));
        let mut close = false;
        let focus = &mut self.focus;
        overlay(ui, "details", 0.6, 0.8, |ui, part| {
            if part == Part::Footer {
                close = widgets::button(
                    ui,
                    focus,
                    &k("details:close"),
                    "Close",
                    None,
                    Variant::Secondary,
                    true,
                    Legend::a("Close"),
                    false,
                )
                .activated;
                return;
            }
            if let Some(f) = &from {
                widgets::label(ui, &format!("From {f}"), theme::small(), color::MUTED);
            }
            widgets::label(ui, &d.title, theme::heading(), color::TEXT);
            widgets::label(ui, &d.body, theme::body(), color::TEXT);
            for l in &d.lines {
                bullet(ui, l);
            }
        });
        if close {
            self.details = None;
        }
    }

    /// The Run-this-yourself card (§8.3), built from the installed manifest's instructions as
    /// hostd lists them (with its `runsCode` flags); a tree can only choose which steps show.
    fn card_layer(&mut self, ui: &mut Ui) {
        let Some(card) = self.card.clone() else { return };
        let ins = self
            .plugin(&card.plugin)
            .and_then(|p| p.contributes.instructions.iter().find(|i| i.id == card.id).cloned());
        let name = self.plugin_name(&card.plugin);
        self.focus.prefer(k("card:close"));
        let mut close = false;
        let mut copied: Option<String> = None;
        let focus = &mut self.focus;
        overlay(ui, "card", 0.72, 0.9, |ui, part| {
            if part == Part::Footer {
                close = widgets::button(
                    ui,
                    focus,
                    &k("card:close"),
                    "Close",
                    None,
                    Variant::Secondary,
                    true,
                    Legend::a("Close"),
                    false,
                )
                .activated;
                return;
            }
            let Some(ins) = &ins else {
                widgets::label(ui, "These steps are not available.", theme::body(), color::MUTED);
                return;
            };
            widgets::label(ui, &format!("Run this yourself — from {name}"), theme::small(), color::MUTED);
            widgets::label(ui, &ins.title, theme::heading(), color::TEXT);
            if ins.admin {
                widgets::banner(ui, "Administrator command", color::BAD);
            }
            for (i, s) in ins.steps.iter().enumerate() {
                if !card.steps.is_empty() && !card.steps.contains(&(i as u32)) {
                    continue;
                }
                widgets::label(ui, &format!("{}. {}", i + 1, s.text), theme::body(), color::TEXT);
                if let Some(cmd) = &s.command {
                    if s.runs_code {
                        widgets::banner(ui, "Downloads or runs code", color::BAD);
                    }
                    egui::Frame::new()
                        .fill(color::EXTREME)
                        .corner_radius(CornerRadius::same(size::RADIUS))
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(egui::RichText::new(cmd).font(theme::mono()).color(color::TEXT))
                                    .wrap(),
                            );
                        });
                    if widgets::button(
                        ui,
                        focus,
                        &k(format!("card:copy:{i}")),
                        "Copy",
                        Some("copy"),
                        Variant::Secondary,
                        true,
                        Legend::a("Copy"),
                        false,
                    )
                    .activated
                    {
                        copied = Some(cmd.clone());
                    }
                }
                if let Some(url) = &s.url {
                    ui.horizontal(|ui| {
                        qr(ui, url, 160.0);
                        ui.vertical(|ui| {
                            widgets::label(ui, url, theme::mono(), color::TEXT);
                            if let Some(h) = &s.sha256 {
                                widgets::label(ui, &format!("SHA-256: {h}"), theme::mono(), color::MUTED);
                            }
                        });
                    });
                }
            }
            widgets::label(ui, "Bathysphere never runs these for you.", theme::strong(), color::MUTED);
        });
        if let Some(c) = copied {
            let ctx = ui.ctx().clone();
            self.host_copy(&ctx, &card.plugin, c);
        }
        if close {
            self.card = None;
        }
    }

    fn popup_layer(&mut self, ui: &mut Ui) {
        let Some(p) = self.popup.clone() else { return };
        let mut done = false;
        let mut close_popup = false;
        match p {
            Popup::Select { from, key: _, label, options, value, target } => {
                self.focus.prefer(k(format!("sel:{value}")));
                let mut chosen = None;
                let focus = &mut self.focus;
                overlay(ui, "popup", 0.5, 0.8, |ui, part| {
                    if part == Part::Footer {
                        close_popup |= widgets::button(
                            ui,
                            focus,
                            &k("popup:close"),
                            "Close",
                            None,
                            Variant::Secondary,
                            true,
                            Legend::a("Close"),
                            false,
                        )
                        .activated;
                        return;
                    }
                    widgets::label(ui, &label, theme::heading(), color::TEXT);
                    for o in &options {
                        let mark = if o.value == value { Some("✔") } else { None };
                        if widgets::row(
                            ui,
                            focus,
                            Some(&k(format!("sel:{}", o.value))),
                            None,
                            &o.label,
                            None,
                            mark,
                            None,
                            Legend::a("Choose"),
                        )
                        .activated
                        {
                            chosen = Some(o.value.clone());
                        }
                    }
                });
                if let Some(v) = chosen {
                    done = true;
                    match (&from, &target) {
                        (Some(sref), SelectTarget::Handler(h)) => {
                            self.set_override(sref, &v);
                            self.tree_actions
                                .push((sref.clone(), TreeAction::Event { handler: *h, value: Some(Value::String(v)) }));
                        }
                        (Some(sref), SelectTarget::Setting(key)) => {
                            self.tree_actions.push((
                                sref.clone(),
                                TreeAction::Setting { key: key.clone(), value: Value::String(v) },
                            ));
                        }
                        (None, SelectTarget::Setting(key)) => {
                            if let Some(crate::app::Screen::Plugin(id)) = self.stack.last().cloned() {
                                if let Some(m) = self.plugin_settings.get_mut(&id) {
                                    m.insert(key.clone(), Value::String(v.clone()));
                                }
                                self.req(
                                    "plugin.settings.set",
                                    json!({ "id": id, "key": key, "value": v }),
                                    crate::app::Pending::SettingChange(id.clone(), "Saving the setting".into()),
                                );
                            }
                        }
                        (None, SelectTarget::Handler(_)) => {}
                    }
                }
            }
            Popup::Links { from, links } => {
                let mut chosen = None;
                let focus = &mut self.focus;
                overlay(ui, "popup", 0.6, 0.8, |ui, part| {
                    if part == Part::Footer {
                        close_popup |= widgets::button(
                            ui,
                            focus,
                            &k("popup:close"),
                            "Close",
                            None,
                            Variant::Secondary,
                            true,
                            Legend::a("Close"),
                            false,
                        )
                        .activated;
                        return;
                    }
                    widgets::label(ui, "Open link", theme::heading(), color::TEXT);
                    for (i, (t, h)) in links.iter().enumerate() {
                        if widgets::row(
                            ui,
                            focus,
                            Some(&k(format!("link:{i}"))),
                            Some("🔗"),
                            t,
                            Some(h),
                            None,
                            None,
                            Legend::a("Open"),
                        )
                        .activated
                        {
                            chosen = Some(h.clone());
                        }
                    }
                });
                if let Some(h) = chosen {
                    done = true;
                    self.tree_actions.push((from, TreeAction::Link(h)));
                }
            }
            Popup::Games => {
                let games = self.games.clone();
                let mut chosen = None;
                let focus = &mut self.focus;
                overlay(ui, "popup", 0.55, 0.85, |ui, part| {
                    if part == Part::Footer {
                        close_popup |= widgets::button(
                            ui,
                            focus,
                            &k("popup:close"),
                            "Close",
                            None,
                            Variant::Secondary,
                            true,
                            Legend::a("Close"),
                            false,
                        )
                        .activated;
                        return;
                    }
                    widgets::label(ui, "Choose a game", theme::heading(), color::TEXT);
                    if games.is_empty() {
                        widgets::label(ui, "No installed games were found.", theme::body(), color::MUTED);
                    }
                    for g in &games {
                        if widgets::row(
                            ui,
                            focus,
                            Some(&k(format!("game:{}", g.appid))),
                            Some("🎮"),
                            &g.name,
                            None,
                            None,
                            None,
                            Legend::a("Choose"),
                        )
                        .activated
                        {
                            chosen = Some(g.clone());
                        }
                    }
                });
                if let Some(g) = chosen {
                    self.game = Some(g);
                    done = true;
                }
            }
            Popup::LeaseTarget { knob, plugins } => {
                let mut chosen = None;
                let focus = &mut self.focus;
                overlay(ui, "popup", 0.5, 0.8, |ui, part| {
                    if part == Part::Footer {
                        close_popup |= widgets::button(
                            ui,
                            focus,
                            &k("popup:close"),
                            "Close",
                            None,
                            Variant::Secondary,
                            true,
                            Legend::a("Close"),
                            false,
                        )
                        .activated;
                        return;
                    }
                    widgets::label(ui, &format!("Give {} to", knob.as_str()), theme::heading(), color::TEXT);
                    for (id, name) in &plugins {
                        if widgets::row(
                            ui,
                            focus,
                            Some(&k(format!("lease:{id}"))),
                            None,
                            name,
                            Some(id.as_str()),
                            None,
                            None,
                            Legend::a("Move"),
                        )
                        .activated
                        {
                            chosen = Some(id.clone());
                        }
                    }
                });
                if let Some(id) = chosen {
                    done = true;
                    self.act(
                        "hardware.lease.move",
                        json!({ "knob": knob, "plugin": id }),
                        "Moving the lease",
                        Refresh::Hardware,
                    );
                }
            }
        }
        if done || close_popup {
            self.popup = None;
        }
    }

    /// The new value of a select shows at once.
    fn set_override(&mut self, _sref: &crate::app::SurfaceRef, _v: &str) {
        // The select row reads the plugin's tree; its next tree shows the choice. Nothing to hold.
    }

    fn viewer_layer(&mut self, ui: &mut Ui) {
        let Some(mut v) = self.viewer.clone() else { return };
        let screen = ui.ctx().screen_rect();
        let n = v.items.len().max(1);
        let mut changed = false;
        {
            let rect = screen;
            let resp = ui.interact(rect, Id::new("viewer#bg"), Sense::click());
            ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
            let hit = widgets::hit(
                ui,
                &mut self.focus,
                &k("viewer"),
                rect,
                &resp,
                Legend { a: None, x: None, y: if n > 1 { Some("Close".into()) } else { None } },
                true,
            );
            if let Some(d) = hit.adjust {
                if n > 1 {
                    v.index = if d == crate::input::Dir::Left { (v.index + n - 1) % n } else { (v.index + 1) % n };
                    changed = true;
                }
            }
            if let Some(it) = v.items.get(v.index) {
                let plugin = v.gallery.as_ref().map(|g| g.0.plugin.clone());
                let img = match &plugin {
                    Some(p) => self.media.image(p, &it.src),
                    None => match self.screen() {
                        crate::app::Screen::Plugin(p) => {
                            let p = p.clone();
                            self.media.image(&p, &it.src)
                        }
                        _ => self
                            .modals
                            .last()
                            .map(|m| m.plugin.clone())
                            .map_or(Img::Failed, |p| self.media.image(&p, &it.src)),
                    },
                };
                let area = rect.shrink2(Vec2::new(24.0, 70.0));
                match &img {
                    Img::Ready(tex, size) => {
                        let (r, uv) = crate::tree::fit_rect(area, *size, bathys_proto::ui::ImageFit::Contain);
                        ui.painter().image(*tex, r, uv, Color32::WHITE);
                    }
                    other => crate::tree::paint_image(
                        ui.painter(),
                        area,
                        other,
                        &it.alt,
                        bathys_proto::ui::ImageFit::Contain,
                    ),
                }
                let bar = Rect::from_min_max(egui::pos2(rect.min.x, rect.max.y - 56.0), rect.max);
                ui.painter().rect_filled(bar, 0.0, Color32::from_black_alpha(200));
                let mut hint = it.title.clone().unwrap_or_default();
                if it.video {
                    hint.push_str(if hint.is_empty() { "Video poster" } else { " · video poster" });
                }
                if n > 1 {
                    hint = format!("{hint}   {} / {n}   ⏴ ⏵", v.index + 1);
                }
                hint.push_str("   B Close");
                ui.painter().text(bar.center(), egui::Align2::CENTER_CENTER, hint.trim(), theme::body(), color::TEXT);
            }
            if hit.options {
                self.viewer_close = true;
            }
        }
        if changed {
            if let Some((sref, key, h)) = &v.gallery {
                if let Some(sid) = &sref.sid {
                    if let Some(s) = self.surfaces.get_mut(sid) {
                        if let Some(g) = s.local.galleries.get_mut(key) {
                            g.index = v.index;
                            g.since = self.now;
                        }
                    }
                }
                if let Some(h) = h {
                    self.tree_actions
                        .push((sref.clone(), TreeAction::Event { handler: *h, value: Some(json!(v.index)) }));
                }
            }
        }
        if std::mem::take(&mut self.viewer_close) {
            self.viewer = None;
        } else {
            self.viewer = Some(v);
        }
    }

    fn consent_layer(&mut self, ui: &mut Ui) {
        let Some(c) = self.consents.front().cloned() else { return };
        let id = c.req.consent_id.clone();
        let waiting = self.now - c.opened < INPUT_DELAY;
        let deny_key = k(format!("consent:{id}:deny"));
        let allow_key = k(format!("consent:{id}:allow"));
        self.focus.prefer(deny_key.clone());
        // "Allow" acts only when focus was already on it when this frame's input arrived (§4):
        // a move and an A press that land in the same frame do not allow.
        let allow_focused_before = self.focus_at_frame_start.as_ref() == Some(&allow_key);
        let trusted = matches!(&self.conn, crate::app::Conn::Up(h) if h.trusted);
        let mut answer: Option<bool> = None;
        let mut keep = c.keep_data;
        let icon = c.req.plugin.icon.as_ref().map(|p| self.media.path(p));
        let focus = &mut self.focus;
        overlay(ui, "consent", 0.8, 0.94, |ui, part| {
            if part == Part::Footer {
                let d = widgets::button(
                    ui,
                    focus,
                    &deny_key,
                    "Don't allow",
                    Some("close"),
                    Variant::Secondary,
                    true,
                    Legend::a("Don't allow"),
                    false,
                );
                if d.activated {
                    answer = Some(false);
                }
                // Neither answer is styled as the expected one (§4): "Allow" looks like "Don't
                // allow".
                let a = widgets::button(
                    ui,
                    focus,
                    &allow_key,
                    "Allow",
                    Some("check"),
                    Variant::Secondary,
                    true,
                    Legend::a("Allow"),
                    false,
                );
                // "Allow" takes effect only once focus was on it before this press (§4).
                if a.activated && allow_focused_before {
                    answer = Some(true);
                }
                if waiting {
                    widgets::label(ui, "Read the list first…", theme::small(), color::MUTED);
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                } else if !allow_focused_before {
                    widgets::label(ui, "To allow, move to “Allow” first.", theme::small(), color::MUTED);
                }
                return;
            }
            consent_body(ui, focus, &id, &c.req, icon.as_ref());
            if c.req.replaces_source {
                let keep_line = bathys_proto::consent::entry("keep.data");
                let hit = widgets::toggle_row(
                    ui,
                    focus,
                    &k(format!("consent:{id}:keep")),
                    keep_line.map_or("", |e| e.line.as_str()),
                    keep_line.map(|e| e.prevents.as_str()),
                    keep,
                    true,
                    Legend::a(if keep { "Don't keep" } else { "Keep" }),
                );
                if hit.activated {
                    keep = !keep;
                }
            }
            if !trusted {
                widgets::banner(ui, "This window is not trusted by Bathysphere, so it cannot answer.", color::BAD);
            }
        });
        if let Some(cs) = self.consents.front_mut() {
            cs.keep_data = keep;
        }
        if let Some(a) = answer {
            if !waiting && trusted {
                self.answer_consent(&id, a);
            }
        }
    }

    /// The approval prompt (§12): a full-screen host frame over everything but consent prompts,
    /// with the password typed on [`keyboard`] only.
    fn prompt_layer(&mut self, ui: &mut Ui) {
        let Some(p) = self.prompts.first_mut() else { return };
        let (d, waiting) = (p.d.clone(), self.now - p.opened < INPUT_DELAY);
        let id = d.dialog_id.clone();
        let deny = k(format!("act:{id}:deny"));
        self.focus.prefer(deny.clone());
        ui.painter().rect_filled(ui.ctx().screen_rect(), 0.0, color::BG);
        let lines = d.prompt.unwrap_or_default();
        let u = widgets::untrusted;
        let focus = &mut self.focus;
        let mut answer = None;
        overlay(ui, "approval", 1.0, 1.0, |ui, part| {
            if part == Part::Footer {
                let b = |ui: &mut Ui, focus: &mut _, key: &FocusKey, label: &str, on: bool| {
                    widgets::button(ui, focus, key, label, None, Variant::Secondary, on, Legend::a(label), false)
                        .activated
                };
                if b(ui, focus, &deny, "Don't allow", true) {
                    answer = Some(false);
                }
                if b(ui, focus, &k(format!("act:{id}:allow")), "Allow", !p.password.is_empty()) {
                    answer = Some(true);
                }
                if waiting {
                    widgets::label(ui, "Read this first…", theme::small(), color::MUTED);
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                return;
            }
            // The host's heading: the plugin's title is in the approval.admin line (§12).
            widgets::label(ui, "Allow an admin action?", theme::title(), color::TEXT);
            widgets::label(ui, &format!("“{}” · {}", u(&d.plugin_name), d.plugin), theme::body(), color::MUTED);
            for (i, l) in lines
                .iter()
                .enumerate()
                .filter(|(_, l)| !matches!(l.id.as_str(), "approval.everyone" | "approval.no-password"))
            {
                let text = l.text(u);
                widgets::readable(ui, focus, &k(format!("act:{id}:line{i}")), |ui| match l.id.as_str() {
                    "source.local" => widgets::banner(ui, &text, color::WARN),
                    _ => bullet(ui, &text),
                });
            }
            let dots = "•".repeat(p.password.chars().count());
            egui::Frame::new()
                .fill(color::extreme())
                .corner_radius(CornerRadius::same(size::RADIUS))
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    widgets::label(
                        ui,
                        if dots.is_empty() { "Type it with the keys below" } else { &dots },
                        theme::body(),
                        color::TEXT,
                    );
                });
            let no_pw = bathys_proto::consent::entry("approval.no-password").map_or("", |e| e.line.as_str());
            widgets::label(ui, no_pw, theme::small(), color::MUTED);
            if let Some(l) = lines.iter().find(|l| l.id == "approval.everyone") {
                let legend = Legend::a(if p.everyone { "Only me" } else { "Everyone" });
                if widgets::toggle_row(
                    ui,
                    focus,
                    &k(format!("act:{id}:everyone")),
                    &l.text(u),
                    None,
                    p.everyone,
                    true,
                    legend,
                )
                .activated
                {
                    p.everyone = !p.everyone;
                }
            }
            keyboard(ui, focus, &id, p);
        });
        if let Some(a) = answer.filter(|_| !waiting) {
            self.answer_prompt(a);
        }
    }

    fn toast_layer(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let screen = ctx.screen_rect();
        let w = (screen.width() * 0.36).clamp(300.0, 520.0);
        let toasts: Vec<_> = self.toasts.iter().rev().take(3).rev().cloned().collect();
        egui::Area::new(Id::new("toasts"))
            .order(Order::Middle)
            .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-20.0, -(size::FOOTER + 16.0)))
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_width(w);
                for t in toasts {
                    egui::Frame::new()
                        .fill(if t.error {
                            theme::tone_fill(Some(bathys_proto::ui::Tone::Bad))
                        } else {
                            color::SURFACE_HI
                        })
                        .stroke(Stroke::new(2.0_f32, if t.error { color::BAD } else { color::ACCENT }))
                        .corner_radius(CornerRadius::same(size::RADIUS))
                        .inner_margin(egui::Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_width(w - 28.0);
                            ui.horizontal(|ui| {
                                if let Some(p) = &t.plugin {
                                    let icon = self
                                        .plugins
                                        .iter()
                                        .find(|e| &e.id == p)
                                        .and_then(crate::screens::plugin_icon)
                                        .map(str::to_owned);
                                    if let Some(icon) = icon {
                                        let img = self.media.path(&icon);
                                        let (r, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                                        crate::tree::paint_image(
                                            ui.painter(),
                                            r,
                                            &img,
                                            "",
                                            bathys_proto::ui::ImageFit::Contain,
                                        );
                                    }
                                }
                                widgets::label(ui, &t.from, theme::small(), color::MUTED);
                            });
                            widgets::label(ui, &t.title, theme::strong(), color::TEXT);
                            if let Some(b) = &t.body {
                                widgets::label(ui, b, theme::body(), color::TEXT);
                            }
                        });
                    ui.add_space(8.0);
                }
            });
    }
}

/// A consent field in plain words (update banner).
pub fn field_words(f: bathys_proto::manifest::ConsentField) -> &'static str {
    use bathys_proto::manifest::ConsentField as F;
    match f {
        F::Network => "servers",
        F::Media => "media servers",
        F::Events => "what starts it",
        F::Background => "running in the background",
        F::LaunchOptions => "launch options",
        F::HomeRead => "files in your home folder",
        F::EnvRead => "environment variables",
        F::UserUnits => "user services",
        F::SystemRead => "system files",
        F::Instructions => "steps to run yourself",
        // Phase D, in the words of their §4.1 lines.
        F::Backend => "a background program",
        F::Programs => "programs it starts",
        F::Actions => "admin actions",
        F::SteamWrites => "changes in Steam",
        F::Routes => "pages in Steam",
    }
}

/// Home's own on-screen keyboard for the approval password (§12; never Steam's): every printable
/// ASCII character, US layout, with a sticky Shift.
fn keyboard(ui: &mut Ui, focus: &mut crate::focus::FocusEngine, id: &str, p: &mut crate::app::ActionPrompt) {
    const KEYS: [[&str; 4]; 2] = [
        ["1234567890-=", "qwertyuiop[]", "asdfghjkl;'\\", "zxcvbnm,./`"],
        ["!@#$%^&*()_+", "QWERTYUIOP{}", "ASDFGHJKL:\"|", "ZXCVBNM<>?~"],
    ];
    let gap = ui.spacing().item_spacing.x;
    let w = ((ui.available_width() + gap) / 12.0 - gap).min(90.0);
    let mut key = |ui: &mut Ui, n: String, label: &str, w: f32| {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, size::CONTROL), Sense::click());
        let h = widgets::hit(ui, focus, &k(format!("act:{id}:{n}")), rect, &resp, Legend::a("Type"), false);
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(size::RADIUS),
            if h.hovered { color::SURFACE_HI } else { color::SURFACE },
        );
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, theme::body(), color::TEXT);
        if h.focused {
            widgets::ring(ui.painter(), rect);
        }
        h.activated
    };
    for (r, row) in KEYS[usize::from(p.shift)].iter().enumerate() {
        ui.horizontal(|ui| {
            for (i, c) in row.chars().enumerate() {
                if key(ui, format!("k{r}:{i}"), &c.to_string(), w) && p.password.len() < crate::app::MAX_PASSWORD {
                    p.password.push(c);
                }
            }
        });
    }
    ui.horizontal(|ui| {
        if key(ui, "shift".into(), if p.shift { "SHIFT" } else { "Shift" }, w * 2.0 + gap) {
            p.shift = !p.shift;
        }
        if key(ui, "space".into(), "Space", w * 6.0 + gap * 5.0) && p.password.len() < crate::app::MAX_PASSWORD {
            p.password.push(' ');
        }
        if key(ui, "back".into(), "Delete", w * 2.0 + gap) {
            p.password.pop();
        }
    });
}

fn consent_body(ui: &mut Ui, focus: &mut crate::focus::FocusEngine, id: &str, r: &ConsentRequest, icon: Option<&Img>) {
    ui.horizontal(|ui| {
        if let Some(img) = icon {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
            crate::tree::paint_image(ui.painter(), rect, img, "", bathys_proto::ui::ImageFit::Contain);
        }
        ui.vertical(|ui| {
            let u = widgets::untrusted;
            let verb = if r.update.is_some() { "Update" } else { "Install" };
            widgets::label(ui, &format!("{verb} “{}”?", u(&r.plugin.name)), theme::title(), color::TEXT);
            widgets::label(
                ui,
                &format!(
                    "{} · version {} · by {}",
                    u(r.plugin.id.as_str()),
                    u(&r.plugin.version),
                    // Plugin-written names, in quotes: an author line cannot pass for the host's.
                    r.plugin.authors.iter().map(|a| format!("“{}”", u(a))).collect::<Vec<_>>().join(", ")
                ),
                theme::small(),
                color::MUTED,
            );
        });
    });
    if let Some(scripts) = widgets::mixed_scripts(&r.plugin.name) {
        widgets::banner(
            ui,
            &format!(
                "⚠  This name mixes letters from different alphabets ({}). Look-alike letters can imitate another name; check the id above.",
                scripts.join(", ")
            ),
            color::WARN,
        );
    }
    widgets::robustness_pill(ui, r.robustness);
    // The plugin's own words, in a box with the host's label, so they cannot pass for the host's.
    egui::Frame::new()
        .fill(color::BG)
        .stroke(Stroke::new(1.0_f32, color::SURFACE_HI))
        .corner_radius(CornerRadius::same(size::RADIUS))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::label(ui, "The plugin describes itself:", theme::small(), color::MUTED);
            widgets::label(ui, &widgets::untrusted(&r.plugin.description), theme::body(), color::TEXT);
        });
    if let Some(u) = &r.update {
        let mut s = format!("Updating from {}.", widgets::untrusted(&u.from));
        if !u.added_permissions.is_empty() {
            s.push_str(&format!(
                " New: {}.",
                u.added_permissions.iter().map(|p| p.description()).collect::<Vec<_>>().join("; ")
            ));
        }
        if !u.changed.is_empty() {
            s.push_str(&format!(
                " Changed: {}.",
                u.changed.iter().map(|c| field_words(*c)).collect::<Vec<_>>().join(", ")
            ));
        }
        widgets::banner(ui, &s, color::ACCENT);
    }
    // The prompt is hostd's lines (§4.1), every value escaped; each is a readable stop, so the D-pad scrolls through
    // them. The source lines and steps for admins or that run code are drawn as warnings; `keep.data` is the toggle.
    for (i, l) in r.lines.iter().enumerate().filter(|(_, l)| l.id != "keep.data") {
        let text = l.text(widgets::untrusted);
        widgets::readable(ui, focus, &k(format!("consent:{id}:line{i}")), |ui| match l.id.as_str() {
            "source.local" | "source.replaces" | "fork.local" => widgets::banner(ui, &text, color::WARN),
            "prompt.can" => {
                widgets::label(ui, &text, theme::heading(), color::TEXT);
            }
            "instructions.admin" | "instructions.code" => {
                widgets::label(ui, &format!("•  {text}"), theme::body(), color::WARN);
            }
            _ => bullet(ui, &text),
        });
    }
    widgets::label(ui, "Consent is all or nothing. You can uninstall it at any time.", theme::small(), color::MUTED);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_alike_names_are_flagged() {
        assert_eq!(widgets::mixed_scripts("\u{412}athysphere"), Some(vec!["Cyrillic", "Latin"]));
        assert_eq!(widgets::mixed_scripts("P\u{430}yPal Helper"), Some(vec!["Latin", "Cyrillic"]));
        assert_eq!(widgets::mixed_scripts("\u{3a4}ext \u{3b1}"), Some(vec!["Greek", "Latin"]));
        assert_eq!(widgets::mixed_scripts("Battery Notes 2"), None);
        assert_eq!(widgets::mixed_scripts("Заметки"), None, "one alphabet is fine");
        assert_eq!(widgets::mixed_scripts("Notes 日本語"), None, "CJK next to Latin is not a look-alike");
        assert_eq!(widgets::mixed_scripts("Crème brûlée"), None);
    }

    #[test]
    fn update_fields_are_in_plain_words() {
        assert_eq!(field_words(bathys_proto::manifest::ConsentField::HomeRead), "files in your home folder");
        assert_eq!(widgets::untrusted("a\nb\u{2028}c\u{9b}d"), "a\\u{a}b\\u{2028}c\\u{9b}d");
        assert_eq!(widgets::untrusted("Café Ünïcode 日本"), "Café Ünïcode 日本", "letters stay");
    }
}
