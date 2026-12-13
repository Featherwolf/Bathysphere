// SPDX-License-Identifier: GPL-2.0-or-later
//! The `richText` sanitiser (§6.4): plugin markup → the delivered `doc`
//! (`bathysphere.richtext-doc/1`).
//!
//! 1. `format` `bbcode` and `markdown` are converted to HTML by fixed converters: BBCode maps the
//!    §6.4 tag list (others stay as text); Markdown is CommonMark 0.31 with GFM tables and
//!    strikethrough (pulldown-cmark) and raw HTML in it is shown as text.
//! 2. The HTML is parsed by html5ever (a linear-time HTML5 parser; no regex parsing) as a
//!    `<body>` fragment.
//! 3. The DOM is mapped onto the fixed node set with the element and attribute rules of
//!    [`bathys_proto::ui::richtext`]: kept elements map to blocks and inlines, removed elements
//!    drop their content, any other element is unwrapped. Attribute values are entity-decoded
//!    to a fixed point before any URL check; links must be `https://` (else the text is kept),
//!    image sources must be on the plugin's `media.images` hosts (else the alt text is kept),
//!    video sources on `media.video` hosts (else the clip is dropped). `style` is reduced to
//!    `text-align`. Content nested deeper than the doc allows is flattened to text.
//!
//! The result is checked by [`bathys_proto::ui::richtext::validate_doc_links`] in
//! [`super::deliver`]; a doc over its limits draws the error card.

use std::borrow::Cow;

use html5ever::tendril::TendrilSink;
use html5ever::{local_name, ns, QualName};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use serde_json::{json, Map, Value};

use bathys_proto::manifest::{Media, MediaGroups};
use bathys_proto::rules::parse_web_url;
use bathys_proto::ui::richtext::{
    element_rule, is_dimension, reduce_style, ElementRule, MAX_DOC_CLIPS, MAX_DOC_IMAGES, MAX_DOC_NESTING,
    MAX_DOC_NODES,
};

/// Markup formats of `richText.format`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// HTML (the default).
    Html,
    /// BBCode (Steam's announcement markup).
    BbCode,
    /// Markdown.
    Markdown,
}

impl Format {
    /// From the prop value (`None`: html).
    pub fn from_prop(v: Option<&str>) -> Format {
        match v {
            Some("bbcode") => Format::BbCode,
            Some("markdown") => Format::Markdown,
            _ => Format::Html,
        }
    }
}

/// The plugin's media rules (§3.2 `media`, §6.4).
#[derive(Debug, Clone, Copy)]
pub struct MediaRules<'a> {
    /// The manifest's `media`.
    pub media: &'a Media,
    /// The host's media groups (`@steam-media`).
    pub groups: &'a MediaGroups,
}

/// A sanitised document.
#[derive(Debug, Clone, PartialEq)]
pub struct Sanitized {
    /// `{v: 1, blocks}`.
    pub doc: Value,
    /// Remote image URLs in it (images and clip posters), for media serving (§6.4).
    pub images: Vec<String>,
}

/// URLs and texts longer than this are not kept.
const MAX_URL_BYTES: usize = 2048;
const MAX_ATTR_TEXT_BYTES: usize = 4096;
const MAX_TYPE_BYTES: usize = 128;
/// DOM nesting followed recursively; anything deeper is flattened to text.
const MAX_DOM_DEPTH: usize = 48;
/// Stop producing nodes a little after the doc limit (the validator then refuses the doc).
const NODE_BUDGET: usize = MAX_DOC_NODES + 1;

/// Sanitise `input` of `format`.
pub fn sanitize(input: &str, format: Format, rules: &MediaRules<'_>) -> Sanitized {
    let html: Cow<'_, str> = match format {
        Format::Html => Cow::Borrowed(input),
        Format::BbCode => Cow::Owned(bbcode_to_html(input)),
        Format::Markdown => Cow::Owned(markdown_to_html(input)),
    };
    let dom = html5ever::parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("body")),
        Vec::new(),
        false,
    )
    .one(html.as_ref());
    // A fragment parse puts the content in an `html` element under the document.
    let root = dom.document.children.borrow().first().cloned();
    let children: Vec<Handle> = root.map(|r| r.children.borrow().clone()).unwrap_or_default();
    let mut c = Conv { rules, images: Vec::new(), nodes: 0, image_count: 0, clips: 0 };
    let blocks = c.blocks(&children, 1, 0);
    Sanitized { doc: json!({"v": 1, "blocks": blocks}), images: c.images }
}

// ---------------------------------------------------------------------------------------------
// Entities and URLs
// ---------------------------------------------------------------------------------------------

