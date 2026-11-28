// SPDX-License-Identifier: MIT
/**
 * Capitalised components for JSX (`<Panel title="…">`, `<Button onClick={…}>Save</Button>`). Each
 * produces the same node as the matching lowercase intrinsic tag and `ui.*` builder. They are plain
 * functions, so they can also be called directly: `Button({ label: "Go", onClick })`.
 */
import { createNode } from "./create.js";
import type {
  BadgeNode,
  ButtonNode,
  CalloutNode,
  CardNode,
  ChipsNode,
  CodeNode,
  ColumnNode,
  DividerNode,
  FieldNode,
  ImageNode,
  InstructionsNode,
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
  VideoNode,
} from "./nodes.js";
import type {
  BadgeProps,
  ButtonProps,
  CalloutProps,
  CardProps,
  ChipsProps,
  CodeProps,
  ColumnProps,
  DividerProps,
  FieldProps,
  ImageProps,
  InstructionsProps,
  ListItemProps,
  ListProps,
  MediaGalleryProps,
  PanelProps,
  ProgressProps,
  RichTextProps,
  RowProps,
  SectionProps,
  SelectProps,
  SettingProps,
  SkeletonProps,
  SliderProps,
  SpacerProps,
  TabsProps,
  TagsProps,
  TextFieldProps,
  TextProps,
  ToggleProps,
  VideoProps,
} from "./props.js";

type AnyProps = Record<string, unknown>;

export function Panel(props: PanelProps): PanelNode {
  return createNode("panel", props as AnyProps) as PanelNode;
}

export function Section(props: SectionProps): SectionNode {
  return createNode("section", props as AnyProps) as SectionNode;
}

export function Row(props: RowProps): RowNode {
  return createNode("row", props as AnyProps) as RowNode;
}

export function Column(props: ColumnProps): ColumnNode {
  return createNode("column", props as AnyProps) as ColumnNode;
}

export function Text(props: TextProps): TextNode {
  return createNode("text", props as AnyProps) as TextNode;
}

export function Image(props: ImageProps): ImageNode {
  return createNode("image", props as AnyProps) as ImageNode;
}

export function Divider(props: DividerProps = {}): DividerNode {
  return createNode("divider", props as AnyProps) as DividerNode;
}

export function Spacer(props: SpacerProps = {}): SpacerNode {
  return createNode("spacer", props as AnyProps) as SpacerNode;
}

export function Progress(props: ProgressProps): ProgressNode {
  return createNode("progress", props as AnyProps) as ProgressNode;
}

export function Badge(props: BadgeProps): BadgeNode {
  return createNode("badge", props as AnyProps) as BadgeNode;
}

export function Button(props: ButtonProps): ButtonNode {
  return createNode("button", props as AnyProps) as ButtonNode;
}

export function Toggle(props: ToggleProps): ToggleNode {
  return createNode("toggle", props as AnyProps) as ToggleNode;
}

export function Slider(props: SliderProps): SliderNode {
  return createNode("slider", props as AnyProps) as SliderNode;
}

export function Select(props: SelectProps): SelectNode {
  return createNode("select", props as AnyProps) as SelectNode;
}

export function TextField(props: TextFieldProps): TextFieldNode {
  return createNode("textField", props as AnyProps) as TextFieldNode;
}

export function List(props: ListProps = {}): ListNode {
  return createNode("list", props as AnyProps) as ListNode;
}

export function ListItem(props: ListItemProps): ListItemNode {
  return createNode("listItem", props as AnyProps) as ListItemNode;
}

export function Tabs(props: TabsProps): TabsNode {
  return createNode("tabs", props as AnyProps) as TabsNode;
}

/** `<Code>upower --dump</Code>` (Phase A). */
export function Code(props: CodeProps): CodeNode {
  return createNode("code", props as AnyProps) as CodeNode;
}

/** `<Callout tone="warn" title="Heads up">…</Callout>` (Phase A). */
export function Callout(props: CalloutProps): CalloutNode {
  return createNode("callout", props as AnyProps) as CalloutNode;
}

/** `<Instructions id="battery-report" />` (Phase A). */
export function Instructions(props: InstructionsProps): InstructionsNode {
  return createNode("instructions", props as AnyProps) as InstructionsNode;
}

/** `<Setting key="fontSize" />`: the host-drawn control of a manifest setting (Phase A). */
export function Setting(props: SettingProps): SettingNode {
  return createNode("setting", props as AnyProps) as SettingNode;
}

/** `<Video key="trailer" poster={…} sources={[…]} />` (Phase B). */
export function Video(props: VideoProps): VideoNode {
  return createNode("video", props as AnyProps) as VideoNode;
}

/** `<RichText format="markdown">{text}</RichText>` (Phase B). */
export function RichText(props: RichTextProps): RichTextNode {
  return createNode("richText", props as AnyProps) as RichTextNode;
}

/** `<MediaGallery key="shots" items={[…]} />` (Phase B). */
export function MediaGallery(props: MediaGalleryProps): MediaGalleryNode {
  return createNode("mediaGallery", props as AnyProps) as MediaGalleryNode;
}

/** `<Card tone="good" onClick={…}>…</Card>` (Phase B). */
export function Card(props: CardProps): CardNode {
  return createNode("card", props as AnyProps) as CardNode;
}

/** `<Chips value={v} options={[…]} onChange={…} />` (Phase B). */
export function Chips(props: ChipsProps): ChipsNode {
  return createNode("chips", props as AnyProps) as ChipsNode;
}

/** `<Skeleton shape="lines" count={3} />` (Phase B). */
export function Skeleton(props: SkeletonProps): SkeletonNode {
  return createNode("skeleton", props as AnyProps) as SkeletonNode;
}

/** `<Tags items={["Indie", "Co-op"]} />` (Phase B). */
export function Tags(props: TagsProps): TagsNode {
  return createNode("tags", props as AnyProps) as TagsNode;
}

/** `<Field label="Size" value="12 GB" />` (Phase B). */
export function Field(props: FieldProps): FieldNode {
  return createNode("field", props as AnyProps) as FieldNode;
}
