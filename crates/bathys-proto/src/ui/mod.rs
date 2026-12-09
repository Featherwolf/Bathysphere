// SPDX-License-Identifier: MIT
//! UI trees (§6): validation over `serde_json::Value` and a typed [`Node`] tree.
//!
//! Plugins describe UI as JSON trees; the host validates every tree before drawing it and shows
//! an error card instead when a rule is broken. Two forms exist:
//!
//! * **plugin trees** (what `render`, `tree` and `ui.modal.open` carry): [`validate_tree`]
//!   checks every rule that needs no plugin data; [`validate_tree_with`] also checks that
//!   `instructions` and `setting` nodes name the plugin's own instructions and settings (hostd
//!   uses this one, with [`crate::manifest::Manifest::tree_context`]);
//! * **delivered trees** (what renderers receive, §6, §6.2, §6.4, §7.1): `date`/`number`
//!   formatted into the text, every `data:` image URL replaced by `data-sha256:<hex>`, every
//!   `richText` replaced by its sanitised `doc`, every `setting` expanded to its control and
//!   current value ([`DeliveredSetting`]), and for shim-l3 no secret `textField` value
//!   ([`validate_delivered`]).
//!
//! Rules (mirrored in `schemas/ui-tree.schema.json`): the root is a `panel` and `panel` appears
//! nowhere else; only `panel`, `section`, `row`, `column`, `list`, `tabs` and `card` have children
//! (others may carry an empty `children` array); `list` children are `listItem`s; unknown props
//! and `null` (except `progress.value`) are errors; handler props are `h:<n>`; `key`s are unique,
//! and required on `video`, `mediaGallery` and collapsible `section`s; a `card` with `onClick`,
//! `actions` or `details` contains no focusable node; plus the prop rules of §6.2 and the limits
//! of §6.3.

pub mod css;
pub mod elements;
mod node;
pub mod richtext;
mod setting;

use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

pub use node::{
    Action, Actions, Align, ButtonVariant, DateStyle, Details, Formatted, GalleryItem, ImageFit, ImageMime, ImageSize, ImageSrc, Node,
    NodeKind, Notch, RichTextBody, RichTextFormat, SkeletonShape, Tab, TextVariant, Tone, VideoAutoplay, VideoSource,
};
pub use setting::{delivered_settings, DeliveredSetting, SettingControl, SETTING_CONTROLS, SETTING_EXPANDED_PROPS};

/// Maximum number of nodes in a tree (nodes parsed from richText do not count).
pub const MAX_NODES: usize = 2000;
/// Maximum depth (root = 1).
pub const MAX_DEPTH: usize = 32;
/// Maximum UTF-8 length of any string in a tree (values and keys).
pub const MAX_STRING_BYTES: usize = 4 * 1024;
/// Maximum length of a data URL in a prop that follows `image.src` rules.
pub const MAX_IMAGE_DATA_BYTES: usize = 256 * 1024;
/// Maximum `richText.html` length.
pub const MAX_RICHTEXT_HTML_BYTES: usize = 256 * 1024;
/// Maximum compact JSON size of a tree.
pub const MAX_TREE_BYTES: usize = 512 * 1024;
/// Maximum compact JSON size of a tree that contains richText.
pub const MAX_TREE_BYTES_RICHTEXT: usize = 960 * 1024;
/// Maximum compact JSON size of a delivered tree.
pub const MAX_DELIVERED_TREE_BYTES: usize = 2 * 1024 * 1024;
/// The props hostd formats `date`/`number` into (`text.text`, `listItem.description`,
/// `field.value`) may be this much longer than [`MAX_STRING_BYTES`] in a delivered tree; every
/// other delivered string has the plugin tree's limit.
pub const MAX_FORMATTED_EXTRA_BYTES: usize = 128;
/// Maximum number of handler props in a tree (occurrences, `actions` handlers included).
pub const MAX_HANDLERS: usize = 500;
/// Maximum distinct remote image URLs per tree (in a delivered tree, richText images and clip
/// posters count too).
pub const MAX_REMOTE_IMAGE_URLS: usize = 200;
/// Maximum `mediaGallery` items.
pub const MAX_GALLERY_ITEMS: usize = 64;
/// Maximum number of digits of a handler number.
pub const MAX_HANDLER_DIGITS: usize = 16;
/// Largest handler number: JavaScript's `Number.MAX_SAFE_INTEGER` (2^53 − 1).
///
/// The SDK numbers handlers with one counter per plugin process that is never reset (ids are
/// fresh for every render), so a long-lived plugin that re-renders often must not run into a
/// small cap; any id a JavaScript number can hold exactly is accepted.
pub const MAX_HANDLER_NUMBER: u64 = crate::strict::MAX_SAFE_INTEGER;
/// Largest `date`: 9999-12-31T23:59:59Z in Unix seconds.
pub const MAX_DATE: i64 = 253_402_300_799;
/// Default `richText.chunk`.
pub const DEFAULT_RICHTEXT_CHUNK: u64 = 1100;

/// The icon names of §6.7.
pub const ICONS: &[&str] = &[
    "add",
    "remove",
    "check",
    "close",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "chevron-down",
    "external-link",
    "copy",
    "refresh",
    "settings",
    "info",
    "warning",
    "error",
    "help",
    "search",
    "filter",
    "edit",
    "trash",
    "download",
    "upload",
    "lock",
    "unlock",
    "eye",
    "eye-off",
    "link",
    "terminal",
    "folder",
    "file",
    "image",
    "video",
    "play",
    "pause",
    "stop",
    "volume",
    "mute",
    "fullscreen",
    "thumbs-up",
    "thumbs-down",
    "star",
    "clock",
    "calendar",
    "news",
    "globe",
    "home",
    "gamepad",
    "battery",
    "bolt",
    "cpu",
    "gpu",
    "fan",
    "thermometer",
    "deck-verified",
    "deck-playable",
    "deck-unsupported",
    "deck-unknown",
];

/// Handler props (each occurrence counts toward [`MAX_HANDLERS`], as do `actions` handlers).
pub const HANDLER_PROPS: &[&str] = &["onClick", "onChange", "onSubmit", "onToggle", "onIndexChange"];

// ---------------------------------------------------------------------------------------------
// Handler ids
// ---------------------------------------------------------------------------------------------

/// A handler id `h:<n>`: the SDK maps it back to a function; the host returns it in
/// `ui.event.handler`. `n` is at most [`MAX_HANDLER_NUMBER`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HandlerId(pub u64);

/// A string that is not a valid handler id.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid handler id `{0}`: expected `h:<n>` (n decimal without leading zeros, at most 2^53 - 1)")]
pub struct InvalidHandlerId(pub String);

impl HandlerId {
    /// Is `s` a valid handler id?
    pub fn is_valid(s: &str) -> bool {
        HandlerId::from_str(s).is_ok()
    }
}

impl FromStr for HandlerId {
    type Err = InvalidHandlerId;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || InvalidHandlerId(s.to_owned());
        let digits = s.strip_prefix("h:").ok_or_else(err)?;
        let b = digits.as_bytes();
        if b.is_empty() || b.len() > MAX_HANDLER_DIGITS || !b.iter().all(u8::is_ascii_digit) || (b[0] == b'0' && b.len() > 1) {
            return Err(err());
        }
        match digits.parse::<u64>() {
            Ok(n) if n <= MAX_HANDLER_NUMBER => Ok(HandlerId(n)),
            _ => Err(err()),
        }
    }
}

impl fmt::Display for HandlerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "h:{}", self.0)
    }
}

impl Serialize for HandlerId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for HandlerId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------------------------
// Node types and props
// ---------------------------------------------------------------------------------------------

