// SPDX-License-Identifier: MIT
//! Typed UI tree for native renderers (bathys-overlay draws delivered trees, §6.5).

use serde_json::{json, Map, Value};

use super::{validate, HandlerId, NodeType, TreeForm, TreeStats, UiError, UiErrorKind};
use crate::manifest::SelectOption;

macro_rules! wire_enum {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident = $wire:literal),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vdoc])* $variant,)*
        }

        impl $name {
            const TABLE: &'static [(&'static str, $name)] = &[$(($wire, $name::$variant)),*];

            /// Wire name.
            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $wire,)* }
            }
        }
    };
}

wire_enum!(
    /// Cross-axis alignment of `row`/`column`.
    Align { /// `start`
        Start = "start", /// `center`
        Center = "center", /// `end`
        End = "end" }
);
wire_enum!(
    /// `text` variant.
    TextVariant { /// `body`
        Body = "body", /// `caption`
        Caption = "caption", /// `heading`
        Heading = "heading", /// `mono`
        Mono = "mono", /// `muted`
        Muted = "muted" }
);
wire_enum!(
    /// `tone` (default neutral).
    Tone { /// `neutral`
        Neutral = "neutral", /// `good`
        Good = "good", /// `warn`
        Warn = "warn", /// `bad`
        Bad = "bad" }
);
wire_enum!(
    /// `button` variant.
    ButtonVariant { /// `primary`
        Primary = "primary", /// `secondary`
        Secondary = "secondary", /// `danger`
        Danger = "danger" }
);
wire_enum!(
    /// `image.fit` (default contain).
    ImageFit { /// `contain`
        Contain = "contain", /// `cover`
        Cover = "cover" }
);
wire_enum!(
    /// `image.size`.
    ImageSize { /// `thumb`: 96 logical px tall
        Thumb = "thumb", /// `inline`: container width
        Inline = "inline", /// `hero`: full width
        Hero = "hero" }
);
wire_enum!(
    /// `dateStyle` (default medium).
    DateStyle { /// `short`
        Short = "short", /// `medium`
        Medium = "medium", /// `long`
        Long = "long" }
);
wire_enum!(
    /// `video.autoplay` (default muted).
    VideoAutoplay { /// `muted`
        Muted = "muted", /// `off`
        Off = "off" }
);
wire_enum!(
    /// `richText.format` (default html).
    RichTextFormat { /// `html`
        Html = "html", /// `bbcode`
        Bbcode = "bbcode", /// `markdown`
        Markdown = "markdown" }
);
wire_enum!(
    /// `skeleton.shape`.
    SkeletonShape { /// `lines`
        Lines = "lines", /// `hero`
        Hero = "hero", /// `strip`
        Strip = "strip", /// `bars`
        Bars = "bars" }
);

/// Image type of a data URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageMime {
    /// `image/png`
    Png,
    /// `image/jpeg`
    Jpeg,
    /// `image/webp`
    Webp,
}

impl ImageMime {
    /// MIME type string.
    pub const fn as_str(self) -> &'static str {
        match self {
            ImageMime::Png => "image/png",
            ImageMime::Jpeg => "image/jpeg",
            ImageMime::Webp => "image/webp",
        }
    }
}

/// A value that follows `image.src` rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSrc {
    /// `asset:<path>`: a file in the plugin package (path relative to the package root).
    Asset(String),
    /// `data:image/…;base64,…` (plugin trees).
    Data {
        /// Image type.
        mime: ImageMime,
        /// Base64 payload (validated: padded standard alphabet).
        base64: String,
    },
    /// `data-sha256:<hex>` (delivered trees): the SHA-256 of the data URL it replaced.
    DataRef(String),
    /// An `https://` URL (fetched by hostd unless the renderer may load it directly, §6.4).
    Remote(String),
}

impl ImageSrc {
    /// The `src` string.
    pub fn to_src(&self) -> String {
        match self {
            ImageSrc::Asset(p) => format!("asset:{p}"),
            ImageSrc::Data { mime, base64 } => format!("data:{};base64,{base64}", mime.as_str()),
            ImageSrc::DataRef(h) => format!("data-sha256:{h}"),
            ImageSrc::Remote(u) => u.clone(),
        }
    }

    fn parse(s: &str) -> Option<ImageSrc> {
        if let Some(p) = s.strip_prefix("asset:") {
            return Some(ImageSrc::Asset(p.to_owned()));
        }
        if let Some(h) = s.strip_prefix("data-sha256:") {
            return Some(ImageSrc::DataRef(h.to_owned()));
        }
        if s.starts_with("https://") {
            return Some(ImageSrc::Remote(s.to_owned()));
        }
        let rest = s.strip_prefix("data:image/")?;
        for (name, mime) in [("png", ImageMime::Png), ("jpeg", ImageMime::Jpeg), ("webp", ImageMime::Webp)] {
            if let Some(b64) = rest.strip_prefix(name).and_then(|r| r.strip_prefix(";base64,")) {
                return Some(ImageSrc::Data { mime, base64: b64.to_owned() });
            }
        }
        None
    }
}

/// A `slider` notch.
#[derive(Debug, Clone, PartialEq)]
pub struct Notch {
    /// Position.
    pub value: f64,
    /// Label.
    pub label: String,
}

/// A `tabs` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    /// Tab id (the `value` of the selected tab).
    pub id: String,
    /// Label.
    pub label: String,
}

/// `details`: Y opens a host-drawn dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    /// Title.
    pub title: String,
    /// Body.
    pub body: String,
    /// Extra lines.
    pub lines: Vec<String>,
}

