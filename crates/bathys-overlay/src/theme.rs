// SPDX-License-Identifier: GPL-2.0-or-later
//! The look: a large, high-contrast dark theme laid out for 1280×800 logical points and scaled
//! to the window (Deck 1280×800 → 1.0, OXP3 1920×1200 → 1.5), icons (§6.7) and fonts.

use eframe::egui::{self, Color32, FontFamily, FontId, TextStyle};

use bathys_proto::ui::Tone;

/// The logical canvas every layout is designed for.
pub const DESIGN_SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);

/// Colours.
pub mod color {
    use super::Color32;
    /// Window background.
    pub const BG: Color32 = Color32::from_rgb(0x0e, 0x13, 0x19);
    /// Side bar and header.
    pub const CHROME: Color32 = Color32::from_rgb(0x15, 0x1c, 0x25);
    /// Cards, list rows, controls.
    pub const SURFACE: Color32 = Color32::from_rgb(0x1d, 0x27, 0x33);
    /// Hovered or pressed controls.
    pub const SURFACE_HI: Color32 = Color32::from_rgb(0x2a, 0x38, 0x48);
    /// Main text.
    pub const TEXT: Color32 = Color32::from_rgb(0xec, 0xf1, 0xf6);
    /// Secondary text.
    pub const MUTED: Color32 = Color32::from_rgb(0xa3, 0xb3, 0xc4);
    /// Focus ring and primary buttons.
    pub const ACCENT: Color32 = Color32::from_rgb(0x4d, 0xb2, 0xff);
    /// Text on accent.
    pub const ON_ACCENT: Color32 = Color32::from_rgb(0x05, 0x10, 0x1c);
    /// Good.
    pub const GOOD: Color32 = Color32::from_rgb(0x4c, 0xc3, 0x8a);
    /// Warn.
    pub const WARN: Color32 = Color32::from_rgb(0xf2, 0xb8, 0x4b);
    /// Bad.
    pub const BAD: Color32 = Color32::from_rgb(0xf0, 0x62, 0x62);
    /// Dim layer behind dialogs.
    pub const SCRIM: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 170);
    /// Placeholder boxes.
    pub const PLACEHOLDER: Color32 = Color32::from_rgb(0x26, 0x30, 0x3c);
    /// Link text.
    pub const LINK: Color32 = Color32::from_rgb(0x7c, 0xc4, 0xff);
    /// Outline of secondary buttons, so they keep their shape on a panel of their own fill
    /// colour (dialog and consent footers) — about 3:1 against `SURFACE`.
    pub const OUTLINE: Color32 = Color32::from_rgb(0x63, 0x75, 0x8a);
    /// The focus ring: near white, so it stands out on every fill (the accent blue of primary
    /// buttons and switches included) and on every background.
    pub const FOCUS: Color32 = Color32::from_rgb(0xf2, 0xf8, 0xff);
    /// Text field and code backgrounds.
    pub const EXTREME: Color32 = Color32::from_rgb(0x0a, 0x0e, 0x13);

    /// [`EXTREME`].
    pub const fn extreme() -> Color32 {
        EXTREME
    }
}

/// Sizes in logical points (before scaling).
pub mod size {
    /// Body text.
    pub const BODY: f32 = 21.0;
    /// Captions and secondary lines.
    pub const SMALL: f32 = 17.0;
    /// Section headings.
    pub const HEADING: f32 = 27.0;
    /// Screen titles.
    pub const TITLE: f32 = 32.0;
    /// Monospace.
    pub const MONO: f32 = 18.0;
    /// Height of buttons, list rows and controls.
    pub const CONTROL: f32 = 52.0;
    /// Corner radius.
    pub const RADIUS: u8 = 10;
    /// Focus ring width.
    pub const RING: f32 = 4.0;
    /// Width of the navigation rail.
    pub const RAIL: f32 = 230.0;
    /// Footer legend height.
    pub const FOOTER: f32 = 50.0;
    /// Page padding.
    pub const PAD: f32 = 24.0;
}

