// SPDX-License-Identifier: GPL-2.0-or-later
//! Navigation with only a gamepad and with only a keyboard (SPEC §6.6, §8.3 Input), on every
//! screen and every host layer: the real app, headless, against the fake hostd over its unix
//! socket (the same fake the Xvfb tests use).
//!
//! On each screen, every focusable widget of the top layer must be reachable from the focused
//! one with the D-pad (arrow keys) alone. The route there is planned on the focus engine's own
//! layout and then pressed, one button at a time, checking after every press that focus went
//! where the plan said, so the plan and the real input path agree. Focus must never be lost,
//! and B (Escape) must lead back out. Keyboard runs send egui key events only; gamepad runs send
//! gilrs buttons through the same mapping and channel the gamepad thread uses, and no key
//! event at all. Both runs must visit the same widgets in the same order.

#[path = "../tests/support/fake_hostd.rs"]
pub(crate) mod fake_hostd;

use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::json;

use crate::app::{App, Config, Conn, Screen, Section};
use crate::args::Args;
use crate::client::{Client, ClientConfig};
use crate::focus::{spatial_pick, Item};
use crate::input::{Button, ButtonEvent, Dir};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Via {
    Keyboard,
    Pad,
}

fn key_for(b: Button) -> egui::Key {
    use egui::Key;
    match b {
        Button::Dir(Dir::Up) => Key::ArrowUp,
        Button::Dir(Dir::Down) => Key::ArrowDown,
        Button::Dir(Dir::Left) => Key::ArrowLeft,
        Button::Dir(Dir::Right) => Key::ArrowRight,
        Button::A => Key::Enter,
        Button::B => Key::Escape,
        Button::X => Key::X,
        Button::Y => Key::Y,
        Button::Lb => Key::Q,
        Button::Rb => Key::E,
    }
}

fn gilrs_for(b: Button) -> gilrs::Button {
    use gilrs::Button as G;
    match b {
        Button::Dir(Dir::Up) => G::DPadUp,
        Button::Dir(Dir::Down) => G::DPadDown,
        Button::Dir(Dir::Left) => G::DPadLeft,
        Button::Dir(Dir::Right) => G::DPadRight,
        Button::A => G::South,
        Button::B => G::East,
        Button::X => G::West,
        Button::Y => G::North,
        Button::Lb => G::LeftTrigger,
        Button::Rb => G::RightTrigger,
    }
}

const DIRS: [Dir; 4] = [Dir::Up, Dir::Down, Dir::Left, Dir::Right];

struct Live {
    app: App,
    ctx: egui::Context,
    pad: mpsc::Sender<ButtonEvent>,
    via: Via,
    fake: fake_hostd::FakeHostd,
    _home: tempfile::TempDir,
    /// Every focus change, in order (compared between the keyboard and the gamepad run).
    trail: Vec<String>,
    /// Screens checked and how many widgets each had.
    checked: BTreeMap<String, usize>,
}

impl Live {
    fn start(via: Via) -> Live {
        // A short path: the socket path must fit sockaddr_un.
        let home = tempfile::Builder::new().prefix("bathys-").tempdir_in("/tmp").unwrap();
        let fake = fake_hostd::FakeHostd::start(home.path());
        let paths = bathys_proto::Paths::under(home.path());
        let (tx, rx) = mpsc::channel();
        let client = Client::start(
            ClientConfig {
                socket: paths.socket_path(),
                kind: bathys_proto::api::ClientKind::Home,
                version: "test".into(),
                home_appid: None,
            },
            tx,
            || {},
        );
        let (ptx, prx) = mpsc::channel();
        let cfg = Config { args: Args { tester: true, ..Args::default() }, paths, home_dir: None, home_appid: None };
        let app = App::new(cfg, Some(client), Some(rx), Some(prx));
        let ctx = egui::Context::default();
        let mut l = Live {
            app,
            ctx: ctx.clone(),
            pad: ptx,
            via,
            fake,
            _home: home,
            trail: Vec::new(),
            checked: BTreeMap::new(),
        };
        l.app.setup(&ctx);
        assert!(
            l.wait(|a| matches!(a.conn, Conn::Up(_)) && !a.plugins.is_empty()),
            "{via:?}: the app did not connect and list plugins"
        );
        l.settle();
        l
    }

