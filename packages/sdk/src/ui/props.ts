// SPDX-License-Identifier: MIT
/**
 * Props accepted by the `ui.*` builders, the capitalised components and JSX intrinsic tags.
 */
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
  Key,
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
  TextChild,
  TextFieldNode,
  TextNode,
  ToggleNode,
  VideoNode,
} from "./nodes.js";

/** Node props without `type`/`children`, with `key` widened to string | number. */
export type BuilderProps<N> = Omit<N, "type" | "key" | "children"> & { key?: Key };

/** Props of a node whose `key` is required (`video`, `mediaGallery`). */
export type KeyedProps<N> = Omit<N, "type" | "key" | "children"> & { key: Key };

/** Props of a node that takes node children. */
export type ContainerProps<N> = BuilderProps<N> & { children?: Child };

/**
 * Props of a text-like node: the text prop (`text`, `label` or `html`) may instead be given as
 * children, e.g. `<Button onClick={save}>Save</Button>`.
 */
export type TextualProps<N, P extends keyof N & string> = Omit<BuilderProps<N>, P> & {
  [K in P]?: string;
} & { children?: TextChild };

export type PanelProps = ContainerProps<PanelNode>;
/** A `collapsible: true` section needs a `key` (checked when the tree is sent). */
export type SectionProps = ContainerProps<SectionNode>;
export type RowProps = ContainerProps<RowNode>;
export type ColumnProps = ContainerProps<ColumnNode>;
export type TextProps = TextualProps<TextNode, "text">;
export type ImageProps = BuilderProps<ImageNode>;
export type DividerProps = BuilderProps<DividerNode>;
export type SpacerProps = BuilderProps<SpacerNode>;
export type ProgressProps = BuilderProps<ProgressNode>;
export type BadgeProps = TextualProps<BadgeNode, "text">;
export type ButtonProps = TextualProps<ButtonNode, "label">;
export type ToggleProps = BuilderProps<ToggleNode>;
export type SliderProps = BuilderProps<SliderNode>;
export type SelectProps = BuilderProps<SelectNode>;
export type TextFieldProps = BuilderProps<TextFieldNode>;
/** JSX children of `list` must be `listItem`s (checked at run time). */
export type ListProps = ContainerProps<ListNode>;
export type ListItemProps = TextualProps<ListItemNode, "label">;
export type TabsProps = ContainerProps<TabsNode>;
export type CodeProps = TextualProps<CodeNode, "text">;
export type CalloutProps = TextualProps<CalloutNode, "text">;
export type InstructionsProps = BuilderProps<InstructionsNode>;
/** `key` is the manifest setting key. */
export type SettingProps = { key: SettingNode["key"] };
export type VideoProps = KeyedProps<VideoNode>;
export type RichTextProps = TextualProps<RichTextNode, "html">;
export type MediaGalleryProps = KeyedProps<MediaGalleryNode>;
export type CardProps = ContainerProps<CardNode>;
export type ChipsProps = BuilderProps<ChipsNode>;
export type SkeletonProps = BuilderProps<SkeletonNode>;
export type TagsProps = BuilderProps<TagsNode>;
export type FieldProps = BuilderProps<FieldNode>;