/// Decode HTML character references once (numeric, and named ones with their `;`).
fn decode_once(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        if let Some((ch, used)) = numeric_ref(tail).or_else(|| named_ref(tail)) {
            out.push_str(&ch);
            rest = &tail[used..];
        } else {
            out.push('&');
            rest = tail;
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

fn numeric_ref(t: &str) -> Option<(String, usize)> {
    let b = t.as_bytes();
    if b.first() != Some(&b'#') {
        return None;
    }
    let (hex, start) = match b.get(1) {
        Some(b'x' | b'X') => (true, 2),
        _ => (false, 1),
    };
    let digits = b[start..].iter().take_while(|c| if hex { c.is_ascii_hexdigit() } else { c.is_ascii_digit() }).count();
    if digits == 0 {
        return None;
    }
    let text = &t[start..start + digits];
    let n = u32::from_str_radix(text, if hex { 16 } else { 10 }).unwrap_or(0x110000);
    let ch = char::from_u32(n).filter(|&c| c != '\0').unwrap_or('\u{FFFD}');
    let mut used = start + digits;
    if b.get(used) == Some(&b';') {
        used += 1;
    }
    Some((ch.to_string(), used))
}

fn named_ref(t: &str) -> Option<(String, usize)> {
    let len = t.bytes().take(40).take_while(u8::is_ascii_alphanumeric).count();
    if len == 0 || t.as_bytes().get(len) != Some(&b';') {
        return None;
    }
    let key = &t[..=len];
    let &(a, b) = html5ever::data::NAMED_ENTITIES.get(key)?;
    if a == 0 {
        return None;
    }
    let mut s = String::new();
    s.extend(char::from_u32(a));
    if b != 0 {
        s.extend(char::from_u32(b));
    }
    Some((s, len + 1))
}

/// Decode character references until nothing changes (§6.4: before any URL check).
pub fn decode_fixed_point(s: &str) -> String {
    let mut cur = s.to_owned();
    for _ in 0..8 {
        let next = decode_once(&cur);
        if next == cur {
            break;
        }
        cur = next.into_owned();
    }
    cur
}

/// An https URL with no userinfo and no port, else `None` (§6.4 links and sources).
fn web_url(raw: &str) -> Option<(String, String)> {
    let s = decode_fixed_point(raw.trim());
    let u = parse_web_url(&s, MAX_URL_BYTES).ok()?;
    if u.port.is_some() {
        return None;
    }
    let host = u.host.clone();
    Some((s, host))
}

fn cut(s: &str, max: usize) -> String {
    super::logs::cut(s, max).to_owned()
}

// ---------------------------------------------------------------------------------------------
// DOM helpers
// ---------------------------------------------------------------------------------------------

fn tag(n: &Handle) -> Option<String> {
    match &n.data {
        NodeData::Element { name, .. } => Some(name.local.to_ascii_lowercase().to_string()),
        _ => None,
    }
}

fn attr(n: &Handle, key: &str) -> Option<String> {
    match &n.data {
        NodeData::Element { attrs, .. } => attrs
            .borrow()
            .iter()
            .find(|a| a.name.ns.is_empty() && str::eq_ignore_ascii_case(&a.name.local, key))
            .map(|a| a.value.to_string()),
        _ => None,
    }
}

fn children(n: &Handle) -> Vec<Handle> {
    n.children.borrow().clone()
}

/// Every text below `n` (removed elements skipped), iteratively; `br` becomes `\n`.
fn text_content(n: &Handle) -> String {
    let mut out = String::new();
    let mut stack = vec![n.clone()];
    while let Some(x) = stack.pop() {
        match &x.data {
            NodeData::Text { contents } => out.push_str(&contents.borrow()),
            NodeData::Element { .. } => {
                let t = tag(&x).unwrap_or_default();
                if t == "br" {
                    out.push('\n');
                    continue;
                }
                if element_rule(&t) == ElementRule::Remove {
                    continue;
                }
                for c in x.children.borrow().iter().rev() {
                    stack.push(c.clone());
                }
            }
            _ => {}
        }
    }
    out
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for ch in s.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c') {
            space = true;
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(ch);
        }
    }
    if space {
        out.push(' ');
    }
    out
}

fn is_heading(t: &str) -> Option<u8> {
    bathys_proto::ui::richtext::HEADING_LEVELS.iter().find(|(h, _)| *h == t).map(|(_, l)| *l)
}

const BLOCKISH: &[&str] = &[
    "p",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "li",
    "blockquote",
    "pre",
    "hr",
    "table",
    "thead",
    "tbody",
    "tr",
    "td",
    "th",
];

/// Elements the sanitiser unwraps that browsers draw as blocks: their content starts and ends a
/// paragraph (at block level) or is set off by spaces (in running text), so words on either side
/// do not run together.
const UNWRAPPED_BLOCKS: &[&str] = &[
    "address",
    "article",
    "aside",
    "center",
    "dd",
    "details",
    "dialog",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "header",
    "hgroup",
    "legend",
    "main",
    "menu",
    "nav",
    "search",
    "section",
    "summary",
];

// ---------------------------------------------------------------------------------------------
// Conversion
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Marks {
    b: bool,
    i: bool,
    u: bool,
    strike: bool,
    sup: bool,
    sub: bool,
    code: bool,
}

impl Marks {
    fn text(self, s: String) -> Value {
        let mut m = Map::new();
        m.insert("t".into(), "text".into());
        m.insert("s".into(), Value::String(s));
        for (k, on) in [
            ("b", self.b),
            ("i", self.i),
            ("u", self.u),
            ("strike", self.strike),
            ("sup", self.sup),
            ("sub", self.sub),
            ("code", self.code),
        ] {
            if on {
                m.insert(k.into(), Value::Bool(true));
            }
        }
        Value::Object(m)
    }

    fn of(v: &Value) -> Marks {
        let f = |k: &str| v.get(k) == Some(&Value::Bool(true));
        Marks { b: f("b"), i: f("i"), u: f("u"), strike: f("strike"), sup: f("sup"), sub: f("sub"), code: f("code") }
    }
}

struct Conv<'a> {
    rules: &'a MediaRules<'a>,
    images: Vec<String>,
    nodes: usize,
    image_count: usize,
    clips: usize,
}

/// May blocks at `depth` hold nested blocks (whose paragraphs hold links)?
fn can_nest(depth: usize) -> bool {
    depth + 3 <= MAX_DOC_NESTING
}