/// `gap` 0–4 (§6.1) in points.
pub fn gap(g: Option<u8>) -> f32 {
    match g.unwrap_or(2) {
        0 => 0.0,
        1 => 6.0,
        2 => 12.0,
        3 => 20.0,
        _ => 32.0,
    }
}

/// Colour of a tone.
pub fn tone(t: Option<Tone>) -> Color32 {
    match t.unwrap_or(Tone::Neutral) {
        Tone::Neutral => color::MUTED,
        Tone::Good => color::GOOD,
        Tone::Warn => color::WARN,
        Tone::Bad => color::BAD,
    }
}

/// A subtle background for a toned card or callout.
pub fn tone_fill(t: Option<Tone>) -> Color32 {
    match t.unwrap_or(Tone::Neutral) {
        Tone::Neutral => color::SURFACE,
        Tone::Good => Color32::from_rgb(0x17, 0x33, 0x29),
        Tone::Warn => Color32::from_rgb(0x3a, 0x2f, 0x15),
        Tone::Bad => Color32::from_rgb(0x3d, 0x1c, 0x1f),
    }
}

/// Scale for a window of `px` physical pixels: the smaller of width/1280 and height/800,
/// within 0.75–3.
pub fn scale_for(px: egui::Vec2) -> f32 {
    if px.x <= 0.0 || px.y <= 0.0 {
        return 1.0;
    }
    (px.x / DESIGN_SIZE.x).min(px.y / DESIGN_SIZE.y).clamp(0.75, 3.0)
}

/// Font for body text.
pub fn body() -> FontId {
    FontId::proportional(size::BODY)
}

/// Font for small text.
pub fn small() -> FontId {
    FontId::proportional(size::SMALL)
}

/// Font for headings.
pub fn heading() -> FontId {
    FontId::new(size::HEADING, bold_family())
}

/// Font for screen titles.
pub fn title() -> FontId {
    FontId::new(size::TITLE, bold_family())
}

/// Monospace font.
pub fn mono() -> FontId {
    FontId::monospace(size::MONO)
}

/// Bold body text.
pub fn strong() -> FontId {
    FontId::new(size::BODY, bold_family())
}

/// The bold family (falls back to the regular one when no bold face was found).
pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// System fonts tried before egui's built-in ones (SteamOS/Arch, Debian/Ubuntu, Fedora paths).
/// Read once at start; only regular files up to 32 MiB.
const SYSTEM_FONTS: &[(&str, &str)] = &[
    ("/usr/share/fonts/noto/NotoSans-Regular.ttf", "/usr/share/fonts/noto/NotoSans-Bold.ttf"),
    ("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf", "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf"),
    ("/usr/share/fonts/google-noto/NotoSans-Regular.ttf", "/usr/share/fonts/google-noto/NotoSans-Bold.ttf"),
    ("/usr/share/fonts/TTF/DejaVuSans.ttf", "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf"),
    ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"),
    ("/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf", "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf"),
];

fn read_font(path: &str) -> Option<Vec<u8>> {
    let m = std::fs::metadata(path).ok()?;
    if !m.is_file() || m.len() > 32 * 1024 * 1024 {
        return None;
    }
    std::fs::read(path).ok()
}

/// Install fonts: a system sans (with its bold face) first when present, egui's fonts after it
/// (they carry the emoji and icon glyphs).
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut bold = None;
    for (regular, b) in SYSTEM_FONTS {
        if let Some(data) = read_font(regular) {
            fonts.font_data.insert("system".into(), egui::FontData::from_owned(data).into());
            fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "system".into());
            if let Some(data) = read_font(b) {
                fonts.font_data.insert("system-bold".into(), egui::FontData::from_owned(data).into());
                bold = Some("system-bold");
            } else {
                bold = Some("system");
            }
            break;
        }
    }
    let mut bold_list: Vec<String> = Vec::new();
    if let Some(b) = bold {
        bold_list.push(b.into());
    }
    bold_list.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(bold_family(), bold_list);
    ctx.set_fonts(fonts);
}

