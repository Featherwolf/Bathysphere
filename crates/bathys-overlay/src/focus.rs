// SPDX-License-Identifier: GPL-2.0-or-later
//! The focus engine (SPEC §6.6): spatial D-pad navigation between focusable nodes, A/X/Y on the
//! focused node, LB/RB on the innermost tab group, layers (surface, modal, dialog, popup, viewer,
//! consent) where only the top layer takes focus, and focus restoration by key (or path) across
//! re-renders: when the focused node is gone, focus moves to the next focusable node in reading
//! order, else the previous one.
//!
//! egui is immediate mode, so every frame each focusable widget [`FocusEngine::register`]s its
//! key and rectangle. Movement at the start of a frame uses the rectangles of the previous frame;
//! the widgets of the current frame then learn whether they are focused or activated.

use std::collections::BTreeMap;

use eframe::egui::{Pos2, Rect};

use crate::input::{Action, Dir};

/// Focus layers, bottom to top. B closes the topmost (§6.6).
pub mod layer {
    /// Host screens and plugin surfaces.
    pub const BASE: u8 = 0;
    /// A plugin modal.
    pub const MODAL: u8 = 1;
    /// A host dialog (`ui.confirm`, details, openUrl, hardware, Run-this-yourself).
    pub const DIALOG: u8 = 2;
    /// A select popup or link list.
    pub const POPUP: u8 = 3;
    /// The fullscreen image viewer.
    pub const VIEWER: u8 = 4;
    /// Home's root-action approval prompt (§12).
    pub const APPROVAL: u8 = 5;
    /// A consent prompt (drawn above everything, never covered by dialogs, §4, §5.3).
    pub const CONSENT: u8 = 6;
}

/// Identity of a focusable widget: stable across frames (built from the surface instance and
/// the node's `key`, or its index path when it has none).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FocusKey(pub String);

impl FocusKey {
    /// From anything printable.
    pub fn new(s: impl Into<String>) -> FocusKey {
        FocusKey(s.into())
    }
}

impl std::fmt::Display for FocusKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The footer legend of a focused widget (§6.6). `a: None` is a readable stop (no A legend).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Legend {
    /// A.
    pub a: Option<String>,
    /// X.
    pub x: Option<String>,
    /// Y.
    pub y: Option<String>,
}

impl Legend {
    /// Only an A legend.
    pub fn a(label: impl Into<String>) -> Legend {
        Legend { a: Some(label.into()), ..Legend::default() }
    }
}

/// One focusable widget in one frame.
#[derive(Debug, Clone)]
pub struct Item {
    /// Key.
    pub key: FocusKey,
    /// Screen rectangle.
    pub rect: Rect,
    /// Layer ([`layer`]).
    pub layer: u8,
    /// Tab groups that contain it, outermost first.
    pub groups: Vec<String>,
    /// Footer legend.
    pub legend: Legend,
    /// Left/right go to the widget (slider, gallery hero) instead of moving focus.
    pub takes_horizontal: bool,
    /// Up/down go to the widget (fullscreen gallery) instead of moving focus.
    pub takes_vertical: bool,
    /// The part of the screen it can be seen in (its scroll area). Left/right consider only the
    /// visible part, so D-pad right on a fixed footer never jumps into a scrolled-away body row
    /// whose full rectangle happens to share the footer's height.
    pub clip: Option<Rect>,
}

impl Item {
    /// A plain item on `layer`.
    pub fn new(key: FocusKey, rect: Rect, layer: u8, legend: Legend) -> Item {
        Item {
            key,
            rect,
            layer,
            groups: Vec::new(),
            legend,
            takes_horizontal: false,
            takes_vertical: false,
            clip: None,
        }
    }

    /// Only `clip` of the screen shows it.
    pub fn clipped(mut self, clip: Rect) -> Item {
        self.clip = Some(clip);
        self
    }