macro_rules! node_types {
    ($( $(#[$doc:meta])* $variant:ident = $name:literal ),* $(,)?) => {
        /// The node types of §6.1.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum NodeType {
            $( $(#[$doc])* #[serde(rename = $name)] $variant, )*
        }

        impl NodeType {
            /// All node types in §6.1 table order.
            pub const ALL: &'static [NodeType] = &[$(NodeType::$variant),*];

            /// The `type` string.
            pub const fn as_str(self) -> &'static str {
                match self { $(NodeType::$variant => $name,)* }
            }
        }
    };
}

node_types! {
    /// `panel` (root only)
    Panel = "panel",
    /// `section`
    Section = "section",
    /// `row`
    Row = "row",
    /// `column`
    Column = "column",
    /// `text`
    Text = "text",
    /// `image`
    Image = "image",
    /// `divider`
    Divider = "divider",
    /// `spacer`
    Spacer = "spacer",
    /// `progress`
    Progress = "progress",
    /// `badge`
    Badge = "badge",
    /// `button`
    Button = "button",
    /// `toggle`
    Toggle = "toggle",
    /// `slider`
    Slider = "slider",
    /// `select`
    Select = "select",
    /// `textField`
    TextField = "textField",
    /// `list`
    List = "list",
    /// `listItem`
    ListItem = "listItem",
    /// `tabs`
    Tabs = "tabs",
    /// `code` (Phase A)
    Code = "code",
    /// `callout` (Phase A)
    Callout = "callout",
    /// `instructions` (Phase A)
    Instructions = "instructions",
    /// `setting` (Phase A)
    Setting = "setting",
    /// `video` (Phase B)
    Video = "video",
    /// `richText` (Phase B)
    RichText = "richText",
    /// `mediaGallery` (Phase B)
    MediaGallery = "mediaGallery",
    /// `card` (Phase B)
    Card = "card",
    /// `chips` (Phase B)
    Chips = "chips",
    /// `skeleton` (Phase B)
    Skeleton = "skeleton",
    /// `tags` (Phase B)
    Tags = "tags",
    /// `field` (Phase B)
    Field = "field",
}

/// The phase that introduced a node type or prop (§6.1 "since").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Phase {
    /// Host API 1.0.
    V1,
    /// Phase A of 1.1 (goal-1 milestone M2).
    A,
    /// Phase B of 1.1 (goal-1 milestone M3).
    B,
}

impl NodeType {
    /// Parse a `type` string.
    pub fn from_name(s: &str) -> Option<NodeType> {
        NodeType::ALL.iter().copied().find(|t| t.as_str() == s)
    }

    /// May nodes of this type have (non-empty) children?
    pub const fn has_children(self) -> bool {
        matches!(
            self,
            NodeType::Panel | NodeType::Section | NodeType::Row | NodeType::Column | NodeType::List | NodeType::Tabs | NodeType::Card
        )
    }

    /// The phase that introduced the node type.
    pub const fn since(self) -> Phase {
        match self {
            NodeType::Code | NodeType::Callout | NodeType::Instructions | NodeType::Setting => Phase::A,
            NodeType::Video
            | NodeType::RichText
            | NodeType::MediaGallery
            | NodeType::Card
            | NodeType::Chips
            | NodeType::Skeleton
            | NodeType::Tags
            | NodeType::Field => Phase::B,
            _ => Phase::V1,
        }
    }

    /// Must a node of this type carry a `key`? (`section` only when `collapsible: true`.)
    pub const fn requires_key(self) -> bool {
        matches!(self, NodeType::Video | NodeType::MediaGallery)
    }

    /// The props this type accepts in plugin trees (besides `type`, `key`, `children`).
    pub fn props(self) -> &'static [PropSpec] {
        use PropKind::*;
        const fn r(name: &'static str, kind: PropKind) -> PropSpec {
            PropSpec { name, kind, required: true }
        }
        const fn o(name: &'static str, kind: PropKind) -> PropSpec {
            PropSpec { name, kind, required: false }
        }
        const ALIGN: &[&str] = &["start", "center", "end"];
        const VARIANT: &[&str] = &["body", "caption", "heading", "mono", "muted"];
        const TONE: PropKind = Enum(&["neutral", "good", "warn", "bad"]);
        const BUTTON: &[&str] = &["primary", "secondary", "danger"];
        const DATE_STYLE: PropKind = Enum(&["short", "medium", "long"]);
        const LABEL32: PropKind = Chars(1, 32);
        const PANEL: &[PropSpec] = &[o("title", Str)];
        const SECTION: &[PropSpec] =
            &[o("title", Str), o("subtitle", Str), o("collapsible", Bool), o("defaultOpen", Bool), o("onToggle", Handler)];
        const ROW: &[PropSpec] = &[o("gap", Gap), o("align", Enum(ALIGN)), o("wrap", Bool)];
        const COLUMN: &[PropSpec] = &[o("gap", Gap), o("align", Enum(ALIGN))];
        const TEXT: &[PropSpec] = &[
            o("text", Str),
            o("variant", Enum(VARIANT)),
            o("wrap", Bool),
            o("tone", TONE),
            o("focusStop", Bool),
            o("date", Date),
            o("dateStyle", DATE_STYLE),
            o("number", Number),
            o("icon", Icon),
        ];
        const IMAGE: &[PropSpec] = &[
            r("src", ImageSrc),
            r("alt", Str),
            o("width", Dimension),
            o("height", Dimension),
            o("srcFull", ImageSrc),
            o("fit", Enum(&["contain", "cover"])),
            o("aspect", Aspect),
            o("size", Enum(&["thumb", "inline", "hero"])),
            o("lazy", Bool),
            o("zoomable", Bool),
        ];
        const NONE: &[PropSpec] = &[];
        const PROGRESS: &[PropSpec] = &[r("value", ProgressValue), o("label", Str), o("tone", TONE)];
        const BADGE: &[PropSpec] = &[r("text", Str), o("tone", TONE), o("icon", Icon)];
        const BUTTON_PROPS: &[PropSpec] = &[
            r("label", Str),
            o("icon", Icon),
            o("variant", Enum(BUTTON)),
            o("disabled", Bool),
            r("onClick", Handler),
            o("details", Details),
            o("actionLabel", LABEL32),
            o("actions", Actions),
        ];
        const TOGGLE: &[PropSpec] = &[
            r("label", Str),
            o("description", Str),
            r("value", Bool),
            o("disabled", Bool),
            r("onChange", Handler),
            o("details", Details),
            o("actionLabel", LABEL32),
            o("actions", Actions),
        ];
        const SLIDER: &[PropSpec] = &[
            r("label", Str),
            r("min", Number),
            r("max", Number),
            r("step", Step),
            r("value", Number),
            o("valueLabel", Str),
            o("notches", Notches),
            r("onChange", Handler),
            o("details", Details),
            o("actions", Actions),
        ];
        const SELECT: &[PropSpec] = &[
            r("label", Str),
            r("options", Options),
            r("value", Str),
            r("onChange", Handler),
            o("details", Details),
            o("actionLabel", LABEL32),
            o("actions", Actions),
        ];
        const TEXT_FIELD: &[PropSpec] =
            &[r("label", Str), r("value", Str), o("placeholder", Str), o("onChange", Handler), o("onSubmit", Handler), o("secret", Bool)];
        const LIST_ITEM: &[PropSpec] = &[
            r("label", Str),
            o("description", Str),
            o("icon", Icon),
            o("trailing", Str),
            o("onClick", Handler),
            o("tone", TONE),
            o("details", Details),
            o("actionLabel", LABEL32),
            o("actions", Actions),
            o("date", Date),
            o("dateStyle", DATE_STYLE),
            o("number", Number),
        ];
        const TABS: &[PropSpec] = &[r("tabs", Tabs), r("value", Str), r("onChange", Handler)];
        const CODE: &[PropSpec] = &[r("text", Str), o("copy", Bool)];
        const CALLOUT: &[PropSpec] = &[o("title", Chars(0, 80)), r("text", Str), o("tone", TONE), o("focusStop", Bool)];
        const INSTRUCTIONS: &[PropSpec] = &[r("id", InstructionId), o("steps", Steps)];
        const SETTING: &[PropSpec] = &[r("key", SettingKey)];
        const VIDEO: &[PropSpec] = &[
            o("title", Str),
            r("poster", ImageSrc),
            r("sources", VideoSources),
            o("dash", HttpsUrl),
            o("autoplay", Enum(&["muted", "off"])),
            o("loop", Bool),
        ];
        const RICH_TEXT: &[PropSpec] =
            &[r("html", Html), o("format", Enum(&["html", "bbcode", "markdown"])), o("chunk", Chunk), o("clamp", Int(1, 50))];
        const GALLERY: &[PropSpec] =
            &[r("items", GalleryItems), o("dwellMs", Int(1000, 60_000)), o("startIndex", Int(0, 63)), o("onIndexChange", Handler)];
        const CARD: &[PropSpec] = &[
            o("tone", TONE),
            o("onClick", Handler),
            o("actionLabel", LABEL32),
            o("actions", Actions),
            o("details", Details),
            o("clampLines", Int(1, 20)),
        ];
        const CHIPS: &[PropSpec] = &[r("value", Str), r("options", ChipOptions), r("onChange", Handler)];
        const SKELETON: &[PropSpec] = &[r("shape", Enum(&["lines", "hero", "strip", "bars"])), o("count", Int(1, 12))];
        const TAGS: &[PropSpec] = &[r("items", TagItems)];
        const FIELD: &[PropSpec] =
            &[r("label", Chars(1, 80)), o("value", Str), o("date", Date), o("dateStyle", DATE_STYLE), o("number", Number)];
        match self {
            NodeType::Panel => PANEL,
            NodeType::Section => SECTION,
            NodeType::Row => ROW,
            NodeType::Column => COLUMN,
            NodeType::Text => TEXT,
            NodeType::Image => IMAGE,
            NodeType::Divider | NodeType::Spacer | NodeType::List => NONE,
            NodeType::Progress => PROGRESS,
            NodeType::Badge => BADGE,
            NodeType::Button => BUTTON_PROPS,
            NodeType::Toggle => TOGGLE,
            NodeType::Slider => SLIDER,
            NodeType::Select => SELECT,
            NodeType::TextField => TEXT_FIELD,
            NodeType::ListItem => LIST_ITEM,
            NodeType::Tabs => TABS,
            NodeType::Code => CODE,
            NodeType::Callout => CALLOUT,
            NodeType::Instructions => INSTRUCTIONS,
            NodeType::Setting => SETTING,
            NodeType::Video => VIDEO,
            NodeType::RichText => RICH_TEXT,
            NodeType::MediaGallery => GALLERY,
            NodeType::Card => CARD,
            NodeType::Chips => CHIPS,
            NodeType::Skeleton => SKELETON,
            NodeType::Tags => TAGS,
            NodeType::Field => FIELD,
        }
    }
}