impl Conv<'_> {
    fn budget(&mut self) -> bool {
        self.nodes += 1;
        self.nodes <= NODE_BUDGET
    }

    fn image_src(&self, raw: &str) -> Option<String> {
        let (url, host) = web_url(raw)?;
        self.rules.media.allows_image_host(&host, self.rules.groups).then_some(url)
    }

    fn video_src(&self, raw: &str) -> Option<String> {
        let (url, host) = web_url(raw)?;
        self.rules.media.allows_video_host(&host, self.rules.groups).then_some(url)
    }

    /// Would [`Conv::clip`] keep this video (a source on the plugin's `media.video` hosts, and room for a clip)?
    fn keeps(&self, video: &Handle) -> bool {
        let ok = |n: &Handle| attr(n, "src").and_then(|s| self.video_src(&s)).is_some();
        self.clips < MAX_DOC_CLIPS
            && (ok(video) || children(video).iter().any(|c| tag(c).as_deref() == Some("source") && ok(c)))
    }

    fn note_image(&mut self, src: &str) {
        self.image_count += 1;
        if !self.images.iter().any(|x| x == src) {
            self.images.push(src.to_owned());
        }
    }

    /// Block content of `nodes` at doc depth `depth`.
    fn blocks(&mut self, nodes: &[Handle], depth: usize, dom: usize) -> Vec<Value> {
        let mut out = Vec::new();
        let mut para = Vec::new();
        self.blocks_into(nodes, depth, dom, &mut out, &mut para);
        self.flush(&mut out, &mut para);
        out
    }

    fn flush(&mut self, out: &mut Vec<Value>, para: &mut Vec<Value>) {
        let inl = finish_inlines(std::mem::take(para));
        if !inl.is_empty() && self.budget() {
            out.push(json!({"t": "p", "inl": inl}));
        }
    }

    fn blocks_into(&mut self, nodes: &[Handle], depth: usize, dom: usize, out: &mut Vec<Value>, para: &mut Vec<Value>) {
        for n in nodes {
            if self.nodes > NODE_BUDGET {
                return;
            }
            let t = match &n.data {
                NodeData::Text { contents } => {
                    push_text(para, &collapse_ws(&contents.borrow()), Marks::default());
                    continue;
                }
                NodeData::Element { .. } => tag(n).unwrap_or_default(),
                _ => continue,
            };
            if dom >= MAX_DOM_DEPTH {
                push_text(para, &collapse_ws(&text_content(n)), Marks::default());
                continue;
            }
            match element_rule(&t) {
                ElementRule::Remove => continue,
                ElementRule::Unwrap if UNWRAPPED_BLOCKS.contains(&t.as_str()) => {
                    self.flush(out, para);
                    self.blocks_into(&children(n), depth, dom + 1, out, para);
                    self.flush(out, para);
                    continue;
                }
                ElementRule::Unwrap => {
                    self.blocks_into(&children(n), depth, dom + 1, out, para);
                    continue;
                }
                ElementRule::Keep => {}
            }
            let align = attr(n, "style").and_then(|s| reduce_style(&s));
            match t.as_str() {
                // A paragraph, heading or inline element holding a clip (Steam's "animated graphics" sit in spans
                // in headings): its parts as blocks, as a clip does not run in a line.
                _ if !matches!(
                    t.as_str(),
                    "div"
                        | "li"
                        | "thead"
                        | "tbody"
                        | "tr"
                        | "td"
                        | "th"
                        | "ul"
                        | "ol"
                        | "blockquote"
                        | "table"
                        | "pre"
                        | "video"
                ) && holds_video(n, &|v| self.keeps(v)) =>
                {
                    self.flush(out, para);
                    let start = out.len();
                    self.blocks_into(&children(n), depth, dom + 1, out, para);
                    self.flush(out, para);
                    // its parts keep the element's alignment (a clip in a centred heading is centred, as in a
                    // browser) and its text, in a heading, its level
                    for b in out[start..].iter_mut().filter(|b| matches!(b["t"].as_str(), Some("p" | "img" | "clip"))) {
                        if let (Some(a), None) = (align, b.get("align")) {
                            b["align"] = a.into();
                        }
                        if let (Some(level), true) = (is_heading(&t), b["t"] == "p") {
                            (b["t"], b["level"]) = ("h".into(), level.into());
                        }
                    }
                }
                "p" => {
                    self.flush(out, para);
                    let inl = finish_inlines(self.inlines(&children(n), Marks::default(), false, dom + 1));
                    if !inl.is_empty() && self.budget() {
                        let mut b = json!({"t": "p", "inl": inl});
                        if let Some(a) = align {
                            b["align"] = a.into();
                        }
                        out.push(b);
                    }
                }
                h if is_heading(h).is_some() => {
                    self.flush(out, para);
                    let level = is_heading(h).unwrap_or(1);
                    let inl = finish_inlines(self.inlines(&children(n), Marks::default(), false, dom + 1));
                    if !inl.is_empty() && self.budget() {
                        let mut b = json!({"t": "h", "level": level, "inl": inl});
                        if let Some(a) = align {
                            b["align"] = a.into();
                        }
                        out.push(b);
                    }
                }
                "div" | "li" | "thead" | "tbody" | "tr" | "td" | "th" => {
                    self.flush(out, para);
                    self.blocks_into(&children(n), depth, dom + 1, out, para);
                    self.flush(out, para);
                }
                "ul" | "ol" | "blockquote" | "table" if !can_nest(depth) => {
                    // Too deep for the doc: flatten to text.
                    self.flush(out, para);
                    push_text(para, &collapse_ws(&text_content(n)), Marks::default());
                    self.flush(out, para);
                }
                "ul" | "ol" => {
                    self.flush(out, para);
                    let items = self.list_items(n, depth, dom);
                    if !items.is_empty() && self.budget() {
                        out.push(json!({"t": t, "items": items}));
                    }
                }
                "blockquote" => {
                    self.flush(out, para);
                    let inner = self.blocks(&children(n), depth + 1, dom + 1);
                    if !inner.is_empty() && self.budget() {
                        out.push(json!({"t": "quote", "blocks": inner}));
                    }
                }
                "pre" => {
                    self.flush(out, para);
                    let text = text_content(n);
                    if !text.is_empty() && self.budget() {
                        out.push(json!({"t": "pre", "text": text}));
                    }
                }
                "hr" => {
                    self.flush(out, para);
                    if self.budget() {
                        out.push(json!({"t": "hr"}));
                    }
                }
                "table" => {
                    self.flush(out, para);
                    let rows = self.table_rows(n, depth, dom);
                    if !rows.is_empty() && self.budget() {
                        out.push(json!({"t": "table", "rows": rows}));
                    }
                }
                "img" | "picture" => {
                    let img = if t == "img" { Some(n.clone()) } else { find_img(n) };
                    let Some(img) = img else { continue };
                    if !para.is_empty() {
                        // Inside running text: an inline image.
                        self.inline_img(&img, para);
                        continue;
                    }
                    match attr(&img, "src").and_then(|s| self.image_src(&s)) {
                        Some(src) if self.image_count < MAX_DOC_IMAGES && self.budget() => {
                            self.note_image(&src);
                            let mut b = json!({"t": "img", "src": src, "alt": cut(&alt(&img), MAX_ATTR_TEXT_BYTES)});
                            for (k, a) in [("w", "width"), ("h", "height")] {
                                if let Some(v) = attr(&img, a).filter(|v| is_dimension(v)) {
                                    b[k] = v.into();
                                }
                            }
                            out.push(b);
                        }
                        _ => push_text(para, &collapse_ws(&alt(&img)), Marks::default()),
                    }
                }
                "video" => {
                    self.flush(out, para);
                    if let Some(clip) = self.clip(n) {
                        out.push(clip);
                    }
                }
                "source" => {}
                // Inline elements at block level: part of the running paragraph.
                _ => self.inline_node(n, Marks::default(), false, dom, para),
            }
        }
    }

    fn list_items(&mut self, list: &Handle, depth: usize, dom: usize) -> Vec<Value> {
        let mut items = Vec::new();
        let mut loose: Vec<Handle> = Vec::new();
        let kids = children(list);
        for c in &kids {
            if tag(c).as_deref() == Some("li") {
                if !loose.is_empty() {
                    let blocks = self.blocks(&std::mem::take(&mut loose), depth + 1, dom + 1);
                    if !blocks.is_empty() {
                        items.push(Value::Array(blocks));
                    }
                }
                let blocks = self.blocks(&children(c), depth + 1, dom + 2);
                items.push(Value::Array(blocks));
            } else {
                loose.push(c.clone());
            }
        }
        if !loose.is_empty() {
            let blocks = self.blocks(&loose, depth + 1, dom + 1);
            if !blocks.is_empty() {
                items.push(Value::Array(blocks));
            }
        }
        items
    }

    fn table_rows(&mut self, table: &Handle, depth: usize, dom: usize) -> Vec<Value> {
        let mut rows = Vec::new();
        let mut stack: Vec<(Handle, usize)> = children(table).into_iter().rev().map(|c| (c, dom + 1)).collect();
        while let Some((n, d)) = stack.pop() {
            match tag(&n).as_deref() {
                Some("tr") => {
                    let mut cells = Vec::new();
                    for cell in children(&n) {
                        let ct = tag(&cell);
                        if matches!(ct.as_deref(), Some("td" | "th")) && self.budget() {
                            let inl = finish_inlines(self.inlines(&children(&cell), Marks::default(), false, d + 2));
                            cells.push(json!({"th": ct.as_deref() == Some("th"), "inl": inl}));
                        }
                    }
                    if !cells.is_empty() {
                        rows.push(json!({"cells": cells}));
                    }
                }
                Some("thead" | "tbody" | "tfoot") if d < MAX_DOM_DEPTH => {
                    for c in children(&n).into_iter().rev() {
                        stack.push((c, d + 1));
                    }
                }
                _ => {}
            }
        }
        let _ = depth;
        rows
    }

    fn clip(&mut self, video: &Handle) -> Option<Value> {
        let mut sources = Vec::new();
        if let Some(src) = attr(video, "src").and_then(|s| self.video_src(&s)) {
            sources.push(json!({"url": src}));
        }
        for c in children(video) {
            if tag(&c).as_deref() == Some("source") {
                if let Some(src) = attr(&c, "src").and_then(|s| self.video_src(&s)) {
                    let mut s = json!({"url": src});
                    if let Some(ty) = attr(&c, "type").filter(|t| !t.is_empty() && t.len() <= MAX_TYPE_BYTES) {
                        s["type"] = ty.into();
                    }
                    sources.push(s);
                }
            }
        }
        if sources.is_empty() || self.clips >= MAX_DOC_CLIPS || !self.budget() {
            return None;
        }
        self.clips += 1;
        let mut clip = json!({"t": "clip", "sources": sources});
        if let Some(p) = attr(video, "poster").and_then(|s| self.image_src(&s)) {
            self.note_image(&p);
            clip["poster"] = p.into();
        }
        Some(clip)
    }

    fn inline_img(&mut self, img: &Handle, out: &mut Vec<Value>) {
        match attr(img, "src").and_then(|s| self.image_src(&s)) {
            Some(src) if self.image_count < MAX_DOC_IMAGES && self.budget() => {
                self.note_image(&src);
                out.push(json!({"t": "img", "src": src, "alt": cut(&alt(img), MAX_ATTR_TEXT_BYTES)}));
            }
            _ => push_text(out, &collapse_ws(&alt(img)), Marks::default()),
        }
    }

    fn inlines(&mut self, nodes: &[Handle], marks: Marks, in_link: bool, dom: usize) -> Vec<Value> {
        let mut out = Vec::new();
        self.inlines_into(nodes, marks, in_link, dom, &mut out);
        out
    }

    /// Inline content of `nodes` appended to `out` (texts merge and spaces collapse across
    /// element boundaries).
    fn inlines_into(&mut self, nodes: &[Handle], marks: Marks, in_link: bool, dom: usize, out: &mut Vec<Value>) {
        for n in nodes {
            if self.nodes > NODE_BUDGET {
                break;
            }
            self.inline_node(n, marks, in_link, dom, out);
        }
    }

    fn inline_node(&mut self, n: &Handle, marks: Marks, in_link: bool, dom: usize, out: &mut Vec<Value>) {
        let t = match &n.data {
            NodeData::Text { contents } => {
                push_text(out, &collapse_ws(&contents.borrow()), marks);
                return;
            }
            NodeData::Element { .. } => tag(n).unwrap_or_default(),
            _ => return,
        };
        if element_rule(&t) == ElementRule::Remove {
            return;
        }
        if dom >= MAX_DOM_DEPTH {
            push_text(out, &collapse_ws(&text_content(n)), marks);
            return;
        }
        let mut m = marks;
        match t.as_str() {
            "b" | "strong" => m.b = true,
            "i" | "em" => m.i = true,
            "u" => m.u = true,
            "s" => m.strike = true,
            "sup" => m.sup = true,
            "sub" => m.sub = true,
            "code" => m.code = true,
            "br" => {
                if self.budget() {
                    out.push(json!({"t": "br"}));
                }
                return;
            }
            "img" | "picture" => {
                let img = if t == "img" { Some(n.clone()) } else { find_img(n) };
                if let Some(img) = img {
                    self.inline_img(&img, out);
                }
                return;
            }
            "a" => {
                let href = attr(n, "href").and_then(|h| web_url(&h)).map(|(u, _)| u);
                if let Some(href) = href.filter(|_| !in_link) {
                    // Space at the edges of the link text separates it from the text around it:
                    // it moves outside the link instead of being dropped with the trim.
                    let edge = collapse_ws(&text_content(n));
                    let inl = finish_inlines(self.inlines(&children(n), marks, true, dom + 1));
                    if !inl.is_empty() && self.budget() {
                        if edge.starts_with(' ') {
                            push_text(out, " ", marks);
                        }
                        out.push(json!({"t": "a", "href": href, "inl": inl}));
                        if edge.ends_with(' ') {
                            push_text(out, " ", marks);
                        }
                    }
                    return;
                }
            }
            "pre" => {
                push_text(out, &text_content(n), m);
                return;
            }
            "video" | "source" | "hr" => return,
            b if BLOCKISH.contains(&b) || UNWRAPPED_BLOCKS.contains(&b) => {
                // A block inside running text: its content, separated by spaces.
                push_text(out, " ", marks);
                self.inlines_into(&children(n), m, in_link, dom + 1, out);
                push_text(out, " ", marks);
                return;
            }
            _ => {}
        }
        self.inlines_into(&children(n), m, in_link, dom + 1, out);
    }
}