/// One X/Y action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    /// Legend.
    pub label: String,
    /// Handler.
    pub handler: HandlerId,
}

/// `actions`: X runs `secondary`, Y runs `options`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Actions {
    /// X.
    pub secondary: Option<Action>,
    /// Y.
    pub options: Option<Action>,
}

/// A `video` source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoSource {
    /// `https://` URL.
    pub url: String,
    /// MIME type.
    pub mime: Option<String>,
}

/// A `mediaGallery` item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GalleryItem {
    /// An image.
    Image {
        /// Item key.
        key: String,
        /// Thumbnail.
        thumb: ImageSrc,
        /// Full image.
        full: ImageSrc,
        /// Title.
        title: Option<String>,
    },
    /// A video.
    Video {
        /// Item key.
        key: String,
        /// Thumbnail.
        thumb: ImageSrc,
        /// Poster.
        poster: ImageSrc,
        /// Sources.
        sources: Vec<VideoSource>,
        /// DASH manifest.
        dash: Option<String>,
        /// Title.
        title: Option<String>,
    },
}

/// What a `richText` node carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RichTextBody {
    /// Plugin tree: the markup.
    Source {
        /// `html`.
        html: String,
        /// `format` (`None`: html).
        format: Option<RichTextFormat>,
    },
    /// Delivered tree: the sanitised document (valid per [`super::richtext::validate_doc`]).
    Doc(Value),
}

/// `date`/`number` of `text`, `listItem` and `field` (plugin trees only; hostd formats them).
#[derive(Debug, Clone, PartialEq)]
pub enum Formatted {
    /// A date (Unix seconds) and its style.
    Date {
        /// Unix seconds.
        secs: i64,
        /// Style (`None`: medium).
        style: Option<DateStyle>,
    },
    /// A number.
    Number(f64),
}

/// A validated UI node. Containers carry `children`; leaves have none.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// Stable key for focus restoration across re-renders (`None` for `setting`, whose `key` is
    /// the setting key).
    pub key: Option<String>,
    /// Type and props.
    pub kind: NodeKind,
    /// Children (empty for leaves).
    pub children: Vec<Node>,
}

/// Node type with typed props (§6.1). Optional props the tree leaves out are `None`, or the
/// default for flags.
#[allow(missing_docs)]
#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    /// Root container.
    Panel { title: Option<String> },
    /// Titled group, optionally collapsible.
    Section { title: Option<String>, subtitle: Option<String>, collapsible: bool, default_open: Option<bool>, on_toggle: Option<HandlerId> },
    /// Horizontal stack.
    Row { gap: Option<u8>, align: Option<Align>, wrap: Option<bool> },
    /// Vertical stack.
    Column { gap: Option<u8>, align: Option<Align> },
    /// Text (with `date`/`number` in plugin trees).
    Text {
        text: Option<String>,
        variant: Option<TextVariant>,
        wrap: Option<bool>,
        tone: Option<Tone>,
        focus_stop: bool,
        formatted: Option<Formatted>,
        icon: Option<String>,
    },
    /// Image.
    Image {
        src: ImageSrc,
        alt: String,
        width: Option<f64>,
        height: Option<f64>,
        src_full: Option<ImageSrc>,
        fit: Option<ImageFit>,
        aspect: Option<String>,
        size: Option<ImageSize>,
        lazy: Option<bool>,
        zoomable: bool,
    },
    /// Horizontal rule.
    Divider,
    /// Flexible space.
    Spacer,
    /// Progress bar (`value` `None` = busy).
    Progress { value: Option<f64>, label: Option<String>, tone: Option<Tone> },
    /// Badge.
    Badge { text: String, tone: Option<Tone>, icon: Option<String> },
    /// Button.
    Button {
        label: String,
        icon: Option<String>,
        variant: Option<ButtonVariant>,
        disabled: bool,
        on_click: HandlerId,
        details: Option<Details>,
        action_label: Option<String>,
        actions: Option<Actions>,
    },
    /// Switch.
    Toggle {
        label: String,
        description: Option<String>,
        value: bool,
        disabled: bool,
        on_change: HandlerId,
        details: Option<Details>,
        action_label: Option<String>,
        actions: Option<Actions>,
    },
    /// Slider.
    Slider {
        label: String,
        min: f64,
        max: f64,
        step: f64,
        value: f64,
        value_label: Option<String>,
        notches: Vec<Notch>,
        on_change: HandlerId,
        details: Option<Details>,
        actions: Option<Actions>,
    },
    /// Drop-down.
    Select {
        label: String,
        options: Vec<SelectOption>,
        value: String,
        on_change: HandlerId,
        details: Option<Details>,
        action_label: Option<String>,
        actions: Option<Actions>,
    },
    /// Text input.
    TextField {
        label: String,
        value: String,
        placeholder: Option<String>,
        on_change: Option<HandlerId>,
        on_submit: Option<HandlerId>,
        secret: bool,
    },
    /// List of `ListItem`s.
    List,
    /// List row.
    ListItem {
        label: String,
        description: Option<String>,
        icon: Option<String>,
        trailing: Option<String>,
        on_click: Option<HandlerId>,
        tone: Option<Tone>,
        details: Option<Details>,
        action_label: Option<String>,
        actions: Option<Actions>,
        formatted: Option<Formatted>,
    },
    /// Tab strip; children are the content of the current tab.
    Tabs { tabs: Vec<Tab>, value: String, on_change: HandlerId },
    /// Monospace text with an optional host Copy button.
    Code { text: String, copy: bool },
    /// Callout.
    Callout { title: Option<String>, text: String, tone: Option<Tone>, focus_stop: bool },
    /// A "Run this yourself" button (empty `steps` = all).
    Instructions { id: String, steps: Vec<u32> },
    /// A host-drawn setting control.
    Setting { key: String },
    /// Video.
    Video {
        title: Option<String>,
        poster: ImageSrc,
        sources: Vec<VideoSource>,
        dash: Option<String>,
        autoplay: Option<VideoAutoplay>,
        looped: Option<bool>,
    },
    /// Rich text.
    RichText { body: RichTextBody, chunk: Option<u32>, clamp: Option<u32> },
    /// Host-owned gallery.
    MediaGallery { items: Vec<GalleryItem>, dwell_ms: Option<u32>, start_index: Option<u32>, on_index_change: Option<HandlerId> },
    /// Card (container).
    Card {
        tone: Option<Tone>,
        on_click: Option<HandlerId>,
        action_label: Option<String>,
        actions: Option<Actions>,
        details: Option<Details>,
        clamp_lines: Option<u32>,
    },
    /// Chips.
    Chips { value: String, options: Vec<SelectOption>, on_change: HandlerId },
    /// Placeholder animation.
    Skeleton { shape: SkeletonShape, count: Option<u32> },
    /// Pills.
    Tags { items: Vec<String> },
    /// Label/value row.
    Field { label: String, value: Option<String>, formatted: Option<Formatted> },
}

