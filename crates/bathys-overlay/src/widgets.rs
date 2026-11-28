// SPDX-License-Identifier: GPL-2.0-or-later
//! Focusable building blocks shared by plugin trees and host screens: buttons, list rows,
//! switches, pills and the focus ring. Every focusable widget goes through [`hit`], which
//! registers it with the [`FocusEngine`], turns a pointer click into focus plus activation,
//! and scrolls a newly focused widget into view, centred (§6.6).

use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Galley, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::focus::{FocusEngine, FocusKey, Item, ItemState, Legend};
use crate::theme::{self, color, size};

/// The outcome of registering one widget.
#[derive(Debug, Clone, Copy)]
pub struct Hit {
    /// Focused now.
    pub focused: bool,
    /// A (or a click) this frame.
    pub activated: bool,
    /// X this frame.
    pub secondary: bool,
    /// Y this frame.
    pub options: bool,
    /// A direction the widget takes (sliders, galleries, tab strips).
    pub adjust: Option<crate::input::Dir>,
    /// The pointer is over it.
    pub hovered: bool,
}

/// Register `rect` (allocated by the caller with `resp`) as a focusable widget.
pub fn hit(
    ui: &mut Ui,
    focus: &mut FocusEngine,
    key: &FocusKey,
    rect: Rect,
    resp: &Response,
    legend: Legend,
    horizontal: bool,
) -> Hit {
    let mut item = Item::new(key.clone(), rect, focus.layer(), legend).clipped(ui.clip_rect());
    if horizontal {
        item = item.horizontal();
    }
    let st: ItemState = focus.register(item);
    let clicked = resp.clicked() && !focus.pointer_blocked() && focus.layer() >= focus.top_layer();
    if clicked {
        focus.focus(key.clone());
    }
    if st.scroll {
        ui.scroll_to_rect(rect, Some(Align::Center));
    }
    Hit {
        focused: st.focused || clicked,
        activated: st.activated || clicked,
        secondary: st.secondary,
        options: st.options,
        adjust: st.adjust,
        hovered: resp.hovered(),
    }
}

/// Width of the dark gap between a focused widget and its ring.
const RING_GAP: f32 = 3.0;

/// Draw the focus ring around `rect`: a dark gap, then a near-white ring, so focus is plain on
/// an accent-filled button as much as on a dark row (a blue ring on a blue button read as a
/// slightly larger button).
pub fn ring(painter: &egui::Painter, rect: Rect) {
    painter.rect_stroke(
        rect.expand(RING_GAP * 0.5),
        CornerRadius::same(size::RADIUS + 1),
        Stroke::new(RING_GAP, color::EXTREME),
        StrokeKind::Middle,
    );
    painter.rect_stroke(
        rect.expand(RING_GAP + size::RING * 0.5),
        CornerRadius::same(size::RADIUS + 4),
        Stroke::new(size::RING, color::FOCUS),
        StrokeKind::Middle,
    );
}

/// A wire value (`serde` name, as hostd sends it) in plain words: `"mayPause"` → "may pause",
/// `"present"` → "present", `null` → "none".
pub fn plain<T: serde::Serialize + ?Sized>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => {
            let mut out = String::with_capacity(s.len() + 4);
            for (i, c) in s.chars().enumerate() {
                if c.is_ascii_uppercase() && i > 0 {
                    out.push(' ');
                    out.push(c.to_ascii_lowercase());
                } else if c == '-' || c == '_' {
                    out.push(' ');
                } else {
                    out.push(c);
                }
            }
            out
        }
        Ok(serde_json::Value::Null) => "none".into(),
        Ok(other) => other.to_string(),
        Err(_) => "?".into(),
    }
}

/// Lay out text.
pub fn galley(ui: &Ui, text: impl Into<String>, font: FontId, color: Color32, wrap: f32) -> Arc<Galley> {
    ui.fonts(|f| f.layout(text.into(), font, color, wrap))
}

/// Button look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// Accent fill.
    Primary,
    /// Surface fill.
    Secondary,
    /// Red fill.
    Danger,
}

