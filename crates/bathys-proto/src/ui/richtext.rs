// SPDX-License-Identifier: MIT
//! Rich text (§6.4): the sanitiser's fixed element and attribute rules as data, and a validator
//! for its output, the delivered `doc` (`schemas/richtext-doc.schema.json`,
//! `bathysphere.richtext-doc/1`).
//!
//! hostd sanitises (`format` bbcode or markdown converted to HTML by fixed converters, a
//! linear-time HTML5 parser, entities decoded to a fixed point before any URL check, then mapped
//! onto the node set below). Renderers receive only the `doc` and never see HTML. Every renderer
//! and the sanitiser are tested against `schemas/fixtures/richtext/`.

use serde_json::{Map, Value};

/// Schema id of a delivered `doc`.
pub const DOC_SCHEMA: &str = "bathysphere.richtext-doc/1";
/// `doc.v`.
pub const DOC_VERSION: u64 = 1;
/// One `doc` as compact JSON.
pub const MAX_DOC_BYTES: usize = 512 * 1024;
/// Parsed nodes per richText.
pub const MAX_DOC_NODES: usize = 2000;
/// Images per richText.
pub const MAX_DOC_IMAGES: usize = 50;
/// Clips (videos) per richText.
pub const MAX_DOC_CLIPS: usize = 10;
/// Nesting per richText (deeper content is flattened by the sanitiser).
pub const MAX_DOC_NESTING: usize = 16;

/// HTML elements the sanitiser keeps (mapped onto the node set).
pub const KEPT_ELEMENTS: &[&str] = &[
    "p",
    "br",
    "hr",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "b",
    "strong",
    "i",
    "em",
    "u",
    "s",
    "sup",
    "sub",
    "ul",
    "ol",
    "li",
    "blockquote",
    "pre",
    "code",
    "table",
    "thead",
    "tbody",
    "tr",
    "td",
    "th",
    "a",
    "img",
    "video",
    "source",
    "picture",
    "span",
    "div",
];

/// HTML elements removed together with their content.
pub const REMOVED_WITH_CONTENT: &[&str] = &[
    "script", "style", "iframe", "object", "embed", "form", "svg", "math", "template", "noscript", "head", "title", "meta", "base", "link",
    "input", "button", "textarea", "select",
];

/// Heading levels: `h1`–`h2` → 1, `h3`–`h4` → 2, `h5`–`h6` → 3.
pub const HEADING_LEVELS: &[(&str, u8)] = &[("h1", 1), ("h2", 1), ("h3", 2), ("h4", 2), ("h5", 3), ("h6", 3)];

/// How the sanitiser treats an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementRule {
    /// Kept and mapped onto the node set.
    Keep,
    /// Removed with its content.
    Remove,
    /// Unwrapped: removed, its children kept.
    Unwrap,
}

/// The rule for an element (ASCII case-insensitive tag name).
pub fn element_rule(tag: &str) -> ElementRule {
    let t = tag.to_ascii_lowercase();
    if KEPT_ELEMENTS.contains(&t.as_str()) {
        ElementRule::Keep
    } else if REMOVED_WITH_CONTENT.contains(&t.as_str()) {
        ElementRule::Remove
    } else {
        ElementRule::Unwrap
    }
}

/// What a kept attribute's value must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttrRule {
    /// `https://` only, else the link is dropped and its text kept.
    HttpsLink,
    /// An image source on the plugin's `media.images` hosts, else the element becomes alt text.
    ImageSource,
    /// A video source on the plugin's `media.video` hosts, else the element is dropped.
    VideoSource,
    /// Text.
    Text,
    /// `^[0-9]{1,4}%?$`.
    Dimension,
    /// A MIME type of at most 128 bytes.
    MimeType,
    /// `style`, reduced to `text-align: left|right|center|justify`.
    TextAlign,
}