impl NodeKind {
    /// The node type.
    pub fn node_type(&self) -> NodeType {
        match self {
            NodeKind::Panel { .. } => NodeType::Panel,
            NodeKind::Section { .. } => NodeType::Section,
            NodeKind::Row { .. } => NodeType::Row,
            NodeKind::Column { .. } => NodeType::Column,
            NodeKind::Text { .. } => NodeType::Text,
            NodeKind::Image { .. } => NodeType::Image,
            NodeKind::Divider => NodeType::Divider,
            NodeKind::Spacer => NodeType::Spacer,
            NodeKind::Progress { .. } => NodeType::Progress,
            NodeKind::Badge { .. } => NodeType::Badge,
            NodeKind::Button { .. } => NodeType::Button,
            NodeKind::Toggle { .. } => NodeType::Toggle,
            NodeKind::Slider { .. } => NodeType::Slider,
            NodeKind::Select { .. } => NodeType::Select,
            NodeKind::TextField { .. } => NodeType::TextField,
            NodeKind::List => NodeType::List,
            NodeKind::ListItem { .. } => NodeType::ListItem,
            NodeKind::Tabs { .. } => NodeType::Tabs,
            NodeKind::Code { .. } => NodeType::Code,
            NodeKind::Callout { .. } => NodeType::Callout,
            NodeKind::Instructions { .. } => NodeType::Instructions,
            NodeKind::Setting { .. } => NodeType::Setting,
            NodeKind::Video { .. } => NodeType::Video,
            NodeKind::RichText { .. } => NodeType::RichText,
            NodeKind::MediaGallery { .. } => NodeType::MediaGallery,
            NodeKind::Card { .. } => NodeType::Card,
            NodeKind::Chips { .. } => NodeType::Chips,
            NodeKind::Skeleton { .. } => NodeType::Skeleton,
            NodeKind::Tags { .. } => NodeType::Tags,
            NodeKind::Field { .. } => NodeType::Field,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Conversion from validated JSON
// ---------------------------------------------------------------------------------------------

/// Reads props of one validated node object.
struct Props<'a> {
    obj: &'a Map<String, Value>,
    pointer: &'a str,
}

impl<'a> Props<'a> {
    fn bad(&self, prop: &str) -> UiError {
        // Unreachable after validation; reported instead of panicking.
        UiError {
            pointer: format!("{}/{prop}", self.pointer),
            kind: UiErrorKind::InvalidProp { prop: prop.to_owned(), reason: "unexpected value".into() },
        }
    }

    fn opt_str(&self, k: &str) -> Option<String> {
        self.obj.get(k).and_then(Value::as_str).map(str::to_owned)
    }

    fn str(&self, k: &str) -> Result<String, UiError> {
        self.opt_str(k).ok_or_else(|| self.bad(k))
    }

    fn opt_bool(&self, k: &str) -> Option<bool> {
        self.obj.get(k).and_then(Value::as_bool)
    }

    fn flag(&self, k: &str) -> bool {
        self.opt_bool(k).unwrap_or(false)
    }

    fn opt_f64(&self, k: &str) -> Option<f64> {
        self.obj.get(k).and_then(Value::as_f64)
    }

    fn opt_u32(&self, k: &str) -> Option<u32> {
        self.opt_f64(k).map(|n| n as u32)
    }

    fn f64(&self, k: &str) -> Result<f64, UiError> {
        self.opt_f64(k).ok_or_else(|| self.bad(k))
    }

    fn opt_handler(&self, k: &str) -> Result<Option<HandlerId>, UiError> {
        match self.obj.get(k) {
            None => Ok(None),
            Some(v) => v.as_str().and_then(|s| s.parse().ok()).map(Some).ok_or_else(|| self.bad(k)),
        }
    }

    fn handler(&self, k: &str) -> Result<HandlerId, UiError> {
        self.opt_handler(k)?.ok_or_else(|| self.bad(k))
    }

    fn opt_enum<T: Copy>(&self, k: &str, table: &[(&str, T)]) -> Result<Option<T>, UiError> {
        match self.obj.get(k) {
            None => Ok(None),
            Some(v) => v
                .as_str()
                .and_then(|s| table.iter().find(|(n, _)| *n == s).map(|(_, t)| *t))
                .map(Some)
                .ok_or_else(|| self.bad(k)),
        }
    }

    fn image(&self, k: &str) -> Result<ImageSrc, UiError> {
        self.opt_image(k)?.ok_or_else(|| self.bad(k))
    }

    fn opt_image(&self, k: &str) -> Result<Option<ImageSrc>, UiError> {
        match self.obj.get(k) {
            None => Ok(None),
            Some(v) => v.as_str().and_then(ImageSrc::parse).map(Some).ok_or_else(|| self.bad(k)),
        }
    }

    fn pairs(&self, k: &str, a: &str, b: &str) -> Result<Vec<(&'a Value, String)>, UiError> {
        let Some(items) = self.obj.get(k).and_then(Value::as_array) else {
            return Ok(Vec::new());
        };
        items
            .iter()
            .map(|it| {
                let first = it.get(a).ok_or_else(|| self.bad(k))?;
                let second = it.get(b).and_then(Value::as_str).ok_or_else(|| self.bad(k))?;
                Ok((first, second.to_owned()))
            })
            .collect()
    }

    fn options(&self, k: &str) -> Result<Vec<SelectOption>, UiError> {
        self.pairs(k, "value", "label")?
            .into_iter()
            .map(|(v, label)| v.as_str().map(|value| SelectOption { value: value.to_owned(), label }).ok_or_else(|| self.bad(k)))
            .collect()
    }

    fn details(&self) -> Result<Option<Details>, UiError> {
        let Some(d) = self.obj.get("details") else { return Ok(None) };
        let s = |k: &str| d.get(k).and_then(Value::as_str).map(str::to_owned);
        Ok(Some(Details {
            title: s("title").ok_or_else(|| self.bad("details"))?,
            body: s("body").ok_or_else(|| self.bad("details"))?,
            lines: d
                .get("lines")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default(),
        }))
    }

    fn actions(&self) -> Result<Option<Actions>, UiError> {
        let Some(a) = self.obj.get("actions") else { return Ok(None) };
        let one = |k: &str| -> Result<Option<Action>, UiError> {
            match a.get(k) {
                None => Ok(None),
                Some(x) => Ok(Some(Action {
                    label: x.get("label").and_then(Value::as_str).ok_or_else(|| self.bad("actions"))?.to_owned(),
                    handler: x.get("handler").and_then(Value::as_str).and_then(|s| s.parse().ok()).ok_or_else(|| self.bad("actions"))?,
                })),
            }
        };
        Ok(Some(Actions { secondary: one("secondary")?, options: one("options")? }))
    }

    fn formatted(&self) -> Result<Option<Formatted>, UiError> {
        if let Some(d) = self.obj.get("date") {
            let secs = d.as_f64().ok_or_else(|| self.bad("date"))? as i64;
            return Ok(Some(Formatted::Date { secs, style: self.opt_enum("dateStyle", DateStyle::TABLE)? }));
        }
        Ok(self.opt_f64("number").map(Formatted::Number))
    }

    fn sources(&self, v: Option<&Value>) -> Vec<VideoSource> {
        v.and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|s| VideoSource {
                url: s.get("url").and_then(Value::as_str).unwrap_or_default().to_owned(),
                mime: s.get("type").and_then(Value::as_str).map(str::to_owned),
            })
            .collect()
    }

    fn gallery(&self) -> Result<Vec<GalleryItem>, UiError> {
        let items = self.obj.get("items").and_then(Value::as_array).ok_or_else(|| self.bad("items"))?;
        items
            .iter()
            .map(|it| {
                let s = |k: &str| it.get(k).and_then(Value::as_str);
                let img = |k: &str| s(k).and_then(ImageSrc::parse).ok_or_else(|| self.bad("items"));
                let key = s("key").ok_or_else(|| self.bad("items"))?.to_owned();
                let title = s("title").map(str::to_owned);
                Ok(match s("kind") {
                    Some("image") => GalleryItem::Image { key, thumb: img("thumb")?, full: img("full")?, title },
                    _ => GalleryItem::Video {
                        key,
                        thumb: img("thumb")?,
                        poster: img("poster")?,
                        sources: self.sources(it.get("sources")),
                        dash: s("dash").map(str::to_owned),
                        title,
                    },
                })
            })
            .collect()
    }
}

impl Node {
    /// Validate a plugin `tree` ([`super::validate_tree`]) and convert it into a typed tree.
    pub fn from_value(tree: &Value) -> Result<Node, UiError> {
        Self::from_value_with_stats(tree).map(|(n, _)| n)
    }