    /// The rectangle used to navigate in `dir` from or to it: the visible part for left/right
    /// (`None` when nothing of it shows), the whole of it for up/down (scrolling reveals it).
    pub fn nav_rect(&self, dir: Dir) -> Option<Rect> {
        match self.clip {
            Some(c) if dir.horizontal() => {
                let v = self.rect.intersect(c);
                (v.is_positive()).then_some(v)
            }
            _ => Some(self.rect),
        }
    }

    /// Left/right adjust this widget.
    pub fn horizontal(mut self) -> Item {
        self.takes_horizontal = true;
        self
    }
}

/// What a widget learns when it registers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ItemState {
    /// It has focus.
    pub focused: bool,
    /// A was pressed on it this frame.
    pub activated: bool,
    /// X was pressed on it this frame.
    pub secondary: bool,
    /// Y was pressed on it this frame.
    pub options: bool,
    /// A direction it takes was pressed this frame.
    pub adjust: Option<Dir>,
    /// Focus just moved here: scroll it into view, centred.
    pub scroll: bool,
}

/// Frames a [`FocusEngine::prefer`] wish waits for its widget.
pub const PREFER_FRAMES: u32 = 8;

/// Pick the best item in `dir` from `from` (indexes into `rects`), or `None`.
///
/// Candidates lie strictly beyond `from`'s centre in `dir`. The score is the gap along the
/// axis plus six times the gap across it (0 when the two overlap across the axis), plus a
/// tenth of the centre offset across the axis, so aligned neighbours win over closer diagonal
/// ones. Ties go to the earlier item (reading order).
pub fn spatial_pick(rects: &[Rect], from: Rect, dir: Dir) -> Option<usize> {
    let fc = from.center();
    let mut best: Option<(f32, usize)> = None;
    for (i, r) in rects.iter().enumerate() {
        if *r == from {
            continue;
        }
        let c = r.center();
        let (ahead, along_gap, across_gap, across_off) = match dir {
            Dir::Down => (
                c.y > fc.y + 0.5,
                (r.min.y - from.max.y).max(0.0),
                interval_gap(r.x_range(), from.x_range()),
                (c.x - fc.x).abs(),
            ),
            Dir::Up => (
                c.y < fc.y - 0.5,
                (from.min.y - r.max.y).max(0.0),
                interval_gap(r.x_range(), from.x_range()),
                (c.x - fc.x).abs(),
            ),
            Dir::Right => (
                c.x > fc.x + 0.5,
                (r.min.x - from.max.x).max(0.0),
                interval_gap(r.y_range(), from.y_range()),
                (c.y - fc.y).abs(),
            ),
            Dir::Left => (
                c.x < fc.x - 0.5,
                (from.min.x - r.max.x).max(0.0),
                interval_gap(r.y_range(), from.y_range()),
                (c.y - fc.y).abs(),
            ),
        };
        if !ahead {
            continue;
        }
        // A candidate whose centre lies within the source's span across the axis is "straight
        // ahead": no offset, so reading order decides between several (a wide tab strip goes
        // to the first chip below it, not the one nearest its middle).
        let within = match dir {
            Dir::Down | Dir::Up => from.x_range().contains(c.x),
            Dir::Left | Dir::Right => from.y_range().contains(c.y),
        };
        let across_off = if within { 0.0 } else { across_off };
        // Left/right only to things that share some of the row (else D-pad right in a list
        // would jump to a far column below).
        if dir.horizontal() && across_gap > from.height().max(r.height()) * 2.0 {
            continue;
        }
        let score = along_gap + 6.0 * across_gap + 0.1 * across_off;
        if best.is_none_or(|(s, _)| score < s - 0.01) {
            best = Some((score, i));
        }
    }
    best.map(|(_, i)| i)
}

fn interval_gap(a: eframe::egui::Rangef, b: eframe::egui::Rangef) -> f32 {
    if a.max < b.min {
        b.min - a.max
    } else if b.max < a.min {
        a.min - b.max
    } else {
        0.0
    }
}