/// A button. `full`: as wide as the layout allows.
#[allow(clippy::too_many_arguments)]
pub fn button(
    ui: &mut Ui,
    focus: &mut FocusEngine,
    key: &FocusKey,
    label: &str,
    icon: Option<&str>,
    variant: Variant,
    enabled: bool,
    legend: Legend,
    full: bool,
) -> Hit {
    let font = theme::body();
    let text = match icon {
        Some(i) => format!("{}  {label}", theme::icon_glyph(i)),
        None => label.to_owned(),
    };
    let fg = match (enabled, variant) {
        (false, _) => color::MUTED.gamma_multiply(0.7),
        (true, Variant::Primary) => color::ON_ACCENT,
        (true, _) => color::TEXT,
    };
    let max_w = ui.available_width().max(80.0);
    let g = galley(ui, text, font, fg, max_w - 36.0);
    let w = if full { max_w } else { (g.size().x + 40.0).clamp(120.0, max_w) };
    let h = (g.size().y + 22.0).max(size::CONTROL);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), if enabled { Sense::click() } else { Sense::hover() });
    let mut out = Hit {
        focused: false,
        activated: false,
        secondary: false,
        options: false,
        adjust: None,
        hovered: resp.hovered(),
    };
    if enabled {
        out = hit(ui, focus, key, rect, &resp, legend, false);
    }
    let fill = match (enabled, variant) {
        (false, _) => color::SURFACE.gamma_multiply(0.6),
        (true, Variant::Primary) => color::ACCENT,
        (true, Variant::Danger) => color::BAD,
        (true, Variant::Secondary) if out.hovered => color::SURFACE_HI,
        (true, Variant::Secondary) => color::SURFACE,
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(size::RADIUS), fill);
    if enabled && variant == Variant::Secondary {
        p.rect_stroke(rect, CornerRadius::same(size::RADIUS), Stroke::new(1.5_f32, color::OUTLINE), StrokeKind::Inside);
    }
    let pos = rect.center() - g.size() * 0.5;
    p.galley(pos, g, fg);
    if out.focused {
        ring(p, rect);
    }
    out
}

/// A full-width row: title, optional subtitle below, optional trailing text, optional leading
/// glyph and tone bar. Focusable when `key` is given.
#[allow(clippy::too_many_arguments)]
pub fn row(
    ui: &mut Ui,
    focus: &mut FocusEngine,
    key: Option<&FocusKey>,
    leading: Option<&str>,
    title: &str,
    subtitle: Option<&str>,
    trailing: Option<&str>,
    tone: Option<Color32>,
    legend: Legend,
) -> Hit {
    let w = ui.available_width().max(120.0);
    let lead_w = if leading.is_some() { 40.0 } else { 0.0 };
    let trail = trailing.map(|t| galley(ui, t, theme::small(), color::MUTED, w * 0.4));
    let trail_w = trail.as_ref().map_or(0.0, |g| g.size().x + 16.0);
    let text_w = (w - 32.0 - lead_w - trail_w).max(60.0);
    let tg = galley(ui, title, theme::body(), color::TEXT, text_w);
    let sg = subtitle.map(|s| galley(ui, s, theme::small(), color::MUTED, text_w));
    let h = (tg.size().y + sg.as_ref().map_or(0.0, |g| g.size().y + 4.0) + 24.0).max(size::CONTROL + 6.0);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(w, h), if key.is_some() { Sense::click() } else { Sense::hover() });
    let out = match key {
        Some(k) => hit(ui, focus, k, rect, &resp, legend, false),
        None => {
            Hit { focused: false, activated: false, secondary: false, options: false, adjust: None, hovered: false }
        }
    };
    let p = ui.painter();
    let fill = if out.hovered && key.is_some() { color::SURFACE_HI } else { color::SURFACE };
    p.rect_filled(rect, CornerRadius::same(size::RADIUS), fill);
    if let Some(c) = tone {
        let bar = Rect::from_min_size(rect.min, Vec2::new(6.0, rect.height()));
        p.rect_filled(bar, CornerRadius { nw: size::RADIUS, sw: size::RADIUS, ne: 0, se: 0 }, c);
    }
    let mut x = rect.min.x + 16.0;
    if let Some(l) = leading {
        p.text(
            egui::pos2(x + 14.0, rect.center().y),
            egui::Align2::CENTER_CENTER,
            l,
            theme::heading(),
            tone.unwrap_or(color::TEXT),
        );
        x += lead_w;
    }
    let total = tg.size().y + sg.as_ref().map_or(0.0, |g| g.size().y + 4.0);
    let mut y = rect.center().y - total * 0.5;
    let th = tg.size().y;
    p.galley(egui::pos2(x, y), tg, color::TEXT);
    y += th + 4.0;
    if let Some(sg) = sg {
        p.galley(egui::pos2(x, y), sg, color::MUTED);
    }
    if let Some(g) = trail {
        p.galley(egui::pos2(rect.max.x - 16.0 - g.size().x, rect.center().y - g.size().y * 0.5), g, color::MUTED);
    }
    if out.focused {
        ring(p, rect);
    }
    out
}