    /// Like [`Node::from_value`], also returning the tree statistics.
    pub fn from_value_with_stats(tree: &Value) -> Result<(Node, TreeStats), UiError> {
        let stats = validate(tree, TreeForm::Plugin(None))?;
        Ok((convert(tree, "")?, stats))
    }

    /// Validate a delivered tree ([`super::validate_delivered`]) and convert it.
    pub fn from_delivered(tree: &Value) -> Result<Node, UiError> {
        validate(tree, TreeForm::Delivered { shim: false })?;
        convert(tree, "")
    }

    /// The node type.
    pub fn node_type(&self) -> NodeType {
        self.kind.node_type()
    }

    /// Does the focus engine stop on this node (§6.1 "focusable")?
    pub fn is_focusable(&self) -> bool {
        super::is_focusable_node(&self.to_value_shallow())
    }

    /// Handler ids of this node (not its children), `actions` handlers included.
    pub fn handlers(&self) -> Vec<HandlerId> {
        super::handler_ids(&self.to_value_shallow())
    }

    /// Visit this node and all descendants depth-first, pre-order, with their index path from
    /// this node (the "path" used for focus restoration when a node has no `key`).
    pub fn walk<'a>(&'a self, f: &mut impl FnMut(&[usize], &'a Node)) {
        fn go<'a>(n: &'a Node, path: &mut Vec<usize>, f: &mut impl FnMut(&[usize], &'a Node)) {
            f(path, n);
            for (i, c) in n.children.iter().enumerate() {
                path.push(i);
                go(c, path, f);
                path.pop();
            }
        }
        go(self, &mut Vec::new(), f);
    }