/// Attributes the sanitiser keeps: `(attribute, elements it is kept on (empty = any kept element), rule)`.
/// Everything else is dropped, including `class`, `id`, `on*`, `data-*` and `srcset`.
pub const KEPT_ATTRIBUTES: &[(&str, &[&str], AttrRule)] = &[
    ("href", &["a"], AttrRule::HttpsLink),
    ("src", &["img"], AttrRule::ImageSource),
    ("src", &["video", "source"], AttrRule::VideoSource),
    ("poster", &["video"], AttrRule::ImageSource),
    ("alt", &[], AttrRule::Text),
    ("title", &[], AttrRule::Text),
    ("width", &[], AttrRule::Dimension),
    ("height", &[], AttrRule::Dimension),
    ("type", &["source"], AttrRule::MimeType),
    ("style", &[], AttrRule::TextAlign),
];

/// The rule for `attr` on `element`, if the attribute is kept there.
pub fn attribute_rule(element: &str, attr: &str) -> Option<AttrRule> {
    let (e, a) = (element.to_ascii_lowercase(), attr.to_ascii_lowercase());
    KEPT_ATTRIBUTES.iter().find(|(name, on, _)| *name == a && (on.is_empty() || on.contains(&e.as_str()))).map(|(_, _, r)| *r)
}

/// BBCode tags the converter maps (others stay as text).
pub const BBCODE_TAGS: &[&str] = &[
    "b", "i", "u", "s", "strike", "h1", "h2", "h3", "p", "hr", "list", "olist", "*", "quote", "code", "noparse", "url", "url=", "img",
    "table", "tr", "th", "td",
];

/// The Markdown dialect: CommonMark 0.31 plus GFM tables and strikethrough; raw HTML is shown as
/// text.
pub const MARKDOWN_DIALECT: &str = "CommonMark 0.31 + GFM tables and strikethrough; raw HTML shown as text";

/// Is `s` a width/height attribute string (`^[0-9]{1,4}%?$`)?
pub fn is_dimension(s: &str) -> bool {
    let d = s.strip_suffix('%').unwrap_or(s);
    (1..=4).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit())
}

/// The value a `style` attribute is reduced to: `left`, `right`, `center` or `justify` from a
/// `text-align` declaration (the last one wins), else nothing.
pub fn reduce_style(style: &str) -> Option<&'static str> {
    let mut out = None;
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        if k.trim().eq_ignore_ascii_case("text-align") {
            out = ["left", "right", "center", "justify"].into_iter().find(|a| v.trim().eq_ignore_ascii_case(a));
        }
    }
    out
}

/// What is wrong with a `doc`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid richText doc at `{pointer}`: {reason}")]
pub struct DocError {
    /// JSON pointer inside the doc.
    pub pointer: String,
    /// Why.
    pub reason: String,
}

/// Counts of a valid `doc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DocStats {
    /// Block and inline nodes.
    pub nodes: usize,
    /// Images (block and inline).
    pub images: usize,
    /// Clips.
    pub clips: usize,
    /// Deepest nesting (a top-level block is 1).
    pub depth: usize,
    /// Compact JSON size.
    pub bytes: usize,
}

/// What a valid `doc` points to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DocRefs {
    /// The `href` of every link, in document order (what `link.open` is checked against, §8.2).
    pub links: Vec<String>,
    /// Every remote image URL (block and inline `img` `src`, clip `poster`) with its JSON pointer
    /// inside the doc, in document order. They count toward a tree's distinct remote image URLs
    /// (§6.3).
    pub images: Vec<(String, String)>,
}

struct V {
    stats: DocStats,
    refs: DocRefs,
}

fn derr<T>(pointer: &str, reason: impl Into<String>) -> Result<T, DocError> {
    Err(DocError { pointer: pointer.to_owned(), reason: reason.into() })
}

fn obj<'a>(v: &'a Value, p: &str) -> Result<&'a Map<String, Value>, DocError> {
    v.as_object().map_or_else(|| derr(p, "must be an object"), Ok)
}

