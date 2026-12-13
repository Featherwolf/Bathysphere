// SPDX-License-Identifier: MIT
/**
 * Delivered UI trees (SPEC §6): what hostd sends to renderers. They differ from plugin trees only
 * as §6.2, §6.4 and §7.1 say: `date`/`number` are formatted into `text` (text, listItem
 * `description`, field `value`), every `data:` image URL is a `data-sha256:<hex>` reference, and
 * every `richText` carries the sanitised `doc` instead of `html`/`format`.
 *
 * These types are local on purpose: the published `.d.ts` files of this package do not depend on
 * `@bathysphere/sdk` (the SDK's validator is bundled into the JavaScript).
 */

/** A handler id `h:<n>`, returned to the host in `ui.event`. */
export type HandlerId = string;
export type Tone = "neutral" | "good" | "warn" | "bad";
export type Gap = 0 | 1 | 2 | 3 | 4;
export type Align = "start" | "center" | "end";

export interface Details {
  title: string;
  body: string;
  lines?: string[];
}

export interface Action {
  label: string;
  handler: HandlerId;
}

export interface Actions {
  secondary?: Action;
  options?: Action;
}

export interface Option {
  value: string;
  label: string;
}

export interface VideoSource {
  url: string;
  type?: string;
}

export interface GalleryImage {
  kind: "image";
  key: string;
  thumb: string;
  full: string;
  title?: string;
}

export interface GalleryVideo {
  kind: "video";
  key: string;
  thumb: string;
  poster: string;
  sources: VideoSource[];
  dash?: string;
  title?: string;
}

export type GalleryItem = GalleryImage | GalleryVideo;

/** richText `doc` (`bathysphere.richtext-doc/1`, schemas/richtext-doc.schema.json). */
export interface RichDoc {
  v: 1;
  blocks: Block[];
}

export type TextAlign = "left" | "right" | "center" | "justify";

export type Block =
  | { t: "p"; align?: TextAlign; inl: Inline[] }
  | { t: "h"; level: 1 | 2 | 3; align?: TextAlign; inl: Inline[] }
  | { t: "ul" | "ol"; items: Block[][] }
  | { t: "quote"; blocks: Block[] }
  | { t: "pre"; text: string }
  | { t: "hr" }
  | { t: "table"; rows: { cells: { th: boolean; inl: Inline[] }[] }[] }
  | { t: "img"; src: string; alt: string; w?: string; h?: string; align?: TextAlign }
  | { t: "clip"; sources: VideoSource[]; poster?: string; align?: TextAlign };

export type Inline =
  | { t: "text"; s: string; b?: true; i?: true; u?: true; strike?: true; sup?: true; sub?: true; code?: true }
  | { t: "br" }
  | { t: "a"; href: string; inl: Inline[] }
  | { t: "img"; src: string; alt: string };

interface Base {
  key?: string;
  children?: DeliveredNode[];
}

interface Focusish {
  details?: Details;
  actionLabel?: string;
  actions?: Actions;
}