/// Where focus goes when `lost` is no longer present: the first key after it in the old reading
/// order that still exists, else the nearest before it, else the first present item.
pub fn restore_target<'a>(old: &[FocusKey], lost: &FocusKey, present: &'a [FocusKey]) -> Option<&'a FocusKey> {
    let find = |k: &FocusKey| present.iter().find(|p| *p == k);
    if let Some(i) = old.iter().position(|k| k == lost) {
        if let Some(k) = old[i + 1..].iter().find_map(find) {
            return Some(k);
        }
        if let Some(k) = old[..i].iter().rev().find_map(find) {
            return Some(k);
        }
    }
    present.first()
}

/// The engine. One per window.
#[derive(Debug, Default)]
pub struct FocusEngine {
    current: Option<FocusKey>,
    items: Vec<Item>,
    prev: Vec<Item>,
    group_stack: Vec<String>,
    activate: Option<FocusKey>,
    secondary: Option<FocusKey>,
    options: Option<FocusKey>,
    adjust: Option<(FocusKey, Dir)>,
    tab_switch: Option<(String, i32)>,
    scroll_pending: bool,
    saved: BTreeMap<u8, FocusKey>,
    prefer: Option<(FocusKey, u32)>,
    declared_top: u8,
    layer: u8,
    pointer_blocked: bool,
}

impl FocusEngine {
    /// A fresh engine.
    pub fn new() -> FocusEngine {
        FocusEngine::default()
    }

    /// Ignore pointer clicks this frame (input delay of consent prompts and confirms, §4).
    pub fn block_pointer(&mut self, blocked: bool) {
        self.pointer_blocked = blocked;
    }

    /// Are pointer clicks ignored this frame?
    pub fn pointer_blocked(&self) -> bool {
        self.pointer_blocked
    }

    /// The focused key.
    pub fn current(&self) -> Option<&FocusKey> {
        self.current.as_ref()
    }

    /// Top focus layer of the previous frame.
    pub fn top_layer(&self) -> u8 {
        self.prev.iter().map(|i| i.layer).max().unwrap_or(0).max(self.declared_top)
    }

    /// Apply this frame's actions using last frame's layout. Returns the actions the engine did
    /// not take: `Back`, tab switches outside any group, and A/X/Y with nothing focused.
    pub fn begin_frame(&mut self, actions: &[Action]) -> Vec<Action> {
        self.items.clear();
        self.group_stack.clear();
        self.activate = None;
        self.secondary = None;
        self.options = None;
        self.adjust = None;
        self.tab_switch = None;
        self.layer = layer::BASE;
        let top = self.top_layer();
        let mut rest = Vec::new();
        for a in actions {
            let cur =
                self.current.clone().and_then(|k| self.prev.iter().find(|i| i.key == k && i.layer == top).cloned());
            match (*a, cur) {
                (Action::Move(d), Some(c))
                    if (d.horizontal() && c.takes_horizontal) || (!d.horizontal() && c.takes_vertical) =>
                {
                    self.adjust = Some((c.key.clone(), d));
                }
                (Action::Move(d), Some(c)) => {
                    let cands: Vec<(&Item, Rect)> = self
                        .prev
                        .iter()
                        .filter(|i| i.layer == top && i.key != c.key)
                        .filter_map(|i| Some((i, i.nav_rect(d)?)))
                        .collect();
                    let rects: Vec<Rect> = cands.iter().map(|(_, r)| *r).collect();
                    let from = c.nav_rect(d).unwrap_or(c.rect);
                    if let Some(i) = spatial_pick(&rects, from, d) {
                        self.current = Some(cands[i].0.key.clone());
                        self.scroll_pending = true;
                    }
                }
                (Action::Move(_), None) => {
                    if let Some(first) = self.prev.iter().find(|i| i.layer == top) {
                        self.current = Some(first.key.clone());
                        self.scroll_pending = true;
                    }
                }
                (Action::Activate, Some(c)) => self.activate = Some(c.key),
                (Action::Secondary, Some(c)) => self.secondary = Some(c.key),
                (Action::Options, Some(c)) => self.options = Some(c.key),
                (Action::TabPrev | Action::TabNext, Some(c)) if !c.groups.is_empty() => {
                    let delta = if *a == Action::TabPrev { -1 } else { 1 };
                    self.tab_switch = Some((c.groups.last().cloned().unwrap_or_default(), delta));
                }
                (other, _) => rest.push(other),
            }
        }
        rest
    }

