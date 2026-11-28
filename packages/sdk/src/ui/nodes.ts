// SPDX-License-Identifier: MIT
/**
 * UI tree node types (SPEC §6, host API 1.1.0: v1 nodes plus Phase A and Phase B).
 *
 * Three families:
 * - `*Node`: what builders, components and JSX produce. Handler props are functions.
 * - `Wire*`: what goes over the protocol. Handler props are `"h:<n>"` ids.
 * - `*Props` (see `props.ts`): what builders and JSX accept.
 */

/** Value of a `key` prop (stringified on the node). Renderers restore focus by key. */
export type Key = string | number;

/** Wire id of a handler, `"h:<n>"`. */
export type HandlerId = `h:${number}`;

/** `asset:<path>` reference to a file inside the plugin package (see `asset()`). */
export type AssetRef = `asset:${string}`;

export type ClickHandler = () => void | Promise<void>;
export type ValueHandler<V> = (value: V) => void | Promise<void>;

export type Gap = 0 | 1 | 2 | 3 | 4;
export type Align = "start" | "center" | "end";
export type TextVariant = "body" | "caption" | "heading" | "mono" | "muted";
/** `tone` of text, badge, progress, listItem, callout and card (default neutral). */
export type Tone = "neutral" | "good" | "warn" | "bad";
/** @deprecated Use {@link Tone}. */
export type BadgeTone = Tone;
export type ButtonVariant = "primary" | "secondary" | "danger";
/** `dateStyle` (default medium): en `11/27/26`, `Nov 27, 2026`, `November 27, 2026`. */
export type DateStyle = "short" | "medium" | "long";

/** The icon names of SPEC §6.7 (drawn in the node's text colour; plugins cannot supply SVG). */
export const ICON_NAMES = [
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
] as const;

export type IconName = (typeof ICON_NAMES)[number];

/** `icon` (button, listItem, badge, text): a §6.7 name or `asset("…png|jpg|jpeg|webp")`. */
export type Icon = IconName | AssetRef;

/**
 * An image source (`image.src`, `srcFull`, `video.poster`, gallery `thumb`/`full`/`poster`):
 * `asset("…png|jpg|jpeg|webp")`, `data:image/png|jpeg|webp;base64,…` (≤ 256 KiB), or an `https://`
 * URL (≤ 2,048 bytes, no userinfo or port) on a host in the manifest's `media.images`.
 */
export type ImageSource = AssetRef | `data:image/${"png" | "jpeg" | "webp"};base64,${string}` | `https://${string}`;

export interface SelectOption {
  value: string;
  label: string;
}

export interface SliderNotch {
  value: number;
  label: string;
}

export interface TabSpec {
  id: string;
  label: string;
}

/** A `chips` option: label 1–32 chars. */
export interface ChipOption {
  value: string;
  label: string;
}

/** `details` (Phase A): Y opens a host-drawn dialog with this text (§5.3 dialog limits). */
export interface Details {
  /** 1–80 chars. */
  title: string;
  /** 1 B–4 KiB. */
  body: string;
  /** ≤ 32 lines of ≤ 200 chars. */
  lines?: string[];
}

/** One of `actions` (Phase A): a labelled handler bound to X (`secondary`) or Y (`options`). */
export interface Action<H = ClickHandler> {
  /** 1–32 chars, the button legend. */
  label: string;
  handler: H;
}

/** `actions` (Phase A): at least one; a node with `details` must not also have `options`. */
export interface Actions<H = ClickHandler> {
  /** X runs it. */
  secondary?: Action<H>;
  /** Y runs it. */
  options?: Action<H>;
}

/** Phase A props of focusable controls: `details`, `actionLabel` (the A legend, 1–32 chars), `actions`. */
interface FocusProps {
  details?: Details;
  /** The A legend for the focused node, 1–32 chars. */
  actionLabel?: string;
  actions?: Actions;
}