    /// Find the first node (pre-order) with `key`.
    pub fn find_key(&self, key: &str) -> Option<&Node> {
        let mut found = None;
        self.walk(&mut |_, n| {
            if found.is_none() && n.key.as_deref() == Some(key) {
                found = Some(n);
            }
        });
        found
    }

    fn to_value_shallow(&self) -> Value {
        let mut n = self.clone();
        n.children.clear();
        n.to_value()
    }

    /// Serialize back to the §6 JSON form (absent optionals and default flags are omitted).
    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("type".into(), Value::String(self.node_type().as_str().into()));
        if let Some(k) = &self.key {
            m.insert("key".into(), Value::String(k.clone()));
        }
        let mut w = Writer(&mut m);
        match &self.kind {
            NodeKind::Panel { title } => w.opt_s("title", title),
            NodeKind::Section { title, subtitle, collapsible, default_open, on_toggle } => {
                w.opt_s("title", title);
                w.opt_s("subtitle", subtitle);
                w.flag("collapsible", *collapsible);
                w.opt_b("defaultOpen", *default_open);
                w.opt_h("onToggle", on_toggle);
            }
            NodeKind::Row { gap, align, wrap } => {
                w.opt_gap(gap);
                w.opt_e("align", align.map(Align::as_str));
                w.opt_b("wrap", *wrap);
            }
            NodeKind::Column { gap, align } => {
                w.opt_gap(gap);
                w.opt_e("align", align.map(Align::as_str));
            }
            NodeKind::Text { text, variant, wrap, tone, focus_stop, formatted, icon } => {
                w.opt_s("text", text);
                w.opt_e("variant", variant.map(TextVariant::as_str));
                w.opt_b("wrap", *wrap);
                w.opt_e("tone", tone.map(Tone::as_str));
                w.flag("focusStop", *focus_stop);
                w.formatted(formatted);
                w.opt_s("icon", icon);
            }
            NodeKind::Image { src, alt, width, height, src_full, fit, aspect, size, lazy, zoomable } => {
                w.s("src", &src.to_src());
                w.s("alt", alt);
                w.opt_n("width", *width);
                w.opt_n("height", *height);
                if let Some(f) = src_full {
                    w.s("srcFull", &f.to_src());
                }
                w.opt_e("fit", fit.map(ImageFit::as_str));
                w.opt_s("aspect", aspect);
                w.opt_e("size", size.map(ImageSize::as_str));
                w.opt_b("lazy", *lazy);
                w.flag("zoomable", *zoomable);
            }
            NodeKind::Divider | NodeKind::Spacer | NodeKind::List => {}
            NodeKind::Progress { value, label, tone } => {
                w.put("value", value.map(num).unwrap_or(Value::Null));
                w.opt_s("label", label);
                w.opt_e("tone", tone.map(Tone::as_str));
            }
            NodeKind::Badge { text, tone, icon } => {
                w.s("text", text);
                w.opt_e("tone", tone.map(Tone::as_str));
                w.opt_s("icon", icon);
            }
            NodeKind::Button { label, icon, variant, disabled, on_click, details, action_label, actions } => {
                w.s("label", label);
                w.opt_s("icon", icon);
                w.opt_e("variant", variant.map(ButtonVariant::as_str));
                w.flag("disabled", *disabled);
                w.h("onClick", on_click);
                w.extras(details, action_label, actions);
            }
            NodeKind::Toggle { label, description, value, disabled, on_change, details, action_label, actions } => {
                w.s("label", label);
                w.opt_s("description", description);
                w.put("value", Value::Bool(*value));
                w.flag("disabled", *disabled);
                w.h("onChange", on_change);
                w.extras(details, action_label, actions);
            }
            NodeKind::Slider { label, min, max, step, value, value_label, notches, on_change, details, actions } => {
                w.s("label", label);
                w.put("min", num(*min));
                w.put("max", num(*max));
                w.put("step", num(*step));
                w.put("value", num(*value));
                w.opt_s("valueLabel", value_label);
                if !notches.is_empty() {
                    w.put("notches", notches.iter().map(|n| json!({"value": num(n.value), "label": n.label})).collect());
                }
                w.h("onChange", on_change);
                w.extras(details, &None, actions);
            }
            NodeKind::Select { label, options, value, on_change, details, action_label, actions } => {
                w.s("label", label);
                w.put("options", options_value(options));
                w.s("value", value);
                w.h("onChange", on_change);
                w.extras(details, action_label, actions);
            }
            NodeKind::TextField { label, value, placeholder, on_change, on_submit, secret } => {
                w.s("label", label);
                w.s("value", value);
                w.opt_s("placeholder", placeholder);
                w.opt_h("onChange", on_change);
                w.opt_h("onSubmit", on_submit);
                w.flag("secret", *secret);
            }
            NodeKind::ListItem { label, description, icon, trailing, on_click, tone, details, action_label, actions, formatted } => {
                w.s("label", label);
                w.opt_s("description", description);
                w.opt_s("icon", icon);
                w.opt_s("trailing", trailing);
                w.opt_h("onClick", on_click);
                w.opt_e("tone", tone.map(Tone::as_str));
                w.extras(details, action_label, actions);
                w.formatted(formatted);
            }
            NodeKind::Tabs { tabs, value, on_change } => {
                w.put("tabs", tabs.iter().map(|t| json!({"id": t.id, "label": t.label})).collect());
                w.s("value", value);
                w.h("onChange", on_change);
            }
            NodeKind::Code { text, copy } => {
                w.s("text", text);
                if !copy {
                    w.put("copy", Value::Bool(false));
                }
            }
            NodeKind::Callout { title, text, tone, focus_stop } => {
                w.opt_s("title", title);
                w.s("text", text);
                w.opt_e("tone", tone.map(Tone::as_str));
                w.flag("focusStop", *focus_stop);
            }
            NodeKind::Instructions { id, steps } => {
                w.s("id", id);
                if !steps.is_empty() {
                    w.put("steps", steps.iter().map(|s| Value::from(*s)).collect());
                }
            }
            NodeKind::Setting { key } => w.s("key", key),
            NodeKind::Video { title, poster, sources, dash, autoplay, looped } => {
                w.opt_s("title", title);
                w.s("poster", &poster.to_src());
                w.put("sources", sources_value(sources));
                w.opt_s("dash", dash);
                w.opt_e("autoplay", autoplay.map(VideoAutoplay::as_str));
                w.opt_b("loop", *looped);
            }
            NodeKind::RichText { body, chunk, clamp } => {
                match body {
                    RichTextBody::Source { html, format } => {
                        w.s("html", html);
                        w.opt_e("format", format.map(RichTextFormat::as_str));
                    }
                    RichTextBody::Doc(doc) => {
                        w.put("doc", doc.clone());
                    }
                }
                if let Some(c) = chunk {
                    w.put("chunk", Value::from(*c));
                }
                if let Some(c) = clamp {
                    w.put("clamp", Value::from(*c));
                }
            }
            NodeKind::MediaGallery { items, dwell_ms, start_index, on_index_change } => {
                w.put("items", items.iter().map(gallery_value).collect());
                if let Some(d) = dwell_ms {
                    w.put("dwellMs", Value::from(*d));
                }
                if let Some(s) = start_index {
                    w.put("startIndex", Value::from(*s));
                }
                w.opt_h("onIndexChange", on_index_change);
            }
            NodeKind::Card { tone, on_click, action_label, actions, details, clamp_lines } => {
                w.opt_e("tone", tone.map(Tone::as_str));
                w.opt_h("onClick", on_click);
                w.extras(details, action_label, actions);
                if let Some(c) = clamp_lines {
                    w.put("clampLines", Value::from(*c));
                }
            }
            NodeKind::Chips { value, options, on_change } => {
                w.s("value", value);
                w.put("options", options_value(options));
                w.h("onChange", on_change);
            }
            NodeKind::Skeleton { shape, count } => {
                w.s("shape", shape.as_str());
                if let Some(c) = count {
                    w.put("count", Value::from(*c));
                }
            }
            NodeKind::Tags { items } => {
                w.put("items", items.iter().map(|s| Value::String(s.clone())).collect());
            }
            NodeKind::Field { label, value, formatted } => {
                w.s("label", label);
                w.opt_s("value", value);
                w.formatted(formatted);
            }
        }
        if !self.children.is_empty() {
            m.insert("children".into(), Value::Array(self.children.iter().map(Node::to_value).collect()));
        }
        Value::Object(m)
    }
}