/// Apply the style.
pub fn apply_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (TextStyle::Small, small()),
        (TextStyle::Body, body()),
        (TextStyle::Button, body()),
        (TextStyle::Heading, heading()),
        (TextStyle::Monospace, mono()),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(12.0, 10.0);
    style.spacing.button_padding = egui::vec2(18.0, 10.0);
    // Our widgets size themselves; this only sets the minimum height of egui rows.
    style.spacing.interact_size = egui::vec2(40.0, 30.0);
    style.spacing.scroll = egui::style::ScrollStyle::solid();
    style.spacing.scroll.bar_width = 10.0;
    let mut v = egui::Visuals::dark();
    v.panel_fill = color::BG;
    v.window_fill = color::SURFACE;
    v.extreme_bg_color = Color32::from_rgb(0x0a, 0x0e, 0x13);
    v.override_text_color = Some(color::TEXT);
    v.selection.bg_fill = color::ACCENT.gamma_multiply(0.5);
    v.hyperlink_color = color::LINK;
    v.widgets.noninteractive.bg_fill = color::SURFACE;
    v.widgets.inactive.bg_fill = color::SURFACE;
    v.widgets.inactive.weak_bg_fill = color::SURFACE;
    v.widgets.hovered.bg_fill = color::SURFACE_HI;
    v.widgets.hovered.weak_bg_fill = color::SURFACE_HI;
    v.widgets.active.bg_fill = color::SURFACE_HI;
    v.text_cursor.stroke = egui::Stroke::new(2.0_f32, color::ACCENT);
    style.visuals = v;
    style.interaction.selectable_labels = false;
    style.animation_time = 0.08;
    ctx.set_style(style);
}

/// The glyph for an icon name (§6.7), drawn in the node's text colour. Names outside the list
/// (never in a valid tree) get a neutral dot.
pub fn icon_glyph(name: &str) -> &'static str {
    match name {
        "add" => "➕",
        "remove" => "➖",
        "check" => "✔",
        "close" => "✖",
        "chevron-left" => "⏴",
        "chevron-right" => "⏵",
        "chevron-up" => "⏶",
        "chevron-down" => "⏷",
        "external-link" => "⮫",
        "copy" => "🗐",
        "refresh" => "🔄",
        "settings" => "⚙",
        "info" => "ℹ",
        "warning" => "⚠",
        "error" => "⊗",
        "help" => "❓",
        "search" => "🔍",
        "filter" => "⛃",
        "edit" => "✏",
        "trash" => "🗑",
        "download" => "⮋",
        "upload" => "⮉",
        "lock" => "🔒",
        "unlock" => "🔓",
        "eye" => "👁",
        "eye-off" => "⊘",
        "link" => "🔗",
        "terminal" => "🖳",
        "folder" => "🗁",
        "file" => "🗋",
        "image" => "🖼",
        "video" => "🎞",
        "play" => "▶",
        "pause" => "⏸",
        "stop" => "⏹",
        "volume" => "🔊",
        "mute" => "🔇",
        "fullscreen" => "⛶",
        "thumbs-up" => "👍",
        "thumbs-down" => "👎",
        "star" => "★",
        "clock" => "🕓",
        "calendar" => "📅",
        "news" => "📰",
        "globe" => "🌐",
        "home" => "🏠",
        "gamepad" => "🎮",
        "battery" => "🔋",
        "bolt" => "⚡",
        "cpu" => "💻",
        "gpu" => "🖵",
        "fan" => "✇",
        "thermometer" => "🌡",
        "deck-verified" => "✅",
        "deck-playable" => "ℹ",
        "deck-unsupported" => "⛔",
        "deck-unknown" => "❔",
        _ => "•",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_matches_the_two_target_screens() {
        assert_eq!(scale_for(egui::vec2(1280.0, 800.0)), 1.0);
        assert_eq!(scale_for(egui::vec2(1920.0, 1200.0)), 1.5);
        assert_eq!(scale_for(egui::vec2(1920.0, 1080.0)), 1.35);
        assert_eq!(scale_for(egui::vec2(320.0, 200.0)), 0.75);
        assert_eq!(scale_for(egui::vec2(0.0, 0.0)), 1.0);
    }

    #[test]
    fn every_spec_icon_has_a_glyph() {
        for name in bathys_proto::ui::ICONS {
            assert_ne!(icon_glyph(name), "•", "{name}");
        }
    }
}