fn only(o: &Map<String, Value>, p: &str, allowed: &[&str]) -> Result<(), DocError> {
    for k in o.keys() {
        if !allowed.contains(&k.as_str()) {
            return derr(&format!("{p}/{}", crate::strict::escape(k)), format!("unknown field `{k}`"));
        }
    }
    Ok(())
}

fn string<'a>(o: &'a Map<String, Value>, p: &str, k: &str) -> Result<&'a str, DocError> {
    match o.get(k) {
        Some(Value::String(s)) => Ok(s),
        Some(_) => derr(&format!("{p}/{k}"), "must be a string"),
        None => derr(p, format!("missing `{k}`")),
    }
}

fn array<'a>(o: &'a Map<String, Value>, p: &str, k: &str) -> Result<&'a [Value], DocError> {
    match o.get(k) {
        Some(Value::Array(a)) => Ok(a),
        Some(_) => derr(&format!("{p}/{k}"), "must be an array"),
        None => derr(p, format!("missing `{k}`")),
    }
}

fn https(o: &Map<String, Value>, p: &str, k: &str) -> Result<String, DocError> {
    let s = string(o, p, k)?;
    crate::rules::check_media_url(s).or_else(|e| derr(&format!("{p}/{k}"), e))?;
    Ok(s.to_owned())
}

fn opt_align(o: &Map<String, Value>, p: &str) -> Result<(), DocError> {
    match o.get("align") {
        None => Ok(()),
        Some(Value::String(s)) if ["left", "right", "center", "justify"].contains(&s.as_str()) => Ok(()),
        Some(_) => derr(&format!("{p}/align"), "must be left, right, center or justify"),
    }
}

impl V {
    fn node(&mut self, p: &str, depth: usize) -> Result<(), DocError> {
        self.stats.nodes += 1;
        if self.stats.nodes > MAX_DOC_NODES {
            return derr(p, format!("more than {MAX_DOC_NODES} nodes"));
        }
        if depth > MAX_DOC_NESTING {
            return derr(p, format!("nested deeper than {MAX_DOC_NESTING}"));
        }
        self.stats.depth = self.stats.depth.max(depth);
        Ok(())
    }

    fn image(&mut self, p: &str) -> Result<(), DocError> {
        self.stats.images += 1;
        if self.stats.images > MAX_DOC_IMAGES {
            return derr(p, format!("more than {MAX_DOC_IMAGES} images"));
        }
        Ok(())
    }

    fn blocks(&mut self, v: &[Value], p: &str, depth: usize) -> Result<(), DocError> {
        for (i, b) in v.iter().enumerate() {
            self.block(b, &format!("{p}/{i}"), depth)?;
        }
        Ok(())
    }