fn num(n: f64) -> Value {
    crate::manifest::number_value(n)
}

fn options_value(options: &[SelectOption]) -> Value {
    options.iter().map(|o| json!({"value": o.value, "label": o.label})).collect()
}

fn sources_value(sources: &[VideoSource]) -> Value {
    sources
        .iter()
        .map(|s| {
            let mut o = Map::new();
            o.insert("url".into(), Value::String(s.url.clone()));
            if let Some(t) = &s.mime {
                o.insert("type".into(), Value::String(t.clone()));
            }
            Value::Object(o)
        })
        .collect()
}

fn gallery_value(it: &GalleryItem) -> Value {
    let mut o = Map::new();
    match it {
        GalleryItem::Image { key, thumb, full, title } => {
            o.insert("kind".into(), "image".into());
            o.insert("key".into(), Value::String(key.clone()));
            o.insert("thumb".into(), Value::String(thumb.to_src()));
            o.insert("full".into(), Value::String(full.to_src()));
            if let Some(t) = title {
                o.insert("title".into(), Value::String(t.clone()));
            }
        }
        GalleryItem::Video { key, thumb, poster, sources, dash, title } => {
            o.insert("kind".into(), "video".into());
            o.insert("key".into(), Value::String(key.clone()));
            o.insert("thumb".into(), Value::String(thumb.to_src()));
            o.insert("poster".into(), Value::String(poster.to_src()));
            o.insert("sources".into(), sources_value(sources));
            if let Some(d) = dash {
                o.insert("dash".into(), Value::String(d.clone()));
            }
            if let Some(t) = title {
                o.insert("title".into(), Value::String(t.clone()));
            }
        }
    }
    Value::Object(o)
}

struct Writer<'a>(&'a mut Map<String, Value>);