    /// Widgets registered from here on belong to `layer`.
    pub fn set_layer(&mut self, layer: u8) {
        self.layer = layer;
        self.declared_top = self.declared_top.max(layer);
    }

    /// The layer new registrations go to.
    pub fn layer(&self) -> u8 {
        self.layer
    }

    /// Declare that layers above `l` are closed (call once per frame before `end_frame`).
    pub fn declare_top(&mut self, l: u8) {
        self.declared_top = l;
    }

    /// Open a tab group (LB/RB switch the innermost group that contains the focus).
    pub fn begin_group(&mut self, name: impl Into<String>) {
        self.group_stack.push(name.into());
    }

    /// Close the innermost tab group.
    pub fn end_group(&mut self) {
        self.group_stack.pop();
    }

    /// LB (−1) or RB (+1) for `group` this frame.
    pub fn take_tab_switch(&mut self, group: &str) -> Option<i32> {
        match &self.tab_switch {
            Some((g, d)) if g == group => {
                let d = *d;
                self.tab_switch = None;
                Some(d)
            }
            _ => None,
        }
    }

    /// Register a focusable widget for this frame.
    pub fn register(&mut self, mut item: Item) -> ItemState {
        item.layer = item.layer.max(self.layer);
        item.groups = self.group_stack.clone();
        let focused = self.current.as_ref() == Some(&item.key);
        let st = ItemState {
            focused,
            activated: focused && self.activate.as_ref() == Some(&item.key),
            secondary: focused && self.secondary.as_ref() == Some(&item.key),
            options: focused && self.options.as_ref() == Some(&item.key),
            adjust: self.adjust.as_ref().filter(|(k, _)| *k == item.key).map(|(_, d)| *d),
            scroll: focused && self.scroll_pending,
        };
        if st.scroll {
            self.scroll_pending = false;
        }
        if st.activated {
            self.activate = None;
        }
        self.items.push(item);
        st
    }

    /// Focus `key` (pointer click, a screen's initial focus).
    pub fn focus(&mut self, key: FocusKey) {
        if self.current.as_ref() != Some(&key) {
            self.current = Some(key);
            self.scroll_pending = true;
        }
    }

    /// When focus has to be placed (nothing focused, the focused widget is gone, or a new layer
    /// opened), prefer `key`. The wish lasts a few frames, so it can name a widget of a screen
    /// that is drawn from the next frame on.
    pub fn prefer(&mut self, key: FocusKey) {
        self.prefer = Some((key, PREFER_FRAMES));
    }

    /// The legend of the focused widget (this frame's, else the last finished frame's).
    pub fn legend(&self) -> Option<&Legend> {
        let k = self.current.as_ref()?;
        self.items.iter().chain(self.prev.iter()).find(|i| &i.key == k).map(|i| &i.legend)
    }