/// Is there a `video` under `n` that `keeps` (looked for in at most `NODE_BUDGET` nodes, without recursion)?
fn holds_video(n: &Handle, keeps: &dyn Fn(&Handle) -> bool) -> bool {
    let mut stack = children(n);
    for _ in 0..NODE_BUDGET {
        let Some(c) = stack.pop() else { return false };
        if tag(&c).as_deref() == Some("video") && keeps(&c) {
            return true;
        }
        stack.extend(children(&c));
    }
    false
}

fn alt(img: &Handle) -> String {
    attr(img, "alt").unwrap_or_default()
}

fn find_img(picture: &Handle) -> Option<Handle> {
    children(picture).into_iter().find(|c| tag(c).as_deref() == Some("img"))
}

/// Append text with `marks`, merging with a preceding text of the same marks and collapsing a
/// space across the boundary.
fn push_text(out: &mut Vec<Value>, s: &str, marks: Marks) {
    if s.is_empty() {
        return;
    }
    let prev_space = match out.last() {
        None => true,
        Some(v) if v.get("t").and_then(Value::as_str) == Some("br") => true,
        Some(v) => v.get("s").and_then(Value::as_str).is_some_and(|p| p.ends_with(' ')),
    };
    let s = if prev_space { s.trim_start_matches(' ') } else { s };
    if s.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut() {
        if last.get("t").and_then(Value::as_str) == Some("text") && Marks::of(last) == marks {
            if let Some(Value::String(p)) = last.get_mut("s") {
                p.push_str(s);
                return;
            }
        }
    }
    out.push(marks.text(s.to_owned()));
}

