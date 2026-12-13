// SPDX-License-Identifier: GPL-2.0-or-later
//! Drawing a sanitised rich-text document (SPEC §6.4, `bathysphere.richtext-doc/1`): the fixed
//! block and inline node set hostd delivers in place of HTML. egui draws text and images; clips
//! become their posters (§6.5).
//!
//! Focus: the document is split at block boundaries into readable stops of at most `chunk`
//! chars (a longer paragraph splits at the last space before the limit). A on a stop with one
//! link sends `link.open`; with several it opens the host's link list; links are activatable
//! only when the plugin holds `ui.openUrl`, otherwise they are plain text. With `clamp`, only the
//! first lines show, followed by a "Show more" stop.

use eframe::egui::{self, text::LayoutJob, Align, CornerRadius, Rect, Sense, Stroke, TextFormat, Ui, Vec2};
use serde_json::Value;

use bathys_proto::ui::{ImageFit, ImageSrc};

use crate::focus::{FocusKey, Legend};
use crate::media::Img;
use crate::theme::{self, color, size};
use crate::tree::{paint_image, Env, TreeAction};
use crate::widgets;

/// One run of inline content.
#[derive(Debug, Clone, PartialEq)]
pub enum Seg {
    /// Text with its flags.
    Text {
        /// Text.
        s: String,
        /// Bold.
        b: bool,
        /// Italic.
        i: bool,
        /// Underline.
        u: bool,
        /// Strikethrough.
        strike: bool,
        /// Superscript.
        sup: bool,
        /// Subscript.
        sub: bool,
        /// Inline code.
        code: bool,
        /// Inside a link to this href.
        href: Option<String>,
    },
    /// Line break.
    Br,
    /// Inline image.
    Img {
        /// Source.
        src: String,
        /// Alt text.
        alt: String,
    },
}