/** Formatted values (formatted by the host in the init locale; §6.2). */
interface FormattedValue {
  /** Unix seconds 0–253,402,300,799, shown as a date in the device time zone. Excludes `number`. */
  date?: number;
  dateStyle?: DateStyle;
  /** Any finite number, rounded half away from zero to ≤ 2 fraction digits. Excludes `date`. */
  number?: number;
}

/** A `video` source: `https://` URL ≤ 2,048 bytes on a `media.video` host, MIME type ≤ 128 bytes. */
export interface VideoSource {
  url: string;
  type?: string;
}

/** A gallery still; `thumb` and `full` follow the {@link ImageSource} rules. */
export interface GalleryImage {
  kind: "image";
  /** Unique within the gallery. */
  key: string;
  thumb: ImageSource | string;
  full: ImageSource | string;
  title?: string;
}

/** A gallery video; `thumb` and `poster` follow the {@link ImageSource} rules, `sources` the {@link VideoSource} rules. */
export interface GalleryVideo {
  kind: "video";
  /** Unique within the gallery. */
  key: string;
  thumb: ImageSource | string;
  poster: ImageSource | string;
  /** 1–8. */
  sources: VideoSource[];
  dash?: string;
  title?: string;
}

export type GalleryItem = GalleryImage | GalleryVideo;

interface NodeBase {
  key?: string;
}

/** Root of every surface and modal tree; appears nowhere else. */
export interface PanelNode extends NodeBase {
  type: "panel";
  title?: string;
  children?: UINode[];
}

/**
 * A titled group. `collapsible: true` (needs a `key`) draws a header that A toggles; the host keeps
 * the open state per instance and key (`defaultOpen`, default true, only the first time).
 */
export interface SectionNode extends NodeBase {
  type: "section";
  title?: string;
  subtitle?: string;
  collapsible?: boolean;
  defaultOpen?: boolean;
  /** The new open state. */
  onToggle?: ValueHandler<boolean>;
  children?: UINode[];
}

export interface RowNode extends NodeBase {
  type: "row";
  gap?: Gap;
  align?: Align;
  /** Phase B: wrap children onto more lines. */
  wrap?: boolean;
  children?: UINode[];
}

export interface ColumnNode extends NodeBase {
  type: "column";
  gap?: Gap;
  align?: Align;
  children?: UINode[];
}

/**
 * Text, or a formatted `date`/`number` (at least one of the three). With `text` as well, `text`
 * holds `{}` exactly once and the formatted value replaces it.
 */
export interface TextNode extends NodeBase, FormattedValue {
  type: "text";
  text?: string;
  variant?: TextVariant;
  wrap?: boolean;
  tone?: Tone;
  /** A readable focus stop (no A action). */
  focusStop?: boolean;
  /** Phase B: drawn before the text. */
  icon?: Icon;
}

export interface ImageNode extends NodeBase {
  type: "image";
  src: ImageSource | string;
  /** Required; `""` for decoration. */
  alt: string;
  /** Logical pixels 1–4,096; excludes `size`. */
  width?: number;
  height?: number;
  /** Phase B: the fullscreen viewer's source (same rules as `src`). */
  srcFull?: ImageSource | string;
  fit?: "contain" | "cover";
  /** `^[1-9][0-9]{0,2}:[1-9][0-9]{0,2}$`, e.g. `"16:9"`. */
  aspect?: string;
  /** thumb (96 px tall), inline (container width), hero (full width); excludes `width`/`height`. */
  size?: "thumb" | "inline" | "hero";
  /** Default true: loaded when within one viewport of being visible. */
  lazy?: boolean;
  /** A opens a host fullscreen viewer. */
  zoomable?: boolean;
}

export interface DividerNode extends NodeBase {
  type: "divider";
}

export interface SpacerNode extends NodeBase {
  type: "spacer";
}