    /// Items registered this frame, in reading order.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Fix the focus after a frame: keep it if its widget is still there on the top layer,
    /// move into a newly opened layer, restore the saved focus of a layer that came back on
    /// top, or apply the reading-order rule when the focused widget is gone.
    pub fn end_frame(&mut self) {
        let top = self.items.iter().map(|i| i.layer).max().unwrap_or(0).max(self.declared_top);
        self.saved.retain(|l, _| *l <= top);
        let top_keys: Vec<FocusKey> = self.items.iter().filter(|i| i.layer == top).map(|i| i.key.clone()).collect();
        let cur_item = self.current.as_ref().and_then(|k| self.items.iter().find(|i| &i.key == k));
        let prefer = match self.prefer.take() {
            Some((p, _)) if top_keys.contains(&p) => Some(p),
            Some((p, n)) if n > 1 => {
                self.prefer = Some((p, n - 1));
                None
            }
            _ => None,
        };
        match cur_item {
            Some(i) if i.layer == top => {
                // Focus is fine where it is; an unused wish keeps waiting (for its frames).
                if let Some(p) = prefer {
                    self.prefer = Some((p, 1));
                }
            }
            Some(i) => {
                // A layer opened above the focus: remember it and go up.
                let l = i.layer;
                if let Some(k) = self.current.take() {
                    self.saved.insert(l, k);
                }
                self.current = prefer.or_else(|| top_keys.first().cloned());
                self.scroll_pending = true;
            }
            None => {
                let saved = self.saved.get(&top).filter(|k| top_keys.contains(k)).cloned();
                let next = if let Some(s) = saved {
                    self.saved.remove(&top);
                    Some(s)
                } else if let Some(p) = prefer {
                    Some(p)
                } else if let Some(lost) = &self.current {
                    let old: Vec<FocusKey> =
                        self.prev.iter().filter(|i| i.layer == top).map(|i| i.key.clone()).collect();
                    restore_target(&old, lost, &top_keys).cloned()
                } else {
                    top_keys.first().cloned()
                };
                if next != self.current {
                    self.scroll_pending = next.is_some();
                }
                self.current = next;
            }
        }
        self.prev = std::mem::take(&mut self.items);
        self.declared_top = 0;
    }

    /// The rectangle of the focused widget in the last finished frame.
    pub fn current_rect(&self) -> Option<Rect> {
        let k = self.current.as_ref()?;
        self.prev.iter().find(|i| &i.key == k).map(|i| i.rect)
    }

    /// The items of the last finished frame (tests, debugging).
    pub fn last_items(&self) -> &[Item] {
        &self.prev
    }

