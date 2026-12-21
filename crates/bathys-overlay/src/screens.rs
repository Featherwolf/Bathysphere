// SPDX-License-Identifier: GPL-2.0-or-later
//! Host screens (SPEC §8.3): plugin list, plugin page (panels, game-page sections for the
//! current game or a picked one, Quick Access tabs, commands, settings form, Run-this-yourself
//! cards, about), store, updates, host settings, hardware, health and the tester screens.

use bathys_proto::api::{CdpBind, PluginEntry, PluginState};
use bathys_proto::hardware::Knob;
use bathys_proto::layers::SurfaceStatus;
use bathys_proto::manifest::{PluginId, SettingDef, Surface, SurfaceKind};
use eframe::egui::{self, Color32, Ui, Vec2};
use serde_json::{json, Value};

use crate::app::{
    App, Conn, LocalAction, LocalDialog, Pending, PluginTab, Popup, Refresh, Screen, Section, SurfaceId, SurfaceRef,
};
use crate::focus::{layer, FocusKey, Legend};
use crate::theme::{self, color, size};
use crate::tree::{Env, TreeAction};
use crate::widgets::{self, TextOutcome, Variant};

fn k(s: impl Into<String>) -> FocusKey {
    FocusKey::new(s)
}

fn h1(ui: &mut Ui, t: &str) {
    widgets::label(ui, t, theme::title(), color::TEXT);
}

fn h2(ui: &mut Ui, t: &str) {
    ui.add_space(6.0);
    widgets::label(ui, t, theme::heading(), color::TEXT);
}

fn muted(ui: &mut Ui, t: &str) {
    widgets::label(ui, t, theme::body(), color::MUTED);
}

fn kv(ui: &mut Ui, key: &str, value: &str) {
    ui.horizontal_wrapped(|ui| {
        widgets::label(ui, key, theme::body(), color::MUTED);
        widgets::label(ui, value, theme::strong(), color::TEXT);
    });
}

/// The path hostd serves a plugin's re-encoded manifest icon at (`plugins.list` `icon`), if it is
/// a plain `/plugin-assets/` path (package paths use only `[A-Za-z0-9._-]` segments).
pub(crate) fn plugin_icon(p: &PluginEntry) -> Option<&str> {
    p.icon.as_deref().filter(|i| {
        i.strip_prefix("/plugin-assets/").is_some_and(|rest| {
            !rest.is_empty()
                && rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
                && !rest.split('/').any(|s| s.is_empty() || s == "." || s == "..")
        })
    })
}

fn state_label(s: PluginState) -> (&'static str, Color32) {
    match s {
        PluginState::Running => ("Running", color::GOOD),
        PluginState::Stopped => ("Idle", color::MUTED),
        PluginState::Crashed => ("Crashed, restarting", color::WARN),
        PluginState::Suspended => ("Suspended after repeated crashes", color::BAD),
        PluginState::Revoked => ("Revoked by the catalog", color::BAD),
    }
}

fn surface_label(k: SurfaceKind) -> &'static str {
    match k {
        SurfaceKind::Panel => "Panel",
        SurfaceKind::GamePageSection => "Game page",
        SurfaceKind::StorePageSection => "Store page",
        SurfaceKind::QuickAccessTab => "Quick Access tab",
        SurfaceKind::Route => "Page in Steam",
    }
}

fn status_color(s: SurfaceStatus) -> Color32 {
    match s {
        SurfaceStatus::Works => color::GOOD,
        SurfaceStatus::Paused => color::WARN,
        SurfaceStatus::Unavailable => color::MUTED,
    }
}