export interface ProgressNode extends NodeBase {
  type: "progress";
  /** 0..1, or `null` for an indeterminate (busy) bar. */
  value: number | null;
  label?: string;
  tone?: Tone;
}

export interface BadgeNode extends NodeBase {
  type: "badge";
  text: string;
  tone?: Tone;
  icon?: Icon;
}

export interface ButtonNode extends NodeBase, FocusProps {
  type: "button";
  label: string;
  icon?: Icon;
  variant?: ButtonVariant;
  disabled?: boolean;
  onClick: ClickHandler;
}

export interface ToggleNode extends NodeBase, FocusProps {
  type: "toggle";
  label: string;
  description?: string;
  value: boolean;
  disabled?: boolean;
  onChange: ValueHandler<boolean>;
}

export interface SliderNode extends NodeBase {
  type: "slider";
  label: string;
  min: number;
  max: number;
  step: number;
  value: number;
  valueLabel?: string;
  /** ≤ 32, values within [min, max]. */
  notches?: SliderNotch[];
  onChange: ValueHandler<number>;
  details?: Details;
  actions?: Actions;
}

export interface SelectNode extends NodeBase, FocusProps {
  type: "select";
  label: string;
  /** 1–64 with unique values; `value` is one of them. */
  options: SelectOption[];
  value: string;
  onChange: ValueHandler<string>;
}

export interface TextFieldNode extends NodeBase {
  type: "textField";
  label: string;
  value: string;
  placeholder?: string;
  onChange?: ValueHandler<string>;
  onSubmit?: ValueHandler<string>;
  /** Masked; never logged; not drawn inside Steam (L3). */
  secret?: boolean;
}

export interface ListNode extends NodeBase {
  type: "list";
  children?: ListItemNode[];
}

/** With `date`/`number`, the formatted value replaces the single `{}` in `description` (or becomes it). */
export interface ListItemNode extends NodeBase, FocusProps, FormattedValue {
  type: "listItem";
  label: string;
  description?: string;
  icon?: Icon;
  trailing?: string;
  onClick?: ClickHandler;
  tone?: Tone;
}

/** Tab strip (1–12 tabs); `children` are the content of the current tab (`value`). */
export interface TabsNode extends NodeBase {
  type: "tabs";
  tabs: TabSpec[];
  value: string;
  onChange: ValueHandler<string>;
  children?: UINode[];
}

/**
 * Phase A: monospace text with line breaks kept. `copy` (default true) adds a host Copy button
 * (then `text` may hold no control or format characters other than LF and TAB).
 */
export interface CodeNode extends NodeBase {
  type: "code";
  text: string;
  copy?: boolean;
}

/** Phase A: a toned box with an optional title (≤ 80 chars). */
export interface CalloutNode extends NodeBase {
  type: "callout";
  title?: string;
  text: string;
  tone?: Tone;
  focusStop?: boolean;
}

/**
 * Phase A: a button that opens the host's "Run this yourself" card for one of the plugin's
 * `contributes.instructions`. `steps` (1–12 unique 0-based indexes) chooses which steps it shows.
 */
export interface InstructionsNode extends NodeBase {
  type: "instructions";
  id: string;
  steps?: number[];
}

/**
 * Phase A: the host draws the manifest setting `key` (its control, label and current value); a
 * change arrives as `settings.changed`. The node's `key` is the setting key.
 */
export interface SettingNode {
  type: "setting";
  key: string;
}

/** Phase B: needs a `key`. Plays only `media.video` hosts (`@steam-media`); elsewhere its poster. */
export interface VideoNode extends NodeBase {
  type: "video";
  title?: string;
  poster: ImageSource | string;
  /** 1–8. */
  sources: VideoSource[];
  /** An `https://` URL of a static DASH manifest. */
  dash?: string;
  autoplay?: "muted" | "off";
  loop?: boolean;
}