/// The font and padding that fit tab `labels` into `width` (body size, else small and tighter).
pub fn tab_font(ui: &Ui, labels: &[&str], width: f32) -> (FontId, f32) {
    let total = |font: &FontId, pad: f32| -> f32 {
        labels.iter().map(|l| galley(ui, *l, font.clone(), color::TEXT, 1000.0).size().x + pad + 6.0).sum()
    };
    if total(&theme::body(), 36.0) <= width {
        (theme::body(), 36.0)
    } else if total(&theme::body(), 22.0) <= width {
        (theme::body(), 22.0)
    } else {
        (theme::small(), 18.0)
    }
}

/// A switch drawn in `rect` (right side of a toggle row).
pub fn switch(painter: &egui::Painter, rect: Rect, on: bool, enabled: bool) {
    let r = rect.height() * 0.5;
    let track = if on { color::ACCENT } else { color::EXTREME };
    let track = if enabled { track } else { track.gamma_multiply(0.5) };
    painter.rect_filled(rect, CornerRadius::same(r as u8), track);
    if !on {
        painter.rect_stroke(rect, CornerRadius::same(r as u8), Stroke::new(2.0_f32, color::MUTED), StrokeKind::Inside);
    }
    let cx = if on { rect.max.x - r } else { rect.min.x + r };
    painter.circle_filled(egui::pos2(cx, rect.center().y), r - 4.0, if on { color::ON_ACCENT } else { color::MUTED });
}

/// A toggle row: label (and description) with a switch. Returns the hit; the caller flips.
#[allow(clippy::too_many_arguments)]
pub fn toggle_row(
    ui: &mut Ui,
    focus: &mut FocusEngine,
    key: &FocusKey,
    label: &str,
    description: Option<&str>,
    on: bool,
    enabled: bool,
    legend: Legend,
) -> Hit {
    let w = ui.available_width().max(160.0);
    let text_w = (w - 130.0).max(60.0);
    let lg = galley(ui, label, theme::body(), if enabled { color::TEXT } else { color::MUTED }, text_w);
    let dg = description.map(|d| galley(ui, d, theme::small(), color::MUTED, text_w));
    let h = (lg.size().y + dg.as_ref().map_or(0.0, |g| g.size().y + 4.0) + 24.0).max(size::CONTROL + 6.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let out = hit(ui, focus, key, rect, &resp, legend, false);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(size::RADIUS), if out.hovered { color::SURFACE_HI } else { color::SURFACE });
    let total = lg.size().y + dg.as_ref().map_or(0.0, |g| g.size().y + 4.0);
    let mut y = rect.center().y - total * 0.5;
    let lh = lg.size().y;
    p.galley(egui::pos2(rect.min.x + 16.0, y), lg, color::TEXT);
    y += lh + 4.0;
    if let Some(dg) = dg {
        p.galley(egui::pos2(rect.min.x + 16.0, y), dg, color::MUTED);
    }
    let sw = Rect::from_center_size(egui::pos2(rect.max.x - 56.0, rect.center().y), Vec2::new(72.0, 36.0));
    switch(p, sw, on, enabled);
    if out.focused {
        ring(p, rect);
    }
    out
}

/// A small pill (badge, tag, robustness label).
pub fn pill(ui: &mut Ui, text: &str, fg: Color32, fill: Color32) -> Response {
    let g = galley(ui, text, theme::small(), fg, ui.available_width().max(40.0) - 20.0);
    let size = g.size() + Vec2::new(20.0, 10.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same((size.y * 0.5) as u8), fill);
    ui.painter().galley(rect.center() - g.size() * 0.5, g, fg);
    resp
}