/// Trim the leading and trailing space of a run of inlines and drop empty texts.
fn finish_inlines(mut v: Vec<Value>) -> Vec<Value> {
    if let Some(Value::String(s)) = v.first_mut().and_then(|f| f.get_mut("s")) {
        *s = s.trim_start_matches(' ').to_owned();
    }
    if let Some(Value::String(s)) = v.last_mut().and_then(|f| f.get_mut("s")) {
        *s = s.trim_end_matches(' ').to_owned();
    }
    v.retain(|x| x.get("t").and_then(Value::as_str) != Some("text") || x.get("s").and_then(Value::as_str) != Some(""));
    // A trailing line break draws nothing.
    while v.last().and_then(|x| x.get("t")).and_then(Value::as_str) == Some("br") {
        v.pop();
    }
    v
}

// ---------------------------------------------------------------------------------------------
// BBCode and Markdown
// ---------------------------------------------------------------------------------------------

fn escape_html(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

/// One BBCode tag as written between `[` and `]`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BbTag {
    name: String,
    close: bool,
    arg: Option<String>,
}

fn parse_bb_tag(inner: &str) -> Option<BbTag> {
    let (close, body) = match inner.strip_prefix('/') {
        Some(b) => (true, b),
        None => (false, inner),
    };
    let (name, arg) = match body.split_once('=') {
        Some((n, a)) => (n, Some(a.trim_matches(|c| c == '"' || c == '\'').to_owned())),
        None => (body, None),
    };
    let name = name.trim().to_ascii_lowercase();
    let known = matches!(
        name.as_str(),
        "b" | "i"
            | "u"
            | "s"
            | "strike"
            | "h1"
            | "h2"
            | "h3"
            | "p"
            | "hr"
            | "list"
            | "olist"
            | "*"
            | "quote"
            | "code"
            | "noparse"
            | "url"
            | "img"
            | "table"
            | "tr"
            | "th"
            | "td"
    );
    if !known || (arg.is_some() && (name != "url" || close)) {
        return None;
    }
    Some(BbTag { name, close, arg })
}

fn bb_html(name: &str) -> &'static str {
    match name {
        "b" => "b",
        "i" => "i",
        "u" => "u",
        "s" | "strike" => "s",
        "h1" => "h1",
        "h2" => "h2",
        "h3" => "h3",
        "p" => "p",
        "list" => "ul",
        "olist" => "ol",
        "*" => "li",
        "quote" => "blockquote",
        "table" => "table",
        "tr" => "tr",
        "th" => "th",
        "td" => "td",
        "url" => "a",
        _ => "span",
    }
}

fn bb_is_block(name: &str) -> bool {
    matches!(
        name,
        "h1" | "h2" | "h3" | "p" | "list" | "olist" | "*" | "quote" | "table" | "tr" | "th" | "td" | "hr" | "code"
    )
}

/// Find `[/name]` (ASCII case-insensitive) in `s`: (start of the closing tag, its length).
fn find_close(s: &str, name: &str) -> Option<(usize, usize)> {
    let pat = format!("[/{name}]");
    let lower = s.to_ascii_lowercase();
    lower.find(&pat).map(|i| (i, pat.len()))
}