export interface PanelNode extends Base { type: "panel"; title?: string }
export interface SectionNode extends Base {
  type: "section";
  title?: string;
  subtitle?: string;
  collapsible?: boolean;
  defaultOpen?: boolean;
  onToggle?: HandlerId;
}
export interface RowNode extends Base { type: "row"; gap?: Gap; align?: Align; wrap?: boolean }
export interface ColumnNode extends Base { type: "column"; gap?: Gap; align?: Align }
export interface TextNode extends Base {
  type: "text";
  text: string;
  variant?: "body" | "caption" | "heading" | "mono" | "muted";
  wrap?: boolean;
  tone?: Tone;
  focusStop?: boolean;
  icon?: string;
}
export interface ImageNode extends Base {
  type: "image";
  src: string;
  alt: string;
  width?: number;
  height?: number;
  srcFull?: string;
  fit?: "contain" | "cover";
  aspect?: string;
  size?: "thumb" | "inline" | "hero";
  lazy?: boolean;
  zoomable?: boolean;
}
export interface DividerNode extends Base { type: "divider" }
export interface SpacerNode extends Base { type: "spacer" }
export interface ProgressNode extends Base { type: "progress"; value: number | null; label?: string; tone?: Tone }
export interface BadgeNode extends Base { type: "badge"; text: string; tone?: Tone; icon?: string }
export interface ButtonNode extends Base, Focusish {
  type: "button";
  label: string;
  icon?: string;
  variant?: "primary" | "secondary" | "danger";
  disabled?: boolean;
  onClick: HandlerId;
}
export interface ToggleNode extends Base, Focusish {
  type: "toggle";
  label: string;
  description?: string;
  value: boolean;
  disabled?: boolean;
  onChange: HandlerId;
}
export interface SliderNode extends Base {
  type: "slider";
  label: string;
  min: number;
  max: number;
  step: number;
  value: number;
  valueLabel?: string;
  notches?: { value: number; label: string }[];
  onChange: HandlerId;
  details?: Details;
  actions?: Actions;
}
export interface SelectNode extends Base, Focusish {
  type: "select";
  label: string;
  options: Option[];
  value: string;
  onChange: HandlerId;
}
export interface TextFieldNode extends Base {
  type: "textField";
  label: string;
  value: string;
  placeholder?: string;
  onChange?: HandlerId;
  onSubmit?: HandlerId;
  secret?: boolean;
}
export interface ListNode extends Base { type: "list" }
export interface ListItemNode extends Base, Focusish {
  type: "listItem";
  label: string;
  description?: string;
  icon?: string;
  trailing?: string;
  onClick?: HandlerId;
  tone?: Tone;
}
export interface TabsNode extends Base { type: "tabs"; tabs: { id: string; label: string }[]; value: string; onChange: HandlerId }
export interface CodeNode extends Base { type: "code"; text: string; copy?: boolean }
export interface CalloutNode extends Base { type: "callout"; title?: string; text: string; tone?: Tone; focusStop?: boolean }
export interface InstructionsNode extends Base { type: "instructions"; id: string; steps?: number[] }
/**
 * A host-drawn setting (§6.2). `key` is the setting key here, not a node key. hostd delivers the
 * manifest label, the control (the setting's `type`) and the current value; `min`/`max`/`step`
 * come with a slider and `options` with a select. `homeOnly` marks a `when` toggle (only Home
 * changes it; shim-l3 draws a host line). A bare `{type, key}` (an older hostd) has no control.
 */
export interface SettingNode {
  type: "setting";
  key: string;
  label?: string;
  control?: "toggle" | "slider" | "select" | "text";
  value?: boolean | number | string;
  min?: number;
  max?: number;
  step?: number;
  options?: Option[];
  homeOnly?: boolean;
  children?: DeliveredNode[];
}
export interface VideoNode extends Base {
  type: "video";
  title?: string;
  poster: string;
  sources: VideoSource[];
  dash?: string;
  autoplay?: "muted" | "off";
  loop?: boolean;
}
export interface RichTextNode extends Base { type: "richText"; chunk: number; clamp?: number; doc: RichDoc }
export interface MediaGalleryNode extends Base {
  type: "mediaGallery";
  items: GalleryItem[];
  dwellMs?: number;
  startIndex?: number;
  onIndexChange?: HandlerId;
}
export interface CardNode extends Base, Focusish { type: "card"; tone?: Tone; onClick?: HandlerId; clampLines?: number }
export interface ChipsNode extends Base { type: "chips"; value: string; options: Option[]; onChange: HandlerId }
export interface SkeletonNode extends Base { type: "skeleton"; shape: "lines" | "hero" | "strip" | "bars"; count?: number }
export interface TagsNode extends Base { type: "tags"; items: string[] }
export interface FieldNode extends Base { type: "field"; label: string; value?: string }

/** Any node of a delivered tree. */
export type DeliveredNode =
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

export type NodeType = DeliveredNode["type"];

/** The root of every delivered surface and modal tree. */
export type DeliveredTree = PanelNode;

/** The node types of SPEC §6.1. */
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