    /// Keys and centres of the last finished frame's items.
    pub fn last_frame(&self) -> Vec<(FocusKey, Pos2)> {
        self.prev.iter().map(|i| (i.key.clone(), i.rect.center())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    }

    #[test]
    fn spatial_prefers_aligned_neighbours() {
        // A 2x2 grid plus a wide item below.
        let rects = [
            r(0., 0., 100., 40.),
            r(120., 0., 100., 40.),
            r(0., 60., 100., 40.),
            r(120., 60., 100., 40.),
            r(0., 120., 220., 40.),
        ];
        assert_eq!(spatial_pick(&rects, rects[0], Dir::Right), Some(1));
        assert_eq!(spatial_pick(&rects, rects[0], Dir::Down), Some(2));
        assert_eq!(spatial_pick(&rects, rects[1], Dir::Down), Some(3));
        assert_eq!(spatial_pick(&rects, rects[3], Dir::Down), Some(4));
        assert_eq!(spatial_pick(&rects, rects[4], Dir::Up), Some(2), "ties go to reading order");
        // A wide strip above two chips goes to the first one.
        let strip = r(0., 0., 600., 40.);
        let chips = [strip, r(0., 60., 60., 40.), r(70., 60., 60., 40.)];
        assert_eq!(spatial_pick(&chips, strip, Dir::Down), Some(1));
        assert_eq!(spatial_pick(&rects, rects[0], Dir::Up), None);
        assert_eq!(spatial_pick(&rects, rects[0], Dir::Left), None);
    }

    #[test]
    fn horizontal_moves_stay_near_the_row() {
        // A vertical list on the left, a far item lower right.
        let rects = [r(0., 0., 100., 40.), r(0., 50., 100., 40.), r(400., 400., 100., 40.)];
        assert_eq!(spatial_pick(&rects, rects[0], Dir::Right), None);
        assert_eq!(spatial_pick(&rects, rects[0], Dir::Down), Some(1));
    }

    #[test]
    fn left_right_ignore_the_scrolled_away_part_of_a_body_row() {
        // A scroll body (clip y 0..600) with a tall row whose full rectangle reaches down past
        // the fixed footer; the footer holds "no" and "yes" side by side.
        let mut e = FocusEngine::new();
        let body = r(0., 0., 800., 600.);
        let frame = |e: &mut FocusEngine, acts: &[Action]| {
            e.begin_frame(acts);
            // y 330..990: only 330..600 shows; its centre (660) is level with the footer.
            e.register(Item::new(FocusKey::new("row"), r(0., 330., 800., 660.), 0, Legend::default()).clipped(body));
            e.register(Item::new(FocusKey::new("no"), r(0., 640., 150., 50.), 0, Legend::default()));
            e.register(Item::new(FocusKey::new("yes"), r(160., 640., 150., 50.), 0, Legend::default()));
            e.end_frame();
        };
        frame(&mut e, &[]);
        e.focus(FocusKey::new("no"));
        frame(&mut e, &[]);
        frame(&mut e, &[Action::Move(Dir::Right)]);
        assert_eq!(e.current(), Some(&FocusKey::new("yes")));
        frame(&mut e, &[Action::Move(Dir::Up)]);
        assert_eq!(e.current(), Some(&FocusKey::new("row")), "up still reaches the body");
    }

    #[test]
    fn diagonal_loses_to_straight_even_if_closer() {
        let from = r(0., 0., 100., 40.);
        let rects = [from, r(110., 45., 100., 40.), r(0., 100., 100., 40.)];
        assert_eq!(spatial_pick(&rects, from, Dir::Down), Some(2));
    }

    #[test]
    fn restore_goes_next_then_previous() {
        let k = |s: &str| FocusKey::new(s);
        let old = vec![k("a"), k("b"), k("c"), k("d")];
        assert_eq!(restore_target(&old, &k("b"), &[k("a"), k("c"), k("d")]), Some(&k("c")));
        assert_eq!(restore_target(&old, &k("b"), &[k("a"), k("d")]), Some(&k("d")));
        assert_eq!(restore_target(&old, &k("d"), &[k("a"), k("b")]), Some(&k("b")));
        assert_eq!(restore_target(&old, &k("x"), &[k("q")]), Some(&k("q")));
        assert_eq!(restore_target(&old, &k("a"), &[]), None);
    }

    fn frame(e: &mut FocusEngine, actions: &[Action], items: &[(&str, Rect, u8)]) -> Vec<(String, ItemState)> {
        e.begin_frame(actions);
        let out = items
            .iter()
            .map(|(k, rect, l)| (k.to_string(), e.register(Item::new(FocusKey::new(*k), *rect, *l, Legend::a("OK")))))
            .collect();
        e.end_frame();
        out
    }

    #[test]
    fn engine_moves_activates_and_restores_by_key() {
        let mut e = FocusEngine::new();
        let a = r(0., 0., 100., 40.);
        let b = r(0., 50., 100., 40.);
        let c = r(0., 100., 100., 40.);
        frame(&mut e, &[], &[("a", a, 0), ("b", b, 0), ("c", c, 0)]);
        assert_eq!(e.current(), Some(&FocusKey::new("a")), "first item gets focus");
        frame(&mut e, &[Action::Move(Dir::Down)], &[("a", a, 0), ("b", b, 0), ("c", c, 0)]);
        assert_eq!(e.current(), Some(&FocusKey::new("b")));
        let st = frame(&mut e, &[Action::Activate], &[("a", a, 0), ("b", b, 0), ("c", c, 0)]);
        assert!(st[1].1.activated && !st[0].1.activated);
        // Re-render with b moved (same key): focus stays on b.
        frame(&mut e, &[], &[("b", a, 0), ("a", b, 0), ("c", c, 0)]);
        assert_eq!(e.current(), Some(&FocusKey::new("b")));
        // b removed: next in old reading order is "a" (it followed b in the last frame).
        frame(&mut e, &[], &[("a", b, 0), ("c", c, 0)]);
        assert_eq!(e.current(), Some(&FocusKey::new("a")));
    }

    #[test]
    fn layers_take_focus_and_give_it_back() {
        let mut e = FocusEngine::new();
        let a = r(0., 0., 100., 40.);
        let b = r(0., 50., 100., 40.);
        frame(&mut e, &[], &[("a", a, 0), ("b", b, 0)]);
        frame(&mut e, &[Action::Move(Dir::Down)], &[("a", a, 0), ("b", b, 0)]);
        assert_eq!(e.current(), Some(&FocusKey::new("b")));
        // A dialog opens with a preferred Cancel.
        e.begin_frame(&[]);
        e.register(Item::new(FocusKey::new("a"), a, 0, Legend::default()));
        e.register(Item::new(FocusKey::new("b"), b, 0, Legend::default()));
        e.register(Item::new(FocusKey::new("ok"), r(500., 0., 80., 40.), layer::DIALOG, Legend::default()));
        e.register(Item::new(FocusKey::new("cancel"), r(600., 0., 80., 40.), layer::DIALOG, Legend::default()));
        e.prefer(FocusKey::new("cancel"));
        e.end_frame();
        assert_eq!(e.current(), Some(&FocusKey::new("cancel")));
        // Moving cannot leave the dialog.
        frame(
            &mut e,
            &[Action::Move(Dir::Down)],
            &[("a", a, 0), ("b", b, 0), ("ok", r(500., 0., 80., 40.), 2), ("cancel", r(600., 0., 80., 40.), 2)],
        );
        assert_eq!(e.current(), Some(&FocusKey::new("cancel")));
        frame(
            &mut e,
            &[Action::Move(Dir::Left)],
            &[("a", a, 0), ("b", b, 0), ("ok", r(500., 0., 80., 40.), 2), ("cancel", r(600., 0., 80., 40.), 2)],
        );
        assert_eq!(e.current(), Some(&FocusKey::new("ok")));
        // The dialog closes: focus goes back to b.
        frame(&mut e, &[], &[("a", a, 0), ("b", b, 0)]);
        assert_eq!(e.current(), Some(&FocusKey::new("b")));
    }

    #[test]
    fn sliders_take_left_right_and_tabs_go_to_innermost_group() {
        let mut e = FocusEngine::new();
        let s = r(0., 0., 300., 40.);
        let other = r(320., 0., 100., 40.);
        for actions in [&[][..], &[Action::Move(Dir::Right)][..], &[Action::TabNext][..]] {
            e.begin_frame(actions);
            e.begin_group("outer");
            e.begin_group("inner");
            let st = e.register(Item::new(FocusKey::new("slider"), s, 0, Legend::default()).horizontal());
            e.end_group();
            e.register(Item::new(FocusKey::new("x"), other, 0, Legend::default()));
            e.end_group();
            if actions == [Action::Move(Dir::Right)] {
                assert_eq!(st.adjust, Some(Dir::Right), "slider adjusts instead of moving focus");
            }
            if actions == [Action::TabNext] {
                assert_eq!(e.take_tab_switch("outer"), None);
                assert_eq!(e.take_tab_switch("inner"), Some(1));
            }
            e.end_frame();
            assert_eq!(e.current(), Some(&FocusKey::new("slider")));
        }
        // Back is never taken by the engine.
        e.begin_frame(&[]);
        e.end_frame();
        assert_eq!(e.begin_frame(&[Action::Back]), vec![Action::Back]);
    }
}