/// BBCode → HTML with the §6.4 tag list; other tags stay as text.
pub fn bbcode_to_html(src: &str) -> String {
    let mut out = String::with_capacity(src.len() + src.len() / 4);
    let mut stack: Vec<String> = Vec::new();
    let mut rest = src;
    let mut skip_newline = false;
    while !rest.is_empty() {
        let Some(open) = rest.find('[') else {
            text_bb(rest, &mut out, &mut skip_newline);
            break;
        };
        text_bb(&rest[..open], &mut out, &mut skip_newline);
        let after = &rest[open + 1..];
        let end = after.find(']').filter(|&e| e <= 512 && !after[..e].contains(['[', '\n']));
        let Some(end) = end else {
            text_bb("[", &mut out, &mut skip_newline);
            rest = after;
            continue;
        };
        let Some(t) = parse_bb_tag(&after[..end]) else {
            text_bb(&rest[open..open + end + 2], &mut out, &mut skip_newline);
            rest = &after[end + 1..];
            continue;
        };
        rest = &after[end + 1..];
        skip_newline = bb_is_block(&t.name);
        if t.close {
            if t.name == "hr" {
                continue;
            }
            let target = if t.name == "strike" { "s".to_owned() } else { t.name.clone() };
            let pos = stack.iter().rposition(|x| {
                *x == target || (target == "list" && x == "list") || (target == "olist" && x == "olist")
            });
            match pos {
                Some(p) => {
                    while stack.len() > p {
                        let top = stack.pop().unwrap_or_default();
                        out.push_str("</");
                        out.push_str(bb_html(&top));
                        out.push('>');
                    }
                }
                None => text_bb(&format!("[/{}]", t.name), &mut out, &mut false),
            }
            continue;
        }
        match t.name.as_str() {
            "noparse" | "code" => {
                let (body, used) = match find_close(rest, &t.name) {
                    Some((i, l)) => (&rest[..i], i + l),
                    None => (rest, rest.len()),
                };
                if t.name == "code" {
                    out.push_str("<pre>");
                    escape_html(body, &mut out);
                    out.push_str("</pre>");
                } else {
                    escape_html(body, &mut out);
                }
                rest = &rest[used..];
            }
            "hr" => out.push_str("<hr>"),
            "img" => {
                let (body, used) = match find_close(rest, "img") {
                    Some((i, l)) => (&rest[..i], i + l),
                    None => (rest, rest.len()),
                };
                out.push_str("<img alt=\"\" src=\"");
                escape_html(body.trim(), &mut out);
                out.push_str("\">");
                rest = &rest[used..];
            }
            "url" => {
                let href = match &t.arg {
                    Some(a) => a.clone(),
                    None => match find_close(rest, "url") {
                        Some((i, _)) => rest[..i].trim().to_owned(),
                        None => rest.trim().to_owned(),
                    },
                };
                out.push_str("<a href=\"");
                escape_html(&href, &mut out);
                out.push_str("\">");
                stack.push("url".into());
            }
            "*" => {
                if stack.last().map(String::as_str) == Some("*") {
                    stack.pop();
                    out.push_str("</li>");
                }
                out.push_str("<li>");
                stack.push("*".into());
            }
            name => {
                let name = if name == "strike" { "s" } else { name };
                out.push('<');
                out.push_str(bb_html(name));
                out.push('>');
                stack.push(name.to_owned());
            }
        }
    }
    while let Some(top) = stack.pop() {
        out.push_str("</");
        out.push_str(bb_html(&top));
        out.push('>');
    }
    out
}

fn text_bb(s: &str, out: &mut String, skip_newline: &mut bool) {
    let mut s = s;
    if *skip_newline {
        s = s.strip_prefix("\r\n").or_else(|| s.strip_prefix('\n')).unwrap_or(s);
        if !s.is_empty() {
            *skip_newline = false;
        }
    }
    let mut first = true;
    for line in s.split('\n') {
        if !first {
            out.push_str("<br>");
        }
        first = false;
        escape_html(line.trim_end_matches('\r'), out);
    }
}