impl fmt::Display for NodeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The value kind of a prop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropKind {
    /// Any string (≤ 4 KiB).
    Str,
    /// A string of `min..=max` characters (≤ 4 KiB).
    Chars(usize, usize),
    /// Boolean.
    Bool,
    /// Handler id `h:<n>`.
    Handler,
    /// Any finite JSON number.
    Number,
    /// Number > 0 (slider `step`).
    Step,
    /// One of these strings.
    Enum(&'static [&'static str]),
    /// Integer 0..=4.
    Gap,
    /// Integer in `[lo, hi]` (integral floats accepted, as JSON Schema `integer` does).
    Int(i64, i64),
    /// `richText.chunk`: 0 or 80–2,000.
    Chunk,
    /// Logical pixels 1–4,096.
    Dimension,
    /// Number in [0, 1], or `null` for busy.
    ProgressValue,
    /// `image.src` rules: `asset:<path>`, a `data:image/…;base64,…` URL (≤ 256 KiB) or an
    /// `https://` URL (≤ 2,048 bytes, no userinfo, no port).
    ImageSrc,
    /// An icon name (§6.7) or an `asset:` raster image path.
    Icon,
    /// `image.aspect`: `^[1-9][0-9]{0,2}:[1-9][0-9]{0,2}$`.
    Aspect,
    /// `text`/`listItem`/`field` `date`: integer Unix seconds 0–253,402,300,799.
    Date,
    /// `[{value: string, label: string}]`, 1–64 unique values.
    Options,
    /// `[{value: number, label: string}]`, ≤ 32.
    Notches,
    /// `[{id: string, label: string}]`, 1–12 unique ids.
    Tabs,
    /// `{title, body, lines?}` with the dialog limits of §5.3.
    Details,
    /// `{secondary?: {label, handler}, options?: {label, handler}}`, at least one.
    Actions,
    /// `instructions.id`: one of the plugin's instruction ids.
    InstructionId,
    /// `instructions.steps`: 1–12 unique 0-based step indexes.
    Steps,
    /// `setting.key`: one of the plugin's setting keys.
    SettingKey,
    /// Delivered `setting.value`: a boolean, a number or a string, per `control`.
    SettingValue,
    /// `video.sources`: 1–8 `{url, type?}`.
    VideoSources,
    /// An `https://` URL (≤ 2,048 bytes, no userinfo, no port).
    HttpsUrl,
    /// `richText.html`: 1 B–256 KiB.
    Html,
    /// `mediaGallery.items`: 1–64 image or video items with unique keys.
    GalleryItems,
    /// `chips.options`: 1–12 with unique values and labels of 1–32 chars.
    ChipOptions,
    /// `tags.items`: 1–64 strings of 1–64 chars.
    TagItems,
}

/// One prop of a node type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropSpec {
    /// Prop name.
    pub name: &'static str,
    /// Value kind.
    pub kind: PropKind,
    /// Must be present.
    pub required: bool,
}

/// What a plugin's trees may reference (§6.2 `instructions` and `setting`), from
/// [`crate::manifest::Manifest::tree_context`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PluginContext {
    /// `(instruction id, number of steps)`.
    pub instructions: Vec<(String, usize)>,
    /// Setting keys.
    pub settings: Vec<String>,
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// What is wrong with a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiErrorKind {
    /// Compact serialization exceeds the size limit.
    TreeTooLarge {
        /// Actual size.
        bytes: usize,
        /// The limit that applied.
        max: usize,
    },
    /// More than [`MAX_NODES`] nodes.
    TooManyNodes,
    /// Deeper than [`MAX_DEPTH`].
    TooDeep,
    /// More than [`MAX_HANDLERS`] handler props.
    TooManyHandlers,
    /// More than [`MAX_REMOTE_IMAGE_URLS`] distinct remote image URLs.
    TooManyRemoteImages,
    /// A node is not a JSON object.
    NotAnObject,
    /// A node has no string `type`.
    MissingType,
    /// Unknown `type`.
    UnknownType(String),
    /// The root is not a `panel`.
    RootNotPanel,
    /// A `panel` below the root.
    PanelNotRoot,
    /// A child that its parent does not accept (`list` takes only `listItem`).
    InvalidChild {
        /// Parent type.
        parent: NodeType,
        /// Child type.
        child: NodeType,
    },
    /// Non-empty `children` on a type without children.
    ChildrenNotAllowed(NodeType),
    /// A prop the type does not have.
    UnknownProp(String),
    /// A required prop is missing (`key` included where it is required).
    MissingProp(&'static str),
    /// A prop has the wrong type or value.
    InvalidProp {
        /// Prop name.
        prop: String,
        /// Why.
        reason: String,
    },
    /// A string exceeds its limit.
    StringTooLong {
        /// UTF-8 length.
        bytes: usize,
        /// Limit.
        max: usize,
    },
    /// A handler prop that is not `h:<n>`.
    InvalidHandler(String),
    /// A `key` used twice in the tree.
    DuplicateKey(String),
    /// A focusable node inside a `card` with `onClick`, `actions` or `details`.
    FocusableInCard,
    /// An `instructions` id or `setting` key the plugin does not have.
    UnknownReference(String),
    /// An element tree that breaks a rule of §6.8 other than a prop's (its shape, a limit).
    InvalidTree(String),
}

impl UiErrorKind {
    /// Stable kebab-case code (used by fixtures and error cards).
    pub fn code(&self) -> &'static str {
        match self {
            UiErrorKind::TreeTooLarge { .. } => "tree-too-large",
            UiErrorKind::TooManyNodes => "too-many-nodes",
            UiErrorKind::TooDeep => "too-deep",
            UiErrorKind::TooManyHandlers => "too-many-handlers",
            UiErrorKind::TooManyRemoteImages => "too-many-remote-images",
            UiErrorKind::NotAnObject => "not-an-object",
            UiErrorKind::MissingType => "missing-type",
            UiErrorKind::UnknownType(_) => "unknown-type",
            UiErrorKind::RootNotPanel => "root-not-panel",
            UiErrorKind::PanelNotRoot => "panel-not-root",
            UiErrorKind::InvalidChild { .. } => "invalid-child",
            UiErrorKind::ChildrenNotAllowed(_) => "children-not-allowed",
            UiErrorKind::UnknownProp(_) => "unknown-prop",
            UiErrorKind::MissingProp(_) => "missing-prop",
            UiErrorKind::InvalidProp { .. } => "invalid-prop",
            UiErrorKind::StringTooLong { .. } => "string-too-long",
            UiErrorKind::InvalidHandler(_) => "invalid-handler",
            UiErrorKind::DuplicateKey(_) => "duplicate-key",
            UiErrorKind::FocusableInCard => "focusable-in-card",
            UiErrorKind::UnknownReference(_) => "unknown-reference",
            UiErrorKind::InvalidTree(_) => "invalid-tree",
        }
    }
}

impl fmt::Display for UiErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UiErrorKind::TreeTooLarge { bytes, max } => write!(f, "tree is {bytes} bytes; at most {max} allowed"),
            UiErrorKind::TooManyNodes => write!(f, "more than {MAX_NODES} nodes"),
            UiErrorKind::TooDeep => write!(f, "deeper than {MAX_DEPTH} levels"),
            UiErrorKind::TooManyHandlers => write!(f, "more than {MAX_HANDLERS} handlers"),
            UiErrorKind::TooManyRemoteImages => write!(f, "more than {MAX_REMOTE_IMAGE_URLS} distinct remote image URLs"),
            UiErrorKind::NotAnObject => f.write_str("node must be an object"),
            UiErrorKind::MissingType => f.write_str("node has no string `type`"),
            UiErrorKind::UnknownType(t) => write!(f, "unknown node type `{t}`"),
            UiErrorKind::RootNotPanel => f.write_str("the root node must be a `panel`"),
            UiErrorKind::PanelNotRoot => f.write_str("`panel` is allowed only as the root"),
            UiErrorKind::InvalidChild { parent, child } => write!(f, "`{parent}` cannot contain `{child}`"),
            UiErrorKind::ChildrenNotAllowed(t) => write!(f, "`{t}` cannot have children"),
            UiErrorKind::UnknownProp(p) => write!(f, "unknown prop `{p}`"),
            UiErrorKind::MissingProp(p) => write!(f, "missing required prop `{p}`"),
            UiErrorKind::InvalidProp { prop, reason } => write!(f, "invalid `{prop}`: {reason}"),
            UiErrorKind::StringTooLong { bytes, max } => write!(f, "string is {bytes} bytes; at most {max} allowed"),
            UiErrorKind::InvalidHandler(h) => write!(f, "invalid handler id `{h}` (expected `h:<n>`)"),
            UiErrorKind::DuplicateKey(k) => write!(f, "key `{k}` is used twice in the tree"),
            UiErrorKind::FocusableInCard => f.write_str("a card with onClick, actions or details must not contain focusable nodes"),
            UiErrorKind::UnknownReference(r) | UiErrorKind::InvalidTree(r) => write!(f, "{r}"),
        }
    }
}

/// A tree failed validation: where (RFC 6901 pointer into the tree) and why.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid UI tree at `{pointer}`: {kind}")]
pub struct UiError {
    /// JSON Pointer to the offending node or prop (`""` = root).
    pub pointer: String,
    /// What is wrong.
    pub kind: UiErrorKind,
}

