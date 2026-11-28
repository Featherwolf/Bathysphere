// SPDX-License-Identifier: MIT
/**
 * `ui.*`: plain-function builders for every node type of SPEC §6. They produce exactly the nodes
 * JSX produces.
 *
 * Containers take optional props followed by children:
 * `ui.section({ title: "Today" }, ui.text("Hi"), ui.button({ label: "Go", onClick }))`
 * or `ui.column(ui.text("a"), ui.text("b"))`. Children may be nodes, strings (become text),
 * arrays, or `null`/`false` (dropped).
 */
import { asset } from "./asset.js";
import { createNode, isElementLike } from "./create.js";
import type {
  BadgeNode,
  ButtonNode,
  CalloutNode,
  CardNode,
  Child,
  ChipsNode,
  CodeNode,
  ColumnNode,
  DividerNode,
  FieldNode,
  ImageNode,
  InstructionsNode,
  ListChild,
  ListItemNode,
  ListNode,
  MediaGalleryNode,
  PanelNode,
  ProgressNode,
  RichTextNode,
  RowNode,
  SectionNode,
  SelectNode,
  SettingNode,
  SkeletonNode,
  SliderNode,
  SpacerNode,
  TabsNode,
  TagsNode,
  TextFieldNode,
  TextNode,
  ToggleNode,
  UINode,
  VideoNode,
} from "./nodes.js";
import type { BuilderProps, KeyedProps } from "./props.js";

/** Props of a container builder (children are passed as further arguments). */
export type ContainerBuilderProps<N> = BuilderProps<N> & { type?: never; children?: Child };

export interface ContainerBuilder<N extends UINode, C = Child> {
  (props: ContainerBuilderProps<N>, ...children: C[]): N;
  (...children: C[]): N;
}

/** Container whose props have required fields (`tabs`): props must come first. */
export interface RequiredPropsContainerBuilder<N extends UINode> {
  (props: ContainerBuilderProps<N>, ...children: Child[]): N;
}

/**
 * Builder of a node with one main text prop (`text` for text, badge, code and callout; `html` for
 * richText): `ui.text("Hello", { variant: "heading" })` or `ui.text({ text: "Hello" })`.
 */
export interface TextBuilder<N extends UINode, P extends string = "text"> {
  (text: string | number, props?: Omit<BuilderProps<N>, P>): N;
  (props: BuilderProps<N>): N;
}

function isPropsArg(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value) && !isElementLike(value);
}

function container<N extends UINode>(type: N["type"]): (first?: unknown, ...rest: unknown[]) => N {
  return (first?: unknown, ...rest: unknown[]): N => {
    let props: Record<string, unknown> | undefined;
    let kids: unknown[];
    if (isPropsArg(first)) {
      props = first;
      kids = rest;
    } else {
      kids = first === undefined && rest.length === 0 ? [] : [first, ...rest];
    }
    const merged: Record<string, unknown> = { ...props };
    merged.children = props && "children" in props ? [props.children, ...kids] : kids;
    return createNode(type, merged) as N;
  };
}

function leaf<N extends UINode>(type: N["type"]): (props?: BuilderProps<N>) => N {
  return (props?: BuilderProps<N>): N => createNode(type, props as Record<string, unknown> | undefined) as N;
}

function textual<N extends UINode, P extends string = "text">(type: N["type"], prop: P): TextBuilder<N, P> {
  return ((first: unknown, props?: Record<string, unknown>): N => {
    if (typeof first === "string" || typeof first === "number") {
      return createNode(type, { ...props, [prop]: String(first) }) as N;
    }
    return createNode(type, first as Record<string, unknown> | undefined) as N;
  }) as TextBuilder<N, P>;
}

