// SPDX-License-Identifier: MIT
//! Element trees (§6.8): [`check_elements`] turns a plugin's element tree into the tree hostd
//! delivers to shim-l3, or refuses it with the error card's [`UiError`].
//!
//! A node of another shape, a missing or repeated `key`, a function prop that is not a handler
//! id, a slot outside a component and a limit exceeded refuse the tree; anything else the rules
//! do not allow is dropped (an element with its subtree, an attribute, a prop, a handler, a
//! declaration). Element props are attributes, named as in HTML and SVG (`class`, `for`,
//! `stroke-width`); a component's props are its own, from the reviewed allowlist
//! `element-components.json`. hostd supplies what needs its state through [`Host`]: host media
//! for image URLs, and the sanitised `doc` of an element's `html`.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use serde_json::{json, Map, Value};

use super::css::{check_css, clips, id_refs, paints, Dropped, Values, MAX_SHEET_BYTES};
use super::{
    classify_image, is_data_image, HandlerId, ImgRef, UiError, UiErrorKind, MAX_REMOTE_IMAGE_URLS, MAX_RICHTEXT_HTML_BYTES,
    MAX_STRING_BYTES,
};
use crate::rpc::broker::check_open_url;
use crate::rules::{check_media_url, is_image_path};
use crate::strict::escape;

/// Maximum nodes in a tree (slots count, and a `use` the nodes it shows, nested `use`s included).
pub const MAX_ELEMENT_NODES: usize = 10_000;
/// Maximum nodes with `ref`.
pub const MAX_REFS: usize = 100;
/// Maximum trees of a plugin in one document, for [`count_document`].
pub const MAX_DOCUMENT_TREES: usize = 8;
/// Maximum depth (the root's children are depth 1).
pub const MAX_ELEMENT_DEPTH: usize = 56;
/// Maximum compact JSON size of an element tree.
pub const MAX_ELEMENT_TREE_BYTES: usize = 960 * 1024;
/// Maximum handler props in a tree.
pub const MAX_ELEMENT_HANDLERS: usize = 5_000;
/// Maximum nesting of a prop's JSON.
pub const MAX_PROP_NESTING: usize = 8;
/// Maximum length of a `key`.
pub const MAX_KEY_BYTES: usize = 64;
/// Maximum compact JSON size of an event's `value` (rule 6).
pub const MAX_EVENT_VALUE_BYTES: usize = 1024;

/// HTML elements dropped with their subtree (rule 4).
pub const BLOCKED_ELEMENTS: &[&str] = &[
    "script", "iframe", "frame", "frameset", "object", "embed", "link", "meta", "base", "template", "noscript", "portal", "math", "html",
    "head", "body", "title",
];
/// The other elements of the HTML standard; any other lowercase name draws as a `span`.
const HTML_ELEMENTS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "bdi",
    "bdo",
    "blockquote",
    "br",
    "button",
    "canvas",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "div",
    "dl",
    "dt",
    "em",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "i",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "main",
    "map",
    "mark",
    "menu",
    "meter",
    "nav",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "picture",
    "pre",
    "progress",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "search",
    "section",
    "select",
    "slot",
    "small",
    "source",
    "span",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "tr",
    "track",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
];
/// SVG elements (rule 5); others inside an `svg` are dropped with their subtree. No `marker`: markers
/// inside markers multiply what one path draws.
pub const SVG_ELEMENTS: &[&str] = &[
    "svg",
    "g",
    "defs",
    "symbol",
    "use",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "text",
    "tspan",
    "textPath",
    "linearGradient",
    "radialGradient",
    "stop",
    "pattern",
    "clipPath",
    "mask",
    "title",
    "desc",
];
/// Attributes of every HTML element (with `aria-*` and `data-*`).
pub const HTML_ATTRIBUTES: &[&str] =
    &["class", "title", "alt", "role", "hidden", "tabindex", "width", "height", "colspan", "rowspan", "draggable", "dir", "lang"];
/// Form controls.
pub const FORM_CONTROLS: &[&str] =
    &["button", "fieldset", "input", "meter", "optgroup", "option", "output", "progress", "select", "textarea"];
/// The attributes of form controls.
pub const FORM_ATTRIBUTES: &[&str] = &[
    "type",
    "value",
    "checked",
    "selected",
    "disabled",
    "readonly",
    "placeholder",
    "min",
    "max",
    "step",
    "maxlength",
    "multiple",
    "rows",
    "cols",
];
/// `video`'s own attributes, with `src` and `poster`.
pub const VIDEO_ATTRIBUTES: &[&str] = &["muted", "loop", "autoplay", "playsinline"];
/// Void elements, which take no `html`.
const VOID_ELEMENTS: &[&str] = &["area", "br", "col", "hr", "img", "input", "source", "track", "wbr"];
/// The steps a slider's range may hold (rule 9).
const MAX_SLIDER_STEPS: f64 = 100_000.0;

/// Is `n` within the range of a `number:<lo>..<hi>` kind?
fn within_range(kind: &str, n: &serde_json::Number) -> bool {
    let range = kind.strip_prefix("number:").and_then(|r| r.split_once(".."));
    let bound = |b: &str| b.parse::<f64>().ok();
    match (range.and_then(|(lo, _)| bound(lo)), range.and_then(|(_, hi)| bound(hi)), n.as_f64()) {
        (Some(lo), Some(hi), Some(x)) => (lo..=hi).contains(&x),
        _ => false,
    }
}