impl App {
    /// Draw the whole window.
    pub(crate) fn draw(&mut self, ctx: &egui::Context) {
        if !self.shown {
            // Hidden overlay: nothing to lay out; keep egui's frame minimal.
            egui::CentralPanel::default().frame(egui::Frame::new().fill(color::BG)).show(ctx, |_| {});
            return;
        }
        self.focus.set_layer(layer::BASE);
        let legend = self.last_legend.clone();
        egui::TopBottomPanel::bottom("legend")
            .exact_height(size::FOOTER)
            .frame(egui::Frame::new().fill(color::CHROME).inner_margin(egui::Margin::symmetric(20, 6)))
            .show(ctx, |ui| self.footer(ui, legend.as_ref()));
        let page = match self.screen() {
            Screen::Route(plugin, _) => Some(plugin.clone()),
            _ => None,
        };
        egui::TopBottomPanel::top("header")
            .exact_height(58.0)
            .frame(egui::Frame::new().fill(color::CHROME).inner_margin(egui::Margin::symmetric(20, 8)))
            .show(ctx, |ui| match &page {
                Some(plugin) => self.route_bar(ui, plugin),
                None => self.header(ui),
            });
        if page.is_none() {
            egui::SidePanel::left("rail")
                .exact_width(size::RAIL)
                .resizable(false)
                .frame(egui::Frame::new().fill(color::CHROME).inner_margin(egui::Margin::same(12)))
                .show(ctx, |ui| self.rail(ui));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(color::BG).inner_margin(egui::Margin::same(size::PAD as i8)))
            .show(ctx, |ui| {
                let id = format!("{:?}", self.screen());
                egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_width(ui.available_width() - 12.0);
                    ui.spacing_mut().item_spacing.y = 12.0;
                    let screen = self.screen().clone();
                    match screen {
                        Screen::Section(Section::Plugins) => self.plugins_screen(ui),
                        Screen::Section(Section::Store) => self.store_screen(ui),
                        Screen::Section(Section::Updates) => self.updates_screen(ui),
                        Screen::Section(Section::Settings) => self.settings_screen(ui),
                        Screen::Section(Section::Hardware) => self.hardware_screen(ui),
                        Screen::Section(Section::Health) => self.health_screen(ui),
                        Screen::Section(Section::Tester) => self.tester_screen(ui),
                        Screen::Plugin(id) => self.plugin_screen(ui, &id),
                        Screen::StoreEntry(id) => self.store_entry_screen(ui, &id),
                        Screen::KeyTest => self.key_test_screen(ui),
                        Screen::Route(plugin, id) => self.route_screen(ui, &plugin, &id),
                    }
                    ui.add_space(40.0);
                });
            });
        if let Some(f) = self.content_focus {
            if self.frames > f {
                let first = self
                    .focus
                    .items()
                    .iter()
                    .find(|i| i.layer == layer::BASE && !i.key.0.starts_with("rail:"))
                    .map(|i| i.key.clone());
                if let Some(k) = first {
                    self.focus.focus(k);
                    self.content_focus = None;
                } else if self.frames > f + 30 {
                    self.content_focus = None;
                }
            }
        }
        self.layers(ctx);
        self.last_legend = self.focus.legend().cloned();
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            let title = match self.screen() {
                Screen::Plugin(id) | Screen::Route(id, _) => self.plugin_name(id),
                Screen::StoreEntry(_) => "Store".to_owned(),
                Screen::KeyTest => "Key test".to_owned(),
                Screen::Section(s) => s.label().to_owned(),
            };
            widgets::label(ui, "Bathysphere", theme::strong(), color::ACCENT);
            widgets::label(ui, &format!("  {title}"), theme::strong(), color::TEXT);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                match &self.conn {
                    Conn::Up(_) => {
                        widgets::pill(
                            ui,
                            "Connected",
                            color::GOOD,
                            theme::tone_fill(Some(bathys_proto::ui::Tone::Good)),
                        );
                    }
                    Conn::Connecting => {
                        widgets::pill(ui, "Connecting…", color::MUTED, color::SURFACE);
                    }
                    Conn::Down(_) => {
                        widgets::pill(
                            ui,
                            "Bathysphere is not running — retrying",
                            color::BAD,
                            theme::tone_fill(Some(bathys_proto::ui::Tone::Bad)),
                        );
                    }
                }
                if self.health.as_ref().is_some_and(|h| h.safe_mode) {
                    widgets::pill(ui, "Safe mode", color::WARN, theme::tone_fill(Some(bathys_proto::ui::Tone::Warn)));
                }
            });
        });
    }

    fn footer(&mut self, ui: &mut Ui, legend: Option<&Legend>) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            let item = |ui: &mut Ui, b: &str, c: Color32, t: &str| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 15.0, c);
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, b, theme::strong(), color::ON_ACCENT);
                    widgets::label(ui, t, theme::body(), color::TEXT);
                });
            };
            if let Some(l) = legend {
                if let Some(a) = &l.a {
                    item(ui, "A", color::GOOD, a);
                }
            }
            let back = if self.mode() == crate::args::Mode::Overlay
                && self.stack.len() == 1
                && self.focus.top_layer() == layer::BASE
            {
                "Close"
            } else {
                "Back"
            };
            item(ui, "B", color::BAD, back);
            if let Some(l) = legend {
                if let Some(x) = &l.x {
                    item(ui, "X", color::ACCENT, x);
                }
                if let Some(y) = &l.y {
                    item(ui, "Y", color::WARN, y);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::label(ui, "LB / RB  Switch tabs", theme::small(), color::MUTED);
            });
        });
    }

    fn rail(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add_space(4.0);
        for s in self.sections() {
            let key = k(format!("rail:{}", s.label()));
            let selected = self.section == s;
            let w = ui.available_width();
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, size::CONTROL), egui::Sense::click());
            let hit = widgets::hit(ui, &mut self.focus, &key, rect, &resp, Legend::a("Open"), false);
            let p = ui.painter();
            if selected {
                p.rect_filled(rect, egui::CornerRadius::same(size::RADIUS), color::SURFACE_HI);
                p.rect_filled(
                    egui::Rect::from_min_size(rect.min, Vec2::new(5.0, rect.height())),
                    egui::CornerRadius::same(2),
                    color::ACCENT,
                );
            }
            p.text(
                rect.left_center() + Vec2::new(18.0, 0.0),
                egui::Align2::LEFT_CENTER,
                theme::icon_glyph(s.icon()),
                theme::body(),
                color::MUTED,
            );
            p.text(
                rect.left_center() + Vec2::new(56.0, 0.0),
                egui::Align2::LEFT_CENTER,
                s.label(),
                theme::body(),
                color::TEXT,
            );
            if hit.focused {
                widgets::ring(p, rect);
            }
            if hit.activated {
                self.go_section(s);
            }
        }
    }

    fn not_connected(&mut self, ui: &mut Ui) -> bool {
        if let Conn::Down(why) = &self.conn {
            let why = why.clone();
            widgets::banner(
                ui,
                "Bathysphere (hostd) is not reachable. It starts with Game Mode; this window retries on its own.",
                color::WARN,
            );
            muted(ui, &why);
            return true;
        }
        false
    }

    // -----------------------------------------------------------------------------------------
    // Plugins
    // -----------------------------------------------------------------------------------------

    fn plugins_screen(&mut self, ui: &mut Ui) {
        h1(ui, "Plugins");
        self.not_connected(ui);
        if self.plugins.is_empty() {
            muted(ui, if self.plugins_loaded { "No plugins are installed yet." } else { "Loading…" });
            if self.settings.get("developerMode") == Some(&Value::Bool(true)) {
                muted(ui, "Developer mode is on: install a local package from Settings.");
            }
            return;
        }
        let plugins = self.plugins.clone();
        for p in &plugins {
            self.plugin_row(ui, p);
        }
    }

    fn plugin_row(&mut self, ui: &mut Ui, p: &PluginEntry) {
        let key = k(format!("plug:{}", p.id));
        let (state, state_c) = state_label(p.state);
        let sub = format!(
            "{} · {}{}",
            p.robustness.label(),
            if p.enabled { state } else { "Disabled" },
            if p.source == bathys_proto::api::PackageSource::File { " · Local package" } else { "" }
        );
        let icon = plugin_icon(p);
        let resp = egui::Frame::new().show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(path) = icon {
                    let img = self.media.path(path);
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(56.0), egui::Sense::hover());
                    crate::tree::paint_image(ui.painter(), r, &img, "", bathys_proto::ui::ImageFit::Contain);
                }
                let hit = widgets::row(
                    ui,
                    &mut self.focus,
                    Some(&key),
                    None,
                    &format!("{}  {}", p.name, p.version),
                    Some(&sub),
                    None,
                    Some(if p.enabled { state_c } else { color::MUTED }),
                    Legend::a("Open"),
                );
                if hit.activated {
                    self.open_plugin(&p.id);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.add_space(8.0);
                widgets::robustness_pill(ui, p.robustness);
                if p.shim_calls_suspended {
                    widgets::pill(ui, "Steam functions paused", color::WARN, color::SURFACE);
                }
                for s in &p.surfaces {
                    widgets::pill(
                        ui,
                        &format!("{} “{}”: {}", surface_label(s.surface), s.title, s.status.label()),
                        status_color(s.status),
                        color::SURFACE,
                    );
                }
            });
        });
        let _ = resp;
        ui.add_space(4.0);
    }

    pub(crate) fn open_plugin(&mut self, id: &PluginId) {
        self.req("plugin.settings.get", json!({ "id": id }), Pending::PluginSettings(id.clone()));
        self.req("plugin.logs", json!({ "id": id, "lines": 50 }), Pending::Logs(id.clone()));
        // Without the helper this is ENOTSUP, and the page shows no approvals (§12).
        self.req("actions.list", json!({ "plugin": id }), Pending::Approvals(id.clone()));
        self.push(Screen::Plugin(id.clone()));
    }

    fn plugin_tabs(&self, p: &PluginEntry) -> Vec<PluginTab> {
        let c = &p.contributes;
        let mut tabs = Vec::new();
        if !c.panels.is_empty() {
            tabs.push(PluginTab::Panels);
        }
        if !c.game_page_sections.is_empty() {
            tabs.push(PluginTab::Game);
        }
        if !c.quick_access_tabs.is_empty() {
            tabs.push(PluginTab::QuickAccess);
        }
        if !c.routes.is_empty() {
            tabs.push(PluginTab::Pages);
        }
        if !c.commands.is_empty() {
            tabs.push(PluginTab::Commands);
        }
        if !p.settings.is_empty() {
            tabs.push(PluginTab::Settings);
        }
        if !c.instructions.is_empty() {
            tabs.push(PluginTab::Instructions);
        }
        tabs.push(PluginTab::About);
        tabs
    }

    fn plugin_screen(&mut self, ui: &mut Ui, id: &PluginId) {
        let Some(p) = self.plugin(id).cloned() else {
            h1(ui, "Plugin");
            muted(ui, "This plugin is no longer installed.");
            return;
        };
        ui.horizontal_wrapped(|ui| {
            h1(ui, &p.name);
            widgets::label(ui, &p.version, theme::body(), color::MUTED);
            widgets::robustness_pill(ui, p.robustness);
            let (s, c) = state_label(p.state);
            widgets::pill(ui, if p.enabled { s } else { "Disabled" }, c, color::SURFACE);
        });
        if !p.enabled {
            widgets::banner(ui, "This plugin is disabled. Turn it on in About.", color::WARN);
        }
        if p.shim_calls_suspended {
            self.steam_functions_paused(ui, &p);
        }
        let tabs = self.plugin_tabs(&p);
        let gk = format!("ptabs:{id}");
        self.focus.begin_group(gk.clone());
        let cur = self.plugin_tab.get(id).copied().filter(|t| tabs.contains(t)).unwrap_or(tabs[0]);
        let idx = tabs.iter().position(|t| *t == cur).unwrap_or(0);
        let mut new_idx = None;
        if let Some(d) = self.focus.take_tab_switch(&gk) {
            new_idx = Some(((idx as i64 + i64::from(d)).rem_euclid(tabs.len() as i64)) as usize);
        }
        let labels: Vec<&str> = tabs.iter().map(|t| t.label()).collect();
        let hit = host_tabs(ui, &mut self.focus, &k(gk.clone()), &labels, idx, &mut new_idx);
        if let Some(d) = hit.adjust {
            let delta = if d == crate::input::Dir::Left { -1 } else { 1 };
            new_idx = Some(((idx as i64 + delta).rem_euclid(tabs.len() as i64)) as usize);
        }
        if let Some(i) = new_idx {
            self.plugin_tab.insert(id.clone(), tabs[i]);
        }
        let cur = tabs[new_idx.unwrap_or(idx)];
        ui.add_space(6.0);
        match cur {
            PluginTab::Panels => {
                let ids: Vec<(String, String)> =
                    p.contributes.panels.iter().map(|x| (x.id.clone(), x.title.clone())).collect();
                self.surface_picker(ui, &p, SurfaceKind::Panel, &ids, None);
            }
            PluginTab::QuickAccess => {
                let ids: Vec<(String, String)> =
                    p.contributes.quick_access_tabs.iter().map(|x| (x.id.clone(), x.title.clone())).collect();
                self.surface_picker(ui, &p, SurfaceKind::QuickAccessTab, &ids, None);
            }
            PluginTab::Game => self.game_tab(ui, &p),
            PluginTab::Pages => {
                for r in p.contributes.routes.clone() {
                    let key = k(format!("route:{}:{}", p.id, r.id));
                    let hit = widgets::button(
                        ui,
                        &mut self.focus,
                        &key,
                        &r.title,
                        None,
                        Variant::Secondary,
                        p.enabled,
                        Legend::a("Open"),
                        true,
                    );
                    if hit.activated && p.enabled {
                        self.push(Screen::Route(p.id.clone(), r.id.clone()));
                    }
                }
            }
            PluginTab::Commands => {
                muted(ui, "Commands run in the plugin; the current game is passed along.");
                for c in p.contributes.commands.clone() {
                    let hit = widgets::button(
                        ui,
                        &mut self.focus,
                        &k(format!("cmd:{}:{}", p.id, c.id)),
                        &c.title,
                        None,
                        Variant::Secondary,
                        p.enabled,
                        Legend::a("Run"),
                        false,
                    );
                    if hit.activated {
                        self.act(
                            "command.run",
                            json!({ "plugin": p.id, "id": c.id }),
                            &format!("“{}”", c.title),
                            Refresh::None,
                        );
                    }
                }
            }
            PluginTab::Settings => self.plugin_settings_form(ui, &p),
            PluginTab::Instructions => {
                muted(ui, "Steps the plugin asks you to do yourself. Bathysphere never runs these for you.");
                for ins in p.contributes.instructions.clone() {
                    let label = if ins.admin { format!("{}  (Administrator)", ins.title) } else { ins.title.clone() };
                    let hit = widgets::button(
                        ui,
                        &mut self.focus,
                        &k(format!("ins:{}:{}", p.id, ins.id)),
                        &label,
                        Some("terminal"),
                        Variant::Secondary,
                        true,
                        Legend::a("Show steps"),
                        true,
                    );
                    if hit.activated {
                        self.card = Some(crate::app::InstructionsCard {
                            plugin: p.id.clone(),
                            id: ins.id.clone(),
                            steps: Vec::new(),
                        });
                    }
                }
            }
            PluginTab::About => self.about_tab(ui, &p),
        }
        self.focus.end_group();
    }

    /// The crash breaker paused this plugin's `steam.call` and `steam.store.get` (§4): say so,
    /// and offer "Re-enable Steam functions", which sends `plugin.enable` for the enabled plugin.
    fn steam_functions_paused(&mut self, ui: &mut Ui, p: &PluginEntry) {
        widgets::banner(
            ui,
            "Steam stopped while this plugin was using one of Steam's functions, so Bathysphere paused its Steam functions. Its other features keep working.",
            color::WARN,
        );
        let hit = widgets::button(
            ui,
            &mut self.focus,
            &k(format!("shimresume:{}", p.id)),
            "Re-enable Steam functions",
            Some("refresh"),
            Variant::Secondary,
            p.enabled,
            Legend::a("Re-enable"),
            false,
        );
        if hit.activated && p.enabled {
            self.act("plugin.enable", json!({ "id": p.id }), "Re-enabling Steam functions", Refresh::Plugins);
        }
    }

    fn surface_picker(
        &mut self,
        ui: &mut Ui,
        p: &PluginEntry,
        kind: SurfaceKind,
        ids: &[(String, String)],
        appid: Option<u32>,
    ) {
        if ids.is_empty() {
            return;
        }
        let ck = (p.id.clone(), kind);
        let mut chosen = self
            .chosen
            .get(&ck)
            .cloned()
            .filter(|c| ids.iter().any(|(i, _)| i == c))
            .unwrap_or_else(|| ids[0].0.clone());
        if ids.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                for (i, t) in ids {
                    let sel = *i == chosen;
                    let hit = widgets::button(
                        ui,
                        &mut self.focus,
                        &k(format!("pick:{}:{kind}:{i}", p.id)),
                        t,
                        None,
                        if sel { Variant::Primary } else { Variant::Secondary },
                        true,
                        Legend::a("Show"),
                        false,
                    );
                    if hit.activated {
                        chosen = i.clone();
                    }
                }
            });
            self.chosen.insert(ck, chosen.clone());
        }
        let status = p.surfaces.iter().find(|s| s.surface == kind && s.id == chosen).map(|s| s.status);
        if kind != SurfaceKind::Panel {
            if let Some(s) = status.filter(|s| *s != SurfaceStatus::Works) {
                muted(ui, &format!("Inside Steam: {}. It works here as always.", s.label()));
            }
        }
        if !p.enabled {
            return;
        }
        let sid = SurfaceId { plugin: p.id.clone(), surface: kind, id: chosen, appid };
        self.draw_surface(ui, &sid);
    }

    fn game_tab(&mut self, ui: &mut Ui, p: &PluginEntry) {
        if !self.games_loaded {
            self.games_loaded = true;
            if let Some(home) = self.cfg.home_dir.clone() {
                let (cur, list) = crate::home::games(&home, self.cfg.home_appid);
                self.game = self.game.clone().or(cur);
                self.games = list;
            }
        }
        ui.horizontal_wrapped(|ui| {
            match &self.game {
                Some(g) => widgets::label(ui, &format!("Game: {}", g.name), theme::strong(), color::TEXT),
                None => widgets::label(ui, "No game is running. Choose one:", theme::body(), color::MUTED),
            };
            let hit = widgets::button(
                ui,
                &mut self.focus,
                &k(format!("gamepick:{}", p.id)),
                "Choose a game",
                Some("gamepad"),
                Variant::Secondary,
                true,
                Legend::a("Choose"),
                false,
            );
            if hit.activated {
                self.popup = Some(Popup::Games);
            }
        });
        let Some(appid) = self.game.as_ref().map(|g| g.appid) else {
            if self.games.is_empty() {
                muted(ui, "No installed games were found in Steam's library folders.");
            }
            return;
        };
        let ids: Vec<(String, String)> =
            p.contributes.game_page_sections.iter().map(|x| (x.id.clone(), x.title.clone())).collect();
        self.surface_picker(ui, p, SurfaceKind::GamePageSection, &ids, Some(appid));
    }

    /// The bar over a route page (§7.3, §8.3): the plugin's icon, its name and "Bathysphere plugin",
    /// drawn by Home where the page cannot reach.
    fn route_bar(&mut self, ui: &mut Ui, plugin: &PluginId) {
        let icon = self.plugin(plugin).and_then(plugin_icon).map(str::to_owned);
        let name = self.plugin_name(plugin);
        ui.horizontal_centered(|ui| {
            if let Some(path) = icon {
                let img = self.media.path(&path);
                let (r, _) = ui.allocate_exact_size(Vec2::splat(36.0), egui::Sense::hover());
                crate::tree::paint_image(ui.painter(), r, &img, "", bathys_proto::ui::ImageFit::Contain);
            }
            widgets::label(ui, &name, theme::strong(), color::TEXT);
            widgets::label(ui, "  Bathysphere plugin", theme::body(), color::MUTED);
        });
    }

    /// A route page: the plugin's `route` surface, full screen under the bar; B goes back.
    fn route_screen(&mut self, ui: &mut Ui, plugin: &PluginId, id: &str) {
        match self.plugin(plugin) {
            Some(p) if p.enabled && p.contributes.routes.iter().any(|r| r.id == id) => {
                let sid =
                    SurfaceId { plugin: plugin.clone(), surface: SurfaceKind::Route, id: id.to_owned(), appid: None };
                self.draw_surface(ui, &sid);
            }
            _ => muted(ui, "This page is no longer available."),
        }
    }

    /// Draw a plugin surface instance (opening it if needed).
    pub(crate) fn draw_surface(&mut self, ui: &mut Ui, sid: &SurfaceId) {
        self.want_surface(sid);
        let instructions = self.plugin(&sid.plugin).map(|p| p.contributes.instructions.clone()).unwrap_or_default();
        let links = self.plugin(&sid.plugin).is_some_and(|p| p.granted.contains(&bathys_proto::Permission::UiOpenUrl));
        let viewport = ui.ctx().screen_rect().size();
        let now = self.now;
        let Some(s) = self.surfaces.get_mut(sid) else { return };
        if let Some(e) = s.error.clone() {
            widgets::banner(ui, &format!("This could not be opened: {e}"), color::BAD);
            let hit = widgets::button(
                ui,
                &mut self.focus,
                &k(format!("retry:{}", sid.scope())),
                "Try again",
                Some("refresh"),
                Variant::Secondary,
                true,
                Legend::a("Retry"),
                false,
            );
            if hit.activated {
                if let Some(s) = self.surfaces.get_mut(sid) {
                    s.error = None;
                }
            }
            return;
        }
        let Some(tree) = s.tree.clone() else {
            crate::tree::render_tree(
                ui,
                &bathys_proto::ui::Node {
                    key: None,
                    kind: bathys_proto::ui::NodeKind::Skeleton {
                        shape: bathys_proto::ui::SkeletonShape::Lines,
                        count: Some(4),
                    },
                    children: vec![],
                },
                &mut Env {
                    plugin: &sid.plugin,
                    scope: sid.scope(),
                    focus: &mut self.focus,
                    media: &mut self.media,
                    local: &mut s.local,
                    editing: &mut self.editing,
                    settings: None,
                    instructions: &[],
                    links: false,
                    out: &mut Vec::new(),
                    now,
                    viewport,
                },
            );
            return;
        };
        let mut out = Vec::new();
        let inst = s.inst;
        crate::tree::render_tree(
            ui,
            &tree,
            &mut Env {
                plugin: &sid.plugin,
                scope: sid.scope(),
                focus: &mut self.focus,
                media: &mut self.media,
                local: &mut s.local,
                editing: &mut self.editing,
                settings: Some(&s.settings),
                instructions: &instructions,
                links,
                out: &mut out,
                now,
                viewport,
            },
        );
        let sref = SurfaceRef {
            plugin: sid.plugin.clone(),
            surface: Surface::from(sid.surface),
            id: sid.id.clone(),
            inst,
            sid: Some(sid.clone()),
        };
        self.tree_actions.extend(out.into_iter().map(|a| (sref.clone(), a)));
    }

    /// The settings form, generated from `plugins.list` `settings` with the values of
    /// `plugin.settings.get` (§8.3).
    fn plugin_settings_form(&mut self, ui: &mut Ui, p: &PluginEntry) {
        let values = self.plugin_settings.get(&p.id).cloned().unwrap_or_default();
        let form = crate::tree::settings_form(&p.settings, &values);
        // Drawn as a host tree of `setting` nodes so the controls are the same as in plugin trees.
        let mut out = Vec::new();
        let scope = format!("settings:{}", p.id);
        let mut local = std::mem::take(&mut self.settings_local);
        for (i, d) in p.settings.iter().enumerate() {
            let node = bathys_proto::ui::Node {
                key: None,
                kind: bathys_proto::ui::NodeKind::Setting { key: d.key().to_owned() },
                children: vec![],
            };
            let mut env = Env {
                plugin: &p.id,
                scope: format!("{scope}/{i}"),
                focus: &mut self.focus,
                media: &mut self.media,
                local: &mut local,
                editing: &mut self.editing,
                settings: Some(&form),
                instructions: &[],
                links: false,
                out: &mut out,
                now: self.now,
                viewport: ui.ctx().screen_rect().size(),
            };
            crate::tree::render_tree(ui, &node, &mut env);
            if let SettingDef::Toggle { key, .. } = d {
                for line in self.when_notes(&p.id, key) {
                    muted(ui, &line);
                }
            }
        }
        self.settings_local = local;
        for a in out {
            match a {
                TreeAction::Setting { key, value } => {
                    if let Some(m) = self.plugin_settings.get_mut(&p.id) {
                        m.insert(key.clone(), value.clone());
                    }
                    self.req(
                        "plugin.settings.set",
                        json!({ "id": p.id, "key": key, "value": value }),
                        Pending::SettingChange(p.id.clone(), "Saving the setting".into()),
                    );
                }
                TreeAction::Select { key, label, options, value, target } => {
                    self.popup = Some(Popup::Select { from: None, key, label, options, value, target });
                }
                TreeAction::KeyboardWanted => self.keyboard_wanted(),
                _ => {}
            }
        }
    }

    /// What the `when` toggle `key` gates, from the installed manifest's `network` and `media`
    /// (§3.2): `net.fetch` to the host, and its images when it is also a `media.images` host.
    fn when_notes(&self, id: &PluginId, key: &str) -> Vec<String> {
        let Some(m) = self.manifests.get(id).and_then(|m| m.as_ref()) else { return Vec::new() };
        m.network
            .iter()
            .filter(|n| n.when.as_deref() == Some(key))
            .map(|n| {
                let images = m.media.images.iter().any(
                    |s| matches!(s, bathys_proto::manifest::MediaSource::Host(h) if h.eq_ignore_ascii_case(&n.host)),
                );
                if images {
                    format!(
                        "While this is off, the plugin cannot contact {} and Bathysphere does not load its images.",
                        n.host
                    )
                } else {
                    format!("While this is off, the plugin cannot contact {}.", n.host)
                }
            })
            .collect()
    }

    /// A one-press revoke of approvals (`actions.forget`, §12); the list is read again after.
    fn forget_button(&mut self, ui: &mut Ui, n: &str, label: &str, params: Value) {
        let hit = widgets::button(
            ui,
            &mut self.focus,
            &k(format!("forget:{n}")),
            label,
            Some("trash"),
            Variant::Danger,
            true,
            Legend::a(label),
            false,
        );
        if hit.activated {
            self.act("actions.forget", params, "Revoking", Refresh::Approvals);
        }
    }

    fn about_tab(&mut self, ui: &mut Ui, p: &PluginEntry) {
        let m = self.manifests.get(&p.id).and_then(|m| m.clone());
        if let Some(m) = &m {
            widgets::label(ui, &m.description, theme::body(), color::TEXT);
            kv(ui, "Authors:", &m.authors.join(", "));
            if let Some(l) = &m.license {
                kv(ui, "Licence:", l);
            }
            if let Some(s) = &m.source {
                kv(ui, "Source:", s);
            }
        }
        kv(ui, "Id:", p.id.as_str());
        kv(
            ui,
            "Installed from:",
            if p.source == bathys_proto::api::PackageSource::File {
                "a local package (developer mode)"
            } else {
                "the catalog"
            },
        );
        let (s, _) = state_label(p.state);
        kv(ui, "State:", s);
        if p.late_replies > 0 {
            kv(ui, "Late replies dropped:", &p.late_replies.to_string());
        }
        let hit = widgets::toggle_row(
            ui,
            &mut self.focus,
            &k(format!("enable:{}", p.id)),
            "Enabled",
            None,
            p.enabled,
            true,
            Legend::a(if p.enabled { "Disable" } else { "Enable" }),
        );
        if hit.activated {
            let op = if p.enabled { "plugin.disable" } else { "plugin.enable" };
            self.act(op, json!({ "id": p.id }), if p.enabled { "Disabling" } else { "Enabling" }, Refresh::Plugins);
        }
        h2(ui, "Where it runs");
        widgets::robustness_pill(ui, p.robustness);
        for s in &p.surfaces {
            ui.horizontal_wrapped(|ui| {
                widgets::label(
                    ui,
                    &format!("{} “{}”:", surface_label(s.surface), s.title),
                    theme::body(),
                    color::MUTED,
                );
                widgets::label(ui, s.status.label(), theme::strong(), status_color(s.status));
            });
        }
        h2(ui, "Permissions");
        if p.permissions.is_empty() {
            muted(ui, "None.");
        }
        for perm in &p.permissions {
            let granted = p.granted.contains(perm);
            ui.horizontal_wrapped(|ui| {
                widgets::label(
                    ui,
                    if granted { "✔" } else { "✖" },
                    theme::body(),
                    if granted { color::GOOD } else { color::BAD },
                );
                widgets::label(ui, perm.description(), theme::body(), color::TEXT);
            });
        }
        let approvals = self.approvals.get(&p.id).cloned().unwrap_or_default();
        if !approvals.is_empty() {
            h2(ui, "Admin actions you approved");
            self.forget_button(ui, p.id.as_str(), "Revoke all", json!({ "plugin": p.id }));
        }
        for a in &approvals {
            widgets::readable(ui, &mut self.focus, &k(format!("approval:{}:{}", p.id, a.action)), |ui| {
                widgets::label(ui, &widgets::untrusted(&a.title), theme::strong(), color::TEXT);
                widgets::label(ui, &widgets::untrusted(&a.description), theme::body(), color::TEXT);
                let who = if a.everyone { "for everyone on this device" } else { "for you" };
                muted(ui, &format!("Approved {} {who}", ago(a.approved_at)));
                for r in &a.runs {
                    let code = r.code.map(|c| format!(", exit code {c}")).unwrap_or_default();
                    muted(ui, &format!("{}: {}{code}", ago(r.at), widgets::plain(&r.outcome)));
                }
            });
            self.forget_button(
                ui,
                &format!("{}:{}", p.id, a.action),
                "Revoke",
                json!({ "plugin": p.id, "action": a.action }),
            );
        }
        h2(ui, "Manage");
        ui.horizontal_wrapped(|ui| {
            let hit = widgets::button(
                ui,
                &mut self.focus,
                &k(format!("rollback:{}", p.id)),
                "Roll back",
                Some("chevron-left"),
                Variant::Secondary,
                true,
                Legend::a("Roll back"),
                false,
            );
            if hit.activated {
                self.req("plugin.rollback", json!({ "id": p.id }), Pending::MaybeConsent("Rolling back".into()));
            }
            let hit = widgets::button(
                ui,
                &mut self.focus,
                &k(format!("uninstall:{}", p.id)),
                "Uninstall",
                Some("trash"),
                Variant::Danger,
                true,
                Legend::a("Uninstall"),
                false,
            );
            if hit.activated {
                self.local_dialog = Some(LocalDialog {
                    title: format!("Uninstall {}?", p.name),
                    body: "Its data is kept, so a reinstall picks up where it left off.".into(),
                    lines: vec![],
                    ok: Some("Uninstall".into()),
                    cancel: "Cancel".into(),
                    destructive: true,
                    action: LocalAction::Uninstall(p.id.clone(), false),
                    opened: self.now,
                    delay: false,
                });
            }
            let hit = widgets::button(
                ui,
                &mut self.focus,
                &k(format!("purge:{}", p.id)),
                "Uninstall and delete its data",
                Some("trash"),
                Variant::Danger,
                true,
                Legend::a("Uninstall"),
                false,
            );
            if hit.activated {
                self.local_dialog = Some(LocalDialog {
                    title: format!("Uninstall {} and delete its data?", p.name),
                    body: "Its storage, secrets and files are deleted. This cannot be undone.".into(),
                    lines: vec![],
                    ok: Some("Delete".into()),
                    cancel: "Cancel".into(),
                    destructive: true,
                    action: LocalAction::Uninstall(p.id.clone(), true),
                    opened: self.now,
                    delay: false,
                });
            }
        });
        h2(ui, "Log");
        let logs = self.logs.get(&p.id).cloned().unwrap_or_default();
        if logs.is_empty() {
            muted(ui, "No log lines.");
        }
        for l in logs.iter().rev().take(30) {
            widgets::label(
                ui,
                &format!("{}  {}", widgets::plain(&l.level), widgets::untrusted(&l.msg)),
                theme::mono(),
                color::MUTED,
            );
        }
    }

    // -----------------------------------------------------------------------------------------
    // Store
    // -----------------------------------------------------------------------------------------

    fn store_screen(&mut self, ui: &mut Ui) {
        h1(ui, "Store");
        if self.not_connected(ui) {
            return;
        }
        let out = widgets::text_field(
            ui,
            &mut self.focus,
            &mut self.editing,
            &k("store:q"),
            "Search",
            &self.search_q.clone(),
            Some("Name or description"),
            false,
            self.now,
        );
        match out {
            TextOutcome::Started => self.keyboard_wanted(),
            TextOutcome::Submitted(q) | TextOutcome::Finished(q) => {
                self.search_q = q.clone();
                if q.trim().is_empty() && self.category.is_none() {
                    self.search = None;
                } else {
                    let mut p = json!({ "q": q });
                    if let Some(c) = &self.category {
                        p["category"] = json!(c);
                    }
                    self.req("store.search", p, Pending::Search);
                }
            }
            _ => {}
        }
        let mut cats: Vec<String> = self
            .catalog
            .as_ref()
            .map(|c| c.plugins.iter().flat_map(|p| p.categories.clone()).collect())
            .unwrap_or_default();
        cats.sort();
        cats.dedup();
        if !cats.is_empty() {
            ui.horizontal_wrapped(|ui| {
                let mut chosen = None;
                for c in std::iter::once("All".to_owned()).chain(cats.iter().cloned()) {
                    let sel =
                        if c == "All" { self.category.is_none() } else { self.category.as_deref() == Some(c.as_str()) };
                    let hit = widgets::button(
                        ui,
                        &mut self.focus,
                        &k(format!("cat:{c}")),
                        &c,
                        None,
                        if sel { Variant::Primary } else { Variant::Secondary },
                        true,
                        Legend::a("Filter"),
                        false,
                    );
                    if hit.activated {
                        chosen = Some(c);
                    }
                }
                if let Some(c) = chosen {
                    self.category = (c != "All").then_some(c);
                    let mut p = json!({ "q": self.search_q });
                    if let Some(c) = &self.category {
                        p["category"] = json!(c);
                    }
                    self.req("store.search", p, Pending::Search);
                }
            });
        }
        let entries = match (&self.search, &self.catalog) {
            (Some(s), _) => s.clone(),
            (None, Some(c)) => c.plugins.clone(),
            (None, None) => {
                muted(ui, "Loading the catalog…");
                Vec::new()
            }
        };
        if let Some(c) = &self.catalog {
            muted(
                ui,
                &match c.fetched_at {
                    Some(t) => format!("Catalog refreshed {}.", ago(t)),
                    None => "The catalog has not been refreshed yet.".to_owned(),
                },
            );
        }
        let hit = widgets::button(
            ui,
            &mut self.focus,
            &k("store:refresh"),
            "Refresh the catalog",
            Some("refresh"),
            Variant::Secondary,
            true,
            Legend::a("Refresh"),
            false,
        );
        if hit.activated {
            self.req("store.catalog", json!({ "refresh": true }), Pending::Catalog);
        }
        if entries.is_empty() && (self.search.is_some() || self.catalog.is_some()) {
            muted(ui, "Nothing found.");
        }
        for e in entries {
            let newest = e.versions.first();
            let trailing = newest.map(|v| v.robustness.label().to_owned());
            let installed = self.plugins.iter().any(|p| p.id == e.id);
            let sub = format!("{}{}", e.description, if installed { "  · Installed" } else { "" });
            let hit = widgets::row(
                ui,
                &mut self.focus,
                Some(&k(format!("store:{}", e.id))),
                None,
                &e.name,
                Some(&sub),
                trailing.as_deref(),
                None,
                Legend::a("Details"),
            );
            if hit.activated {
                self.push(Screen::StoreEntry(e.id.clone()));
            }
        }
    }

    fn store_entry_screen(&mut self, ui: &mut Ui, id: &PluginId) {
        let entry = self
            .search
            .iter()
            .flatten()
            .chain(self.catalog.iter().flat_map(|c| c.plugins.iter()))
            .find(|e| &e.id == id)
            .cloned();
        let Some(e) = entry else {
            h1(ui, "Store");
            muted(ui, "This plugin is not in the catalog any more.");
            return;
        };
        h1(ui, &e.name);
        widgets::label(ui, &e.description, theme::body(), color::TEXT);
        kv(ui, "By:", &e.authors.join(", "));
        if !e.categories.is_empty() {
            kv(ui, "Categories:", &e.categories.join(", "));
        }
        if let Some(v) = e.versions.first() {
            kv(ui, "Version:", &v.version.to_string());
            widgets::robustness_pill(ui, v.robustness);
            h2(ui, "It asks for");
            if v.permissions.is_empty() {
                muted(ui, "No permissions.");
            }
            for p in &v.permissions {
                widgets::label(ui, &format!("•  {}", p.description()), theme::body(), color::TEXT);
            }
            if !v.network.is_empty() {
                h2(ui, "Can contact these servers");
                for h in &v.network {
                    widgets::label(ui, &format!("•  {h}"), theme::body(), color::TEXT);
                }
            }
            if let Some(m) = &v.media {
                for h in m.images.iter().chain(m.video.iter()) {
                    widgets::label(ui, &format!("•  {h} (images and video)"), theme::body(), color::TEXT);
                }
            }
        }
        muted(ui, "Installing shows the full consent prompt first.");
        let installed = self.plugins.iter().any(|p| &p.id == id);
        if installed {
            let hit = widgets::button(
                ui,
                &mut self.focus,
                &k(format!("store:open:{id}")),
                "Open",
                Some("chevron-right"),
                Variant::Primary,
                true,
                Legend::a("Open"),
                false,
            );
            if hit.activated {
                self.open_plugin(id);
            }
        } else {
            let hit = widgets::button(
                ui,
                &mut self.focus,
                &k(format!("store:install:{id}")),
                "Install",
                Some("download"),
                Variant::Primary,
                true,
                Legend::a("Install"),
                false,
            );
            if hit.activated {
                self.req(
                    "install.start",
                    json!({ "source": "catalog", "id": id }),
                    Pending::MaybeConsent("Installing".into()),
                );
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Updates
    // -----------------------------------------------------------------------------------------

    fn updates_screen(&mut self, ui: &mut Ui) {
        h1(ui, "Updates");
        if self.not_connected(ui) {
            return;
        }
        let hit = widgets::button(
            ui,
            &mut self.focus,
            &k("upd:check"),
            "Check for updates",
            Some("refresh"),
            Variant::Secondary,
            true,
            Legend::a("Check"),
            false,
        );
        if hit.activated {
            self.req("update.check", json!({}), Pending::Updates);
        }
        match self.updates.clone() {
            None => muted(ui, "Checking…"),
            Some(list) if list.is_empty() => muted(ui, "Everything is up to date."),
            Some(list) => {
                for u in list {
                    let name = self.plugin_name(&u.id);
                    let sub = format!(
                        "{} → {}{}",
                        u.from,
                        u.to,
                        if u.needs_consent { " · asks for new permissions: you review them first" } else { "" }
                    );
                    ui.horizontal(|ui| {
                        let w = ui.available_width() - 200.0;
                        ui.allocate_ui(Vec2::new(w, 0.0), |ui| {
                            widgets::row(
                                ui,
                                &mut self.focus,
                                None,
                                None,
                                &name,
                                Some(&sub),
                                None,
                                if u.needs_consent { Some(color::WARN) } else { None },
                                Legend::default(),
                            );
                        });
                        let hit = widgets::button(
                            ui,
                            &mut self.focus,
                            &k(format!("upd:{}", u.id)),
                            "Update",
                            Some("download"),
                            Variant::Primary,
                            true,
                            Legend::a("Update"),
                            false,
                        );
                        if hit.activated {
                            self.req("update.apply", json!({ "id": u.id }), Pending::MaybeConsent("Updating".into()));
                        }
                    });
                }
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Settings
    // -----------------------------------------------------------------------------------------

    fn setting_bool(&self, key: &str) -> bool {
        self.settings.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    fn set_setting(&mut self, key: &str, value: Value) {
        self.settings.insert(key.to_owned(), value.clone());
        self.act("settings.set", json!({ "key": key, "value": value }), "Changing the setting", Refresh::Settings);
    }

    fn settings_screen(&mut self, ui: &mut Ui) {
        h1(ui, "Settings");
        if self.not_connected(ui) {
            return;
        }
        h2(ui, "Inside Steam");
        let l2 = self.setting_bool("layers.l2");
        let hit = widgets::toggle_row(
            ui,
            &mut self.focus,
            &k("set:l2"),
            "Steam's stable API (L2)",
            Some("Needs Steam's debug port. Plugins that use Steam's own functions work only while this is on."),
            l2,
            true,
            Legend::a(if l2 { "Turn off" } else { "Turn on" }),
        );
        if hit.activated {
            if l2 {
                self.set_setting("layers.l2", Value::Bool(false));
            } else {
                self.local_dialog = Some(self.debug_port_notice());
            }
        }
        let l3 = self.setting_bool("layers.l3");
        let hit = widgets::toggle_row(
            ui,
            &mut self.focus,
            &k("set:l3"),
            "Quick Access tabs and game-page sections in Steam (L3)",
            Some(if l2 {
                "May pause after Steam updates; the plugin's page here keeps working."
            } else {
                "Turn on Steam's stable API first."
            }),
            l3,
            l2,
            Legend::a(if l3 { "Turn off" } else { "Turn on" }),
        );
        if hit.activated && (l2 || l3) {
            self.set_setting("layers.l3", Value::Bool(!l3));
        }
        h2(ui, "Other devices");
        let web = self.setting_bool("web.enabled");
        let hit = widgets::toggle_row(
            ui,
            &mut self.focus,
            &k("set:web"),
            "Web UI on this device",
            Some("Serves the browser UI on 127.0.0.1:33771 while on."),
            web,
            true,
            Legend::a(if web { "Turn off" } else { "Turn on" }),
        );
        if hit.activated {
            self.set_setting("web.enabled", Value::Bool(!web));
        }
        let remote = self.setting_bool("remote.enabled");
        let hit = widgets::toggle_row(
            ui,
            &mut self.focus,
            &k("set:remote"),
            "Phone access over the local network",
            Some("HTTPS on port 33772. Phones must be paired with a code."),
            remote,
            true,
            Legend::a(if remote { "Turn off" } else { "Turn on" }),
        );
        if hit.activated {
            self.set_setting("remote.enabled", Value::Bool(!remote));
            if !remote {
                self.req("remote.devices", json!({}), Pending::Devices);
            } else {
                self.pairing = None;
            }
        }
        if remote {
            let hit = widgets::button(
                ui,
                &mut self.focus,
                &k("set:pair"),
                "Pair a phone",
                Some("link"),
                Variant::Primary,
                true,
                Legend::a("Show code"),
                false,
            );
            if hit.activated {
                self.req("remote.pair.start", json!({}), Pending::PairStart);
            }
            if let Some(p) = self.pairing.clone() {
                let left = (p.expires_at as i64 - now_ms()) / 1000;
                egui::Frame::new()
                    .fill(color::SURFACE)
                    .corner_radius(egui::CornerRadius::same(size::RADIUS))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        widgets::label(ui, "Enter this code on the phone:", theme::body(), color::MUTED);
                        let code: String = p.code.as_str().chars().flat_map(|c| [c, ' ']).collect();
                        widgets::label(ui, code.trim_end(), egui::FontId::new(64.0, theme::bold_family()), color::TEXT);
                        if left > 0 {
                            widgets::label(ui, &format!("Valid for {left} s."), theme::body(), color::MUTED);
                        } else {
                            widgets::label(ui, "This code has expired. Press Pair again.", theme::body(), color::WARN);
                        }
                        widgets::label(
                            ui,
                            "Check that the phone shows this certificate fingerprint:",
                            theme::small(),
                            color::MUTED,
                        );
                        widgets::label(ui, &p.fingerprint, theme::mono(), color::TEXT);
                    });
                if left > 0 {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                }
            }
            if let Some(devs) = self.devices.clone() {
                if devs.is_empty() {
                    muted(ui, "No phones are paired.");
                }
                for d in devs {
                    ui.horizontal(|ui| {
                        let w = ui.available_width() - 180.0;
                        ui.allocate_ui(Vec2::new(w, 0.0), |ui| {
                            widgets::row(
                                ui,
                                &mut self.focus,
                                None,
                                Some("📱"),
                                &d.name,
                                Some(&format!("Paired {}", ago(d.paired_at))),
                                d.last_seen.map(ago).as_deref(),
                                None,
                                Legend::default(),
                            );
                        });
                        let hit = widgets::button(
                            ui,
                            &mut self.focus,
                            &k(format!("revoke:{}", d.device_id)),
                            "Remove",
                            Some("trash"),
                            Variant::Danger,
                            true,
                            Legend::a("Remove"),
                            false,
                        );
                        if hit.activated {
                            self.act(
                                "remote.revoke",
                                json!({ "deviceId": d.device_id }),
                                "Removing the phone",
                                Refresh::Devices,
                            );
                        }
                    });
                }
            }
        }
        h2(ui, "Plugins");
        let au = self.settings.get("autoUpdate").and_then(Value::as_bool).unwrap_or(true);
        let hit = widgets::toggle_row(
            ui,
            &mut self.focus,
            &k("set:auto"),
            "Install updates automatically",
            Some("Updates that ask for new permissions always wait for you."),
            au,
            true,
            Legend::a(if au { "Turn off" } else { "Turn on" }),
        );
        if hit.activated {
            self.set_setting("autoUpdate", Value::Bool(!au));
        }
        let cat = self.settings.get("catalogUrl").and_then(Value::as_str).unwrap_or_default().to_owned();
        match widgets::text_field(
            ui,
            &mut self.focus,
            &mut self.editing,
            &k("set:catalog"),
            "Catalog URL",
            &cat,
            Some("No catalog (https://…)"),
            false,
            self.now,
        ) {
            TextOutcome::Started => self.keyboard_wanted(),
            TextOutcome::Submitted(s) | TextOutcome::Finished(s) if s != cat => {
                self.set_setting(
                    "catalogUrl",
                    if s.trim().is_empty() { Value::Null } else { Value::String(s.trim().to_owned()) },
                );
            }
            _ => {}
        }
        let dev = self.setting_bool("developerMode");
        let hit = widgets::toggle_row(
            ui,
            &mut self.focus,
            &k("set:dev"),
            "Developer mode",
            Some("Allows installing local .bpk packages. Consent prompts still show."),
            dev,
            true,
            Legend::a(if dev { "Turn off" } else { "Turn on" }),
        );
        if hit.activated {
            self.set_setting("developerMode", Value::Bool(!dev));
        }
        if dev {
            let path = self.local_path.clone();
            match widgets::text_field(
                ui,
                &mut self.focus,
                &mut self.editing,
                &k("set:localpath"),
                "Local package (absolute path)",
                &path,
                Some("/home/deck/plugin.bpk"),
                false,
                self.now,
            ) {
                TextOutcome::Started => self.keyboard_wanted(),
                TextOutcome::Submitted(s) | TextOutcome::Finished(s) => self.local_path = s,
                _ => {}
            }
            let hit = widgets::button(
                ui,
                &mut self.focus,
                &k("set:localinstall"),
                "Install local package",
                Some("download"),
                Variant::Secondary,
                !self.local_path.is_empty(),
                Legend::a("Install"),
                false,
            );
            if hit.activated {
                let p = self.local_path.trim().to_owned();
                self.req(
                    "install.start",
                    json!({ "source": "file", "path": p }),
                    Pending::MaybeConsent("Installing the local package".into()),
                );
            }
        }
        h2(ui, "Overlay");
        let chord = self.settings.get("overlay.chord").and_then(Value::as_str).unwrap_or_default().to_owned();
        match widgets::text_field(
            ui,
            &mut self.focus,
            &mut self.editing,
            &k("set:chord"),
            "Overlay key chord (empty: none)",
            &chord,
            Some("ctrl+shift+xf86launch9"),
            false,
            self.now,
        ) {
            TextOutcome::Started => self.keyboard_wanted(),
            TextOutcome::Submitted(s) | TextOutcome::Finished(s) if s != chord => {
                let s = s.trim().to_lowercase();
                self.set_setting("overlay.chord", if s.is_empty() { Value::Null } else { Value::String(s) });
            }
            _ => {}
        }
        muted(ui, "Bind it in Steam Input to a back button of the Home shortcut's controller layout.");
        h2(ui, "Recovery");
        ui.horizontal_wrapped(|ui| {
            let hit = widgets::button(ui, &mut self.focus, &k("set:steamrestart"), "Restart Steam", Some("refresh"), Variant::Secondary, true, Legend::a("Restart"), false);
            if hit.activated {
                self.local_dialog = Some(LocalDialog {
                    title: "Restart Steam?".into(),
                    body: "Bathysphere restarts Steam only when it has run for at least 90 seconds and no quick restarts are pending; a running game is named first.".into(),
                    lines: vec![],
                    ok: Some("Restart".into()),
                    cancel: "Cancel".into(),
                    destructive: false,
                    action: LocalAction::RestartSteam,
                    opened: self.now,
                    delay: false,
                });
            }
            let safe = self.health.as_ref().is_some_and(|h| h.safe_mode);
            if safe {
                let hit = widgets::button(ui, &mut self.focus, &k("set:safeoff"), "Leave safe mode", Some("unlock"), Variant::Primary, true, Legend::a("Leave"), false);
                if hit.activated {
                    self.act("safemode.set", json!({ "on": false }), "Leaving safe mode", Refresh::Settings);
                }
            } else {
                let hit = widgets::button(ui, &mut self.focus, &k("set:safe"), "Restart Bathysphere in safe mode", Some("lock"), Variant::Danger, true, Legend::a("Restart"), false);
                if hit.activated {
                    self.local_dialog = Some(LocalDialog {
                        title: "Restart in safe mode?".into(),
                        body: "All plugins are turned off and the in-Steam layers stay off until you leave safe mode. Hardware leases are released.".into(),
                        lines: vec![],
                        ok: Some("Restart".into()),
                        cancel: "Cancel".into(),
                        destructive: true,
                        action: LocalAction::SafeModeOn,
                        opened: self.now,
                        delay: false,
                    });
                }
            }
        });
    }

    /// The L2 debug-port notice (§4 Shim), with the warnings health supports.
    pub(crate) fn debug_port_notice(&self) -> LocalDialog {
        let mut lines = vec![
            "While this is on, any program running as you can control Steam through its debug port.".to_owned(),
            "Bathysphere creates Steam's debug switch file; it takes effect at Steam's next start.".to_owned(),
        ];
        if let Some(h) = &self.health {
            if h.cdp.origin_check == Some(false) {
                lines.push("⚠ Steam did not refuse a foreign web page: web pages you open could control Steam while this is on.".into());
            }
            if h.cdp.bind == CdpBind::Any {
                lines.push("⚠ Steam's debug port (8080) listens on a non-loopback address: other devices on your network may reach it.".into());
            }
            if h.cdp.bind == CdpBind::Foreign {
                lines.push("⚠ Port 8080 belongs to another program, so Bathysphere will not connect to it.".into());
            }
            if !h.cdp.other_clients.is_empty() {
                lines.push(format!("Other tools already use the debug port: {}.", h.cdp.other_clients.join(", ")));
            }
        }
        LocalDialog {
            title: "Use Steam's debug port?".into(),
            body: "Plugins with the “Uses Steam's stable API” label need it.".into(),
            lines,
            ok: Some("Turn on".into()),
            cancel: "Cancel".into(),
            destructive: true,
            action: LocalAction::EnableL2,
            opened: self.now,
            delay: true,
        }
    }

    // -----------------------------------------------------------------------------------------
    // Hardware
    // -----------------------------------------------------------------------------------------

    fn hardware_screen(&mut self, ui: &mut Ui) {
        h1(ui, "Hardware");
        if self.not_connected(ui) {
            return;
        }
        let Some(hw) = self.hardware.clone() else {
            muted(ui, "Loading…");
            return;
        };
        if let Some(h) = &self.health {
            hardware_warnings(ui, &h.hardware.warnings);
        }
        h2(ui, "Provider");
        match &hw.provider {
            None => muted(ui, "No hardware provider is installed. Knobs that need one show “not available”."),
            Some(p) => {
                kv(ui, "Name:", &format!("{} {} (Hw1 API {})", p.name, p.version, p.api));
                kv(ui, "Device:", &p.device);
                kv(ui, "State:", &widgets::plain(&p.state));
                kv(ui, "Grants:", &widgets::plain(&p.grants));
                if matches!(p.state, bathys_proto::rpc::broker::ProviderState::Revoked) {
                    widgets::banner(ui, &format!("This provider version is revoked. Bathysphere does not use it. Remove the package {} with your system's package manager.", p.name), color::BAD);
                }
            }
        }
        h2(ui, "Knobs");
        if hw.knobs.is_empty() {
            muted(ui, "No hardware controls were found on this device.");
        }
        for kb in hw.knobs.clone() {
            self.knob_row(ui, &kb, true);
        }
    }

    fn knob_row(&mut self, ui: &mut Ui, kb: &bathys_proto::api::HostKnob, full: bool) {
        let lease = kb.lease.as_ref().map(|l| self.plugin_name(l));
        let controlled = match (&lease, kb.owner.as_str()) {
            (Some(l), _) => format!("Controlled by {l}"),
            (None, "steam") => "Controlled by Steam".to_owned(),
            (None, "none") => "Not controlled".to_owned(),
            (None, o) => format!("Controlled by {o}"),
        };
        let mut sub = format!("{} · backend {}", controlled, kb.backend);
        if kb.overridden {
            sub.push_str(" · changed by something else");
        }
        if !kb.co_writers.is_empty() {
            sub.push_str(&format!(" · also written by {}", kb.co_writers.join(", ")));
        }
        if let Some(rb) = kb.last_read_back {
            sub.push_str(&format!(" · last read-back {}", widgets::plain(&rb)));
        }
        widgets::row(
            ui,
            &mut self.focus,
            None,
            None,
            kb.knob.as_str(),
            Some(&sub),
            None,
            if kb.overridden { Some(color::WARN) } else { None },
            Legend::default(),
        );
        if kb.lease.is_none() && !(full && kb.knob.is_leased()) {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if kb.lease.is_some() {
                let hit = widgets::button(
                    ui,
                    &mut self.focus,
                    &k(format!("hw:rel:{}:{}", full, kb.knob)),
                    "Release",
                    Some("unlock"),
                    Variant::Secondary,
                    true,
                    Legend::a("Release"),
                    false,
                );
                if hit.activated {
                    self.act("hardware.release", json!({ "knob": kb.knob }), "Releasing", Refresh::Hardware);
                }
            }
            if !full {
                return;
            }
            if kb.overridden && kb.lease.is_some() {
                let hit = widgets::button(
                    ui,
                    &mut self.focus,
                    &k(format!("hw:take:{}", kb.knob)),
                    "Take control",
                    Some("bolt"),
                    Variant::Secondary,
                    true,
                    Legend::a("Take control"),
                    false,
                );
                if hit.activated {
                    self.act("hardware.takeControl", json!({ "knob": kb.knob }), "Taking control", Refresh::Hardware);
                }
            }
            let perm = kb.knob.permission();
            let candidates: Vec<(PluginId, String)> = self
                .plugins
                .iter()
                .filter(|p| p.granted.contains(&perm) && Some(&p.id) != kb.lease.as_ref())
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect();
            if !candidates.is_empty() {
                let hit = widgets::button(
                    ui,
                    &mut self.focus,
                    &k(format!("hw:move:{}", kb.knob)),
                    "Move lease",
                    Some("chevron-right"),
                    Variant::Secondary,
                    true,
                    Legend::a("Choose"),
                    false,
                );
                if hit.activated {
                    self.popup = Some(Popup::LeaseTarget { knob: kb.knob, plugins: candidates });
                }
            }
            if kb.knob.confirm().is_some() {
                if let Some(l) = &kb.lease {
                    let hit = widgets::button(
                        ui,
                        &mut self.focus,
                        &k(format!("hw:reset:{}", kb.knob)),
                        "Reset confirm",
                        Some("refresh"),
                        Variant::Secondary,
                        true,
                        Legend::a("Reset"),
                        false,
                    );
                    if hit.activated {
                        self.act(
                            "hardware.confirm.reset",
                            json!({ "plugin": l, "knob": kb.knob }),
                            "Resetting the confirm",
                            Refresh::Hardware,
                        );
                    }
                }
            }
        });
    }

    // -----------------------------------------------------------------------------------------
    // Health
    // -----------------------------------------------------------------------------------------

    fn health_screen(&mut self, ui: &mut Ui) {
        h1(ui, "Health");
        if self.not_connected(ui) {
            return;
        }
        let hit = widgets::button(
            ui,
            &mut self.focus,
            &k("health:refresh"),
            "Refresh",
            Some("refresh"),
            Variant::Secondary,
            true,
            Legend::a("Refresh"),
            false,
        );
        if hit.activated {
            self.req("health", json!({}), Pending::Health);
            self.req("hardware.state", json!({}), Pending::Hardware);
        }
        let Some(h) = self.health.clone() else {
            muted(ui, "Loading…");
            return;
        };
        if h.safe_mode {
            widgets::banner(
                ui,
                "Safe mode is on: plugins are off and the in-Steam layers are treated as off.",
                color::WARN,
            );
        }
        h2(ui, "Layers");
        for (name, l) in [
            ("L0 — below Steam", &h.layers.l0),
            ("L1 — our own windows", &h.layers.l1),
            ("L2 — Steam's stable API", &h.layers.l2),
            ("L3 — in-Steam points", &h.layers.l3),
        ] {
            let (txt, c) = match l.state {
                bathys_proto::layers::LayerState::Ok => ("OK", color::GOOD),
                bathys_proto::layers::LayerState::Degraded => ("Degraded", color::WARN),
                bathys_proto::layers::LayerState::Off => ("Off", color::MUTED),
                bathys_proto::layers::LayerState::Unavailable => ("Not available", color::MUTED),
            };
            ui.horizontal_wrapped(|ui| {
                widgets::label(ui, name, theme::body(), color::TEXT);
                widgets::pill(ui, txt, c, color::SURFACE);
                if let Some(r) = &l.reason {
                    widgets::label(ui, r, theme::small(), color::MUTED);
                }
            });
        }
        h2(ui, "Sandbox and kernel");
        match &h.isolation {
            Some(i) => kv(
                ui,
                "Last sandbox:",
                &format!(
                    "bubblewrap {}, Landlock {}, seccomp {}, cgroup {}{}",
                    yes(i.bwrap),
                    i.landlock_abi.map_or("no".to_owned(), |a| format!("ABI {a}")),
                    yes(i.seccomp),
                    yes(i.cgroup),
                    i.reason.as_ref().map(|r| format!(" — {r}")).unwrap_or_default()
                ),
            ),
            None => kv(ui, "Last sandbox:", "none started yet"),
        }
        kv(
            ui,
            "Kernel:",
            &format!(
                "Landlock {}, LSMs {}, user namespaces {}",
                h.kernel.landlock_abi.map_or("absent".into(), |a| format!("ABI {a}")),
                h.kernel.lsm.join(","),
                yes(h.kernel.userns)
            ),
        );
        h2(ui, "Steam and gamescope");
        kv(
            ui,
            "Steam:",
            &if h.steam.running {
                format!(
                    "running, build {}, up {} s",
                    h.steam.build.clone().unwrap_or("?".into()),
                    h.steam.uptime_s.unwrap_or(0)
                )
            } else {
                "not running".to_owned()
            },
        );
        kv(
            ui,
            "gamescope:",
            &format!(
                "{}; key binding {}",
                if h.gamescope.present { "present" } else { "absent" },
                if h.gamescope.action_binding { "available" } else { "unavailable" }
            ),
        );
        kv(
            ui,
            "Debug switch file:",
            &format!(
                "{} (owner: {})",
                if h.debug_flag.present { "present" } else { "absent" },
                widgets::plain(&h.debug_flag.owner)
            ),
        );
        kv(
            ui,
            "Debug port:",
            &format!(
                "{}; origin check {}; other clients {}; dropped {}",
                widgets::plain(&h.cdp.bind),
                h.cdp.origin_check.map_or("not checked".to_owned(), |b| if b {
                    "refused foreign pages".into()
                } else {
                    "did NOT refuse foreign pages".into()
                }),
                if h.cdp.other_clients.is_empty() { "none".to_owned() } else { h.cdp.other_clients.join(", ") },
                h.cdp.dropped
            ),
        );
        kv(ui, "Quick-restart tracker:", &format!("{} lines", h.restart_tracker.lines));
        kv(ui, "Web UI listener:", if h.web.bound { "bound" } else { "closed" });
        kv(
            ui,
            "L3 data pack:",
            &h.l3.data_pack.clone().map_or("none for this Steam build".to_owned(), |p| {
                format!("{p} ({})", widgets::plain(&h.l3.pack_source))
            }),
        );
        for p in &h.l3.points {
            kv(
                ui,
                &format!("  {}:", widgets::plain(&p.point)),
                &format!(
                    "{}{}",
                    if p.ok { "OK" } else { "failing" },
                    p.reason.as_ref().map(|r| format!(" — {r}")).unwrap_or_default()
                ),
            );
        }
        h2(ui, "Images");
        match &h.media {
            Some(m) => {
                let state = match m.state {
                    bathys_proto::api::MediaState::Idle => "idle (starts with the next image)".to_owned(),
                    bathys_proto::api::MediaState::Running => "running".to_owned(),
                    bathys_proto::api::MediaState::Unavailable => format!(
                        "not available{} — images show a placeholder",
                        m.reason.as_ref().map(|r| format!(" ({})", widgets::untrusted(r))).unwrap_or_default()
                    ),
                };
                kv(ui, "Image worker:", &state);
                kv(
                    ui,
                    "Since Bathysphere started:",
                    &format!("{} images, {} refused or failed, {} too slow", m.images, m.errors, m.timeouts),
                );
            }
            None => kv(ui, "Image worker:", "not reported"),
        }
        h2(ui, "Hardware");
        let hw = &h.hardware;
        hardware_warnings(ui, &hw.warnings);
        kv(ui, "SteamOS Manager:", &widgets::plain(&hw.steamos_manager));
        for i in &hw.interfaces {
            kv(
                ui,
                &format!("  {}:", i.name),
                &format!(
                    "{}{}",
                    widgets::plain(&i.backend),
                    i.owner.as_ref().map(|o| format!(" via {o}")).unwrap_or_default()
                ),
            );
        }
        kv(ui, "power-profiles-daemon:", &widgets::plain(&hw.ppd));
        match &hw.provider {
            Some(p) => kv(
                ui,
                "Provider:",
                &format!(
                    "{} {} ({}, grants {})",
                    p.name,
                    p.version,
                    widgets::plain(&p.state),
                    widgets::plain(&p.grants)
                ),
            ),
            None => kv(ui, "Provider:", "none"),
        }
        for d in &hw.daemons {
            if d.present {
                let txt = if d.authenticated {
                    format!("{} (authenticates writers)", d.name)
                } else {
                    format!("{} accepts writes from any program", d.name)
                };
                widgets::banner(ui, &txt, if d.authenticated { color::MUTED } else { color::WARN });
            }
        }
        for kb in hw.knobs.clone() {
            self.knob_row(ui, &kb, false);
        }
    }

    // -----------------------------------------------------------------------------------------
    // Tester (§10.1)
    // -----------------------------------------------------------------------------------------

    fn tester_screen(&mut self, ui: &mut Ui) {
        h1(ui, "Device tester");
        muted(ui, "This runs Bathysphere's device checks and asks you a few questions. Nothing is sent anywhere; you send the report yourself.");
        self.not_connected(ui);
        h2(ui, "Buttons");
        muted(
            ui,
            "Press A, B, X, Y, the D-pad and both bumpers. Each press is listed here. The Key test screen lists every key and button, releases too.",
        );
        let log = self.input.log.iter().rev().take(12).cloned().collect::<Vec<_>>().join("  ");
        kv(ui, &format!("{} presses:", self.input.presses), if log.is_empty() { "—" } else { &log });
        ui.horizontal_wrapped(|ui| {
            let hit = widgets::button(
                ui,
                &mut self.focus,
                &k("tester:tap"),
                &format!("Tap me ({})", self.tester.taps),
                None,
                Variant::Primary,
                true,
                Legend::a("Count"),
                false,
            );
            if hit.activated {
                self.tester.taps += 1;
            }
            let hit = widgets::button(
                ui,
                &mut self.focus,
                &k("tester:keytest"),
                "Key test",
                Some("gamepad"),
                Variant::Secondary,
                true,
                Legend::a("Open"),
                false,
            );
            if hit.activated {
                self.open_key_test();
            }
        });
        let typed = self.tester.typed.clone();
        match widgets::text_field(
            ui,
            &mut self.focus,
            &mut self.editing,
            &k("tester:type"),
            "Keyboard check: type abc",
            &typed,
            Some("abc"),
            false,
            self.now,
        ) {
            TextOutcome::Started => self.keyboard_wanted(),
            TextOutcome::Changed(s) | TextOutcome::Submitted(s) | TextOutcome::Finished(s) => self.tester.typed = s,
            TextOutcome::None => {}
        }
        h2(ui, "What the checks may do");
        let flags: Vec<String> = self.tester.consent.keys().cloned().collect();
        for f in flags {
            let on = self.tester.consent[&f];
            let (label, desc) = consent_flag_text(&f);
            let hit = widgets::toggle_row(
                ui,
                &mut self.focus,
                &k(format!("tester:flag:{f}")),
                label,
                Some(desc),
                on,
                self.tester.run.is_none(),
                Legend::a(if on { "Turn off" } else { "Turn on" }),
            );
            if hit.activated && self.tester.run.is_none() {
                self.tester.consent.insert(f, !on);
            }
        }
        let running = self.tester.run.is_some()
            && !self.tester.status.as_ref().is_some_and(|s| {
                matches!(s.state, bathys_proto::doctor::RunState::Done | bathys_proto::doctor::RunState::Error)
            });
        let hit = widgets::button(
            ui,
            &mut self.focus,
            &k("tester:run"),
            if running { "Checks are running…" } else { "Run the checks" },
            Some("play"),
            Variant::Primary,
            !running,
            Legend::a("Run"),
            false,
        );
        if hit.activated && !running {
            let consent: serde_json::Map<String, Value> =
                self.tester.consent.iter().map(|(k, v)| (k.clone(), Value::Bool(*v))).collect();
            self.req("doctor.run", json!({ "consent": consent }), Pending::DoctorRun);
        }
        if let Some(st) = self.tester.status.clone() {
            if let (Some(step), Some(run)) = (&st.step, self.tester.run.clone()) {
                egui::Frame::new()
                    .fill(color::SURFACE_HI)
                    .corner_radius(egui::CornerRadius::same(size::RADIUS))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        widgets::label(ui, &step.say, theme::strong(), color::TEXT);
                        ui.horizontal_wrapped(|ui| {
                            for o in &step.options {
                                let hit = widgets::button(
                                    ui,
                                    &mut self.focus,
                                    &k(format!("tester:ans:{}:{}", step.id, o.value)),
                                    &o.label,
                                    None,
                                    Variant::Secondary,
                                    true,
                                    Legend::a("Answer"),
                                    false,
                                );
                                if hit.activated {
                                    self.act(
                                        "doctor.answer",
                                        json!({ "runId": run, "step": step.id, "answer": o.value }),
                                        "Answering",
                                        Refresh::None,
                                    );
                                    self.tester.polled = 0.0;
                                }
                            }
                        });
                    });
            }
            kv(ui, "State:", &widgets::plain(&st.state));
            for r in &st.results {
                let c = match r.status {
                    bathys_proto::doctor::CheckStatus::Pass => color::GOOD,
                    bathys_proto::doctor::CheckStatus::Fail | bathys_proto::doctor::CheckStatus::Error => color::BAD,
                    bathys_proto::doctor::CheckStatus::Warn => color::WARN,
                    _ => color::MUTED,
                };
                ui.horizontal(|ui| {
                    widgets::label(ui, &r.id, theme::mono(), color::TEXT);
                    widgets::pill(ui, r.status.as_str(), c, color::SURFACE);
                });
            }
        }
    }

    pub(crate) fn open_key_test(&mut self) {
        self.key_test.opened();
        self.push(Screen::KeyTest);
    }

    /// The Key test screen (§8.3, §10.1): the key to bind for the chord checks, counters, and
    /// every key and button press and release this window received while it was shown, newest
    /// first. B leaves it, as everywhere.
    fn key_test_screen(&mut self, ui: &mut Ui) {
        h1(ui, "Key test");
        muted(
            ui,
            "Every key and gamepad button this window receives while it has the focus is listed here, newest first, with the time since the list started. B leaves this screen.",
        );
        h2(ui, "Key to bind for the chord checks");
        let chord = self.chord();
        ui.horizontal_wrapped(|ui| {
            for (i, cap) in crate::keytest::chord_caps(&chord).iter().enumerate() {
                if i > 0 {
                    widgets::label(ui, "+", theme::heading(), color::MUTED);
                }
                key_cap(ui, cap);
            }
        });
        muted(
            ui,
            if self.settings.get("overlay.chord").and_then(Value::as_str).is_some() {
                "This is the overlay chord from Settings."
            } else {
                "No overlay chord is set in Settings, so this is the one Bathysphere suggests."
            },
        );
        muted(ui, "In Steam, set a back button of this shortcut's controller layout to these keys (Edit Layout > Back Buttons).");
        let kt = &self.key_test;
        let counts = [
            ("Presses of the chord key:", kt.chord_presses),
            ("Key presses:", kt.key_presses),
            ("Key releases:", kt.key_releases),
            ("Button presses:", kt.button_presses),
            ("Button releases:", kt.button_releases),
        ];
        egui::Frame::new()
            .fill(color::SURFACE)
            .corner_radius(egui::CornerRadius::same(size::RADIUS))
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 28.0;
                    for (label, n) in counts {
                        ui.vertical(|ui| {
                            widgets::label(ui, label, theme::small(), color::MUTED);
                            widgets::label(ui, &n.to_string(), theme::title(), color::TEXT);
                        });
                    }
                });
            });
        let source = match &kt.listener {
            crate::keytest::Listener::Running => "Keys are read from X11 with their keysyms.".to_owned(),
            crate::keytest::Listener::Failed(e) => {
                format!("X11 key events are not available ({}), so only named keys are listed.", widgets::untrusted(e))
            }
            crate::keytest::Listener::NotStarted => "Only named keys are listed.".to_owned(),
        };
        muted(ui, &source);
        let hit = widgets::button(
            ui,
            &mut self.focus,
            &k("keytest:clear"),
            "Clear the list",
            Some("trash"),
            Variant::Secondary,
            true,
            Legend::a("Clear"),
            false,
        );
        if hit.activated {
            self.key_test.clear();
        }
        h2(ui, "Received");
        if self.key_test.log.is_empty() {
            muted(ui, "Nothing yet. Press a key or a button.");
        }
        for (t, e) in self.key_test.log.iter().take(40) {
            let c = match e.kind {
                crate::keytest::Kind::Focus => color::WARN,
                _ if e.pressed => color::TEXT,
                _ => color::MUTED,
            };
            widgets::label(
                ui,
                &format!("{t:>9.3} s   {:<23} {}", e.what(), widgets::untrusted(&e.name)),
                theme::mono(),
                c,
            );
        }
    }
}