/** Phase B: HTML, BBCode or Markdown (1 B–256 KiB), sanitised by the host. */
export interface RichTextNode extends NodeBase {
  type: "richText";
  html: string;
  format?: "html" | "bbcode" | "markdown";
  /** Chars per readable stop: 0 (none) or 80–2,000 (default 1,100). */
  chunk?: number;
  /** Show the first 1–50 lines and a "Show more" stop. */
  clamp?: number;
}

/** Phase B: a host-owned gallery (needs a `key`); 1–64 items with unique keys. */
export interface MediaGalleryNode extends NodeBase {
  type: "mediaGallery";
  items: GalleryItem[];
  /** Stills advance after 1,000–60,000 ms (default 5,000). */
  dwellMs?: number;
  startIndex?: number;
  /** The selected index. */
  onIndexChange?: ValueHandler<number>;
}

/**
 * Phase B: a toned container. With `onClick`, `actions` or `details` it is one focus stop and must
 * not contain focusable nodes.
 */
export interface CardNode extends NodeBase, FocusProps {
  type: "card";
  tone?: Tone;
  onClick?: ClickHandler;
  /** Clamp the card's text to 1–20 lines. */
  clampLines?: number;
  children?: UINode[];
}

/** Phase B: one focus stop per chip (1–12 options, labels 1–32 chars). */
export interface ChipsNode extends NodeBase {
  type: "chips";
  value: string;
  options: ChipOption[];
  onChange: ValueHandler<string>;
}

/** Phase B: an animated placeholder (`count` 1–12, default 3). */
export interface SkeletonNode extends NodeBase {
  type: "skeleton";
  shape: "lines" | "hero" | "strip" | "bars";
  count?: number;
}

/** Phase B: wrapping pills (1–64 items of 1–64 chars). */
export interface TagsNode extends NodeBase {
  type: "tags";
  items: string[];
}

/**
 * Phase B: one label/value row (label 1–80 chars) with at least one of `value`, `date`, `number`;
 * a formatted value replaces the single `{}` in `value` (or becomes it).
 */
export interface FieldNode extends NodeBase, FormattedValue {
  type: "field";
  label: string;
  value?: string;
}

/** Any UI node as produced by builders, components and JSX. */
export type UINode =
  | PanelNode
  | SectionNode
  | RowNode
  | ColumnNode
  | TextNode
  | ImageNode
  | DividerNode
  | SpacerNode
  | ProgressNode
  | BadgeNode
  | ButtonNode
  | ToggleNode
  | SliderNode
  | SelectNode
  | TextFieldNode
  | ListNode
  | ListItemNode
  | TabsNode
  | CodeNode
  | CalloutNode
  | InstructionsNode
  | SettingNode
  | VideoNode
  | RichTextNode
  | MediaGalleryNode
  | CardNode
  | ChipsNode
  | SkeletonNode
  | TagsNode
  | FieldNode;

export type NodeType = UINode["type"];

/** All node types of SPEC §6.1, in table order (`divider` and `spacer` share a row). */
export const NODE_TYPES: readonly NodeType[] = [
  "panel",
  "section",
  "row",
  "column",
  "text",
  "image",
  "divider",
  "spacer",
  "progress",
  "badge",
  "button",
  "toggle",
  "slider",
  "select",
  "textField",
  "list",
  "listItem",
  "tabs",
  "code",
  "callout",
  "instructions",
  "setting",
  "video",
  "richText",
  "mediaGallery",
  "card",
  "chips",
  "skeleton",
  "tags",
  "field",
];

/** `type` of a fragment. Fragments are flattened into their parent and never reach the wire. */
export const FRAGMENT = "#fragment";

/** Result of `<>…</>`, `Fragment` or a component that returned several nodes. */
export interface FragmentNode {
  type: typeof FRAGMENT;
  children: Array<UINode | string>;
}

/** What JSX expressions evaluate to and render functions return. */
export type Element = UINode | FragmentNode;