/// The elements an `html` (drawn as blocks of flow content, rule 2) may be on.
const FLOW_HOLDERS: &[&str] = &[
    "article",
    "aside",
    "blockquote",
    "caption",
    "dd",
    "details",
    "dialog",
    "div",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "header",
    "li",
    "main",
    "nav",
    "section",
    "td",
    "th",
];
/// The `aria-*` attributes of WAI-ARIA 1.2 that do not name ids; any other is dropped.
const ARIA_ATTRIBUTES: &[&str] = &[
    "aria-atomic",
    "aria-autocomplete",
    "aria-braillelabel",
    "aria-brailleroledescription",
    "aria-busy",
    "aria-checked",
    "aria-colcount",
    "aria-colindex",
    "aria-colindextext",
    "aria-colspan",
    "aria-current",
    "aria-description",
    "aria-disabled",
    "aria-expanded",
    "aria-haspopup",
    "aria-hidden",
    "aria-invalid",
    "aria-keyshortcuts",
    "aria-label",
    "aria-level",
    "aria-live",
    "aria-modal",
    "aria-multiline",
    "aria-multiselectable",
    "aria-orientation",
    "aria-placeholder",
    "aria-posinset",
    "aria-pressed",
    "aria-readonly",
    "aria-relevant",
    "aria-required",
    "aria-roledescription",
    "aria-rowcount",
    "aria-rowindex",
    "aria-rowindextext",
    "aria-rowspan",
    "aria-selected",
    "aria-setsize",
    "aria-sort",
    "aria-valuemax",
    "aria-valuemin",
    "aria-valuenow",
    "aria-valuetext",
];
/// The `aria-*` attributes that name ids.
const ARIA_ID_REFS: &[&str] = &[
    "aria-activedescendant",
    "aria-controls",
    "aria-describedby",
    "aria-details",
    "aria-errormessage",
    "aria-flowto",
    "aria-labelledby",
    "aria-owns",
];
/// SVG's presentation and geometry attributes, with `viewBox` and `preserveAspectRatio`.
pub const SVG_ATTRIBUTES: &[&str] = &[
    "alignment-baseline",
    "baseline-shift",
    "clip-path",
    "clip-rule",
    "color",
    "color-interpolation",
    "color-interpolation-filters",
    "cursor",
    "direction",
    "display",
    "dominant-baseline",
    "fill",
    "fill-opacity",
    "fill-rule",
    "filter",
    "flood-color",
    "flood-opacity",
    "font-family",
    "font-size",
    "font-size-adjust",
    "font-stretch",
    "font-style",
    "font-variant",
    "font-weight",
    "image-rendering",
    "letter-spacing",
    "lighting-color",
    "mask",
    "mask-type",
    "opacity",
    "overflow",
    "paint-order",
    "pointer-events",
    "shape-rendering",
    "stop-color",
    "stop-opacity",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "text-anchor",
    "text-decoration",
    "text-overflow",
    "text-rendering",
    "transform",
    "transform-origin",
    "unicode-bidi",
    "vector-effect",
    "visibility",
    "white-space",
    "word-spacing",
    "writing-mode",
    "x",
    "y",
    "width",
    "height",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "x1",
    "y1",
    "x2",
    "y2",
    "fx",
    "fy",
    "fr",
    "d",
    "points",
    "dx",
    "dy",
    "rotate",
    "textLength",
    "lengthAdjust",
    "startOffset",
    "method",
    "spacing",
    "side",
    "offset",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "patternUnits",
    "patternContentUnits",
    "patternTransform",
    "clipPathUnits",
    "maskUnits",
    "maskContentUnits",
    "refX",
    "refY",
    "viewBox",
    "preserveAspectRatio",
];
/// Element events (`on` and one of these, rule 6).
pub const EVENTS: &[&str] = &[
    "Click",
    "DoubleClick",
    "ContextMenu",
    "Change",
    "Input",
    "Submit",
    "Focus",
    "Blur",
    "KeyDown",
    "KeyUp",
    "PointerDown",
    "PointerUp",
    "PointerMove",
    "PointerEnter",
    "PointerLeave",
    "MouseDown",
    "MouseUp",
    "MouseMove",
    "MouseEnter",
    "MouseLeave",
    "Wheel",
    "Scroll",
    "Load",
    "Error",
    "Play",
    "Pause",
    "Ended",
    "TimeUpdate",
    "LoadedData",
    "LoadedMetadata",
    "CanPlay",
    "AnimationEnd",
    "TransitionEnd",
    "Toggle",
];
/// The element events that are user activations (§5.3).
pub const ACTIVATION_EVENTS: &[&str] = &["Click", "ContextMenu", "Submit"];
/// A component's press props: user activations.
pub const PRESS_PROPS: &[&str] = &["onClick", "onActivate", "onOKButton", "onSecondaryButton", "onOptionsButton", "onSelected"];

/// `element-components.json`: per component, its props and their kinds.
pub static COMPONENTS: LazyLock<Map<String, Value>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../element-components.json")).expect("element-components.json is an object"));

/// What hostd supplies to the element-tree and CSS checks.
pub trait Host {
    /// The reference hostd delivers for an image URL that passed `image.src`'s rules (§6.2):
    /// `data-sha256:<hex>` for a `data:` URL, the `asset:` path, or (an `img` `src` or `video`
    /// `poster`) the `https://` URL; `None` drops it. CSS takes only the first two.
    fn media(&mut self, url: &str) -> Option<String>;
    /// The sanitised `doc` (§6.4) of an element's `html`, or why it is refused.
    fn doc(&mut self, html: &str) -> Result<Value, String>;
}

/// The checks' first pass, which only learns the tree's ids.
struct NoHost;

impl Host for NoHost {
    fn media(&mut self, _: &str) -> Option<String> {
        None
    }

    fn doc(&mut self, _: &str) -> Result<Value, String> {
        Ok(Value::Null)
    }
}

/// A checked element tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Elements {
    /// The tree hostd delivers.
    pub tree: Value,
    /// Its handler ids, each with whether its event is a user activation (rule 6).
    pub handlers: Vec<(HandlerId, bool)>,
    /// The size of its checked `style` elements, which count toward a plugin's CSS (§6.9 rule 4).
    pub css_bytes: usize,
    /// Their rules.
    pub css_rules: usize,
    /// What the check dropped, for hostd's log (rule 3).
    pub dropped: Dropped,
    /// What it shows (rule 3), for [`count_document`].
    pub shows: usize,
}

/// The prefix of a plugin's ids, keyframe and layer names: `bs`, the first 16 hex digits of the
/// SHA-256 of its id, and `-`.
pub fn id_prefix(plugin: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("bs{}-", &hex::encode(Sha256::digest(plugin.as_bytes()))[..16])
}

/// An `id` value, and an id a reference names: not empty, without `%`, spaces or controls (U+0000 to
/// U+0020, U+007F), which a URL's fragment would decode or strip so that it names another id.
pub(crate) fn is_id(s: &str) -> bool {
    !s.is_empty() && !s.contains(|c: char| c == '%' || c <= ' ' || c == '\u{7f}')
}

fn tree_err(at: &str, reason: impl Into<String>) -> UiError {
    UiError { pointer: at.to_owned(), kind: UiErrorKind::InvalidTree(reason.into()) }
}