impl Writer<'_> {
    fn put(&mut self, k: &str, v: Value) -> &mut Self {
        self.0.insert(k.to_owned(), v);
        self
    }
    fn s(&mut self, k: &str, v: &str) {
        self.put(k, Value::String(v.to_owned()));
    }
    fn opt_s(&mut self, k: &str, v: &Option<String>) {
        if let Some(v) = v {
            self.s(k, v);
        }
    }
    fn opt_e(&mut self, k: &str, v: Option<&str>) {
        if let Some(v) = v {
            self.s(k, v);
        }
    }
    fn opt_b(&mut self, k: &str, v: Option<bool>) {
        if let Some(v) = v {
            self.put(k, Value::Bool(v));
        }
    }
    fn flag(&mut self, k: &str, v: bool) {
        if v {
            self.put(k, Value::Bool(true));
        }
    }
    fn opt_n(&mut self, k: &str, v: Option<f64>) {
        if let Some(v) = v {
            self.put(k, num(v));
        }
    }
    fn opt_gap(&mut self, g: &Option<u8>) {
        if let Some(g) = g {
            self.put("gap", Value::from(*g));
        }
    }
    fn h(&mut self, k: &str, h: &HandlerId) {
        self.put(k, Value::String(h.to_string()));
    }
    fn opt_h(&mut self, k: &str, h: &Option<HandlerId>) {
        if let Some(h) = h {
            self.h(k, h);
        }
    }
    fn formatted(&mut self, f: &Option<Formatted>) {
        match f {
            Some(Formatted::Date { secs, style }) => {
                self.put("date", Value::from(*secs));
                if let Some(s) = style {
                    self.s("dateStyle", s.as_str());
                }
            }
            Some(Formatted::Number(n)) => {
                self.put("number", num(*n));
            }
            None => {}
        }
    }
    fn extras(&mut self, details: &Option<Details>, action_label: &Option<String>, actions: &Option<Actions>) {
        if let Some(d) = details {
            let mut o = Map::new();
            o.insert("title".into(), Value::String(d.title.clone()));
            o.insert("body".into(), Value::String(d.body.clone()));
            if !d.lines.is_empty() {
                o.insert("lines".into(), d.lines.iter().map(|l| Value::String(l.clone())).collect());
            }
            self.put("details", Value::Object(o));
        }
        self.opt_s("actionLabel", action_label);
        if let Some(a) = actions {
            let mut o = Map::new();
            for (k, x) in [("secondary", &a.secondary), ("options", &a.options)] {
                if let Some(x) = x {
                    o.insert(k.into(), json!({"label": x.label, "handler": x.handler.to_string()}));
                }
            }
            self.put("actions", Value::Object(o));
        }
    }
}