/// Statistics of a valid tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TreeStats {
    /// Number of nodes.
    pub nodes: usize,
    /// Depth (root = 1).
    pub depth: usize,
    /// Number of handler props.
    pub handlers: usize,
    /// Compact JSON size in bytes: as `JSON.stringify` writes a plugin tree
    /// ([`crate::strict::js_json_len`]), as serde_json writes a delivered one.
    pub bytes: usize,
    /// Number of richText nodes.
    pub rich_texts: usize,
    /// Distinct remote image URLs.
    pub remote_images: usize,
}

// ---------------------------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------------------------

/// Which form of tree is validated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeForm<'a> {
    /// A plugin tree; with a context, `instructions` and `setting` references are checked too.
    Plugin(Option<&'a PluginContext>),
    /// A delivered tree (§6); `shim`: delivered to shim-l3 (secret `textField` values are `""`).
    Delivered {
        /// For shim-l3.
        shim: bool,
    },
}

/// Validate a plugin UI tree against every §6 rule that needs no plugin data. Fails on the first
/// problem found.
pub fn validate_tree(tree: &Value) -> Result<TreeStats, UiError> {
    validate(tree, TreeForm::Plugin(None))
}

/// Validate a plugin UI tree, including that `instructions` ids, their `steps` and `setting` keys
/// exist in `ctx` (hostd: [`crate::manifest::Manifest::tree_context`]).
pub fn validate_tree_with(tree: &Value, ctx: &PluginContext) -> Result<TreeStats, UiError> {
    validate(tree, TreeForm::Plugin(Some(ctx)))
}

/// Validate a delivered tree (what renderers receive).
pub fn validate_delivered(tree: &Value, shim: bool) -> Result<TreeStats, UiError> {
    validate(tree, TreeForm::Delivered { shim })
}

/// Validate a tree in the given form.
pub fn validate(tree: &Value, form: TreeForm<'_>) -> Result<TreeStats, UiError> {
    let delivered = matches!(form, TreeForm::Delivered { .. });
    // A plugin tree is measured as the plugin's `JSON.stringify` wrote it (the SDK checks the same
    // number), not as serde_json would re-serialise it (it writes some numbers differently); a
    // delivered tree is what hostd itself serialises for renderers.
    let bytes = if delivered { serde_json::to_vec(tree).map(|b| b.len()).unwrap_or(usize::MAX) } else { crate::strict::js_json_len(tree) };
    let hard_max = if delivered { MAX_DELIVERED_TREE_BYTES } else { MAX_TREE_BYTES_RICHTEXT };
    if bytes > hard_max {
        return Err(UiError { pointer: String::new(), kind: UiErrorKind::TreeTooLarge { bytes, max: hard_max } });
    }
    let mut v = Validator {
        stats: TreeStats { bytes, ..TreeStats::default() },
        form,
        keys: HashSet::new(),
        remote: HashSet::new(),
        formatted_prop: false,
    };
    v.node(tree, String::new(), 1, None)?;
    if !delivered {
        let max = if v.stats.rich_texts > 0 { MAX_TREE_BYTES_RICHTEXT } else { MAX_TREE_BYTES };
        if bytes > max {
            return Err(UiError { pointer: String::new(), kind: UiErrorKind::TreeTooLarge { bytes, max } });
        }
    }
    Ok(v.stats)
}

struct Validator<'a> {
    stats: TreeStats,
    form: TreeForm<'a>,
    keys: HashSet<String>,
    remote: HashSet<String>,
    /// The prop being checked is one hostd formats `date`/`number` into (delivered trees).
    formatted_prop: bool,
}

fn err<T>(pointer: &str, kind: UiErrorKind) -> Result<T, UiError> {
    Err(UiError { pointer: pointer.to_owned(), kind })
}

fn escape(key: &str) -> String {
    crate::strict::escape(key)
}

fn invalid(prop: &str, reason: impl Into<String>) -> UiErrorKind {
    UiErrorKind::InvalidProp { prop: prop.to_owned(), reason: reason.into() }
}

fn check_string(pointer: &str, s: &str, max: usize) -> Result<(), UiError> {
    if s.len() > max {
        return err(pointer, UiErrorKind::StringTooLong { bytes: s.len(), max });
    }
    Ok(())
}

/// What an image-rule value is.
pub(crate) enum ImgRef<'a> {
    Asset(&'a str),
    Data,
    DataRef,
    Remote,
}

/// Is `s` a `data-sha256:<64 lowercase hex>` reference (delivered trees, §6.4)?
pub fn is_data_ref(s: &str) -> bool {
    s.strip_prefix("data-sha256:").is_some_and(|h| crate::rules::is_lower_hex(h, 64))
}

/// The `data-sha256:` reference hostd puts in place of a data URL (§6.4).
pub fn data_ref(data_url: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("data-sha256:{}", hex::encode(Sha256::digest(data_url.as_bytes())))
}

fn float_int(v: &Value) -> Option<i64> {
    let n = v.as_f64()?;
    (v.is_number() && n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15).then_some(n as i64)
}