/// Is a string of an image attribute, an SVG attribute or a style value within 4 KiB once its
/// `data:` image URLs within `image.src`'s rules (each 256 KiB at most) are left out (rule 3)?
fn within(s: &str) -> bool {
    let (mut rest, mut other) = (s, 0);
    while let Some(i) = rest.find("data:image/") {
        let url = &rest[i..];
        let n = url.find(|c: char| matches!(c, ')' | '"' | '\'') || c.is_ascii_whitespace()).unwrap_or(url.len());
        other += if is_data_image(&url[..n]) { i } else { i + n };
        rest = &url[n..];
    }
    other + rest.len() <= MAX_STRING_BYTES
}

/// A `ui.event` `value`: a boolean, number or string, or an element tree's event (rule 6), which may be an
/// object or an array of at most [`MAX_EVENT_VALUE_BYTES`].
pub fn check_event_value(v: &Value) -> Result<(), &'static str> {
    match v {
        Value::Object(_) | Value::Array(_) if crate::strict::js_json_len(v) > MAX_EVENT_VALUE_BYTES => {
            Err("an event `value` that is an object or array is at most 1 KiB")
        }
        _ => Ok(()),
    }
}

/// The event of a handler prop (`onClick` → `Click`).
fn event(prop: &str) -> Option<&str> {
    prop.strip_prefix("on").filter(|e| e.starts_with(|c: char| c.is_ascii_uppercase()))
}

/// Check `plugin`'s element tree (§6.8) and return it as hostd delivers it.
pub fn check_elements(plugin: &str, tree: &Value, host: &mut dyn Host) -> Result<Elements, UiError> {
    let bytes = crate::strict::js_json_len(tree);
    if bytes > MAX_ELEMENT_TREE_BYTES {
        return Err(UiError { pointer: String::new(), kind: UiErrorKind::TreeTooLarge { bytes, max: MAX_ELEMENT_TREE_BYTES } });
    }
    let children = match tree.as_object() {
        Some(o) if o.len() == 2 && o.get("type") == Some(&Value::from("elements")) => o.get("children").and_then(Value::as_array),
        _ => None,
    }
    .ok_or_else(|| tree_err("", "the root must be {\"type\": \"elements\", \"children\": [...]}"))?;
    // `href` and `url(#id)` name ids of elements the check keeps, which a first pass learns (it
    // leaves the CSS to the second).
    let mut none = NoHost;
    let mut first = Walk::new(plugin, &mut none, None);
    first.children(children, "", 0, Cx::default())?;
    let ids = first.ids;
    let mut w = Walk::new(plugin, host, Some(&ids));
    let mut children = w.children(children, "", 0, Cx::default())?;
    let (shows, cut) = count(&children.iter().collect::<Vec<_>>(), MAX_ELEMENT_NODES)?;
    let mut i = 0;
    for v in &mut children {
        strip(v, &mut i, &cut, &mut w.dropped);
    }
    let tree = json!({"type": "elements", "children": children});
    Ok(Elements { tree, handlers: w.handlers, css_bytes: w.css.0, css_rules: w.css.1, dropped: w.dropped, shows })
}

/// Count a plugin's checked trees that share one document (Steam's main window, the Quick
/// Access menu's) as one tree (rule 3): they share its ids, so a reference in one names the
/// largest element with its id in any of them. Together they may show what each shows alone, and
/// [`MAX_ELEMENT_NODES`] more: what this catches is a reference that multiplies across them, not
/// their sizes. A cycle through several trees is refused, as each delivered tree keeps its
/// references, and so are more than [`MAX_DOCUMENT_TREES`] trees. hostd runs it whenever one of
/// them changes. Returns what they show.
pub fn count_document(trees: &[&Elements]) -> Result<usize, UiError> {
    if trees.len() > MAX_DOCUMENT_TREES {
        return Err(tree_err("", format!("more than {MAX_DOCUMENT_TREES} of the plugin's trees in one document")));
    }
    let nodes: Vec<&Value> = trees.iter().flat_map(|e| kids(&e.tree)).collect();
    let own = trees.iter().fold(0, |n: usize, e| n.saturating_add(e.shows));
    let (total, cut) = count(&nodes, own.saturating_add(MAX_ELEMENT_NODES))?;
    if !cut.is_empty() {
        return Err(tree_err("", "the trees' references form a cycle that no one tree has"));
    }
    Ok(total)
}

/// Drop the references [`count`] cut (in cycles, which browsers ignore, and the fills and strokes
/// where [`El::holds`]) from the delivered tree, numbering its nodes in document order.
fn strip(v: &mut Value, i: &mut usize, cut: &HashMap<usize, Vec<Ref>>, dropped: &mut Dropped) {
    if let (Some(rs), Some(props)) = (cut.get(i), v.get_mut("props").and_then(Value::as_object_mut)) {
        for r in rs {
            match &r.decl {
                Some(d) => props.get_mut("style").and_then(Value::as_object_mut).and_then(|s| s.remove(d)),
                None => props.remove(&r.prop),
            };
        }
        let key = v["key"].as_str().unwrap_or_default();
        dropped.add("reference", || format!("{key}: {}", rs[0].decl.as_ref().map_or(rs[0].prop.clone(), |d| format!("style/{d}"))));
    }
    *i += 1;
    for k in v.get_mut("children").and_then(Value::as_array_mut).into_iter().flatten() {
        strip(k, i, cut, dropped);
    }
}

/// A node's children.
fn kids(v: &Value) -> impl DoubleEndedIterator<Item = &Value> {
    v.get("children").and_then(Value::as_array).into_iter().flatten()
}

/// How a reference reaches what paints with it (rule 3).
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// `href`: its element shows the target once.
    Href,
    /// `fill`, `stroke`: inherited, so every node its element shows may paint with it.
    Paint,
    /// `clip-path`, `mask*`: not inherited, so its element and the descendants that say `inherit`.
    Clip,
}

/// A reference to an id: the attribute, or the declaration of the inline style, that holds it.
#[derive(Clone)]
struct Ref {
    prop: String,
    decl: Option<String>,
    id: String,
    kind: Kind,
}