    fn block(&mut self, v: &Value, p: &str, depth: usize) -> Result<(), DocError> {
        let o = obj(v, p)?;
        self.node(p, depth)?;
        match string(o, p, "t")? {
            "p" => {
                only(o, p, &["t", "align", "inl"])?;
                opt_align(o, p)?;
                self.inlines(array(o, p, "inl")?, &format!("{p}/inl"), depth + 1, false)
            }
            "h" => {
                only(o, p, &["t", "level", "align", "inl"])?;
                if !matches!(o.get("level").and_then(Value::as_u64), Some(1..=3)) || !o["level"].is_u64() {
                    return derr(&format!("{p}/level"), "must be 1, 2 or 3");
                }
                opt_align(o, p)?;
                self.inlines(array(o, p, "inl")?, &format!("{p}/inl"), depth + 1, false)
            }
            "ul" | "ol" => {
                only(o, p, &["t", "items"])?;
                for (i, item) in array(o, p, "items")?.iter().enumerate() {
                    let ip = format!("{p}/items/{i}");
                    let Some(blocks) = item.as_array() else { return derr(&ip, "a list item must be an array of blocks") };
                    self.blocks(blocks, &ip, depth + 1)?;
                }
                Ok(())
            }
            "quote" => {
                only(o, p, &["t", "blocks"])?;
                self.blocks(array(o, p, "blocks")?, &format!("{p}/blocks"), depth + 1)
            }
            "pre" => {
                only(o, p, &["t", "text"])?;
                string(o, p, "text").map(|_| ())
            }
            "hr" => only(o, p, &["t"]),
            "table" => {
                only(o, p, &["t", "rows"])?;
                for (r, row) in array(o, p, "rows")?.iter().enumerate() {
                    let rp = format!("{p}/rows/{r}");
                    let ro = obj(row, &rp)?;
                    only(ro, &rp, &["cells"])?;
                    for (c, cell) in array(ro, &rp, "cells")?.iter().enumerate() {
                        let cp = format!("{rp}/cells/{c}");
                        let co = obj(cell, &cp)?;
                        only(co, &cp, &["th", "inl"])?;
                        if !co.get("th").is_some_and(Value::is_boolean) {
                            return derr(&format!("{cp}/th"), "must be a boolean");
                        }
                        self.inlines(array(co, &cp, "inl")?, &format!("{cp}/inl"), depth + 1, false)?;
                    }
                }
                Ok(())
            }
            "img" => {
                only(o, p, &["t", "src", "alt", "w", "h", "align"])?;
                opt_align(o, p)?;
                self.image(p)?;
                let src = https(o, p, "src")?;
                self.refs.images.push((format!("{p}/src"), src));
                string(o, p, "alt")?;
                for k in ["w", "h"] {
                    if o.contains_key(k) && !is_dimension(string(o, p, k)?) {
                        return derr(&format!("{p}/{k}"), "must match ^[0-9]{1,4}%?$");
                    }
                }
                Ok(())
            }
            "clip" => {
                only(o, p, &["t", "sources", "poster", "align"])?;
                opt_align(o, p)?;
                self.stats.clips += 1;
                if self.stats.clips > MAX_DOC_CLIPS {
                    return derr(p, format!("more than {MAX_DOC_CLIPS} clips"));
                }
                let sources = array(o, p, "sources")?;
                if sources.is_empty() {
                    return derr(&format!("{p}/sources"), "needs at least one source");
                }
                for (i, s) in sources.iter().enumerate() {
                    let sp = format!("{p}/sources/{i}");
                    let so = obj(s, &sp)?;
                    only(so, &sp, &["url", "type"])?;
                    https(so, &sp, "url")?;
                    if so.contains_key("type") && string(so, &sp, "type")?.len() > 128 {
                        return derr(&format!("{sp}/type"), "at most 128 bytes");
                    }
                }
                if o.contains_key("poster") {
                    let poster = https(o, p, "poster")?;
                    self.refs.images.push((format!("{p}/poster"), poster));
                }
                Ok(())
            }
            other => derr(&format!("{p}/t"), format!("unknown block type `{other}`")),
        }
    }

    fn inlines(&mut self, v: &[Value], p: &str, depth: usize, in_link: bool) -> Result<(), DocError> {
        for (i, x) in v.iter().enumerate() {
            self.inline(x, &format!("{p}/{i}"), depth, in_link)?;
        }
        Ok(())
    }

    fn inline(&mut self, v: &Value, p: &str, depth: usize, in_link: bool) -> Result<(), DocError> {
        let o = obj(v, p)?;
        self.node(p, depth)?;
        match string(o, p, "t")? {
            "text" => {
                const FLAGS: [&str; 7] = ["b", "i", "u", "strike", "sup", "sub", "code"];
                only(o, p, &["t", "s", "b", "i", "u", "strike", "sup", "sub", "code"])?;
                string(o, p, "s")?;
                for f in FLAGS {
                    if o.get(f).is_some_and(|x| x != &Value::Bool(true)) {
                        return derr(&format!("{p}/{f}"), "flags are `true` when present");
                    }
                }
                Ok(())
            }
            "br" => only(o, p, &["t"]),
            "a" => {
                only(o, p, &["t", "href", "inl"])?;
                if in_link {
                    return derr(p, "links do not nest");
                }
                let href = https(o, p, "href")?;
                self.refs.links.push(href);
                self.inlines(array(o, p, "inl")?, &format!("{p}/inl"), depth + 1, true)
            }
            "img" => {
                only(o, p, &["t", "src", "alt"])?;
                self.image(p)?;
                let src = https(o, p, "src")?;
                self.refs.images.push((format!("{p}/src"), src));
                string(o, p, "alt").map(|_| ())
            }
            other => derr(&format!("{p}/t"), format!("unknown inline type `{other}`")),
        }
    }
}