/// Flatten inline nodes (`inl`) into segments.
pub fn segments(inl: &[Value]) -> Vec<Seg> {
    fn walk(v: &Value, href: Option<&str>, out: &mut Vec<Seg>, depth: usize) {
        if depth > 32 {
            return;
        }
        let flag = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
        match v.get("t").and_then(Value::as_str) {
            Some("text") => out.push(Seg::Text {
                s: v.get("s").and_then(Value::as_str).unwrap_or_default().to_owned(),
                b: flag("b"),
                i: flag("i"),
                u: flag("u"),
                strike: flag("strike"),
                sup: flag("sup"),
                sub: flag("sub"),
                code: flag("code"),
                href: href.map(str::to_owned),
            }),
            Some("br") => out.push(Seg::Br),
            Some("a") => {
                let h = v.get("href").and_then(Value::as_str);
                for c in v.get("inl").and_then(Value::as_array).into_iter().flatten() {
                    walk(c, h, out, depth + 1);
                }
            }
            Some("img") => out.push(Seg::Img {
                src: v.get("src").and_then(Value::as_str).unwrap_or_default().to_owned(),
                alt: v.get("alt").and_then(Value::as_str).unwrap_or_default().to_owned(),
            }),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for v in inl {
        walk(v, None, &mut out, 0);
    }
    out
}

fn seg_chars(s: &[Seg]) -> usize {
    s.iter()
        .map(|x| match x {
            Seg::Text { s, .. } => s.chars().count(),
            Seg::Br => 1,
            Seg::Img { alt, .. } => alt.chars().count().max(1),
        })
        .sum()
}

/// Split segments into parts of at most `limit` chars, cutting at the last space before the
/// limit (or at the limit when a word is longer).
pub fn split_segments(segs: &[Seg], limit: usize) -> Vec<Vec<Seg>> {
    if limit == 0 || seg_chars(segs) <= limit {
        return vec![segs.to_vec()];
    }
    let mut parts = Vec::new();
    let mut cur: Vec<Seg> = Vec::new();
    let mut cur_len = 0usize;
    for seg in segs {
        match seg {
            Seg::Text { s, .. } => {
                let mut rest: &str = s;
                while !rest.is_empty() {
                    let room = limit - cur_len;
                    let n = rest.chars().count();
                    if n <= room {
                        cur.push(with_text(seg, rest));
                        cur_len += n;
                        break;
                    }
                    // Take up to `room` chars, cut at the last space in them.
                    let byte_end = rest.char_indices().nth(room).map_or(rest.len(), |(i, _)| i);
                    let head = &rest[..byte_end];
                    let cut = match head.rfind(' ') {
                        Some(i) if i > 0 => i + 1,
                        _ if cur_len > 0 => 0,
                        _ => byte_end,
                    };
                    if cut > 0 {
                        cur.push(with_text(seg, &rest[..cut]));
                    }
                    parts.push(std::mem::take(&mut cur));
                    cur_len = 0;
                    rest = &rest[cut..];
                }
            }
            other => {
                if cur_len + 1 > limit && !cur.is_empty() {
                    parts.push(std::mem::take(&mut cur));
                    cur_len = 0;
                }
                cur.push(other.clone());
                cur_len += 1;
            }
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

fn with_text(seg: &Seg, s: &str) -> Seg {
    match seg {
        Seg::Text { b, i, u, strike, sup, sub, code, href, .. } => Seg::Text {
            s: s.to_owned(),
            b: *b,
            i: *i,
            u: *u,
            strike: *strike,
            sup: *sup,
            sub: *sub,
            code: *code,
            href: href.clone(),
        },
        other => other.clone(),
    }
}

/// A piece of one readable stop.
#[derive(Debug, Clone)]
enum Piece<'a> {
    /// A whole block.
    Block(&'a Value),
    /// (Part of) a paragraph or heading.
    Para { segs: Vec<Seg>, level: Option<u8>, align: Option<String> },
}

fn block_chars(b: &Value) -> usize {
    let mut n = 0;
    fn walk(v: &Value, n: &mut usize, depth: usize) {
        if depth > 40 {
            return;
        }
        match v {
            Value::Object(o) => {
                if let Some(s) = o.get("s").and_then(Value::as_str) {
                    *n += s.chars().count();
                }
                if let Some(s) = o.get("text").and_then(Value::as_str) {
                    *n += s.chars().count();
                }
                for (k, c) in o {
                    if k != "s" && k != "text" {
                        walk(c, n, depth + 1);
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|c| walk(c, n, depth + 1)),
            _ => {}
        }
    }
    walk(b, &mut n, 0);
    n.max(1)
}

/// Group blocks into readable stops (chunk 0: one stop that is not focusable).
fn stops(blocks: &[Value], chunk: usize) -> Vec<Vec<Piece<'_>>> {
    let mut out: Vec<Vec<Piece<'_>>> = Vec::new();
    let mut cur: Vec<Piece<'_>> = Vec::new();
    let mut cur_len = 0;
    for b in blocks {
        let t = b.get("t").and_then(Value::as_str).unwrap_or_default();
        let para = matches!(t, "p" | "h");
        let n = block_chars(b);
        if para && chunk > 0 && n > chunk {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
                cur_len = 0;
            }
            let segs = segments(b.get("inl").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default());
            let level = b.get("level").and_then(Value::as_u64).map(|l| l as u8);
            let align = b.get("align").and_then(Value::as_str).map(str::to_owned);
            for part in split_segments(&segs, chunk) {
                out.push(vec![Piece::Para {
                    segs: part,
                    level: if t == "h" { level } else { None },
                    align: align.clone(),
                }]);
            }
            continue;
        }
        if chunk > 0 && cur_len + n > chunk && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            cur_len = 0;
        }
        cur.push(Piece::Block(b));
        cur_len += n;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn links_of(piece: &Piece<'_>, out: &mut Vec<(String, String)>) {
    fn from_segs(segs: &[Seg], out: &mut Vec<(String, String)>) {
        let mut last: Option<(String, String)> = None;
        for s in segs {
            if let Seg::Text { s, href: Some(h), .. } = s {
                match &mut last {
                    Some((t, lh)) if lh == h => t.push_str(s),
                    _ => {
                        if let Some(l) = last.take() {
                            out.push(l);
                        }
                        last = Some((s.clone(), h.clone()));
                    }
                }
            } else if let Some(l) = last.take() {
                out.push(l);
            }
        }
        if let Some(l) = last {
            out.push(l);
        }
    }
    fn from_value(v: &Value, out: &mut Vec<(String, String)>, depth: usize) {
        if depth > 40 {
            return;
        }
        if let Some(inl) = v.get("inl").and_then(Value::as_array) {
            if v.get("t").and_then(Value::as_str) != Some("a") {
                from_segs(&segments(inl), out);
                return;
            }
        }
        match v {
            Value::Object(o) => o.values().for_each(|c| from_value(c, out, depth + 1)),
            Value::Array(a) => a.iter().for_each(|c| from_value(c, out, depth + 1)),
            _ => {}
        }
    }
    match piece {
        Piece::Block(b) => from_value(b, out, 0),
        Piece::Para { segs, .. } => from_segs(segs, out),
    }
}

/// Draw `doc` for the richText node with focus key `key`.
pub fn render(ui: &mut Ui, doc: &Value, chunk: usize, clamp: Option<u32>, key: &FocusKey, env: &mut Env<'_>) {
    let blocks: &[Value] = doc.get("blocks").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let expanded = env.local.expanded.contains(&key.0);
    if let (Some(lines), false) = (clamp, expanded) {
        let max_h = lines as f32 * size::BODY * 1.45;
        let out = egui::ScrollArea::vertical()
            .id_salt(format!("{}#clamp", key.0))
            .max_height(max_h)
            .scroll_source(egui::scroll_area::ScrollSource::NONE)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for b in blocks {
                    block(ui, b, env, 0);
                }
            });
        if out.content_size.y > max_h + 1.0 {
            let mk = FocusKey(format!("{}#more", key.0));
            let hit = widgets::button(
                ui,
                env.focus,
                &mk,
                "Show more",
                Some("chevron-down"),
                widgets::Variant::Secondary,
                true,
                Legend::a("Show more"),
                false,
            );
            if hit.activated {
                env.local.expanded.insert(key.0.clone());
            }
        }
        return;
    }
    let groups = stops(blocks, chunk);
    for (i, pieces) in groups.iter().enumerate() {
        let resp = ui
            .scope(|ui| {
                ui.set_width(ui.available_width());
                for p in pieces {
                    match p {
                        Piece::Block(b) => block(ui, b, env, 0),
                        Piece::Para { segs, level, align } => para(ui, segs, *level, align.as_deref(), env),
                    }
                }
            })
            .response;
        if chunk == 0 {
            continue;
        }
        let mut links = Vec::new();
        for p in pieces {
            links_of(p, &mut links);
        }
        let usable = env.links && !links.is_empty();
        let sk = FocusKey(format!("{}#c{i}", key.0));
        let rect = resp.rect.expand(4.0);
        let r = ui.interact(rect, egui::Id::new(&sk.0), Sense::click());
        let a = if usable {
            Some(if links.len() == 1 { "Open link".to_owned() } else { "Links".to_owned() })
        } else {
            None
        };
        let hit = widgets::hit(ui, env.focus, &sk, rect, &r, Legend { a, ..Legend::default() }, false);
        if hit.focused {
            widgets::ring(ui.painter(), rect);
        }
        if hit.activated && usable {
            if links.len() == 1 {
                env.out.push(TreeAction::Link(links[0].1.clone()));
            } else {
                env.out.push(TreeAction::LinkList(links));
            }
        }
    }
}

fn job(segs: &[Seg], font_size: f32, bold_all: bool, links: bool, wrap: f32, align: Option<&str>) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap;
    job.halign = match align {
        Some("center") => Align::Center,
        Some("right") => Align::Max,
        _ => Align::Min,
    };
    for s in segs {
        match s {
            Seg::Text { s, b, i, u, strike, sup, sub, code, href } => {
                let size = if *sup || *sub { font_size * 0.7 } else { font_size };
                let font = if *code {
                    egui::FontId::monospace(size * 0.92)
                } else if *b || bold_all {
                    egui::FontId::new(size, theme::bold_family())
                } else {
                    egui::FontId::proportional(size)
                };
                let is_link = href.is_some() && links;
                let color = if is_link { color::LINK } else { color::TEXT };
                let mut f = TextFormat { font_id: font, color, italics: *i, ..TextFormat::default() };
                if *u || is_link {
                    f.underline = Stroke::new(1.5_f32, color);
                }
                if *strike {
                    f.strikethrough = Stroke::new(1.5_f32, color);
                }
                if *sup {
                    f.valign = Align::Min;
                } else if *sub {
                    f.valign = Align::Max;
                }
                if *code {
                    f.background = color::SURFACE_HI;
                }
                job.append(s, 0.0, f);
            }
            Seg::Br => job.append(
                "\n",
                0.0,
                TextFormat { font_id: egui::FontId::proportional(font_size), ..TextFormat::default() },
            ),
            Seg::Img { alt, .. } => {
                // Inline images are drawn after the line; keep their alt text in the flow.
                if !alt.is_empty() {
                    job.append(
                        &format!("[{alt}]"),
                        0.0,
                        TextFormat {
                            font_id: egui::FontId::proportional(font_size),
                            color: color::MUTED,
                            ..TextFormat::default()
                        },
                    );
                }
            }
        }
    }
    job
}

fn para(ui: &mut Ui, segs: &[Seg], level: Option<u8>, align: Option<&str>, env: &mut Env<'_>) {
    let fs = match level {
        Some(1) => 30.0,
        Some(2) => 26.0,
        Some(_) => 23.0,
        None => size::BODY,
    };
    let j = job(segs, fs, level.is_some(), env.links, ui.available_width(), align);
    ui.label(j);
    for s in segs {
        if let Seg::Img { src, alt } = s {
            doc_image(ui, src, alt, None, None, env);
        }
    }
}

fn doc_image(ui: &mut Ui, src: &str, alt: &str, w: Option<&str>, h: Option<&str>, env: &mut Env<'_>) {
    let avail = ui.available_width();
    let dim = |s: Option<&str>, full: f32| -> Option<f32> {
        let s = s?;
        if let Some(p) = s.strip_suffix('%') {
            p.parse::<f32>().ok().map(|p| full * p / 100.0)
        } else {
            s.parse::<f32>().ok()
        }
    };
    let isrc = if src.starts_with("https://") { Some(ImageSrc::Remote(src.to_owned())) } else { None };
    let probe = Rect::from_min_size(ui.cursor().min, Vec2::new(avail, 200.0));
    let visible = ui.clip_rect().expand2(Vec2::new(0.0, env.viewport.y)).intersects(probe);
    let img = match (&isrc, visible) {
        (Some(s), true) => env.media.image(env.plugin, s),
        _ => Img::Failed,
    };
    let natural = match &img {
        Img::Ready(_, s) => Some(*s),
        _ => None,
    };
    let width = dim(w, avail).or(natural.map(|n| n.x)).unwrap_or(avail.min(480.0)).min(avail).max(24.0);
    let ratio = natural.map(|n| n.x / n.y.max(1.0)).unwrap_or(16.0 / 9.0);
    let height = dim(h, env.viewport.y).unwrap_or(width / ratio).clamp(16.0, 2000.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let img = if isrc.is_some() && matches!(img, Img::Failed) && !visible { Img::Loading } else { img };
    paint_image(ui.painter(), rect, &img, alt, ImageFit::Contain);
}

fn inl_of(b: &Value) -> Vec<Seg> {
    segments(b.get("inl").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default())
}

fn block(ui: &mut Ui, b: &Value, env: &mut Env<'_>, depth: usize) {
    if depth > 20 {
        return;
    }
    let s = |k: &str| b.get(k).and_then(Value::as_str);
    match s("t") {
        Some("p") => para(ui, &inl_of(b), None, s("align"), env),
        Some("h") => {
            let level = b.get("level").and_then(Value::as_u64).unwrap_or(1) as u8;
            para(ui, &inl_of(b), Some(level), s("align"), env);
        }
        Some(t @ ("ul" | "ol")) => {
            for (i, item) in b.get("items").and_then(Value::as_array).into_iter().flatten().enumerate() {
                ui.horizontal_top(|ui| {
                    let marker = if t == "ol" { format!("{}.", i + 1) } else { "•".to_owned() };
                    ui.add_sized(
                        Vec2::new(32.0, size::BODY * 1.3),
                        egui::Label::new(egui::RichText::new(marker).font(theme::body()).color(color::MUTED)),
                    );
                    ui.vertical(|ui| {
                        for c in item.as_array().into_iter().flatten() {
                            block(ui, c, env, depth + 1);
                        }
                    });
                });
            }
        }
        Some("quote") => {
            let resp = egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 0, top: 4, bottom: 4 }).show(
                ui,
                |ui| {
                    for c in b.get("blocks").and_then(Value::as_array).into_iter().flatten() {
                        block(ui, c, env, depth + 1);
                    }
                },
            );
            let r = resp.response.rect;
            ui.painter().rect_filled(
                Rect::from_min_size(r.min, Vec2::new(5.0, r.height())),
                CornerRadius::same(2),
                color::MUTED,
            );
        }
        Some("pre") => {
            egui::Frame::new()
                .fill(color::EXTREME)
                .corner_radius(CornerRadius::same(size::RADIUS))
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(s("text").unwrap_or_default()).font(theme::mono()).color(color::TEXT),
                        )
                        .wrap(),
                    );
                });
        }
        Some("hr") => {
            let w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 12.0), Sense::hover());
            ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.5_f32, color::SURFACE_HI));
        }
        Some("table") => {
            let rows = b.get("rows").and_then(Value::as_array).cloned().unwrap_or_default();
            egui::Grid::new(ui.next_auto_id()).striped(true).spacing(Vec2::new(20.0, 8.0)).show(ui, |ui| {
                for row in &rows {
                    for cell in row.get("cells").and_then(Value::as_array).into_iter().flatten() {
                        let th = cell.get("th").and_then(Value::as_bool).unwrap_or(false);
                        let j = job(&inl_of(cell), size::BODY, th, env.links, 360.0, None);
                        ui.label(j);
                    }
                    ui.end_row();
                }
            });
        }
        Some("img") => aligned(ui, s("align"), |ui| {
            doc_image(ui, s("src").unwrap_or_default(), s("alt").unwrap_or_default(), s("w"), s("h"), env)
        }),
        Some("clip") => {
            // Clips become their poster (or are left out) where video cannot play (§6.4).
            if let Some(p) = s("poster") {
                aligned(ui, s("align"), |ui| {
                    doc_image(ui, p, "Clip", None, None, env);
                    widgets::label(ui, "Clip (plays in Steam and in the web UI)", theme::small(), color::MUTED);
                });
            }
        }
        _ => {}
    }
}