/// The references a node makes: its `href` (a `use` shows what it names, a `pattern` without
/// children paints those of the pattern it names), and each `url(#id)` of its `fill`, `stroke`,
/// `clip-path` and `mask*`, as attributes or in its inline style.
fn refs(v: &Value) -> Vec<Ref> {
    let Some(props) = v.get("props").and_then(Value::as_object) else { return Vec::new() };
    let element = v["tag"].as_str().is_some_and(|t| t.starts_with(|c: char| c.is_ascii_lowercase()));
    let mut out = Vec::new();
    for (prop, x) in props {
        let decls: Vec<(Option<&String>, &Value)> = match x.as_object() {
            Some(style) if prop == "style" => style.iter().map(|(d, x)| (Some(d), x)).collect(),
            _ if element => vec![(None, x)],
            _ => Vec::new(),
        };
        for (decl, x) in decls {
            let kind = match decl.unwrap_or(prop).as_str() {
                "href" if decl.is_none() => Kind::Href,
                n if paints(n) => Kind::Paint,
                n if clips(n) => Kind::Clip,
                _ => continue,
            };
            let Some(s) = x.as_str() else { continue };
            let ids = match kind {
                Kind::Href => s.strip_prefix('#').map(str::to_owned).into_iter().collect(),
                _ => id_refs(s),
            };
            out.extend(ids.into_iter().map(|id| Ref { prop: prop.clone(), decl: decl.cloned(), id, kind }));
        }
    }
    out
}

/// A node of the count.
struct El {
    kids: Vec<usize>,
    refs: Vec<Ref>,
    /// What the node itself counts when a reference shows it again: a text one node per 64 bytes,
    /// rounded up (drawn once, it counts one).
    w: usize,
    /// It says `inherit` (or `var()`) to a clip or mask.
    inh: bool,
    pattern: bool,
    /// A `pattern` or `mask`.
    paints: bool,
    /// One is under it: their contents inherit its `fill` and `stroke` and are painted wherever
    /// they are used, which its own count does not see, so it names nothing there (what it names
    /// may be a `pattern` in another of the plugin's trees).
    holds: bool,
}