export const ui = {
  /** Root of a surface or modal: `ui.panel({ title }, ...children)`. */
  panel: container<PanelNode>("panel") as ContainerBuilder<PanelNode>,
  /**
   * Titled group: `ui.section({ title, subtitle }, ...children)`. Collapsible:
   * `ui.section({ key: "adv", title: "Advanced", collapsible: true, defaultOpen: false }, …)`.
   */
  section: container<SectionNode>("section") as ContainerBuilder<SectionNode>,
  /** Horizontal layout: `ui.row({ gap: 2, align: "center", wrap: true }, ...children)`. */
  row: container<RowNode>("row") as ContainerBuilder<RowNode>,
  /** Vertical layout: `ui.column({ gap: 1 }, ...children)`. */
  column: container<ColumnNode>("column") as ContainerBuilder<ColumnNode>,
  /**
   * `ui.text("Hello", { variant: "heading", tone: "good" })`, `ui.text({ date: unixSeconds })` or
   * `ui.text("Updated {}", { date: unixSeconds, dateStyle: "long" })` (the host formats the value).
   */
  text: textual<TextNode>("text", "text"),
  /** `ui.image({ src: asset("assets/cover.png"), alt: "Cover", size: "hero", zoomable: true })`. */
  image: leaf<ImageNode>("image") as (props: BuilderProps<ImageNode>) => ImageNode,
  divider: leaf<DividerNode>("divider"),
  spacer: leaf<SpacerNode>("spacer"),
  /** `ui.progress({ value: 0.4, label: "Copying", tone: "warn" })`; `value: null` shows a busy bar. */
  progress: leaf<ProgressNode>("progress") as (props: BuilderProps<ProgressNode>) => ProgressNode,
  /** `ui.badge("New", { tone: "good", icon: "star" })`. */
  badge: textual<BadgeNode>("badge", "text"),
  /** `ui.button({ label: "Save", onClick: save, variant: "primary", details: {title, body} })`. */
  button: leaf<ButtonNode>("button") as (props: BuilderProps<ButtonNode>) => ButtonNode,
  /** `ui.toggle({ label, value, onChange: (on) => … })`. */
  toggle: leaf<ToggleNode>("toggle") as (props: BuilderProps<ToggleNode>) => ToggleNode,
  /** `ui.slider({ label, min, max, step, value, onChange: (n) => … })`. */
  slider: leaf<SliderNode>("slider") as (props: BuilderProps<SliderNode>) => SliderNode,
  /** `ui.select({ label, options: [{ value, label }], value, onChange: (v) => … })`. */
  select: leaf<SelectNode>("select") as (props: BuilderProps<SelectNode>) => SelectNode,
  /** `ui.textField({ label, value, onChange, onSubmit, secret })`. */
  textField: leaf<TextFieldNode>("textField") as (props: BuilderProps<TextFieldNode>) => TextFieldNode,
  /** `ui.list(ui.listItem({ label: "A" }), ui.listItem({ label: "B" }))`; only list items. */
  list: container<ListNode>("list") as ContainerBuilder<ListNode, ListChild>,
  /** `ui.listItem({ label, description, trailing, onClick, actions: { secondary: { label, handler } } })`. */
  listItem: leaf<ListItemNode>("listItem") as (props: BuilderProps<ListItemNode>) => ListItemNode,
  /** `ui.tabs({ tabs: [{ id, label }], value, onChange }, ...contentOfCurrentTab)`. */
  tabs: container<TabsNode>("tabs") as RequiredPropsContainerBuilder<TabsNode>,
  /** `ui.code("upower --dump")`; `{ copy: false }` drops the host Copy button. */
  code: textual<CodeNode>("code", "text"),
  /** `ui.callout("Restart Steam to apply.", { title: "Heads up", tone: "warn" })`. */
  callout: textual<CalloutNode>("callout", "text"),
  /** `ui.instructions({ id: "battery-report", steps: [0, 2] })`: a "Run this yourself" button. */
  instructions: leaf<InstructionsNode>("instructions") as (props: BuilderProps<InstructionsNode>) => InstructionsNode,
  /** `ui.setting("fontSize")`: the host draws that manifest setting's control. */
  setting: ((key: string | { key: string }): SettingNode =>
    createNode("setting", typeof key === "string" ? { key } : key) as SettingNode) as (key: string | { key: string }) => SettingNode,
  /** `ui.video({ key: "trailer", poster, sources: [{ url, type: "video/mp4" }] })`. */
  video: leaf<VideoNode>("video") as (props: KeyedProps<VideoNode>) => VideoNode,
  /** `ui.richText(markdown, { format: "markdown", clamp: 6 })`. */
  richText: textual<RichTextNode, "html">("richText", "html"),
  /** `ui.mediaGallery({ key: "shots", items: [{ kind: "image", key, thumb, full }] })`. */
  mediaGallery: leaf<MediaGalleryNode>("mediaGallery") as (props: KeyedProps<MediaGalleryNode>) => MediaGalleryNode,
  /** `ui.card({ tone: "warn", onClick }, ...children)`; a focusable card holds no focusable nodes. */
  card: container<CardNode>("card") as ContainerBuilder<CardNode>,
  /** `ui.chips({ value, options: [{ value, label }], onChange })`. */
  chips: leaf<ChipsNode>("chips") as (props: BuilderProps<ChipsNode>) => ChipsNode,
  /** `ui.skeleton({ shape: "lines", count: 4 })`: a placeholder while data loads. */
  skeleton: leaf<SkeletonNode>("skeleton") as (props: BuilderProps<SkeletonNode>) => SkeletonNode,
  /** `ui.tags(["Indie", "Co-op"])` or `ui.tags({ items, key })`. */
  tags: ((items: string[] | BuilderProps<TagsNode>): TagsNode =>
    createNode("tags", Array.isArray(items) ? { items } : (items as Record<string, unknown>)) as TagsNode) as (
    items: string[] | BuilderProps<TagsNode>,
  ) => TagsNode,
  /** `ui.field({ label: "Size", value: "12 GB" })` or `ui.field({ label: "Released", date })`. */
  field: leaf<FieldNode>("field") as (props: BuilderProps<FieldNode>) => FieldNode,
  /** Same as the top-level {@link asset}. */
  asset,
} as const;