/// A keyboard key drawn as a key cap.
fn key_cap(ui: &mut Ui, text: &str) {
    egui::Frame::new()
        .fill(color::SURFACE_HI)
        .stroke(egui::Stroke::new(2.0_f32, color::MUTED))
        .corner_radius(egui::CornerRadius::same(size::RADIUS))
        .inner_margin(egui::Margin::symmetric(18, 10))
        .show(ui, |ui| {
            widgets::label(ui, text, theme::heading(), color::TEXT);
        });
}

/// `health.hardware.warnings` (§8.2): what the hardware probes found wrong, one banner each.
fn hardware_warnings(ui: &mut Ui, warnings: &[String]) {
    if warnings.is_empty() {
        return;
    }
    h2(ui, "Problems found");
    for w in warnings.iter().take(bathys_proto::api::MAX_HARDWARE_WARNINGS) {
        widgets::banner(ui, &widgets::untrusted(w), color::WARN);
    }
}

fn consent_flag_text(f: &str) -> (&'static str, &'static str) {
    match f {
        "includeGameNames" => ("Include game names", "Otherwise games are listed as game#1, game#2 …"),
        "screenshots" => ("Screenshots", "Each one is shown to you before it goes into the report."),
        "hardwareWrites" => ("Hardware changes", "Set a value, read it back and restore it within 5 seconds."),
        "steamRestart" => ("Steam restarts", "At most 3, each only after Steam has run 90 seconds."),
        "l2" => ("Steam's debug port (L2)", "Turned off again at the end of the block."),
        "l3" => ("In-Steam points (L3)", "Needs L2."),
        _ => ("Other check", ""),
    }
}