/// A block image or clip of a block that had an alignment (a clip in a centred heading): placed so.
fn aligned(ui: &mut Ui, align: Option<&str>, add: impl FnOnce(&mut Ui)) {
    match align {
        Some("center") => _ = ui.with_layout(egui::Layout::top_down(egui::Align::Center), add),
        Some("right") => _ = ui.with_layout(egui::Layout::top_down(egui::Align::Max), add),
        _ => add(ui),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(segs: &[Seg]) -> String {
        segs.iter()
            .map(|s| match s {
                Seg::Text { s, .. } => s.clone(),
                Seg::Br => "\n".into(),
                Seg::Img { .. } => "[img]".into(),
            })
            .collect()
    }

    #[test]
    fn segments_keep_flags_and_links() {
        let inl = json!([{"t":"text","s":"a ","b":true},{"t":"a","href":"https://x.example/","inl":[{"t":"text","s":"link"}]},{"t":"br"}]);
        let s = segments(inl.as_array().unwrap());
        assert_eq!(s.len(), 3);
        assert!(matches!(&s[0], Seg::Text { b: true, href: None, .. }));
        assert!(matches!(&s[1], Seg::Text { href: Some(h), .. } if h == "https://x.example/"));
        assert_eq!(s[2], Seg::Br);
    }

    #[test]
    fn long_paragraphs_split_at_spaces() {
        let segs = vec![Seg::Text {
            s: "aaaa bbbb cccc dddd".into(),
            b: false,
            i: false,
            u: false,
            strike: false,
            sup: false,
            sub: false,
            code: false,
            href: None,
        }];
        let parts = split_segments(&segs, 10);
        let texts: Vec<String> = parts.iter().map(|p| text(p)).collect();
        assert_eq!(texts, vec!["aaaa bbbb ", "cccc dddd"]);
        assert!(parts.iter().all(|p| seg_chars(p) <= 10));
        // A word longer than the limit is cut hard.
        let segs = vec![Seg::Text {
            s: "x".repeat(25),
            b: false,
            i: false,
            u: false,
            strike: false,
            sup: false,
            sub: false,
            code: false,
            href: None,
        }];
        assert_eq!(split_segments(&segs, 10).len(), 3);
        assert_eq!(split_segments(&segs, 0).len(), 1);
    }

    #[test]
    fn blocks_group_into_stops() {
        let blocks = json!([
            {"t":"p","inl":[{"t":"text","s":"one"}]},
            {"t":"p","inl":[{"t":"text","s":"two"}]},
            {"t":"hr"},
            {"t":"p","inl":[{"t":"text","s":"x".repeat(30)}]}
        ]);
        let b = blocks.as_array().unwrap();
        assert_eq!(stops(b, 0).len(), 1);
        assert_eq!(stops(b, 1100).len(), 1);
        let s = stops(b, 10);
        assert!(s.len() >= 4, "{}", s.len());
    }

    #[test]
    fn link_collection_merges_runs() {
        let b = json!({"t":"p","inl":[
            {"t":"a","href":"https://a.example/","inl":[{"t":"text","s":"A"},{"t":"text","s":"B","b":true}]},
            {"t":"text","s":" and "},
            {"t":"a","href":"https://b.example/","inl":[{"t":"text","s":"C"}]}
        ]});
        let mut out = Vec::new();
        links_of(&Piece::Block(&b), &mut out);
        assert_eq!(
            out,
            vec![("AB".to_owned(), "https://a.example/".to_owned()), ("C".to_owned(), "https://b.example/".to_owned())]
        );
    }
}