fn convert(v: &Value, pointer: &str) -> Result<Node, UiError> {
    let internal = |what: &str| UiError {
        pointer: pointer.to_owned(),
        kind: UiErrorKind::InvalidProp { prop: what.to_owned(), reason: "unexpected value".into() },
    };
    let obj = v.as_object().ok_or_else(|| internal("node"))?;
    let ty = super::node_type_of(v).ok_or_else(|| internal("type"))?;
    let p = Props { obj, pointer };
    let gap = || p.opt_f64("gap").map(|g| g as u8);
    let tone = || p.opt_enum("tone", Tone::TABLE);
    let kind = match ty {
        NodeType::Panel => NodeKind::Panel { title: p.opt_str("title") },
        NodeType::Section => NodeKind::Section {
            title: p.opt_str("title"),
            subtitle: p.opt_str("subtitle"),
            collapsible: p.flag("collapsible"),
            default_open: p.opt_bool("defaultOpen"),
            on_toggle: p.opt_handler("onToggle")?,
        },
        NodeType::Row => NodeKind::Row { gap: gap(), align: p.opt_enum("align", Align::TABLE)?, wrap: p.opt_bool("wrap") },
        NodeType::Column => NodeKind::Column { gap: gap(), align: p.opt_enum("align", Align::TABLE)? },
        NodeType::Text => NodeKind::Text {
            text: p.opt_str("text"),
            variant: p.opt_enum("variant", TextVariant::TABLE)?,
            wrap: p.opt_bool("wrap"),
            tone: tone()?,
            focus_stop: p.flag("focusStop"),
            formatted: p.formatted()?,
            icon: p.opt_str("icon"),
        },
        NodeType::Image => NodeKind::Image {
            src: p.image("src")?,
            alt: p.str("alt")?,
            width: p.opt_f64("width"),
            height: p.opt_f64("height"),
            src_full: p.opt_image("srcFull")?,
            fit: p.opt_enum("fit", ImageFit::TABLE)?,
            aspect: p.opt_str("aspect"),
            size: p.opt_enum("size", ImageSize::TABLE)?,
            lazy: p.opt_bool("lazy"),
            zoomable: p.flag("zoomable"),
        },
        NodeType::Divider => NodeKind::Divider,
        NodeType::Spacer => NodeKind::Spacer,
        NodeType::Progress => NodeKind::Progress { value: p.opt_f64("value"), label: p.opt_str("label"), tone: tone()? },
        NodeType::Badge => NodeKind::Badge { text: p.str("text")?, tone: tone()?, icon: p.opt_str("icon") },
        NodeType::Button => NodeKind::Button {
            label: p.str("label")?,
            icon: p.opt_str("icon"),
            variant: p.opt_enum("variant", ButtonVariant::TABLE)?,
            disabled: p.flag("disabled"),
            on_click: p.handler("onClick")?,
            details: p.details()?,
            action_label: p.opt_str("actionLabel"),
            actions: p.actions()?,
        },
        NodeType::Toggle => NodeKind::Toggle {
            label: p.str("label")?,
            description: p.opt_str("description"),
            value: p.opt_bool("value").ok_or_else(|| p.bad("value"))?,
            disabled: p.flag("disabled"),
            on_change: p.handler("onChange")?,
            details: p.details()?,
            action_label: p.opt_str("actionLabel"),
            actions: p.actions()?,
        },
        NodeType::Slider => NodeKind::Slider {
            label: p.str("label")?,
            min: p.f64("min")?,
            max: p.f64("max")?,
            step: p.f64("step")?,
            value: p.f64("value")?,
            value_label: p.opt_str("valueLabel"),
            notches: p
                .pairs("notches", "value", "label")?
                .into_iter()
                .map(|(v, label)| v.as_f64().map(|value| Notch { value, label }).ok_or_else(|| p.bad("notches")))
                .collect::<Result<_, _>>()?,
            on_change: p.handler("onChange")?,
            details: p.details()?,
            actions: p.actions()?,
        },
        NodeType::Select => NodeKind::Select {
            label: p.str("label")?,
            options: p.options("options")?,
            value: p.str("value")?,
            on_change: p.handler("onChange")?,
            details: p.details()?,
            action_label: p.opt_str("actionLabel"),
            actions: p.actions()?,
        },
        NodeType::TextField => NodeKind::TextField {
            label: p.str("label")?,
            value: p.str("value")?,
            placeholder: p.opt_str("placeholder"),
            on_change: p.opt_handler("onChange")?,
            on_submit: p.opt_handler("onSubmit")?,
            secret: p.flag("secret"),
        },
        NodeType::List => NodeKind::List,
        NodeType::ListItem => NodeKind::ListItem {
            label: p.str("label")?,
            description: p.opt_str("description"),
            icon: p.opt_str("icon"),
            trailing: p.opt_str("trailing"),
            on_click: p.opt_handler("onClick")?,
            tone: tone()?,
            details: p.details()?,
            action_label: p.opt_str("actionLabel"),
            actions: p.actions()?,
            formatted: p.formatted()?,
        },
        NodeType::Tabs => NodeKind::Tabs {
            tabs: p
                .pairs("tabs", "id", "label")?
                .into_iter()
                .map(|(v, label)| v.as_str().map(|id| Tab { id: id.to_owned(), label }).ok_or_else(|| p.bad("tabs")))
                .collect::<Result<_, _>>()?,
            value: p.str("value")?,
            on_change: p.handler("onChange")?,
        },
        NodeType::Code => NodeKind::Code { text: p.str("text")?, copy: p.opt_bool("copy").unwrap_or(true) },
        NodeType::Callout => {
            NodeKind::Callout { title: p.opt_str("title"), text: p.str("text")?, tone: tone()?, focus_stop: p.flag("focusStop") }
        }
        NodeType::Instructions => NodeKind::Instructions {
            id: p.str("id")?,
            steps: obj
                .get("steps")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_f64).map(|n| n as u32).collect())
                .unwrap_or_default(),
        },
        NodeType::Setting => NodeKind::Setting { key: p.str("key")? },
        NodeType::Video => NodeKind::Video {
            title: p.opt_str("title"),
            poster: p.image("poster")?,
            sources: p.sources(obj.get("sources")),
            dash: p.opt_str("dash"),
            autoplay: p.opt_enum("autoplay", VideoAutoplay::TABLE)?,
            looped: p.opt_bool("loop"),
        },
        NodeType::RichText => NodeKind::RichText {
            body: match obj.get("doc") {
                Some(doc) => RichTextBody::Doc(doc.clone()),
                None => RichTextBody::Source { html: p.str("html")?, format: p.opt_enum("format", RichTextFormat::TABLE)? },
            },
            chunk: p.opt_u32("chunk"),
            clamp: p.opt_u32("clamp"),
        },
        NodeType::MediaGallery => NodeKind::MediaGallery {
            items: p.gallery()?,
            dwell_ms: p.opt_u32("dwellMs"),
            start_index: p.opt_u32("startIndex"),
            on_index_change: p.opt_handler("onIndexChange")?,
        },
        NodeType::Card => NodeKind::Card {
            tone: tone()?,
            on_click: p.opt_handler("onClick")?,
            action_label: p.opt_str("actionLabel"),
            actions: p.actions()?,
            details: p.details()?,
            clamp_lines: p.opt_u32("clampLines"),
        },
        NodeType::Chips => NodeKind::Chips { value: p.str("value")?, options: p.options("options")?, on_change: p.handler("onChange")? },
        NodeType::Skeleton => NodeKind::Skeleton {
            shape: p.opt_enum("shape", SkeletonShape::TABLE)?.ok_or_else(|| p.bad("shape"))?,
            count: p.opt_u32("count"),
        },
        NodeType::Tags => NodeKind::Tags {
            items: obj
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default(),
        },
        NodeType::Field => NodeKind::Field { label: p.str("label")?, value: p.opt_str("value"), formatted: p.formatted()? },
    };
    let mut children = Vec::new();
    if let Some(items) = obj.get("children").and_then(Value::as_array) {
        for (i, c) in items.iter().enumerate() {
            children.push(convert(c, &format!("{pointer}/children/{i}"))?);
        }
    }
    let key = if ty == NodeType::Setting { None } else { p.opt_str("key") };
    Ok(Node { key, kind, children })
}