fn yes(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

/// Unix milliseconds now.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// "5 minutes ago" for a Unix-ms time.
pub fn ago(ms: u64) -> String {
    let d = (now_ms() - ms as i64).max(0) / 1000;
    match d {
        0..=59 => "just now".to_owned(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86_399 => format!("{} h ago", d / 3600),
        _ => format!("{} days ago", d / 86_400),
    }
}

/// A host tab strip (one focus stop; left/right and LB/RB switch).
pub(crate) fn host_tabs(
    ui: &mut Ui,
    focus: &mut crate::focus::FocusEngine,
    key: &FocusKey,
    labels: &[&str],
    idx: usize,
    clicked: &mut Option<usize>,
) -> widgets::Hit {
    let w = ui.available_width();
    let h = size::CONTROL + 4.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::click());
    let hit = widgets::hit(ui, focus, key, rect, &resp, Legend { a: None, x: None, y: None }, true);
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius::same(size::RADIUS), color::SURFACE);
    let mut x = rect.min.x + 6.0;
    let click = if resp.clicked() { resp.interact_pointer_pos() } else { None };
    let (font, pad) = widgets::tab_font(ui, labels, w - 12.0);
    for (i, l) in labels.iter().enumerate() {
        let g = widgets::galley(ui, *l, font.clone(), if i == idx { color::ON_ACCENT } else { color::TEXT }, 400.0);
        let tw = g.size().x + pad;
        let tr = egui::Rect::from_min_size(egui::pos2(x, rect.min.y + 5.0), Vec2::new(tw, h - 10.0));
        if i == idx {
            p.rect_filled(tr, egui::CornerRadius::same(size::RADIUS - 2), color::ACCENT);
        }
        p.galley(tr.center() - g.size() * 0.5, g, color::TEXT);
        if click.is_some_and(|c| tr.contains(c)) {
            *clicked = Some(i);
        }
        x += tw + 6.0;
    }
    if hit.focused {
        widgets::ring(p, rect);
    }
    hit
}

/// Knob names for screens.
#[allow(dead_code)]
pub fn knob_label(k: Knob) -> &'static str {
    k.as_str()
}