    fn frame(&mut self, buttons: &[Button]) {
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
            ..Default::default()
        };
        for b in buttons {
            match self.via {
                Via::Keyboard => {
                    for pressed in [true, false] {
                        raw.events.push(egui::Event::Key {
                            key: key_for(*b),
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        });
                    }
                }
                Via::Pad => {
                    let mapped = crate::input::pad_button(gilrs_for(*b)).expect("mapped");
                    assert_eq!(mapped, *b);
                    self.pad.send(ButtonEvent::Pressed(mapped)).unwrap();
                    self.pad.send(ButtonEvent::Released(mapped)).unwrap();
                }
            }
        }
        let before = self.app.focus.current().cloned();
        let ctx = self.ctx.clone();
        let _ = ctx.run(raw, |c| self.app.frame(c));
        let after = self.app.focus.current().cloned();
        if after != before {
            if let Some(k) = after {
                self.trail.push(k.0);
            }
        }
    }

    /// Let responses arrive and layout (scroll, heights kept in memory) settle.
    fn settle(&mut self) {
        for _ in 0..8 {
            self.frame(&[]);
            std::thread::sleep(Duration::from_millis(12));
        }
    }

    fn press(&mut self, b: Button) {
        self.frame(&[b]);
        self.settle();
    }

    fn wait(&mut self, f: impl Fn(&App) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(8);
        while Instant::now() < end {
            self.frame(&[]);
            if f(&self.app) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// The selected section's rail key.
    fn rail(&self) -> String {
        format!("rail:{}", self.app.section.label())
    }

    fn focused(&self) -> String {
        self.app.focus.current().map(|k| k.0.clone()).unwrap_or_default()
    }

    /// Let the 1 s input delay of a prompt or confirm pass (without sleeping).
    fn skip_input_delay(&mut self) {
        self.app.start -= Duration::from_millis(1100);
        self.settle();
    }

    fn top_items(&self) -> Vec<Item> {
        let items = self.app.focus.last_items();
        let top = items.iter().map(|i| i.layer).max().unwrap_or(0);
        items.iter().filter(|i| i.layer == top).cloned().collect()
    }

    /// Every focusable widget of the top layer is reachable from the focused one with the
    /// D-pad alone. Returns their number.
    fn check_all_reachable(&mut self, what: &str) -> usize {
        let items = self.top_items();
        let cur =
            self.app.focus.current().cloned().unwrap_or_else(|| panic!("{what} ({:?}): nothing focused", self.via));
        let start = items
            .iter()
            .position(|i| i.key == cur)
            .unwrap_or_else(|| panic!("{what} ({:?}): focus {cur} is not on the top layer", self.via));
        let mut seen = vec![false; items.len()];
        seen[start] = true;
        let mut q = VecDeque::from([start]);
        while let Some(i) = q.pop_front() {
            for (_, j) in neighbours(&items, i, &self.rail()) {
                if !seen[j] {
                    seen[j] = true;
                    q.push_back(j);
                }
            }
        }
        let missing: Vec<&str> = items.iter().zip(&seen).filter(|(_, s)| !**s).map(|(i, _)| i.key.0.as_str()).collect();
        assert!(
            missing.is_empty(),
            "{what} ({:?}): not reachable with the D-pad from {cur}: {missing:?}\nall: {:?}",
            self.via,
            items.iter().map(|i| i.key.0.as_str()).collect::<Vec<_>>()
        );
        self.checked.insert(what.to_owned(), items.len());
        items.len()
    }

    /// Press the D-pad along the planned route until a widget whose key contains `want` has
    /// focus; after every press, focus must be where the plan said.
    fn go_to(&mut self, want: &str) {
        for _ in 0..120 {
            if self.focused().contains(want) {
                return;
            }
            let items = self.top_items();
            let cur = self.app.focus.current().cloned();
            let Some(start) = cur.as_ref().and_then(|c| items.iter().position(|i| &i.key == c)) else {
                panic!("{:?}: lost focus on the way to {want}", self.via)
            };
            let Some((dir, next)) = route(&items, start, &self.rail(), |i| i.key.0.contains(want)) else {
                panic!(
                    "{:?}: no D-pad route from {} to {want} in {:?}",
                    self.via,
                    items[start].key,
                    items.iter().map(|i| i.key.0.as_str()).collect::<Vec<_>>()
                )
            };
            let expect = items[next].key.clone();
            self.press(Button::Dir(dir));
            assert_eq!(
                self.app.focus.current(),
                Some(&expect),
                "{:?}: {dir:?} from {} went elsewhere",
                self.via,
                items[start].key
            );
        }
        panic!("{:?}: {want} not reached", self.via);
    }

    fn section(&mut self, s: Section) {
        // Back to the root of the current section, then onto the rail.
        for _ in 0..4 {
            if self.app.stack.len() <= 1 {
                break;
            }
            self.press(Button::B);
        }
        self.go_to("rail:");
        self.go_to(&format!("rail:{}", s.label()));
        self.press(Button::A);
        assert!(self.wait(|a| a.section == s), "{:?}: {s:?} did not open", self.via);
        self.settle();
    }
}

/// The widget focus reaches from `items[i]` in each direction (the engine's own rule). A
/// focused widget that is not fully visible is scrolled into view (centred) first, as the app
/// does, so left and right are
/// planned on what is visible once `items[i]` has focus: the other items of its scroll area
/// move with it.
fn neighbours(items: &[Item], i: usize, rail: &str) -> Vec<(Dir, usize)> {
    let c = &items[i];
    let same_area = |a: Option<egui::Rect>, b: Option<egui::Rect>| match (a, b) {
        (Some(a), Some(b)) => (a.min - b.min).length() < 0.5 && (a.max - b.max).length() < 0.5,
        _ => false,
    };
    // Only a widget that is not fully visible is scrolled (and then centred).
    let dy = c.clip.filter(|clip| !clip.contains_rect(c.rect)).map_or(0.0, |clip| clip.center().y - c.rect.center().y);
    let scrolled = |it: &Item| -> Item {
        let mut it = it.clone();
        if same_area(it.clip, c.clip) {
            it.rect = it.rect.translate(egui::vec2(0.0, dy));
        }
        it
    };
    let c = scrolled(c);
    let mut out = Vec::new();
    for d in DIRS {
        if (d.horizontal() && c.takes_horizontal) || (!d.horizontal() && c.takes_vertical) {
            continue;
        }
        let cands: Vec<(usize, egui::Rect)> = items
            .iter()
            .enumerate()
            .filter(|(j, it)| *j != i && it.key != c.key)
            .filter_map(|(j, it)| Some((j, scrolled(it).nav_rect(d)?)))
            .collect();
        let rects: Vec<egui::Rect> = cands.iter().map(|x| x.1).collect();
        let from = c.nav_rect(d).unwrap_or(c.rect);
        let picked = spatial_pick(&rects, from, d).map(|k| cands[k].0);
        // The app's rail rule (App::rail_moves) on top of the spatial one.
        let on_rail = |j: usize| items[j].key.0.starts_with("rail:");
        let picked = match d {
            Dir::Right if on_rail(i) && picked.is_none() => (0..items.len()).find(|&j| !on_rail(j)),
            Dir::Left if !on_rail(i) && !c.takes_horizontal && picked.is_none_or(on_rail) => {
                items.iter().position(|it| it.key.0 == rail).or(picked)
            }
            _ => picked,
        };
        if let Some(j) = picked {
            out.push((d, j));
        }
    }
    out
}

/// First step of a shortest D-pad route from `start` to an item matching `goal`.
fn route(items: &[Item], start: usize, rail: &str, goal: impl Fn(&Item) -> bool) -> Option<(Dir, usize)> {
    let mut first: Vec<Option<(Dir, usize)>> = vec![None; items.len()];
    let mut seen = vec![false; items.len()];
    seen[start] = true;
    let mut q = VecDeque::from([start]);
    while let Some(i) = q.pop_front() {
        if i != start && goal(&items[i]) {
            return first[i];
        }
        for (d, j) in neighbours(items, i, rail) {
            if !seen[j] {
                seen[j] = true;
                first[j] = if i == start { Some((d, j)) } else { first[i] };
                q.push_back(j);
            }
        }
    }
    None
}

/// The whole tour, with one input source.
fn tour(via: Via) -> Live {
    let mut l = Live::start(via);
    let demo = fake_hostd::DEMO;

    // Every section's root screen.
    for s in l.app.sections() {
        l.section(s);
        l.check_all_reachable(&format!("section {}", s.label()));
        // Right on the section's rail item enters its content, whatever the layout; Left from
        // the content's first widget comes back to that rail item (not a neighbouring section).
        let rail = format!("rail:{}", s.label());
        assert_eq!(l.focused(), rail, "{via:?}");
        l.press(Button::Dir(Dir::Right));
        assert!(!l.focused().starts_with("rail:"), "{via:?}: Right on {rail} stays on the rail");
        l.check_all_reachable(&format!("section {} content", s.label()));
        l.press(Button::Dir(Dir::Left));
        assert_eq!(l.focused(), rail, "{via:?}: Left from the content of {}", s.label());
    }

    // The tester's Key test screen: open it, every widget reachable, B leaves it.
    l.section(Section::Tester);
    l.go_to("tester:keytest");
    l.press(Button::A);
    assert!(l.wait(|a| matches!(a.screen(), Screen::KeyTest)), "{via:?}: Key test screen");
    l.settle();
    l.check_all_reachable("key test");
    assert_eq!(l.focused(), "keytest:clear", "{via:?}: the screen opens on its only button");
    l.press(Button::B);
    assert!(matches!(l.app.screen(), Screen::Section(Section::Tester)), "{via:?}: B leaves the Key test screen");
    assert_eq!(l.focused(), "tester:keytest", "{via:?}: focus back where it was");

    // The plugin page, every tab of it.
    l.section(Section::Plugins);
    l.go_to(&format!("plug:{demo}"));
    l.press(Button::A);
    assert!(l.wait(|a| matches!(a.screen(), Screen::Plugin(_))), "{via:?}: plugin page");
    l.settle();
    let id = bathys_proto::manifest::PluginId::new(demo).unwrap();
    let mut tabs = Vec::new();
    for _ in 0..10 {
        let tab = l.app.plugin_tab.get(&id).copied().unwrap_or(crate::app::PluginTab::Panels);
        if tabs.contains(&tab) {
            break;
        }
        tabs.push(tab);
        l.settle();
        l.check_all_reachable(&format!("plugin page: {}", tab.label()));
        l.go_to("ptabs:");
        l.press(Button::Rb);
    }
    assert!(tabs.len() >= 6, "{via:?}: RB walks every page tab: {tabs:?}");

    // Layers drawn above the panel: back to the Panels tab.
    for _ in 0..10 {
        if l.app.plugin_tab.get(&id) == Some(&crate::app::PluginTab::Panels) {
            break;
        }
        l.go_to("ptabs:");
        l.press(Button::Rb);
    }
    l.settle();
    // A select popup.
    l.go_to("k:sel");
    l.press(Button::A);
    assert!(l.app.popup.is_some(), "{via:?}: A on a select opens its options");
    l.check_all_reachable("select popup");
    l.press(Button::B);
    assert!(l.app.popup.is_none() && l.focused().contains("k:sel"), "{via:?}: B closes the popup, focus back");
    // Details (Y) of a button.
    l.go_to("k:inc");
    l.press(Button::Y);
    assert!(l.app.details.is_some(), "{via:?}: Y opens details");
    l.check_all_reachable("details dialog");
    l.press(Button::B);
    assert!(l.app.details.is_none() && l.focused().contains("k:inc"));
    // A plugin modal.
    l.go_to("k:modal");
    let t = Instant::now();
    l.press(Button::A);
    assert!(l.wait(|a| !a.modals.is_empty()), "{via:?}: modal opened");
    l.settle();
    l.check_all_reachable("plugin modal");
    l.press(Button::B);
    assert!(l.app.modals.is_empty());
    assert!(l.fake.wait_for("surface.close", t, Duration::from_secs(3), |p| p["surface"] == "modal").is_some());
    // A host confirm from the plugin.
    l.go_to("k:ask");
    let t = Instant::now();
    l.press(Button::A);
    assert!(l.wait(|a| !a.dialogs.is_empty()), "{via:?}: confirm");
    l.settle();
    l.check_all_reachable("confirm dialog");
    l.press(Button::B);
    assert!(l.fake.wait_for("dialog.answer", t, Duration::from_secs(3), |p| p["value"] == json!(false)).is_some());
    assert!(l.wait(|a| a.dialogs.is_empty()));
    // The fullscreen image viewer.
    l.go_to("k:img");
    l.press(Button::A);
    assert!(l.app.viewer.is_some(), "{via:?}: viewer");
    l.check_all_reachable("image viewer");
    l.press(Button::B);
    assert!(l.app.viewer.is_none());
    // The Run-this-yourself card.
    l.go_to("k:instr");
    l.press(Button::A);
    assert!(l.app.card.is_some(), "{via:?}: Run this yourself card");
    l.check_all_reachable("Run this yourself card");
    l.press(Button::B);
    assert!(l.app.card.is_none());

    // Host dialogs pushed by hostd: openUrl (a confirm), hardware, details.
    for (name, extra) in [
        (
            "openUrl dialog",
            json!({"kind": "openUrl", "title": "Open this page?", "url": "https://www.example.com/guide", "domain": "example.com", "confirm": true}),
        ),
        (
            "hardware confirm",
            json!({"kind": "hardware", "knob": "fan", "title": "Let Demo Notes set the fan to Quiet?", "body": "The fan returns to Auto at 90 °C.", "ok": "Allow", "cancel": "Cancel"}),
        ),
        ("details from hostd", json!({"kind": "details", "title": "About", "body": "Text", "lines": ["One", "Two"]})),
    ] {
        let id = format!("{:032x}", l.checked.len() + 1);
        let mut p = json!({"dialogId": id, "plugin": demo, "pluginName": "Demo Notes"});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        l.fake.push("dialog.open", p);
        assert!(l.wait(|a| !a.dialogs.is_empty()), "{via:?}: {name}");
        l.settle();
        l.check_all_reachable(name);
        l.skip_input_delay();
        let t = Instant::now();
        l.press(Button::B);
        assert!(
            l.fake.wait_for("dialog.answer", t, Duration::from_secs(3), |p| p["dialogId"] == json!(id)).is_some(),
            "{name}"
        );
        assert!(l.wait(|a| a.dialogs.is_empty()), "{via:?}: {name} closed");
    }

    // Store: an entry, Install, the consent prompt.
    l.section(Section::Store);
    l.go_to(&format!("store:{}", fake_hostd::STORE_PLUGIN));
    l.press(Button::A);
    assert!(l.wait(|a| matches!(a.screen(), Screen::StoreEntry(_))), "{via:?}: store entry");
    l.settle();
    l.check_all_reachable("store entry");
    l.go_to(&format!("store:install:{}", fake_hostd::STORE_PLUGIN));
    l.press(Button::A);
    assert!(l.wait(|a| !a.consents.is_empty()), "{via:?}: consent prompt");
    l.settle();
    assert!(l.focused().ends_with(":deny"), "{via:?}: consent opens on Don't allow");
    l.check_all_reachable("consent prompt");
    l.skip_input_delay();
    let t = Instant::now();
    l.press(Button::B);
    assert!(
        l.fake.wait_for("consent.answer", t, Duration::from_secs(3), |p| p["accept"] == json!(false)).is_some(),
        "{via:?}: B refuses"
    );
    l.press(Button::B);
    assert!(matches!(l.app.screen(), Screen::Section(Section::Store)), "{via:?}: B leaves the entry");

    // Host settings: the L2 debug-port notice (a host confirm).
    l.section(Section::Settings);
    l.go_to("set:l2");
    l.press(Button::A);
    assert!(l.app.local_dialog.is_some(), "{via:?}: turning L2 on shows the debug-port notice first");
    l.settle();
    l.check_all_reachable("debug-port notice");
    l.skip_input_delay();
    l.press(Button::B);
    assert!(l.app.local_dialog.is_none());
    assert!(!l.fake.ops("settings.set").iter().any(|r| r.p["key"] == "layers.l2"), "B changed nothing");
    l
}

#[test]
fn every_screen_and_layer_works_with_only_a_keyboard_and_with_only_a_gamepad() {
    let k = tour(Via::Keyboard);
    let p = tour(Via::Pad);
    assert_eq!(k.checked, p.checked, "both input sources reach the same screens with the same widgets");
    assert_eq!(k.trail, p.trail, "both input sources move focus identically");
    assert!(k.checked.len() >= 25, "screens checked: {:#?}", k.checked);
    eprintln!("screens checked (widgets each): {:#?}", k.checked);
}