/// Count what the tree shows (rule 3): a node shows itself, its subtree and what its references
/// show. A reference shows its target once per node that paints with it: an `href` once; a
/// `fill` or `stroke` once per node its element shows if it names a `pattern`, else once; a clip or
/// mask once for its element and each descendant that inherits it (through a `use` too). A
/// reference names the largest element with its id. Returns the total, and the references to drop
/// (in cycles, and fills and strokes where [`El::holds`]) by node in document order.
fn count(nodes: &[&Value], max: usize) -> Result<(usize, HashMap<usize, Vec<Ref>>), UiError> {
    let over = || tree_err("", format!("more than {max} nodes (a reference counts what it shows once per node that paints with it)"));
    // The graph: the nodes in document order, then one vertex per id with an edge to each element
    // with it; a node has an edge to each child and to the id of each reference.
    fn index(v: &Value, els: &mut Vec<El>, ids: &mut HashMap<String, Vec<usize>>) -> usize {
        let says = |n: &str, x: &Value| {
            (clips(n) || n == "all") && x.as_str().is_some_and(|s| ["inherit", "var("].iter().any(|k| s.to_ascii_lowercase().contains(k)))
        };
        let props = v.get("props").and_then(Value::as_object).into_iter().flatten();
        let inh = props.clone().any(|(n, x)| says(n, x))
            || props.filter(|(n, _)| *n == "style").filter_map(|(_, s)| s.as_object()).flatten().any(|(n, x)| says(n, x));
        let tag = v["tag"].as_str();
        let w = v["text"].as_str().map_or(1, |t| t.len().div_ceil(64).max(1));
        let i = els.len();
        let (pattern, paints) = (tag == Some("pattern"), matches!(tag, Some("pattern" | "mask")));
        els.push(El { kids: Vec::new(), refs: refs(v), w, inh, pattern, paints, holds: false });
        if let Some(id) = v.pointer("/props/id").and_then(Value::as_str) {
            ids.entry(id.to_owned()).or_default().push(i);
        }
        let kids: Vec<usize> = kids(v).map(|k| index(k, els, ids)).collect();
        els[i].holds = kids.iter().any(|k| els[*k].paints || els[*k].holds);
        els[i].kids = kids;
        i
    }
    let (mut els, mut ids) = (Vec::new(), HashMap::new());
    let roots: Vec<usize> = nodes.iter().map(|v| index(v, &mut els, &mut ids)).collect();
    // Each node counts at least itself.
    if els.len() > max {
        return Err(over());
    }
    let names: Vec<&String> = ids.keys().collect();
    let vertex: HashMap<&String, usize> = names.iter().enumerate().map(|(j, id)| (*id, els.len() + j)).collect();
    let pattern: Vec<bool> = names.iter().map(|id| ids[*id].iter().any(|e| els[*e].pattern)).collect();
    let target = |r: &Ref| vertex.get(&r.id).copied();
    let edges = |v: usize| -> Vec<usize> {
        match els.get(v) {
            Some(e) => e.kids.iter().copied().chain(e.refs.iter().filter_map(target)).collect(),
            None => ids[names[v - els.len()]].clone(),
        }
    };
    // Tarjan's strongly connected components: a reference within one is in a cycle.
    let n = els.len() + names.len();
    let (mut index, mut low, mut on, mut comp) = (vec![usize::MAX; n], vec![0; n], vec![false; n], vec![0; n]);
    let (mut next, mut stack) = (0, Vec::new());
    for s in 0..n {
        if index[s] != usize::MAX {
            continue;
        }
        let mut call = vec![(s, edges(s), 0)];
        (index[s], low[s], on[s]) = (next, next, true);
        next += 1;
        stack.push(s);
        while let Some((v, out, i)) = call.last_mut() {
            let v = *v;
            if let Some(&w) = out.get(*i) {
                *i += 1;
                if index[w] == usize::MAX {
                    (index[w], low[w], on[w]) = (next, next, true);
                    next += 1;
                    stack.push(w);
                    call.push((w, edges(w), 0));
                } else if on[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            call.pop();
            if let Some((u, ..)) = call.last() {
                low[*u] = low[*u].min(low[v]);
            }
            if low[v] == index[v] {
                while let Some(w) = stack.pop() {
                    (on[w], comp[w]) = (false, v);
                    if w == v {
                        break;
                    }
                }
            }
        }
    }
    let live = |v: usize, r: &Ref| target(r).filter(|t| comp[*t] != comp[v] && !(r.kind == Kind::Paint && els[v].holds));
    // Per vertex: what it shows; the nodes that paint with what it inherits; and what inherits its
    // clip or mask (of an id, from a `use` of it). Past the limit no more; children and targets
    // first.
    let cap = max.saturating_add(1);
    let add = |a: usize, b: usize| a.saturating_add(b).min(cap);
    let mut shows = vec![None; n];
    for s in 0..n {
        let mut todo = vec![(s, false)];
        while let Some((v, done)) = todo.pop() {
            if shows[v].is_some() {
                continue;
            }
            if !done {
                todo.push((v, true));
                todo.extend(
                    match els.get(v) {
                        Some(e) => e.kids.iter().copied().chain(e.refs.iter().filter_map(|r| live(v, r))).collect(),
                        None => edges(v),
                    }
                    .into_iter()
                    .map(|w| (w, false)),
                );
                continue;
            }
            let got = |w: usize| shows[w].unwrap_or((0, 0, 0, 0));
            shows[v] = Some(match els.get(v) {
                None => edges(v).into_iter().fold((0, 0, 0, 0), |(d, t, p, i), e| {
                    let (ed, et, ep, ei) = got(e);
                    (d.max(ed), t.max(et), p.max(ep), if els[e].inh { i.max(ei) } else { i })
                }),
                Some(e) => {
                    // Drawn once here (`d`); shown again by a reference (`t`).
                    let (mut d, mut t, mut p, mut i) = (1, e.w, e.w, 1);
                    for k in &e.kids {
                        let (kd, kt, kp, ki) = got(*k);
                        (d, t, p, i) = (add(d, kd), add(t, kt), add(p, kp), if els[*k].inh { add(i, ki) } else { i });
                    }
                    for x in e.refs.iter().filter(|r| r.kind == Kind::Href).filter_map(|r| live(v, r)) {
                        let (_, xt, xp, xi) = got(x);
                        (d, t, p, i) = (add(d, xt), add(t, xt), add(p, xp), add(i, xi));
                    }
                    for r in &e.refs {
                        let Some(x) = live(v, r) else { continue };
                        let times = match r.kind {
                            Kind::Paint if pattern[x - els.len()] => p,
                            Kind::Clip => i,
                            _ => 1,
                        };
                        if r.kind != Kind::Href {
                            let c = times.saturating_mul(got(x).1);
                            (d, t) = (add(d, c), add(t, c));
                        }
                    }
                    (d, t, p, i)
                }
            });
        }
    }
    let total = roots.iter().fold(0, |n: usize, r| n.saturating_add(shows[*r].map_or(0, |s| s.0)));
    if total > max {
        return Err(over());
    }
    let mut cut: HashMap<usize, Vec<Ref>> = HashMap::new();
    for (v, e) in els.iter().enumerate() {
        for r in e.refs.iter().filter(|r| target(r).is_some() && live(v, r).is_none()) {
            cut.entry(v).or_default().push(r.clone());
        }
    }
    Ok((total, cut))
}

/// Where a node is.
#[derive(Clone, Copy, Default)]
struct Cx {
    svg: bool,
    /// A child of a `video`.
    video: bool,
    /// A child of a `style`.
    style: bool,
    /// In a `clipPath`, `mask` or `pattern`, which clip and mask nothing (rule 5).
    clip: bool,
    comp: Comp,
}

/// The component a node is a child of.
#[derive(Clone, Copy, Default)]
enum Comp {
    #[default]
    None,
    /// One not in `element-components.json`: its slots are dropped.
    Unknown,
    Known(&'static Map<String, Value>),
}

/// What an attribute's value is.
#[derive(Clone, Copy, PartialEq)]
enum A {
    Keep,
    Id,
    /// `for`.
    IdRef,
    /// The `aria-*` attributes that name ids.
    IdRefs,
    /// `img` `src`, `video` `poster`: `image.src`'s rules.
    Image,
    /// `video` `src`, a `source` `src` in a `video`: §6.4's video rules.
    Video,
    /// `a` `href`: a URL `ui.openUrl` takes.
    Link,
    /// SVG `href`: `#id` of the tree.
    Href,
}

fn attribute(tag: &str, svg: bool, in_video: bool, name: &str) -> Option<A> {
    let aria = ARIA_ATTRIBUTES.contains(&name);
    let data = name.strip_prefix("data-").is_some_and(|r| {
        !r.is_empty()
            && !r.starts_with("bs-")
            && !r.starts_with("bathysphere")
            && r.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
    });
    Some(match name {
        "id" => A::Id,
        _ if ARIA_ID_REFS.contains(&name) => A::IdRefs,
        _ if aria => A::Keep,
        "href" if svg => A::Href,
        _ if svg => (name == "class" || name == "role" || SVG_ATTRIBUTES.contains(&name)).then_some(A::Keep)?,
        "for" if tag == "label" => A::IdRef,
        "open" if tag == "details" => A::Keep,
        "src" if tag == "img" => A::Image,
        "poster" if tag == "video" => A::Image,
        "src" if tag == "video" || (tag == "source" && in_video) => A::Video,
        _ if tag == "video" && VIDEO_ATTRIBUTES.contains(&name) => A::Keep,
        "href" if tag == "a" => A::Link,
        _ if data || HTML_ATTRIBUTES.contains(&name) || (FORM_ATTRIBUTES.contains(&name) && FORM_CONTROLS.contains(&tag)) => A::Keep,
        _ => return None,
    })
}

/// Does a slot's path, its segments after the first, name a `node` in `kind` (an array's kinds
/// are alternatives)?
fn slot_ok(kind: &Value, path: &[&str]) -> bool {
    match (kind, path) {
        (k, []) => k == "node",
        (Value::Object(f), [seg, rest @ ..]) => f.get(*seg).is_some_and(|k| slot_ok(k, rest)),
        (Value::Array(ks), [seg, rest @ ..]) => {
            seg.parse::<u16>().is_ok_and(|n| n.to_string() == *seg) && ks.iter().any(|k| slot_ok(k, rest))
        }
        _ => false,
    }
}

struct Walk<'a> {
    plugin: &'a str,
    prefix: String,
    host: &'a mut dyn Host,
    /// The ids `href` and `url(#id)` may name; `None` in the first pass.
    names: Option<&'a HashSet<String>>,
    /// The ids of the elements kept.
    ids: HashSet<String>,
    keys: HashSet<String>,
    refs: usize,
    remote: HashSet<String>,
    handlers: Vec<(HandlerId, bool)>,
    css: (usize, usize),
    dropped: Dropped,
}

impl<'a> Walk<'a> {
    fn new(plugin: &'a str, host: &'a mut dyn Host, names: Option<&'a HashSet<String>>) -> Self {
        Walk {
            plugin,
            prefix: id_prefix(plugin),
            host,
            names,
            ids: HashSet::new(),
            keys: HashSet::new(),
            refs: 0,
            remote: HashSet::new(),
            handlers: Vec::new(),
            css: (0, 0),
            dropped: Dropped::default(),
        }
    }

    fn values(&mut self) -> Values<'_> {
        Values { prefix: &self.prefix, host: &mut *self.host, ids: self.names }
    }

    fn drop(&mut self, kind: &'static str, at: &str) {
        self.dropped.add(kind, || at.to_owned());
    }

    fn string(&self, at: &str, s: &str, max: usize) -> Result<(), UiError> {
        if s.len() > max {
            return Err(UiError { pointer: at.to_owned(), kind: UiErrorKind::StringTooLong { bytes: s.len(), max } });
        }
        Ok(())
    }

    /// A prop's JSON: its strings within 4 KiB (`data` URLs left out when `data`, see [`within`]),
    /// nested at most [`MAX_PROP_NESTING`] levels.
    fn json(&self, at: &str, v: &Value, depth: usize, data: bool) -> Result<(), UiError> {
        if (v.is_array() || v.is_object()) && depth >= MAX_PROP_NESTING {
            return Err(tree_err(at, format!("a prop is nested more than {MAX_PROP_NESTING} levels")));
        }
        match v {
            Value::String(s) if data && within(s) => Ok(()),
            Value::String(s) => self.string(at, s, MAX_STRING_BYTES),
            Value::Array(a) => a.iter().enumerate().try_for_each(|(i, x)| self.json(&format!("{at}/{i}"), x, depth + 1, data)),
            Value::Object(o) => o.iter().try_for_each(|(k, x)| {
                let at = format!("{at}/{}", escape(k));
                self.string(&at, k, MAX_STRING_BYTES)?;
                self.json(&at, x, depth + 1, data)
            }),
            _ => Ok(()),
        }
    }

    fn children(&mut self, c: &[Value], at: &str, depth: usize, cx: Cx) -> Result<Vec<Value>, UiError> {
        let mut out = Vec::new();
        for (i, v) in c.iter().enumerate() {
            out.extend(self.node(v, &format!("{at}/children/{i}"), depth + 1, cx)?);
        }
        Ok(out)
    }

    /// A handler prop: an error unless it holds a handler id; kept if `keep`.
    fn handler(&mut self, at: &str, v: &Value, keep: bool, activation: bool) -> Result<Option<Value>, UiError> {
        let Value::String(s) = v else { return Ok(None) };
        let h = s.parse::<HandlerId>().map_err(|_| UiError { pointer: at.to_owned(), kind: UiErrorKind::InvalidHandler(s.clone()) })?;
        if !keep {
            return Ok(None);
        }
        self.handlers.push((h, activation));
        if self.handlers.len() > MAX_ELEMENT_HANDLERS {
            return Err(tree_err(at, format!("more than {MAX_ELEMENT_HANDLERS} handler props")));
        }
        Ok(Some(v.clone()))
    }

    fn node(&mut self, v: &Value, at: &str, depth: usize, cx: Cx) -> Result<Option<Value>, UiError> {
        let Some(o) = v.as_object() else { return Err(tree_err(at, "a node must be an object")) };
        if depth > MAX_ELEMENT_DEPTH {
            return Err(tree_err(at, format!("deeper than {MAX_ELEMENT_DEPTH} levels")));
        }
        let key = match o.get("key") {
            Some(Value::String(k)) if (1..=MAX_KEY_BYTES).contains(&k.len()) => k,
            _ => return Err(tree_err(&format!("{at}/key"), format!("a node needs a `key` of 1 to {MAX_KEY_BYTES} bytes"))),
        };
        if !self.keys.insert(key.clone()) {
            return Err(UiError { pointer: format!("{at}/key"), kind: UiErrorKind::DuplicateKey(key.clone()) });
        }
        let fields: &[&str] = if o.contains_key("text") {
            &["key", "text"]
        } else if o.contains_key("slot") {
            &["key", "slot", "children"]
        } else {
            &["key", "tag", "props", "children", "ref", "html"]
        };
        if let Some(f) = o.keys().find(|f| !fields.contains(&f.as_str())) {
            return Err(tree_err(&format!("{at}/{}", escape(f)), format!("a node of this shape has no `{f}`")));
        }
        let string = |f: &str| match o.get(f) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(tree_err(&format!("{at}/{f}"), format!("`{f}` must be a string"))),
        };
        let children = match o.get("children") {
            None => &[][..],
            Some(Value::Array(c)) => c,
            Some(_) => return Err(tree_err(&format!("{at}/children"), "`children` must be an array")),
        };
        if let Some(t) = string("text")? {
            self.string(&format!("{at}/text"), t, if cx.style { MAX_SHEET_BYTES } else { MAX_STRING_BYTES })?;
            return Ok(Some(json!({"key": key, "text": t})));
        }
        if let Some(path) = string("slot")? {
            self.string(&format!("{at}/slot"), path, MAX_STRING_BYTES)?;
            let (first, rest) = path.split_once('/').map_or((path.as_str(), vec![]), |(f, r)| (f, r.split('/').collect()));
            match cx.comp {
                Comp::None => return Err(tree_err(at, "a slot must be a child of a component")),
                Comp::Known(spec) if spec.get(first).is_some_and(|k| slot_ok(k, &rest)) => {}
                _ => {
                    self.drop("element", at);
                    return Ok(None);
                }
            };
            let kids = self.children(children, at, depth, Cx::default())?;
            return Ok(Some(json!({"key": key, "slot": path, "children": kids})));
        }
        let Some(tag) = string("tag")? else { return Err(tree_err(&format!("{at}/tag"), "an element needs a `tag`")) };
        self.string(&format!("{at}/tag"), tag, MAX_STRING_BYTES)?;
        let refd = match o.get("ref") {
            None => false,
            Some(Value::Bool(true)) => true,
            Some(_) => return Err(tree_err(&format!("{at}/ref"), "`ref` must be `true`")),
        };
        let empty = Map::new();
        let props = match o.get("props") {
            None => &empty,
            Some(Value::Object(p)) => p,
            Some(_) => return Err(tree_err(&format!("{at}/props"), "`props` must be an object")),
        };
        let html = string("html")?;
        if let Some(h) = html {
            self.string(&format!("{at}/html"), h, MAX_RICHTEXT_HTML_BYTES)?;
        }
        if refd {
            self.refs += 1;
            if self.refs > MAX_REFS {
                return Err(tree_err(&format!("{at}/ref"), format!("more than {MAX_REFS} nodes with `ref`")));
            }
        }
        let (tag, props, kids_cx, element) = if cx.style {
            (None, Map::new(), Cx::default(), false)
        } else if tag.starts_with(|c: char| c.is_ascii_uppercase()) && !cx.svg {
            match COMPONENTS.get(tag.as_str()) {
                Some(Value::Object(spec)) => {
                    (Some(tag.as_str()), self.component(at, spec, props)?, Cx { comp: Comp::Known(spec), ..Cx::default() }, false)
                }
                _ => {
                    if !props.is_empty() {
                        self.drop("prop", &format!("{at}/props"));
                    }
                    (Some("div"), Map::new(), Cx { comp: Comp::Unknown, ..Cx::default() }, false)
                }
            }
        } else {
            let t = if cx.svg || tag == "svg" {
                SVG_ELEMENTS.iter().copied().find(|t| *t == tag.as_str())
            } else if BLOCKED_ELEMENTS.contains(&tag.as_str()) {
                None
            } else {
                Some(HTML_ELEMENTS.iter().copied().find(|t| *t == tag.as_str()).unwrap_or("span"))
            };
            let kind = props.get("type").and_then(Value::as_str).map(str::to_ascii_lowercase);
            let t = t.filter(|t| !(*t == "input" && matches!(kind.as_deref(), Some("file" | "image"))));
            let svg = cx.svg || t == Some("svg");
            let clip = cx.clip || matches!(t, Some("clipPath" | "mask" | "pattern"));
            let props = match t {
                Some("style") if !props.is_empty() => {
                    self.drop("attribute", &format!("{at}/props"));
                    Map::new()
                }
                Some(t) => self.attributes(at, t, svg, Cx { clip, ..cx }, props, kind.as_deref() == Some("password"))?,
                None => Map::new(),
            };
            (t, props, Cx { svg, video: t == Some("video"), style: t == Some("style"), clip, comp: Comp::None }, !svg)
        };
        let Some(tag) = tag else {
            self.drop("element", at);
            return Ok(None);
        };
        // A void element has no children, and a `textarea` only texts (shim-l3 joins them; React throws otherwise).
        let void = element && VOID_ELEMENTS.contains(&tag);
        let mut kids = if void { Vec::new() } else { self.children(children, at, depth, kids_cx)? };
        let walked = kids.len();
        if tag == "textarea" {
            kids.retain(|k| k.get("text").is_some());
        }
        if (void && !children.is_empty()) || kids.len() < walked {
            self.drop("element", &format!("{at}/children"));
        }
        // The second pass checks the CSS.
        if tag == "style" && self.names.is_some() {
            let css: String = kids.iter().filter_map(|k| k["text"].as_str()).collect();
            self.string(at, &css, MAX_SHEET_BYTES)?;
            let sheet = check_css(self.plugin, &css, &mut *self.host)
                .ok_or_else(|| tree_err(at, "the stylesheet goes over a plugin's CSS limits"))?;
            self.css = (self.css.0 + sheet.text.len(), self.css.1 + sheet.rules);
            for (k, w) in sheet.dropped.0 {
                self.dropped.add(k, || format!("{at}: {w}"));
            }
            kids = kids.first().map(|k| json!({"key": k["key"], "text": sheet.text})).into_iter().collect();
        }
        let mut out = Map::new();
        out.insert("key".into(), key.clone().into());
        out.insert("tag".into(), tag.into());
        if !props.is_empty() {
            out.insert("props".into(), Value::Object(props));
        }
        // An element's `html` is the host's rich text, in place of children.
        match html {
            Some(h) if element && FLOW_HOLDERS.contains(&tag) && kids.is_empty() => {
                let doc = self.host.doc(h).map_err(|reason| UiError {
                    pointer: format!("{at}/html"),
                    kind: UiErrorKind::InvalidProp { prop: "html".into(), reason },
                })?;
                out.insert("doc".into(), doc);
            }
            Some(_) => self.drop("prop", &format!("{at}/html")),
            None => {}
        }
        if !kids.is_empty() {
            out.insert("children".into(), Value::Array(kids));
        }
        if refd {
            out.insert("ref".into(), true.into());
        }
        Ok(Some(Value::Object(out)))
    }

    fn attributes(
        &mut self,
        at: &str,
        tag: &str,
        svg: bool,
        cx: Cx,
        props: &Map<String, Value>,
        password: bool,
    ) -> Result<Map<String, Value>, UiError> {
        let mut out = Map::new();
        for (name, v) in props {
            let at = format!("{at}/props/{}", escape(name));
            self.string(&at, name, MAX_STRING_BYTES)?;
            let kind = attribute(tag, svg, cx.video, name).filter(|_| !(cx.clip && clips(name)));
            self.json(&at, v, 0, kind == Some(A::Image) || (svg && kind.is_some()) || name == "style")?;
            let kept = if let Some(e) = event(name) {
                let kept = self.handler(&at, v, EVENTS.contains(&e), ACTIVATION_EVENTS.contains(&e))?;
                if kept.is_none() {
                    self.drop("handler", &at);
                }
                kept
            } else if name == "style" {
                v.as_object().map(|s| self.style(&at, s, cx.clip))
            } else {
                match kind {
                    Some(k) if !(password && name == "value") => self.attribute(&at, k, svg, name, v)?,
                    _ => None,
                }
            };
            match kept {
                Some(v) => {
                    out.insert(name.clone(), v);
                }
                None if event(name).is_none() && !(password && name == "value") => self.drop("attribute", &at),
                None => {}
            }
        }
        Ok(out)
    }

    fn attribute(&mut self, at: &str, kind: A, svg: bool, name: &str, v: &Value) -> Result<Option<Value>, UiError> {
        let s = match v {
            Value::String(s) => s.as_str(),
            Value::Number(_) | Value::Bool(_) if kind == A::Keep => return Ok(Some(v.clone())),
            _ => return Ok(None),
        };
        // Rule 5: every SVG attribute value passes rule 7's value check.
        let checked = if svg {
            match self.values().inline(name, s) {
                Some(c) => c,
                None => return Ok(None),
            }
        } else {
            s.to_owned()
        };
        let p = self.prefix.clone();
        Ok(match kind {
            A::Keep => Some(checked),
            A::Id if is_id(s) => {
                self.ids.insert(s.to_owned());
                Some(format!("{p}{s}"))
            }
            A::IdRef if is_id(s) => Some(format!("{p}{s}")),
            A::Id | A::IdRef => None,
            A::IdRefs => {
                let ids: Vec<&str> = s.split_ascii_whitespace().collect();
                (!ids.is_empty() && ids.iter().all(|i| is_id(i)))
                    .then(|| ids.iter().map(|i| format!("{p}{i}")).collect::<Vec<_>>().join(" "))
            }
            A::Href => s.strip_prefix('#').filter(|i| is_id(i) && self.names.is_none_or(|n| n.contains(*i))).map(|i| format!("#{p}{i}")),
            A::Image => self.image(at, s)?,
            A::Video => check_media_url(s).is_ok().then(|| s.to_owned()),
            A::Link => check_open_url(s).is_ok().then(|| s.to_owned()),
        }
        .map(Value::String))
    }

    /// An image URL (`image.src`'s rules) as hostd delivers it.
    fn image(&mut self, at: &str, s: &str) -> Result<Option<String>, UiError> {
        let ok = match classify_image(s) {
            Some(ImgRef::Asset(p)) => is_image_path(p),
            Some(ImgRef::Data) => is_data_image(s),
            Some(ImgRef::Remote) => check_media_url(s).is_ok(),
            _ => false,
        };
        if !ok {
            return Ok(None);
        }
        let Some(r) = self.host.media(s) else { return Ok(None) };
        match classify_image(&r) {
            Some(ImgRef::DataRef) => {}
            Some(ImgRef::Asset(p)) if is_image_path(p) => {}
            Some(ImgRef::Remote) if check_media_url(&r).is_ok() => {
                if self.remote.insert(r.clone()) && self.remote.len() > MAX_REMOTE_IMAGE_URLS {
                    return Err(UiError { pointer: at.to_owned(), kind: UiErrorKind::TooManyRemoteImages });
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(r))
    }

    /// An inline `style` (rule 7): CSS property names (custom properties too) to strings; in a
    /// `clipPath`, `mask` or `pattern` (`clip`), no clip, mask or `all`.
    fn style(&mut self, at: &str, s: &Map<String, Value>, clip: bool) -> Value {
        let mut out = Map::new();
        for (k, v) in s {
            let custom = k.len() > 2 && k.starts_with("--") && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            let plain = k.trim_start_matches('-').starts_with(|c: char| c.is_ascii_lowercase())
                && !k.starts_with("--")
                && k.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            let nests = clip && (clips(k) || k == "all");
            match v.as_str().filter(|_| (custom || plain) && !nests).and_then(|v| self.values().inline(k, v)) {
                Some(v) => {
                    out.insert(k.clone(), Value::String(v));
                }
                None => self.drop("declaration", &format!("{at}/{}", escape(k))),
            }
        }
        Value::Object(out)
    }

    /// A component's props, as `element-components.json` lists them (rule 9).
    fn component(&mut self, at: &str, spec: &Map<String, Value>, props: &Map<String, Value>) -> Result<Map<String, Value>, UiError> {
        let mut out = Map::new();
        for (name, v) in props {
            let at = format!("{at}/props/{}", escape(name));
            self.string(&at, name, MAX_STRING_BYTES)?;
            self.json(&at, v, 0, name == "style")?;
            match spec.get(name).map(|kind| self.prop(&at, kind, v, PRESS_PROPS.contains(&name.as_str()))).transpose()?.flatten() {
                Some(v) => {
                    out.insert(name.clone(), v);
                }
                None => self.drop("prop", &at),
            }
        }
        // A slider's range holds at most 100,000 steps or D-pad moves, as Steam reads its props (a range needs
        // `min` below `max`; the step is 1 when none is given, 0 is continuous): a step or granularity past
        // that is dropped, then a range still past it.
        let n = |o: &Map<String, Value>, k: &str| o.get(k).and_then(Value::as_f64);
        let range = match (n(&out, "min"), n(&out, "max")) {
            (Some(lo), Some(hi)) if lo < hi => hi - lo,
            _ => 0.0,
        };
        let over = |g: f64| g > 0.0 && range / g > MAX_SLIDER_STEPS;
        for k in ["step", "minimumDpadGranularity"] {
            if n(&out, k).is_some_and(over) {
                out.remove(k);
                self.drop("prop", &format!("{at}/props/{k}"));
            }
        }
        if over(n(&out, "step").unwrap_or(1.0)) {
            for k in ["min", "max"] {
                out.remove(k);
                self.drop("prop", &format!("{at}/props/{k}"));
            }
        }
        // A password field is delivered without its value (rule 4).
        if out.get("bIsPassword") == Some(&Value::Bool(true)) {
            out.remove("value");
            out.remove("defaultValue");
        }
        Ok(out)
    }

    /// A component prop of `kind` (`element-components.json`): what to deliver, or `None` to drop it.
    fn prop(&mut self, at: &str, kind: &Value, v: &Value, press: bool) -> Result<Option<Value>, UiError> {
        Ok(match (kind, v) {
            (Value::String(k), _) => match (k.as_str(), v) {
                ("string" | "class", Value::String(_))
                | ("number", Value::Number(_))
                | ("boolean", Value::Bool(_))
                | ("node", Value::String(_) | Value::Number(_))
                | ("json", _) => Some(v.clone()),
                ("handler", _) => self.handler(at, v, true, press)?,
                ("style", Value::Object(s)) => Some(self.style(at, s, false)),
                // `number:<lo>..<hi>`: a number in that range (one Steam would loop or allocate over is dropped).
                (k, Value::Number(n)) if k.starts_with("number:") => within_range(k, n).then(|| v.clone()),
                // `=word`: that string.
                (k, Value::String(x)) if k.strip_prefix('=') == Some(x.as_str()) => Some(v.clone()),
                _ => None,
            },
            // The items of an array take the first of its kinds that fits; one that fits none drops the array.
            (Value::Array(kinds), Value::Array(items)) => {
                let mut out = Vec::new();
                for (i, x) in items.iter().enumerate() {
                    let at = format!("{at}/{i}");
                    let mut kept = None;
                    for k in kinds {
                        kept = self.prop(&at, k, x, false)?;
                        if kept.is_some() {
                            break;
                        }
                    }
                    let Some(x) = kept else { return Ok(None) };
                    out.push(x);
                }
                Some(Value::Array(out))
            }
            (Value::Object(fields), Value::Object(o)) => {
                let mut out = Map::new();
                for (f, x) in o {
                    let at = format!("{at}/{}", escape(f));
                    match fields.get(f).map(|k| self.prop(&at, k, x, false)).transpose()?.flatten() {
                        Some(x) => {
                            out.insert(f.clone(), x);
                        }
                        None => self.drop("prop", &at),
                    }
                }
                Some(Value::Object(out))
            }
            _ => None,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