/**
 * Anything accepted as children: nodes, fragments, strings and numbers (become text), arrays
 * (flattened), and `null`/`undefined`/booleans (dropped, so `{cond && <x/>}` works).
 */
export type Child = Element | string | number | boolean | null | undefined | readonly Child[];

/** Children of text-like nodes (`text`, `badge`, `button`, `listItem`, `code`, `callout`, `richText`): joined into one string. */
export type TextChild = string | number | boolean | null | undefined | readonly TextChild[];

/** Children accepted by `ui.list` (only list items). */
export type ListChild = ListItemNode | FragmentNode | boolean | null | undefined | readonly ListChild[];

// ---------------------------------------------------------------------------------------------
// Wire (serialized) nodes

type WireProp<V> = V extends (...args: never[]) => unknown ? HandlerId : V;

/** Maps a node type to its wire form: functions become handler ids, children wire nodes. */
export type WireOf<N> = {
  [K in keyof N]: K extends "children" ? WireNode[] : K extends "actions" ? Actions<HandlerId> : WireProp<N[K]>;
};

export interface WirePanelNode extends WireOf<PanelNode> {}
export interface WireSectionNode extends WireOf<SectionNode> {}
export interface WireRowNode extends WireOf<RowNode> {}
export interface WireColumnNode extends WireOf<ColumnNode> {}
export interface WireTextNode extends WireOf<TextNode> {}
export interface WireImageNode extends WireOf<ImageNode> {}
export interface WireDividerNode extends WireOf<DividerNode> {}
export interface WireSpacerNode extends WireOf<SpacerNode> {}
export interface WireProgressNode extends WireOf<ProgressNode> {}
export interface WireBadgeNode extends WireOf<BadgeNode> {}
export interface WireButtonNode extends WireOf<ButtonNode> {}
export interface WireToggleNode extends WireOf<ToggleNode> {}
export interface WireSliderNode extends WireOf<SliderNode> {}
export interface WireSelectNode extends WireOf<SelectNode> {}
export interface WireTextFieldNode extends WireOf<TextFieldNode> {}
export interface WireListNode extends WireOf<ListNode> {}
export interface WireListItemNode extends WireOf<ListItemNode> {}
export interface WireTabsNode extends WireOf<TabsNode> {}
export interface WireCodeNode extends WireOf<CodeNode> {}
export interface WireCalloutNode extends WireOf<CalloutNode> {}
export interface WireInstructionsNode extends WireOf<InstructionsNode> {}
export interface WireSettingNode extends WireOf<SettingNode> {}
export interface WireVideoNode extends WireOf<VideoNode> {}
export interface WireRichTextNode extends WireOf<RichTextNode> {}
export interface WireMediaGalleryNode extends WireOf<MediaGalleryNode> {}
export interface WireCardNode extends WireOf<CardNode> {}
export interface WireChipsNode extends WireOf<ChipsNode> {}
export interface WireSkeletonNode extends WireOf<SkeletonNode> {}
export interface WireTagsNode extends WireOf<TagsNode> {}
export interface WireFieldNode extends WireOf<FieldNode> {}

/** A node as sent in `reply` to `render`, in `tree` pushes and in `ui.modal.open`. */
export type WireNode =
  | WirePanelNode
  | WireSectionNode
  | WireRowNode
  | WireColumnNode
  | WireTextNode
  | WireImageNode
  | WireDividerNode
  | WireSpacerNode
  | WireProgressNode
  | WireBadgeNode
  | WireButtonNode
  | WireToggleNode
  | WireSliderNode
  | WireSelectNode
  | WireTextFieldNode
  | WireListNode
  | WireListItemNode
  | WireTabsNode
  | WireCodeNode
  | WireCalloutNode
  | WireInstructionsNode
  | WireSettingNode
  | WireVideoNode
  | WireRichTextNode
  | WireMediaGalleryNode
  | WireCardNode
  | WireChipsNode
  | WireSkeletonNode
  | WireTagsNode
  | WireFieldNode;