impl Validator<'_> {
    fn delivered(&self) -> bool {
        matches!(self.form, TreeForm::Delivered { .. })
    }

    fn max_string(&self) -> usize {
        if self.delivered() && self.formatted_prop {
            MAX_STRING_BYTES + MAX_FORMATTED_EXTRA_BYTES
        } else {
            MAX_STRING_BYTES
        }
    }

    /// Count a remote image URL toward [`MAX_REMOTE_IMAGE_URLS`].
    fn remote_image(&mut self, pointer: &str, url: &str) -> Result<(), UiError> {
        if self.remote.insert(url.to_owned()) {
            self.stats.remote_images += 1;
            if self.stats.remote_images > MAX_REMOTE_IMAGE_URLS {
                return err(pointer, UiErrorKind::TooManyRemoteImages);
            }
        }
        Ok(())
    }

    fn str_prop<'v>(&self, pp: &str, name: &str, v: &'v Value) -> Result<&'v str, UiError> {
        match v {
            Value::String(s) => {
                check_string(pp, s, self.max_string())?;
                Ok(s)
            }
            _ => err(pp, invalid(name, "must be a string")),
        }
    }

    fn chars_prop(&self, pp: &str, name: &str, v: &Value, min: usize, max: usize) -> Result<(), UiError> {
        let s = self.str_prop(pp, name, v)?;
        let n = crate::rules::char_len(s);
        if n < min || n > max {
            return err(pp, invalid(name, format!("must be {min} to {max} characters")));
        }
        Ok(())
    }

    fn handler(&mut self, pp: &str, name: &str, v: &Value) -> Result<(), UiError> {
        let Value::String(s) = v else {
            return err(pp, invalid(name, "must be a handler id string `h:<n>`"));
        };
        check_string(pp, s, MAX_STRING_BYTES)?;
        if !HandlerId::is_valid(s) {
            return err(pp, UiErrorKind::InvalidHandler(s.clone()));
        }
        self.stats.handlers += 1;
        if self.stats.handlers > MAX_HANDLERS {
            return err(pp, UiErrorKind::TooManyHandlers);
        }
        Ok(())
    }

    /// An image-rule value (`image.src`, `srcFull`, `video.poster`, gallery `thumb`/`full`/`poster`).
    fn image_src(&mut self, pp: &str, name: &str, v: &Value) -> Result<(), UiError> {
        let Value::String(s) = v else { return err(pp, invalid(name, "must be a string")) };
        match classify_image(s) {
            Some(ImgRef::Asset(path)) => {
                check_string(pp, s, MAX_STRING_BYTES)?;
                if !crate::rules::is_image_path(path) {
                    return err(pp, invalid(name, "asset must be a package path ending in .png, .jpg, .jpeg or .webp"));
                }
                Ok(())
            }
            Some(ImgRef::Data) => {
                check_string(pp, s, MAX_IMAGE_DATA_BYTES)?;
                if self.delivered() {
                    return err(pp, invalid(name, "delivered trees carry data-sha256: references, not data URLs"));
                }
                match data_image_payload(s) {
                    Some(b) if crate::rules::is_base64(b) => Ok(()),
                    Some(_) => err(pp, invalid(name, "data URL payload is not padded base64")),
                    None => err(pp, invalid(name, "data URL must be data:image/png|jpeg|webp;base64,…")),
                }
            }
            Some(ImgRef::DataRef) => {
                if !self.delivered() {
                    return err(pp, invalid(name, "data-sha256: references exist only in delivered trees"));
                }
                Ok(())
            }
            Some(ImgRef::Remote) => {
                check_string(pp, s, MAX_STRING_BYTES)?;
                crate::rules::check_media_url(s).map_err(|e| UiError { pointer: pp.to_owned(), kind: invalid(name, e) })?;
                self.remote_image(pp, s)
            }
            None => {
                check_string(pp, s, MAX_STRING_BYTES)?;
                err(pp, invalid(name, "must be `asset:<path>`, a data:image/png|jpeg|webp;base64 URL or an https:// URL"))
            }
        }
    }

    fn https_url(&self, pp: &str, name: &str, v: &Value) -> Result<(), UiError> {
        let s = self.str_prop(pp, name, v)?;
        crate::rules::check_media_url(s).map_err(|e| UiError { pointer: pp.to_owned(), kind: invalid(name, e) })
    }

    fn video_sources(&self, pp: &str, name: &str, v: &Value) -> Result<(), UiError> {
        let Some(items) = v.as_array() else { return err(pp, invalid(name, "must be an array")) };
        if items.is_empty() || items.len() > 8 {
            return err(pp, invalid(name, "must have 1 to 8 sources"));
        }
        for (i, it) in items.iter().enumerate() {
            let ip = format!("{pp}/{i}");
            let Some(o) = it.as_object() else { return err(&ip, invalid(name, "items must be objects")) };
            for k in o.keys() {
                if k != "url" && k != "type" {
                    return err(&format!("{ip}/{}", escape(k)), invalid(name, format!("unknown item field `{k}`")));
                }
            }
            let Some(url) = o.get("url") else { return err(&format!("{ip}/url"), invalid(name, "item is missing `url`")) };
            self.https_url(&format!("{ip}/url"), name, url)?;
            if let Some(t) = o.get("type") {
                let s = self.str_prop(&format!("{ip}/type"), name, t)?;
                if s.len() > 128 {
                    return err(&format!("{ip}/type"), invalid(name, "a MIME type of at most 128 bytes"));
                }
            }
        }
        Ok(())
    }

    /// `[{a: string|number, b: string}]` items (options, tabs, notches, chips); returns the
    /// first fields as JSON values.
    fn items(&self, pp: &str, name: &str, v: &Value, fields: [(&str, bool); 2]) -> Result<Vec<Value>, UiError> {
        let Some(items) = v.as_array() else { return err(pp, invalid(name, "must be an array")) };
        let mut firsts = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let ip = format!("{pp}/{i}");
            let Some(obj) = item.as_object() else { return err(&ip, invalid(name, "items must be objects")) };
            for k in obj.keys() {
                if !fields.iter().any(|(f, _)| f == k) {
                    return err(&format!("{ip}/{}", escape(k)), invalid(name, format!("unknown item field `{k}`")));
                }
            }
            for (field, numeric) in fields {
                let fp = format!("{ip}/{field}");
                match obj.get(field) {
                    None => return err(&fp, invalid(name, format!("item is missing `{field}`"))),
                    Some(Value::Number(_)) if numeric => {}
                    Some(Value::String(s)) if !numeric => check_string(&fp, s, self.max_string())?,
                    Some(_) => {
                        let want = if numeric { "a number" } else { "a string" };
                        return err(&fp, invalid(name, format!("item `{field}` must be {want}")));
                    }
                }
            }
            firsts.push(obj[fields[0].0].clone());
        }
        Ok(firsts)
    }

    fn unique_firsts(pp: &str, name: &str, firsts: &[Value], what: &str) -> Result<(), UiError> {
        let mut seen = HashSet::new();
        for (i, f) in firsts.iter().enumerate() {
            if !seen.insert(f.to_string()) {
                return err(&format!("{pp}/{i}/{what}"), invalid(name, format!("`{what}` values must be unique")));
            }
        }
        Ok(())
    }

    fn details(&self, pp: &str, v: &Value) -> Result<(), UiError> {
        let name = "details";
        let Some(o) = v.as_object() else { return err(pp, invalid(name, "must be an object {title, body, lines?}")) };
        for k in o.keys() {
            if !matches!(k.as_str(), "title" | "body" | "lines") {
                return err(&format!("{pp}/{}", escape(k)), invalid(name, format!("unknown field `{k}`")));
            }
        }
        let title = o.get("title").ok_or(()).or_else(|_| err(pp, invalid(name, "missing `title`")))?;
        self.chars_prop(&format!("{pp}/title"), name, title, 1, 80)?;
        let body = o.get("body").ok_or(()).or_else(|_| err(pp, invalid(name, "missing `body`")))?;
        let b = self.str_prop(&format!("{pp}/body"), name, body)?;
        if b.is_empty() {
            return err(&format!("{pp}/body"), invalid(name, "`body` must be 1 byte to 4 KiB"));
        }
        if let Some(lines) = o.get("lines") {
            let lp = format!("{pp}/lines");
            let Some(a) = lines.as_array() else { return err(&lp, invalid(name, "`lines` must be an array")) };
            if a.len() > 32 {
                return err(&lp, invalid(name, "at most 32 lines"));
            }
            for (i, l) in a.iter().enumerate() {
                self.chars_prop(&format!("{lp}/{i}"), name, l, 0, 200)?;
            }
        }
        Ok(())
    }

    fn actions(&mut self, pp: &str, v: &Value) -> Result<(), UiError> {
        let name = "actions";
        let Some(o) = v.as_object() else { return err(pp, invalid(name, "must be an object {secondary?, options?}")) };
        if o.is_empty() {
            return err(pp, invalid(name, "needs `secondary` or `options`"));
        }
        for (k, a) in o {
            let ap = format!("{pp}/{}", escape(k));
            if k != "secondary" && k != "options" {
                return err(&ap, invalid(name, format!("unknown action `{k}`")));
            }
            let Some(ao) = a.as_object() else { return err(&ap, invalid(name, "an action is {label, handler}")) };
            for f in ao.keys() {
                if f != "label" && f != "handler" {
                    return err(&format!("{ap}/{}", escape(f)), invalid(name, format!("unknown field `{f}`")));
                }
            }
            let label = ao.get("label").ok_or(()).or_else(|_| err(&ap, invalid(name, "missing `label`")))?;
            self.chars_prop(&format!("{ap}/label"), name, label, 1, 32)?;
            let h = ao.get("handler").ok_or(()).or_else(|_| err(&ap, invalid(name, "missing `handler`")))?;
            self.handler(&format!("{ap}/handler"), name, h)?;
        }
        Ok(())
    }

    fn gallery(&mut self, pp: &str, v: &Value) -> Result<usize, UiError> {
        let name = "items";
        let Some(items) = v.as_array() else { return err(pp, invalid(name, "must be an array")) };
        if items.is_empty() || items.len() > MAX_GALLERY_ITEMS {
            return err(pp, invalid(name, "must have 1 to 64 items"));
        }
        let mut keys = HashSet::new();
        for (i, it) in items.iter().enumerate() {
            let ip = format!("{pp}/{i}");
            let Some(o) = it.as_object() else { return err(&ip, invalid(name, "items must be objects")) };
            let kind = o.get("kind").and_then(Value::as_str);
            let allowed: &[&str] = match kind {
                Some("image") => &["kind", "key", "thumb", "full", "title"],
                Some("video") => &["kind", "key", "thumb", "poster", "sources", "dash", "title"],
                _ => return err(&format!("{ip}/kind"), invalid(name, "`kind` must be \"image\" or \"video\"")),
            };
            for k in o.keys() {
                if !allowed.contains(&k.as_str()) {
                    return err(&format!("{ip}/{}", escape(k)), invalid(name, format!("unknown item field `{k}`")));
                }
            }
            let required: &[&str] = if kind == Some("image") { &["key", "thumb", "full"] } else { &["key", "thumb", "poster", "sources"] };
            for r in required {
                if !o.contains_key(*r) {
                    return err(&format!("{ip}/{r}"), invalid(name, format!("item is missing `{r}`")));
                }
            }
            let key = self.str_prop(&format!("{ip}/key"), name, &o["key"])?;
            if !keys.insert(key.to_owned()) {
                return err(&format!("{ip}/key"), invalid(name, "item keys must be unique"));
            }
            for f in ["thumb", "full", "poster"] {
                if let Some(x) = o.get(f) {
                    self.image_src(&format!("{ip}/{f}"), name, x)?;
                }
            }
            if let Some(s) = o.get("sources") {
                self.video_sources(&format!("{ip}/sources"), name, s)?;
            }
            if let Some(d) = o.get("dash") {
                self.https_url(&format!("{ip}/dash"), name, d)?;
            }
            if let Some(t) = o.get("title") {
                self.str_prop(&format!("{ip}/title"), name, t)?;
            }
        }
        Ok(items.len())
    }

    fn prop(&mut self, pp: &str, spec: &PropSpec, v: &Value) -> Result<(), UiError> {
        let name = spec.name;
        match spec.kind {
            PropKind::Str => self.str_prop(pp, name, v).map(|_| ()),
            PropKind::Chars(min, max) => self.chars_prop(pp, name, v, min, max),
            PropKind::Bool => match v {
                Value::Bool(_) => Ok(()),
                _ => err(pp, invalid(name, "must be a boolean")),
            },
            PropKind::Handler => self.handler(pp, name, v),
            PropKind::Number => match v {
                Value::Number(_) => Ok(()),
                _ => err(pp, invalid(name, "must be a number")),
            },
            PropKind::Step => match v.as_f64() {
                Some(n) if v.is_number() && n > 0.0 => Ok(()),
                _ => err(pp, invalid(name, "must be a number greater than 0")),
            },
            PropKind::Dimension => match v.as_f64() {
                Some(n) if v.is_number() && (1.0..=4096.0).contains(&n) => Ok(()),
                _ => err(pp, invalid(name, "must be 1 to 4096 logical pixels")),
            },
            PropKind::Enum(allowed) => match v {
                Value::String(s) if allowed.contains(&s.as_str()) => Ok(()),
                _ => err(pp, invalid(name, format!("must be one of {}", allowed.join(", ")))),
            },
            // JSON Schema `integer` accepts integral floats such as `2.0`; so do we.
            PropKind::Gap => match float_int(v) {
                Some(n) if (0..=4).contains(&n) => Ok(()),
                _ => err(pp, invalid(name, "must be an integer from 0 to 4")),
            },
            PropKind::Int(lo, hi) => match float_int(v) {
                Some(n) if (lo..=hi).contains(&n) => Ok(()),
                _ => err(pp, invalid(name, format!("must be an integer from {lo} to {hi}"))),
            },
            PropKind::Chunk => match float_int(v) {
                Some(n) if n == 0 || (80..=2000).contains(&n) => Ok(()),
                _ => err(pp, invalid(name, "must be 0 or an integer from 80 to 2000")),
            },
            PropKind::Date => match float_int(v) {
                Some(n) if (0..=MAX_DATE).contains(&n) => Ok(()),
                _ => err(pp, invalid(name, "must be integer Unix seconds from 0 to 253402300799")),
            },
            PropKind::ProgressValue => match v {
                Value::Null => Ok(()),
                Value::Number(n) if n.as_f64().is_some_and(|x| (0.0..=1.0).contains(&x)) => Ok(()),
                _ => err(pp, invalid(name, "must be a number from 0 to 1, or null for busy")),
            },
            PropKind::ImageSrc => self.image_src(pp, name, v),
            PropKind::HttpsUrl => self.https_url(pp, name, v),
            PropKind::Icon => {
                let s = self.str_prop(pp, name, v)?;
                let ok = ICONS.contains(&s) || s.strip_prefix("asset:").is_some_and(crate::rules::is_image_path);
                if ok {
                    Ok(())
                } else {
                    err(pp, invalid(name, "must be an icon name from §6.7 or an asset: path to a png, jpg, jpeg or webp"))
                }
            }
            PropKind::Aspect => {
                let s = self.str_prop(pp, name, v)?;
                let part = |p: &str| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()) && !p.starts_with('0');
                match s.split_once(':') {
                    Some((a, b)) if part(a) && part(b) => Ok(()),
                    _ => err(pp, invalid(name, "must look like 16:9 (^[1-9][0-9]{0,2}:[1-9][0-9]{0,2}$)")),
                }
            }
            PropKind::Options => {
                let firsts = self.items(pp, name, v, [("value", false), ("label", false)])?;
                if firsts.is_empty() || firsts.len() > 64 {
                    return err(pp, invalid(name, "must have 1 to 64 options"));
                }
                Self::unique_firsts(pp, name, &firsts, "value")
            }
            PropKind::ChipOptions => {
                let firsts = self.items(pp, name, v, [("value", false), ("label", false)])?;
                if firsts.is_empty() || firsts.len() > 12 {
                    return err(pp, invalid(name, "must have 1 to 12 options"));
                }
                Self::unique_firsts(pp, name, &firsts, "value")?;
                for (i, it) in v.as_array().into_iter().flatten().enumerate() {
                    self.chars_prop(&format!("{pp}/{i}/label"), name, &it["label"], 1, 32)?;
                }
                Ok(())
            }
            PropKind::Notches => {
                let firsts = self.items(pp, name, v, [("value", true), ("label", false)])?;
                if firsts.len() > 32 {
                    return err(pp, invalid(name, "at most 32 notches"));
                }
                Ok(())
            }
            PropKind::Tabs => {
                let firsts = self.items(pp, name, v, [("id", false), ("label", false)])?;
                if firsts.is_empty() || firsts.len() > 12 {
                    return err(pp, invalid(name, "must have 1 to 12 tabs"));
                }
                Self::unique_firsts(pp, name, &firsts, "id")
            }
            PropKind::TagItems => {
                let Some(items) = v.as_array() else { return err(pp, invalid(name, "must be an array of strings")) };
                if items.is_empty() || items.len() > 64 {
                    return err(pp, invalid(name, "must have 1 to 64 items"));
                }
                for (i, it) in items.iter().enumerate() {
                    self.chars_prop(&format!("{pp}/{i}"), name, it, 1, 64)?;
                }
                Ok(())
            }
            PropKind::Details => self.details(pp, v),
            PropKind::Actions => self.actions(pp, v),
            PropKind::InstructionId | PropKind::SettingKey => self.str_prop(pp, name, v).map(|_| ()),
            PropKind::SettingValue => match v {
                Value::Bool(_) | Value::Number(_) => Ok(()),
                Value::String(s) => check_string(pp, s, self.max_string()),
                _ => err(pp, invalid(name, "must be a boolean, a number or a string")),
            },
            PropKind::Steps => {
                let Some(items) = v.as_array() else { return err(pp, invalid(name, "must be an array of step indexes")) };
                if items.is_empty() || items.len() > 12 {
                    return err(pp, invalid(name, "must have 1 to 12 step indexes"));
                }
                let mut seen = HashSet::new();
                for (i, it) in items.iter().enumerate() {
                    match float_int(it) {
                        Some(n) if (0..12).contains(&n) && seen.insert(n) => {}
                        Some(n) if (0..12).contains(&n) => return err(&format!("{pp}/{i}"), invalid(name, "step indexes must be unique")),
                        _ => return err(&format!("{pp}/{i}"), invalid(name, "a 0-based step index from 0 to 11")),
                    }
                }
                Ok(())
            }
            PropKind::VideoSources => self.video_sources(pp, name, v),
            PropKind::Html => {
                let Value::String(s) = v else { return err(pp, invalid(name, "must be a string")) };
                check_string(pp, s, MAX_RICHTEXT_HTML_BYTES)?;
                if s.is_empty() {
                    return err(pp, invalid(name, "must be 1 byte to 256 KiB"));
                }
                Ok(())
            }
            PropKind::GalleryItems => self.gallery(pp, v).map(|_| ()),
        }
    }

    /// The props of `ty` in this form (delivered richText and formatted nodes differ).
    fn specs(&self, ty: NodeType) -> Vec<PropSpec> {
        let base = ty.props();
        if !self.delivered() {
            return base.to_vec();
        }
        match ty {
            NodeType::RichText => vec![
                PropSpec { name: "chunk", kind: PropKind::Chunk, required: true },
                PropSpec { name: "clamp", kind: PropKind::Int(1, 50), required: false },
                PropSpec { name: "doc", kind: PropKind::Str, required: true },
            ],
            NodeType::Text => {
                let mut v: Vec<PropSpec> = base.iter().filter(|p| !matches!(p.name, "date" | "dateStyle" | "number")).copied().collect();
                if let Some(t) = v.iter_mut().find(|p| p.name == "text") {
                    t.required = true;
                }
                v
            }
            NodeType::ListItem | NodeType::Field => {
                base.iter().filter(|p| !matches!(p.name, "date" | "dateStyle" | "number")).copied().collect()
            }
            // Expanded by hostd (§6.2); which of these a node needs depends on `control`
            // (checked in `cross_checks`).
            NodeType::Setting => {
                let o = |name, kind| PropSpec { name, kind, required: false };
                let mut v = base.to_vec();
                v.extend([
                    o("label", PropKind::Chars(1, 64)),
                    o("control", PropKind::Enum(SETTING_CONTROLS)),
                    o("value", PropKind::SettingValue),
                    o("min", PropKind::Number),
                    o("max", PropKind::Number),
                    o("step", PropKind::Step),
                    o("options", PropKind::Options),
                    o("homeOnly", PropKind::Bool),
                ]);
                v
            }
            _ => base.to_vec(),
        }
    }

    fn node(&mut self, v: &Value, pointer: String, depth: usize, parent: Option<NodeType>) -> Result<(), UiError> {
        let Some(obj) = v.as_object() else {
            return err(&pointer, UiErrorKind::NotAnObject);
        };
        self.stats.nodes += 1;
        if self.stats.nodes > MAX_NODES {
            return err(&pointer, UiErrorKind::TooManyNodes);
        }
        if depth > MAX_DEPTH {
            return err(&pointer, UiErrorKind::TooDeep);
        }
        self.stats.depth = self.stats.depth.max(depth);

        let Some(Value::String(ty)) = obj.get("type") else {
            return err(&pointer, UiErrorKind::MissingType);
        };
        let Some(ty) = NodeType::from_name(ty) else {
            check_string(&format!("{pointer}/type"), ty, MAX_STRING_BYTES)?;
            return err(&pointer, UiErrorKind::UnknownType(ty.clone()));
        };
        match (parent, ty) {
            (None, NodeType::Panel) => {}
            (None, _) => return err(&pointer, UiErrorKind::RootNotPanel),
            (Some(_), NodeType::Panel) => return err(&pointer, UiErrorKind::PanelNotRoot),
            (Some(NodeType::List), child) if child != NodeType::ListItem => {
                return err(&pointer, UiErrorKind::InvalidChild { parent: NodeType::List, child });
            }
            _ => {}
        }
        if ty == NodeType::RichText {
            self.stats.rich_texts += 1;
        }

        let specs = self.specs(ty);
        for (k, pv) in obj {
            let pp = format!("{pointer}/{}", escape(k));
            match k.as_str() {
                "type" | "children" => {}
                // `setting` nodes have a `key` prop (the setting key), and no node key.
                "key" if ty != NodeType::Setting => {
                    let Value::String(s) = pv else { return err(&pp, invalid("key", "must be a string")) };
                    check_string(&pp, s, MAX_STRING_BYTES)?;
                    if !self.keys.insert(s.clone()) {
                        return err(&pp, UiErrorKind::DuplicateKey(s.clone()));
                    }
                }
                "doc" if self.delivered() && ty == NodeType::RichText => {
                    let (_, refs) = richtext::validate_doc_refs(pv)
                        .map_err(|e| UiError { pointer: format!("{pp}{}", e.pointer), kind: invalid("doc", e.reason) })?;
                    for (ip, url) in &refs.images {
                        self.remote_image(&format!("{pp}{ip}"), url)?;
                    }
                }
                _ => {
                    let Some(spec) = specs.iter().find(|s| s.name == k) else {
                        return err(&pp, UiErrorKind::UnknownProp(k.clone()));
                    };
                    self.formatted_prop = matches!(
                        (ty, k.as_str()),
                        (NodeType::Text, "text") | (NodeType::ListItem, "description") | (NodeType::Field, "value")
                    );
                    let r = self.prop(&pp, spec, pv);
                    self.formatted_prop = false;
                    r?;
                }
            }
        }
        for spec in specs.iter().filter(|s| s.required) {
            if !obj.contains_key(spec.name) {
                return err(&pointer, UiErrorKind::MissingProp(spec.name));
            }
        }
        self.cross_checks(ty, obj, &pointer)?;

        if let Some(children) = obj.get("children") {
            let cp = format!("{pointer}/children");
            let Some(children) = children.as_array() else {
                return err(&cp, invalid("children", "must be an array"));
            };
            if !children.is_empty() && !ty.has_children() {
                return err(&cp, UiErrorKind::ChildrenNotAllowed(ty));
            }
            for (i, child) in children.iter().enumerate() {
                self.node(child, format!("{cp}/{i}"), depth + 1, Some(ty))?;
            }
            if ty == NodeType::Card && card_is_interactive(obj) {
                if let Some(i) = children.iter().position(contains_focusable) {
                    return err(&format!("{cp}/{i}"), UiErrorKind::FocusableInCard);
                }
            }
        }
        Ok(())
    }

    fn cross_checks(&self, ty: NodeType, obj: &Map<String, Value>, pointer: &str) -> Result<(), UiError> {
        let at = |p: &str| format!("{pointer}/{p}");
        let num = |k: &str| obj.get(k).and_then(Value::as_f64);
        let s = |k: &str| obj.get(k).and_then(Value::as_str);
        if (ty.requires_key() || (ty == NodeType::Section && obj.get("collapsible") == Some(&Value::Bool(true))))
            && !obj.contains_key("key")
        {
            return err(pointer, UiErrorKind::MissingProp("key"));
        }
        if obj.contains_key("details") && obj.get("actions").is_some_and(|a| a.get("options").is_some()) {
            return err(&at("details"), invalid("details", "a node with details must not also have actions.options"));
        }
        if obj.contains_key("dateStyle") && !obj.contains_key("date") {
            return err(&at("dateStyle"), invalid("dateStyle", "needs `date`"));
        }
        let formatted = |host: &str, required: bool| -> Result<(), UiError> {
            let has_date = obj.contains_key("date");
            let has_num = obj.contains_key("number");
            if has_date && has_num {
                return err(&at("number"), invalid("number", "`date` and `number` exclude each other"));
            }
            if required && !obj.contains_key(host) && !has_date && !has_num {
                return err(pointer, invalid(host, format!("needs at least one of `{host}`, `date`, `number`")));
            }
            if has_date || has_num {
                if let Some(t) = s(host) {
                    if t.matches("{}").count() != 1 {
                        return err(&at(host), invalid(host, "with `date` or `number`, must contain `{}` exactly once"));
                    }
                }
            }
            Ok(())
        };
        match ty {
            NodeType::Text => formatted("text", true)?,
            NodeType::ListItem => formatted("description", false)?,
            NodeType::Field => formatted("value", true)?,
            NodeType::Slider => {
                if let (Some(min), Some(max)) = (num("min"), num("max")) {
                    if min >= max {
                        return err(&at("max"), invalid("max", "must be greater than `min`"));
                    }
                    if let Some(v) = num("value") {
                        if v < min || v > max {
                            return err(&at("value"), invalid("value", "must be within [min, max]"));
                        }
                    }
                    for (i, n) in obj.get("notches").and_then(Value::as_array).into_iter().flatten().enumerate() {
                        if n.get("value").and_then(Value::as_f64).is_some_and(|x| x < min || x > max) {
                            return err(&format!("{pointer}/notches/{i}/value"), invalid("notches", "values must be within [min, max]"));
                        }
                    }
                }
            }
            NodeType::Select | NodeType::Chips => {
                let value = s("value");
                let ok = obj
                    .get("options")
                    .and_then(Value::as_array)
                    .is_some_and(|o| o.iter().any(|x| x.get("value").and_then(Value::as_str) == value));
                if !ok {
                    return err(&at("value"), invalid("value", "must be one of the option values"));
                }
            }
            NodeType::Tabs => {
                let value = s("value");
                let ok = obj
                    .get("tabs")
                    .and_then(Value::as_array)
                    .is_some_and(|o| o.iter().any(|x| x.get("id").and_then(Value::as_str) == value));
                if !ok {
                    return err(&at("value"), invalid("value", "must be one of the tab ids"));
                }
            }
            NodeType::Image => {
                if obj.contains_key("size") && (obj.contains_key("width") || obj.contains_key("height")) {
                    return err(&at("size"), invalid("size", "`size` and `width`/`height` exclude each other"));
                }
            }
            NodeType::Code => {
                if obj.get("copy") != Some(&Value::Bool(false)) {
                    if let Some(t) = s("text") {
                        let bad = t.chars().any(|c| (c.is_control() && c != '\n' && c != '\t') || is_format_char(c));
                        if bad {
                            return err(
                                &at("text"),
                                invalid("text", "with copy, must not contain control (other than LF and TAB) or format characters"),
                            );
                        }
                    }
                }
            }
            NodeType::MediaGallery => {
                let n = obj.get("items").and_then(Value::as_array).map_or(0, Vec::len);
                if let Some(i) = obj.get("startIndex").and_then(float_int) {
                    if i as usize >= n {
                        return err(&at("startIndex"), invalid("startIndex", "must be a valid item index"));
                    }
                }
            }
            NodeType::TextField => {
                if matches!(self.form, TreeForm::Delivered { shim: true })
                    && obj.get("secret") == Some(&Value::Bool(true))
                    && s("value") != Some("")
                {
                    return err(&at("value"), invalid("value", "secret values are never sent to shim-l3"));
                }
            }
            NodeType::Instructions => {
                if let TreeForm::Plugin(Some(ctx)) = self.form {
                    let id = s("id").unwrap_or_default();
                    let Some((_, n)) = ctx.instructions.iter().find(|(i, _)| i == id) else {
                        return err(&at("id"), UiErrorKind::UnknownReference(format!("`{id}` is not one of the plugin's instructions")));
                    };
                    for (i, st) in obj.get("steps").and_then(Value::as_array).into_iter().flatten().enumerate() {
                        if float_int(st).is_some_and(|x| x as usize >= *n) {
                            return err(
                                &format!("{pointer}/steps/{i}"),
                                UiErrorKind::UnknownReference(format!("instruction `{id}` has {n} steps")),
                            );
                        }
                    }
                }
            }
            NodeType::Setting => {
                if let TreeForm::Plugin(Some(ctx)) = self.form {
                    let key = s("key").unwrap_or_default();
                    if !ctx.settings.iter().any(|k| k == key) {
                        return err(&at("key"), UiErrorKind::UnknownReference(format!("`{key}` is not one of the plugin's settings")));
                    }
                }
                if self.delivered() {
                    delivered_setting_checks(obj, pointer)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// The rules of an expanded delivered `setting` (§6.2), after its props' own checks. Without
/// `control` the node is the bare `{type, key}`. With it: no prop of another control (in
/// [`SETTING_EXPANDED_PROPS`] order), then `label`, `value` and the control's props are required,
/// `value` has the control's type, a slider has `min` < `max` and a value within them, a select's
/// value is one of its `options`, and `homeOnly` belongs to toggles only. Last, what the manifest
/// rules for settings (§3.2) guarantee of anything hostd fills in: the `key` is a setting key,
/// the `label` and each option's `value` and `label` are 1–64 characters of text, and a text
/// setting's value is at most 1,024 characters of text (text: no control characters; a
/// non-empty one not blank).
fn delivered_setting_checks(obj: &Map<String, Value>, pointer: &str) -> Result<(), UiError> {
    let at = |p: &str| format!("{pointer}/{p}");
    let Some(control) = obj.get("control").and_then(Value::as_str) else {
        if let Some(k) = SETTING_EXPANDED_PROPS.iter().copied().find(|k| obj.contains_key(*k)) {
            return err(&at(k), invalid(k, "an expanded setting needs `control`"));
        }
        return Ok(());
    };
    let (own, want): (&[&'static str], &str) = match control {
        "toggle" => (&["homeOnly"], "a boolean"),
        "slider" => (&["max", "min", "step"], "a number"),
        "select" => (&["options"], "one of the option values"),
        _ => (&[], "a string"),
    };
    for k in SETTING_EXPANDED_PROPS.iter().copied() {
        if obj.contains_key(k) && !matches!(k, "control" | "label" | "value") && !own.contains(&k) {
            return err(&at(k), invalid(k, format!("not a prop of a {control} setting")));
        }
    }
    for k in ["label", "value"].into_iter().chain(own.iter().copied().filter(|k| *k != "homeOnly")) {
        if !obj.contains_key(k) {
            return err(pointer, UiErrorKind::MissingProp(k));
        }
    }
    let value = &obj["value"];
    let fits = match control {
        "toggle" => value.is_boolean(),
        "slider" => value.is_number(),
        _ => value.is_string(),
    };
    if !fits {
        return err(&at("value"), invalid("value", format!("a {control} setting's value is {want}")));
    }
    let num = |k: &str| obj.get(k).and_then(Value::as_f64);
    if let (Some(min), Some(max), Some(v)) = (num("min"), num("max"), num("value")) {
        if min >= max {
            return err(&at("max"), invalid("max", "must be greater than `min`"));
        }
        if v < min || v > max {
            return err(&at("value"), invalid("value", "must be within [min, max]"));
        }
    }
    if control == "select" {
        let v = value.as_str();
        let ok =
            obj.get("options").and_then(Value::as_array).is_some_and(|o| o.iter().any(|x| x.get("value").and_then(Value::as_str) == v));
        if !ok {
            return err(&at("value"), invalid("value", "must be one of the option values"));
        }
    }
    let text = |p: &str, name: &'static str, v: &Value, min: usize, max: usize| match v.as_str() {
        Some(s) => crate::rules::check_text(s, min, max).or_else(|reason| err(p, invalid(name, reason))),
        None => err(p, invalid(name, "must be a string")),
    };
    if !obj.get("key").and_then(Value::as_str).is_some_and(crate::rules::is_setting_key) {
        return err(&at("key"), invalid("key", "must be a setting key (^[a-zA-Z][a-zA-Z0-9_]{0,31}$)"));
    }
    text(&at("label"), "label", &obj["label"], 1, crate::manifest::MAX_TITLE_CHARS)?;
    if control == "select" {
        for (i, o) in obj["options"].as_array().into_iter().flatten().enumerate() {
            for f in ["value", "label"] {
                text(&format!("{pointer}/options/{i}/{f}"), "options", &o[f], 1, crate::manifest::MAX_TITLE_CHARS)?;
            }
        }
    }
    if control == "text" {
        text(&at("value"), "value", value, 0, crate::manifest::MAX_TEXT_SETTING_CHARS)?;
    }
    Ok(())
}

/// General_Category Cf (format characters), from the generated Unicode tables.
pub(crate) fn is_format_char(c: char) -> bool {
    crate::rules::is_format(c)
}

/// The payload of a `data:image/png|jpeg|webp;base64,` URL.
fn data_image_payload(s: &str) -> Option<&str> {
    ["png", "jpeg", "webp"].iter().find_map(|m| s.strip_prefix("data:image/")?.strip_prefix(m)?.strip_prefix(";base64,"))
}

/// Is `s` a `data:` URL within `image.src`'s rules (§6.2)?
pub(crate) fn is_data_image(s: &str) -> bool {
    s.len() <= MAX_IMAGE_DATA_BYTES && data_image_payload(s).is_some_and(crate::rules::is_base64)
}

pub(crate) fn classify_image(s: &str) -> Option<ImgRef<'_>> {
    if let Some(p) = s.strip_prefix("asset:") {
        Some(ImgRef::Asset(p))
    } else if s.starts_with("data:image/") {
        Some(ImgRef::Data)
    } else if is_data_ref(s) {
        Some(ImgRef::DataRef)
    } else if s.starts_with("https://") {
        Some(ImgRef::Remote)
    } else {
        None
    }
}

fn card_is_interactive(o: &Map<String, Value>) -> bool {
    o.contains_key("onClick") || o.contains_key("actions") || o.contains_key("details")
}

/// Is this JSON node focusable (§6.1 "focusable" column)? Its children are not considered.
pub fn is_focusable_node(v: &Value) -> bool {
    let Some(o) = v.as_object() else { return false };
    let flag = |k: &str| o.get(k) == Some(&Value::Bool(true));
    match o.get("type").and_then(Value::as_str).and_then(NodeType::from_name) {
        Some(NodeType::Button) => !flag("disabled"),
        Some(
            NodeType::Toggle
            | NodeType::Slider
            | NodeType::Select
            | NodeType::TextField
            | NodeType::Tabs
            | NodeType::Instructions
            | NodeType::Setting
            | NodeType::Video
            | NodeType::MediaGallery
            | NodeType::Chips,
        ) => true,
        Some(NodeType::Section) => flag("collapsible"),
        Some(NodeType::Text | NodeType::Callout) => flag("focusStop"),
        Some(NodeType::Image) => flag("zoomable"),
        Some(NodeType::ListItem) => o.contains_key("onClick") || o.contains_key("details") || o.contains_key("actions"),
        Some(NodeType::Code) => o.get("copy") != Some(&Value::Bool(false)),
        Some(NodeType::RichText) => o.contains_key("clamp") || o.get("chunk").and_then(Value::as_f64).is_none_or(|c| c != 0.0),
        Some(NodeType::Card) => card_is_interactive(o),
        _ => false,
    }
}

/// Does this node or any descendant focus?
pub fn contains_focusable(v: &Value) -> bool {
    is_focusable_node(v) || v.get("children").and_then(Value::as_array).is_some_and(|c| c.iter().any(contains_focusable))
}

/// Convenience: the `type` of a JSON node, if it is a known one.
pub fn node_type_of(v: &Value) -> Option<NodeType> {
    v.get("type").and_then(Value::as_str).and_then(NodeType::from_name)
}

/// Collect all handler ids in a (valid or not) tree, in document order (`actions` handlers
/// included).
pub fn handler_ids(tree: &Value) -> Vec<HandlerId> {
    fn walk(v: &Value, out: &mut Vec<HandlerId>, depth: usize) {
        let Some(obj) = v.as_object() else { return };
        if depth > MAX_DEPTH {
            return;
        }
        for (k, pv) in obj {
            if HANDLER_PROPS.contains(&k.as_str()) {
                if let Some(h) = pv.as_str().and_then(|s| s.parse().ok()) {
                    out.push(h);
                }
            }
            if k == "actions" {
                for a in pv.as_object().into_iter().flat_map(|m| m.values()) {
                    if let Some(h) = a.get("handler").and_then(Value::as_str).and_then(|s| s.parse().ok()) {
                        out.push(h);
                    }
                }
            }
        }
        if let Some(children) = obj.get("children").and_then(Value::as_array) {
            for c in children {
                walk(c, out, depth + 1);
            }
        }
    }
    let mut out = Vec::new();
    walk(tree, &mut out, 1);
    out
}

/// Every `setting` key and `richText`/`doc` link in a delivered tree (what `ui.setting` and
/// `link.open` are checked against, §8.2).
pub fn delivered_references(tree: &Value) -> (Vec<String>, Vec<String>) {
    fn walk(v: &Value, settings: &mut Vec<String>, links: &mut Vec<String>, depth: usize) {
        let Some(obj) = v.as_object() else { return };
        if depth > MAX_DEPTH {
            return;
        }
        match obj.get("type").and_then(Value::as_str) {
            Some("setting") => settings.extend(obj.get("key").and_then(Value::as_str).map(str::to_owned)),
            Some("richText") => {
                if let Some(doc) = obj.get("doc") {
                    if let Ok((_, l)) = richtext::validate_doc_links(doc) {
                        links.extend(l);
                    }
                }
            }
            _ => {}
        }
        for c in obj.get("children").and_then(Value::as_array).into_iter().flatten() {
            walk(c, settings, links, depth + 1);
        }
    }
    let (mut s, mut l) = (Vec::new(), Vec::new());
    walk(tree, &mut s, &mut l, 1);
    (s, l)
}

/// Replace `{}` in `template` with `formatted` (§6.2: with `text` present as well, the formatted
/// `date`/`number` replaces the single `{}`; without it, the formatted value is the text).
pub fn fill_placeholder(template: Option<&str>, formatted: &str) -> String {
    match template {
        Some(t) => t.replacen("{}", formatted, 1),
        None => formatted.to_owned(),
    }
}

/// Build a `{type: …}` node object (helper for hosts that synthesize trees, e.g. error cards).
pub fn node_object(ty: NodeType, props: &[(&str, Value)], children: Vec<Value>) -> Value {
    let mut m = Map::new();
    m.insert("type".into(), Value::String(ty.as_str().into()));
    for (k, v) in props {
        m.insert((*k).to_owned(), v.clone());
    }
    if !children.is_empty() {
        m.insert("children".into(), Value::Array(children));
    }
    Value::Object(m)
}

/// The error card the host draws instead of an invalid tree (§6.3): the plugin name and the first
/// error's JSON pointer.
pub fn error_card(plugin_name: &str, error: &UiError) -> Value {
    let mut msg = error.to_string();
    if msg.len() > MAX_STRING_BYTES {
        let mut end = MAX_STRING_BYTES;
        while !msg.is_char_boundary(end) {
            end -= 1;
        }
        msg.truncate(end);
    }
    let mut title: String = plugin_name.chars().take(256).collect();
    while title.len() > MAX_STRING_BYTES {
        title.pop();
    }
    node_object(
        NodeType::Panel,
        &[("title", Value::String(title))],
        vec![
            node_object(NodeType::Badge, &[("text", "Error".into()), ("tone", "bad".into())], vec![]),
            node_object(NodeType::Text, &[("text", Value::String(msg)), ("variant", "mono".into()), ("wrap", true.into())], vec![]),
        ],
    )
}

#[cfg(test)]
mod tests;