/// Validate a delivered `doc` (`{v: 1, blocks: [Block]}`, §6.4) and return its counts.
pub fn validate_doc(doc: &Value) -> Result<DocStats, DocError> {
    validate_doc_links(doc).map(|(s, _)| s)
}

/// [`validate_doc`], also returning the `href` of every link in document order (what `link.open`
/// is checked against, §8.2).
pub fn validate_doc_links(doc: &Value) -> Result<(DocStats, Vec<String>), DocError> {
    validate_doc_refs(doc).map(|(s, r)| (s, r.links))
}

/// [`validate_doc`], also returning its links and remote images ([`DocRefs`]).
pub fn validate_doc_refs(doc: &Value) -> Result<(DocStats, DocRefs), DocError> {
    let bytes = serde_json::to_vec(doc).map(|b| b.len()).unwrap_or(usize::MAX);
    if bytes > MAX_DOC_BYTES {
        return derr("", format!("doc is {bytes} bytes; at most {MAX_DOC_BYTES}"));
    }
    let o = obj(doc, "")?;
    only(o, "", &["v", "blocks"])?;
    if o.get("v") != Some(&Value::from(DOC_VERSION)) {
        return derr("/v", "must be 1");
    }
    let mut v = V { stats: DocStats { bytes, ..DocStats::default() }, refs: DocRefs::default() };
    v.blocks(array(o, "", "blocks")?, "/blocks", 1)?;
    Ok((v.stats, v.refs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec_64() -> &'static str {
        let s = include_str!("../../../../docs/spec/SPEC.md");
        &s[s.find("### 6.4 Remote media and rich text").unwrap()..s.find("### 6.5").unwrap()]
    }

    fn spans_between<'a>(text: &'a str, start: &str, end: &str) -> Vec<&'a str> {
        let a = text.find(start).unwrap() + start.len();
        let b = a + text[a..].find(end).unwrap();
        text[a..b].split('`').skip(1).step_by(2).collect()
    }

    #[test]
    fn element_lists_match_spec() {
        let s = spec_64();
        let kept: Vec<&str> = spans_between(s, "- Elements kept: ", " (`h1`").iter().flat_map(|x| x.split_whitespace()).collect();
        assert_eq!(kept, KEPT_ELEMENTS);
        let removed: Vec<&str> =
            spans_between(s, "Removed with their content: ", ". Any other").iter().flat_map(|x| x.split_whitespace()).collect();
        assert_eq!(removed, REMOVED_WITH_CONTENT);
        let bb: Vec<String> = spans_between(s, "- BBCode tags mapped: ", "; other tags")
            .iter()
            .flat_map(|x| x.split_whitespace())
            .map(|t| t.trim_start_matches('[').trim_end_matches(']').replace("…", ""))
            .collect();
        assert_eq!(bb, BBCODE_TAGS);
        assert_eq!(element_rule("SCRIPT"), ElementRule::Remove);
        assert_eq!(element_rule("marquee"), ElementRule::Unwrap);
        assert_eq!(element_rule("Strong"), ElementRule::Keep);
        assert_eq!(attribute_rule("a", "href"), Some(AttrRule::HttpsLink));
        assert_eq!(attribute_rule("img", "href"), None);
        assert_eq!(attribute_rule("source", "src"), Some(AttrRule::VideoSource));
        assert_eq!(attribute_rule("p", "onclick"), None);
        assert_eq!(attribute_rule("p", "class"), None);
        assert_eq!(reduce_style("color: red; TEXT-ALIGN : Center"), Some("center"));
        assert_eq!(reduce_style("text-align: start"), None);
        assert!(is_dimension("100%") && is_dimension("9999") && !is_dimension("10px") && !is_dimension("%"));
    }

    #[test]
    fn docs() {
        let doc = json!({"v": 1, "blocks": [
            {"t": "h", "level": 1, "inl": [{"t": "text", "s": "Patch notes", "b": true}]},
            {"t": "p", "align": "center", "inl": [{"t": "text", "s": "See "}, {"t": "a", "href": "https://store.steampowered.com/news", "inl": [{"t": "text", "s": "news"}]}, {"t": "br"}]},
            {"t": "ul", "items": [[{"t": "p", "inl": [{"t": "text", "s": "one"}]}], []]},
            {"t": "quote", "blocks": [{"t": "pre", "text": "x"}]},
            {"t": "hr"},
            {"t": "table", "rows": [{"cells": [{"th": true, "inl": []}, {"th": false, "inl": [{"t": "img", "src": "https://clan.akamai.steamstatic.com/a.png", "alt": ""}]}]}]},
            {"t": "img", "src": "https://shared.akamai.steamstatic.com/b.jpg", "alt": "b", "w": "50%"},
            {"t": "clip", "sources": [{"url": "https://video.akamai.steamstatic.com/c.webm", "type": "video/webm"}], "poster": "https://cdn.steamstatic.com/p.jpg"}
        ]});
        let (stats, links) = validate_doc_links(&doc).unwrap();
        assert_eq!(stats.images, 2);
        assert_eq!(stats.clips, 1);
        assert_eq!(links, ["https://store.steampowered.com/news"]);
        for (bad, ptr) in [
            (json!({"v": 2, "blocks": []}), "/v"),
            (json!({"v": 1, "blocks": [], "x": 1}), "/x"),
            (json!({"v": 1, "blocks": [{"t": "div"}]}), "/blocks/0/t"),
            (json!({"v": 1, "blocks": [{"t": "h", "level": 4, "inl": []}]}), "/blocks/0/level"),
            (json!({"v": 1, "blocks": [{"t": "p", "inl": [{"t": "text", "s": "x", "b": false}]}]}), "/blocks/0/inl/0/b"),
            (
                json!({"v": 1, "blocks": [{"t": "p", "inl": [{"t": "a", "href": "javascript:alert(1)", "inl": []}]}]}),
                "/blocks/0/inl/0/href",
            ),
            (
                json!({"v": 1, "blocks": [{"t": "p", "inl": [{"t": "a", "href": "https://a.example", "inl": [{"t": "a", "href": "https://b.example", "inl": []}]}]}]}),
                "/blocks/0/inl/0/inl/0",
            ),
            (json!({"v": 1, "blocks": [{"t": "img", "src": "https://a.example/x.png", "alt": "", "w": "10px"}]}), "/blocks/0/w"),
            (json!({"v": 1, "blocks": [{"t": "p", "align": "start", "inl": []}]}), "/blocks/0/align"),
            (json!({"v": 1, "blocks": [{"t": "clip", "sources": []}]}), "/blocks/0/sources"),
        ] {
            assert_eq!(validate_doc(&bad).unwrap_err().pointer, ptr, "{bad}");
        }
        // Limits.
        let imgs: Vec<Value> = (0..51).map(|_| json!({"t": "img", "src": "https://a.example/x.png", "alt": ""})).collect();
        assert!(validate_doc(&json!({"v": 1, "blocks": imgs})).unwrap_err().reason.contains("images"));
        let mut deep = json!({"t": "hr"});
        for _ in 0..16 {
            deep = json!({"t": "quote", "blocks": [deep]});
        }
        assert!(validate_doc(&json!({"v": 1, "blocks": [deep]})).unwrap_err().reason.contains("nested"));
        let many: Vec<Value> = (0..2001).map(|_| json!({"t": "hr"})).collect();
        assert!(validate_doc(&json!({"v": 1, "blocks": many})).unwrap_err().reason.contains("nodes"));
    }
}