/// A wrapped label in `font` and `color`, as wide as the layout allows.
/// Plugin-supplied text made safe to draw next to host text: every control character
/// (Unicode Cc, Cf, Zl, Zp, Co, Cs, Cn: line breaks, bidirectional overrides, zero-width
/// characters …) is shown as a visible `\u{…}` escape, so a string can never add a line, hide a
/// part of itself or reorder what the host draws after it. hostd validates manifests against
/// these characters already (SPEC Conventions); this keeps the prompt honest even if a string
/// slips through.
pub fn untrusted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if bathys_proto::rules::is_control(c) {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// The letter scripts in `s` that are commonly confused with each other (Latin, Greek,
/// Cyrillic, Armenian, Cherokee), when there is more than one: a name like "Вathysphere" (a
/// Cyrillic В) imitates another name.
pub fn mixed_scripts(s: &str) -> Option<Vec<&'static str>> {
    let mut seen: Vec<&'static str> = Vec::new();
    for c in s.chars().filter(|c| c.is_alphabetic()) {
        let script = match c as u32 {
            0x41..=0x5a | 0x61..=0x7a | 0xc0..=0x24f | 0x1e00..=0x1eff | 0xff21..=0xff5a => "Latin",
            0x370..=0x3ff | 0x1f00..=0x1fff => "Greek",
            0x400..=0x52f | 0x1c80..=0x1c8f | 0x2de0..=0x2dff | 0xa640..=0xa69f => "Cyrillic",
            0x530..=0x58f => "Armenian",
            0x13a0..=0x13ff | 0xab70..=0xabbf => "Cherokee",
            _ => continue,
        };
        if !seen.contains(&script) {
            seen.push(script);
        }
    }
    (seen.len() > 1).then_some(seen)
}

pub fn label(ui: &mut Ui, text: &str, font: FontId, color: Color32) -> Response {
    ui.add(egui::Label::new(egui::RichText::new(text).font(font).color(color)).wrap())
}

/// The plain-words robustness label with its colour (§0, §3.4).
pub fn robustness_pill(ui: &mut Ui, r: bathys_proto::Robustness) -> Response {
    let (fg, fill) = match r {
        bathys_proto::Robustness::OutsideSteam => (color::GOOD, theme::tone_fill(Some(bathys_proto::ui::Tone::Good))),
        bathys_proto::Robustness::StableApi => (color::ACCENT, color::SURFACE_HI),
        bathys_proto::Robustness::MayPause => (color::WARN, theme::tone_fill(Some(bathys_proto::ui::Tone::Warn))),
    };
    pill(ui, r.label(), fg, fill)
}

/// A red banner (Run-this-yourself cards, `code` nodes, debug-port notice).
pub fn banner(ui: &mut Ui, text: &str, tone: Color32) {
    egui::Frame::new()
        .fill(tone.gamma_multiply(0.25))
        .stroke(Stroke::new(2.0_f32, tone))
        .corner_radius(CornerRadius::same(size::RADIUS))
        .inner_margin(egui::Margin::symmetric(14, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            label(ui, text, theme::strong(), color::TEXT);
        });
}

/// A neutral box with `alt` text (missing, failed or not allowed image, §6.4).
pub fn placeholder(painter: &egui::Painter, rect: Rect, alt: &str) {
    painter.rect_filled(rect, CornerRadius::same(size::RADIUS), color::PLACEHOLDER);
    if !alt.is_empty() && rect.width() > 30.0 && rect.height() > 20.0 {
        let g = painter.layout(alt.to_owned(), theme::small(), color::MUTED, rect.width() - 16.0);
        let pos = rect.center() - g.size() * 0.5;
        painter.with_clip_rect(rect).galley(pos, g, color::MUTED);
    }
}

/// The one text field being edited (only one at a time, window-wide).
#[derive(Debug, Clone)]
pub struct Editing {
    /// Its focus key.
    pub key: FocusKey,
    /// The text being edited.
    pub buf: String,
    /// egui focus still has to be requested.
    pub start: bool,
    /// Changed since the last `Changed` report.
    pub dirty: bool,
    /// When `Changed` was last reported (seconds).
    pub last_report: f64,
}