/// Markdown (CommonMark 0.31 + GFM tables and strikethrough) → HTML; raw HTML becomes text.
pub fn markdown_to_html(src: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    // Raw HTML becomes text first; then strikethrough, which the HTML writer renders as the
    // unkept `<del>`, is written as the kept `<s>`.
    let events = Parser::new_ext(src, opts).map(|e| match e {
        Event::Html(h) | Event::InlineHtml(h) => Event::Text(h),
        Event::Start(Tag::Strikethrough) => Event::InlineHtml("<s>".into()),
        Event::End(TagEnd::Strikethrough) => Event::InlineHtml("</s>".into()),
        other => other,
    });
    let mut out = String::with_capacity(src.len() + src.len() / 2);
    pulldown_cmark::html::push_html(&mut out, events);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use bathys_proto::ui::richtext::validate_doc_links;

    fn media() -> (Media, MediaGroups) {
        use bathys_proto::manifest::MediaSource;
        let m = Media {
            images: vec![MediaSource::Group("@steam-media".into()), MediaSource::Host("img.example.com".into())],
            video: vec![MediaSource::Group("@steam-media".into())],
        };
        (m, MediaGroups::builtin())
    }

    fn run(input: &str, format: Format) -> Sanitized {
        let (m, g) = media();
        let s = sanitize(input, format, &MediaRules { media: &m, groups: &g });
        validate_doc_links(&s.doc).unwrap_or_else(|e| panic!("{e}: {}", s.doc));
        s
    }

    #[test]
    fn paragraphs_marks_and_links() {
        let s = run(
            r#"<h1 style="color:red;text-align:center">Patch <b>notes</b></h1>
               <p>See <a href="https://store.steampowered.com/news" onclick="x()">the <i>news</i></a> and
               <a href="javascript:alert(1)">this</a>.<br>Next line</p>
               <script>alert(1)</script><style>p{}</style><marquee>kept text</marquee>"#,
            Format::Html,
        );
        assert_eq!(
            s.doc,
            json!({"v": 1, "blocks": [
                {"t": "h", "level": 1, "align": "center", "inl": [{"t": "text", "s": "Patch "}, {"t": "text", "s": "notes", "b": true}]},
                {"t": "p", "inl": [
                    {"t": "text", "s": "See "},
                    {"t": "a", "href": "https://store.steampowered.com/news", "inl": [{"t": "text", "s": "the "}, {"t": "text", "s": "news", "i": true}]},
                    {"t": "text", "s": " and this."},
                    {"t": "br"},
                    {"t": "text", "s": "Next line"}
                ]},
                {"t": "p", "inl": [{"t": "text", "s": "kept text"}]}
            ]})
        );
    }

    #[test]
    fn entities_are_decoded_to_a_fixed_point_before_url_checks() {
        let s = run(
            r#"<a href="&amp;#106;avascript:alert(1)">x</a><a href="https&#58;//a.example.com/&amp;amp;">y</a>"#,
            Format::Html,
        );
        let blocks = s.doc["blocks"][0]["inl"].as_array().unwrap();
        assert_eq!(blocks[0], json!({"t": "text", "s": "x"}), "decoded javascript: is not a link");
        assert_eq!(blocks[1]["href"], json!("https://a.example.com/&"));
    }

    #[test]
    fn images_and_clips_follow_media_rules() {
        let s = run(
            r#"<img src="https://img.example.com/a.png" alt="A" width="50%" height="10px">
               <p>x <img src="https://evil.example.org/b.png" alt="B"> y</p>
               <video src="https://video.akamai.steamstatic.com/c.webm" poster="https://cdn.akamai.steamstatic.com/p.jpg"><source src="https://evil.example.org/d.mp4"></video>
               <video src="https://evil.example.org/e.mp4"></video>"#,
            Format::Html,
        );
        let b = s.doc["blocks"].as_array().unwrap();
        assert_eq!(b[0], json!({"t": "img", "src": "https://img.example.com/a.png", "alt": "A", "w": "50%"}));
        assert_eq!(b[1], json!({"t": "p", "inl": [{"t": "text", "s": "x B y"}]}));
        assert_eq!(
            b[2],
            json!({"t": "clip", "sources": [{"url": "https://video.akamai.steamstatic.com/c.webm"}], "poster": "https://cdn.akamai.steamstatic.com/p.jpg"})
        );
        assert_eq!(b.len(), 3, "a clip with no allowed source is dropped");
        assert_eq!(s.images, ["https://img.example.com/a.png", "https://cdn.akamai.steamstatic.com/p.jpg"]);
    }

    #[test]
    fn a_clip_in_a_heading_or_paragraph_is_a_block_of_its_own() {
        // As in 10 Million Pixels' About (through EnhancedGV): each heading an image, then its animated clip.
        let s = run(
            r#"<h2 style="text-align: center"><span><picture><img src="https://shared.akamai.steamstatic.com/a.png" width="1560" height="186"></picture></span><span><video autoplay muted loop poster="https://shared.akamai.steamstatic.com/a.poster.avif"><source src="https://shared.akamai.steamstatic.com/a.webm" type="video/webm; codecs=vp9"></video></span></h2>
               <p>before <video src="https://video.akamai.steamstatic.com/b.webm"></video> after</p>"#,
            Format::Html,
        );
        let t: Vec<&str> = s.doc["blocks"].as_array().unwrap().iter().map(|b| b["t"].as_str().unwrap()).collect();
        // the heading's image in a line of its own (a heading still, centred), then its clip; the paragraph's text either
        // side of its clip
        assert_eq!(t, ["h", "clip", "p", "clip", "p"], "{}", s.doc);
        assert_eq!(
            (&s.doc["blocks"][0]["inl"][0]["t"], &s.doc["blocks"][0]["level"], &s.doc["blocks"][0]["align"]),
            (&json!("img"), &json!(1), &json!("center"))
        );
        assert_eq!(s.doc["blocks"][1]["sources"][0]["url"], "https://shared.akamai.steamstatic.com/a.webm");
        // the heading's clip is centred as the heading is (Decky's look, the VM device test); the paragraph's is not
        assert_eq!((&s.doc["blocks"][1]["align"], s.doc["blocks"][3].get("align")), (&json!("center"), None));
        bathys_proto::ui::richtext::validate_doc(&s.doc).expect("a doc the check accepts");
        // a video from a host the plugin may not show splits nothing
        let s = run(r#"<p>before <video src="https://evil.example.org/x.webm"></video> after</p>"#, Format::Html);
        assert_eq!(s.doc["blocks"], json!([{"t": "p", "inl": [{"t": "text", "s": "before after"}]}]));
    }

    #[test]
    fn at_most_ten_clips_and_fifty_images_are_kept() {
        // one more of each made a doc the check refuses (review round 5): the plugin's tree drew the error card
        let clips = (0..12).map(|i| {
            format!(r#"<h2><span><video src="https://video.akamai.steamstatic.com/{i}.webm"></video></span></h2>"#)
        });
        let imgs = (0..52).map(|i| format!(r#"<img src="https://img.example.com/{i}.png" alt="">"#));
        let s = run(&clips.chain(imgs).collect::<String>(), Format::Html);
        let count = |t: &str| s.doc["blocks"].as_array().unwrap().iter().filter(|b| b["t"] == t).count();
        assert_eq!((count("clip"), count("img")), (10, 50));
    }

    #[test]
    fn lists_quotes_tables_pre() {
        let s = run(
            "<ul><li>one</li><li><p>two</p><ol><li>three</li></ol></li></ul><blockquote>q</blockquote>\
             <table><thead><tr><th>H</th></tr></thead><tbody><tr><td>c <b>d</b></td></tr></tbody></table><pre>  a\n  b</pre><hr>",
            Format::Html,
        );
        let b = s.doc["blocks"].as_array().unwrap();
        assert_eq!(b[0]["t"], "ul");
        assert_eq!(b[0]["items"][0], json!([{"t": "p", "inl": [{"t": "text", "s": "one"}]}]));
        assert_eq!(b[0]["items"][1][1]["t"], "ol");
        assert_eq!(b[1], json!({"t": "quote", "blocks": [{"t": "p", "inl": [{"t": "text", "s": "q"}]}]}));
        assert_eq!(b[2]["rows"][0]["cells"][0], json!({"th": true, "inl": [{"t": "text", "s": "H"}]}));
        assert_eq!(b[2]["rows"][1]["cells"][0]["inl"][1], json!({"t": "text", "s": "d", "b": true}));
        assert_eq!(b[3], json!({"t": "pre", "text": "  a\n  b"}));
        assert_eq!(b[4], json!({"t": "hr"}));
    }

    #[test]
    fn spaces_at_link_edges_and_unwrapped_blocks_keep_words_apart() {
        let s = run(
            r#"<p>Read<a href="https://a.example.com/"> the notes </a>now and <a href="https://b.example.com/">here</a>.</p>"#,
            Format::Html,
        );
        assert_eq!(
            s.doc["blocks"][0]["inl"],
            json!([
                {"t": "text", "s": "Read "},
                {"t": "a", "href": "https://a.example.com/", "inl": [{"t": "text", "s": "the notes"}]},
                {"t": "text", "s": " now and "},
                {"t": "a", "href": "https://b.example.com/", "inl": [{"t": "text", "s": "here"}]},
                {"t": "text", "s": "."}
            ])
        );
        let s = run("<details><summary>Summary</summary>Body</details><p>x<figure>in</figure>y</p>", Format::Html);
        assert_eq!(
            s.doc["blocks"],
            json!([
                {"t": "p", "inl": [{"t": "text", "s": "Summary"}]},
                {"t": "p", "inl": [{"t": "text", "s": "Body"}]},
                {"t": "p", "inl": [{"t": "text", "s": "x"}]},
                {"t": "p", "inl": [{"t": "text", "s": "in"}]},
                {"t": "p", "inl": [{"t": "text", "s": "y"}]}
            ])
        );
        let s = run("<b>a<section>b</section>c</b>", Format::Html);
        assert_eq!(
            s.doc["blocks"][0]["inl"],
            json!([{"t": "text", "s": "a b c", "b": true}]),
            "in running text: spaces"
        );
    }

    #[test]
    fn deep_nesting_is_flattened() {
        let deep = "<blockquote>".repeat(40) + "deep" + &"</blockquote>".repeat(40);
        let s = run(&deep, Format::Html);
        assert!(s.doc.to_string().contains("deep"));
        let very = "<b>".repeat(100_000) + "x";
        let s = run(&very, Format::Html);
        assert!(s.doc.to_string().contains("\"x\""));
        let spans = "<span>".repeat(50_000) + "y" + &"</span>".repeat(50_000);
        assert!(run(&spans, Format::Html).doc.to_string().contains("\"y\""));
    }

    #[test]
    fn bbcode_converter() {
        assert_eq!(
            bbcode_to_html(
                "[b]bold[/b] [url=https://a.example.com]link[/url] [foo]x[/foo] [noparse][b]no[/b][/noparse]"
            ),
            "<b>bold</b> <a href=\"https://a.example.com\">link</a> [foo]x[/foo] [b]no[/b]"
        );
        assert_eq!(bbcode_to_html("[list]\n[*]a\n[*]b\n[/list]"), "<ul><li>a<br></li><li>b<br></li></ul>");
        assert_eq!(bbcode_to_html("<script>[i]x"), "&lt;script&gt;<i>x</i>");
        let s = run(
            "[h1]Title[/h1]\n[img]https://clan.akamai.steamstatic.com/x.png[/img][code]a<b[/code][STRIKE]s[/strike]",
            Format::BbCode,
        );
        let b = s.doc["blocks"].as_array().unwrap();
        assert_eq!(b[0], json!({"t": "h", "level": 1, "inl": [{"t": "text", "s": "Title"}]}));
        assert_eq!(b[1]["t"], "img");
        assert_eq!(b[2], json!({"t": "pre", "text": "a<b"}));
        assert_eq!(b[3], json!({"t": "p", "inl": [{"t": "text", "s": "s", "strike": true}]}));
    }

    /// schemas/fixtures/richtext/sanitise: every `<case>.{html,bbcode,md}` sanitises to its
    /// `<case>.doc.json` with the rules in `media.json`. With `BATHYS_BLESS=1` the docs are
    /// written instead (review every diff by hand before keeping it).
    #[test]
    fn shared_sanitise_fixtures() {
        use bathys_proto::manifest::MediaSource;
        use std::path::Path;
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/fixtures/richtext/sanitise");
        let rules: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("media.json")).unwrap()).unwrap();
        let sources = |k: &str| -> Vec<MediaSource> {
            rules[k]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .map(|s| if s.starts_with('@') { MediaSource::Group(s.into()) } else { MediaSource::Host(s.into()) })
                .collect()
        };
        let media = Media { images: sources("images"), video: sources("video") };
        let groups = MediaGroups::builtin();
        let bless = std::env::var_os("BATHYS_BLESS").is_some_and(|v| v == "1");
        let mut inputs: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().is_some_and(|n| n != "README.md"))
            .filter_map(|p| {
                let format = match p.extension()?.to_str()? {
                    "html" => Format::Html,
                    "bbcode" => Format::BbCode,
                    "md" => Format::Markdown,
                    _ => return None,
                };
                Some((p, format))
            })
            .collect();
        inputs.sort_by(|a, b| a.0.cmp(&b.0));
        assert!(inputs.len() >= 15, "found {} inputs", inputs.len());
        let mut cases = std::collections::BTreeSet::new();
        for (path, format) in &inputs {
            let case = path.file_stem().unwrap().to_string_lossy().into_owned();
            assert!(cases.insert(case.clone()), "{case}: two inputs for one case");
            let input = std::fs::read_to_string(path).unwrap();
            let got = sanitize(&input, *format, &MediaRules { media: &media, groups: &groups });
            validate_doc_links(&got.doc).unwrap_or_else(|e| panic!("{case}: {e}"));
            let doc_path = dir.join(format!("{case}.doc.json"));
            if bless {
                std::fs::write(&doc_path, serde_json::to_string_pretty(&got.doc).unwrap() + "\n").unwrap();
                continue;
            }
            let text =
                std::fs::read_to_string(&doc_path).unwrap_or_else(|e| panic!("{case}: no {}: {e}", doc_path.display()));
            let want: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(got.doc, want, "{case}: the sanitiser's doc differs from {}", doc_path.display());
        }
        // Every doc has its input.
        for e in std::fs::read_dir(&dir).unwrap() {
            let name = e.unwrap().file_name().to_string_lossy().into_owned();
            if let Some(case) = name.strip_suffix(".doc.json") {
                assert!(cases.contains(case), "{name} has no input");
            }
        }
    }

    #[test]
    fn markdown_converter() {
        let s = run(
            "# Head\n\nSome *em* and ~~gone~~ and <b>raw</b> [l](https://a.example.com) [j](javascript:x)\n\n| a | b |\n|---|---|\n| 1 | 2 |\n",
            Format::Markdown,
        );
        let b = s.doc["blocks"].as_array().unwrap();
        assert_eq!(b[0], json!({"t": "h", "level": 1, "inl": [{"t": "text", "s": "Head"}]}));
        let p = b[1]["inl"].as_array().unwrap();
        assert!(p.contains(&json!({"t": "text", "s": "em", "i": true})));
        assert!(p.contains(&json!({"t": "text", "s": "gone", "strike": true})));
        assert!(s.doc.to_string().contains("<b>raw</b>"), "raw HTML is text: {}", s.doc);
        assert!(p.iter().any(|x| x["t"] == "a" && x["href"] == "https://a.example.com"));
        assert!(!s.doc.to_string().contains("javascript"), "{}", s.doc);
        assert_eq!(b[2]["t"], "table");
    }
}