/// What a text field reports this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextOutcome {
    /// Nothing.
    None,
    /// Editing started (Home opens Steam's on-screen keyboard, §8.3).
    Started,
    /// The text changed (throttled to every 300 ms while typing).
    Changed(String),
    /// Enter: submitted (editing ends).
    Submitted(String),
    /// Editing ended without Enter (B, Escape, focus moved away).
    Finished(String),
}

/// Interval between `Changed` reports while typing.
pub const CHANGE_INTERVAL: f64 = 0.3;

/// A labelled text field. Not editing, it is a focus stop showing the value (masked when
/// `secret`); A starts editing with a real text edit that has the keyboard until Enter
/// (submit), Escape or B (finish).
#[allow(clippy::too_many_arguments)]
pub fn text_field(
    ui: &mut Ui,
    focus: &mut FocusEngine,
    editing: &mut Option<Editing>,
    key: &FocusKey,
    label_text: &str,
    value: &str,
    placeholder: Option<&str>,
    secret: bool,
    now: f64,
) -> TextOutcome {
    let w = ui.available_width().max(160.0);
    if !label_text.is_empty() {
        label(ui, label_text, theme::small(), color::MUTED);
    }
    let is_editing = editing.as_ref().is_some_and(|e| &e.key == key);
    if is_editing {
        let e = editing.as_mut().expect("editing");
        let mut out = TextOutcome::None;
        let resp = egui::Frame::new()
            .fill(color::SURFACE_HI)
            .corner_radius(CornerRadius::same(size::RADIUS))
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                let te = egui::TextEdit::singleline(&mut e.buf)
                    .password(secret)
                    .font(theme::body())
                    .frame(false)
                    .desired_width(w - 28.0)
                    .hint_text(placeholder.unwrap_or(""));
                ui.add(te)
            })
            .inner;
        let rect = resp.rect.expand2(Vec2::new(12.0, 10.0));
        let _ = hit(ui, focus, key, rect, &resp, Legend { a: Some("Done".into()), ..Legend::default() }, true);
        ring(ui.painter(), rect);
        if e.start {
            resp.request_focus();
            e.start = false;
            out = TextOutcome::Started;
        }
        if resp.changed() {
            e.dirty = true;
        }
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        if resp.lost_focus() {
            let buf = e.buf.clone();
            *editing = None;
            return if enter { TextOutcome::Submitted(buf) } else { TextOutcome::Finished(buf) };
        }
        if e.dirty && now - e.last_report >= CHANGE_INTERVAL {
            e.dirty = false;
            e.last_report = now;
            return TextOutcome::Changed(e.buf.clone());
        }
        if e.dirty {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        return out;
    }
    let shown: String = if secret { "•".repeat(value.chars().count().min(32)) } else { value.to_owned() };
    let (txt, col) =
        if shown.is_empty() { (placeholder.unwrap_or("").to_owned(), color::MUTED) } else { (shown, color::TEXT) };
    let g = galley(ui, txt, theme::body(), col, w - 28.0);
    let h = (g.size().y + 20.0).max(size::CONTROL);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let st = hit(ui, focus, key, rect, &resp, Legend::a("Edit"), false);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(size::RADIUS), color::extreme());
    p.rect_stroke(rect, CornerRadius::same(size::RADIUS), Stroke::new(1.5_f32, color::SURFACE_HI), StrokeKind::Inside);
    p.galley(egui::pos2(rect.min.x + 14.0, rect.center().y - g.size().y * 0.5), g, col);
    if st.focused {
        ring(p, rect);
    }
    if st.activated {
        *editing =
            Some(Editing { key: key.clone(), buf: value.to_owned(), start: true, dirty: false, last_report: now });
        ui.ctx().request_repaint();
    }
    TextOutcome::None
}

/// A group drawn by `add` that is a readable focus stop (no A action, §6.6).
pub fn readable<R>(ui: &mut Ui, focus: &mut FocusEngine, key: &FocusKey, add: impl FnOnce(&mut Ui) -> R) -> R {
    let inner = ui.scope(|ui| {
        ui.set_width(ui.available_width());
        add(ui)
    });
    let rect = inner.response.rect.expand(4.0);
    let resp = ui.interact(rect, egui::Id::new(&key.0), Sense::click());
    let h = hit(ui, focus, key, rect, &resp, Legend::default(), false);
    if h.focused {
        ring(ui.painter(), rect);
    }
    inner.inner
}
