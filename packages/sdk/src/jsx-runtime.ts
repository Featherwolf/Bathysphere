// SPDX-License-Identifier: MIT
/**
 * JSX automatic runtime: set `"jsx": "react-jsx", "jsxImportSource": "@bathysphere/sdk"` in
 * tsconfig (esbuild: `jsx: "automatic", jsxImportSource: "@bathysphere/sdk"`).
 *
 * Lowercase intrinsic tags are the node types of SPEC §6 (`<panel>`, `<textField>`, `<listItem>`,
 * `<callout>`, `<mediaGallery>`…);
 * the capitalised components (`Panel`, `TextField`, …) exported from `@bathysphere/sdk` produce the
 * same nodes.
 */
import type { Child, Element as UIElement, Key } from "./ui/nodes.js";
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
} from "./ui/props.js";

export { Fragment, jsx, jsxs } from "./ui/jsx.js";
export type { Component } from "./ui/jsx.js";

export declare namespace JSX {
  /** Type of every JSX expression: a UI node or a fragment. */
  type Element = UIElement;

  /** Valid tags: intrinsic names and function components (which may return any child). */
  type ElementType = keyof IntrinsicElements | ((props: any) => Child);

  interface ElementChildrenAttribute {
    children: {};
  }

  /** `key` is accepted on every element, including components. */
  interface IntrinsicAttributes {
    key?: Key;
  }

  interface IntrinsicElements {
    panel: PanelProps;
    section: SectionProps;
    row: RowProps;
    column: ColumnProps;
    text: TextProps;
    image: ImageProps;
    divider: DividerProps;
    spacer: SpacerProps;
    progress: ProgressProps;
    badge: BadgeProps;
    button: ButtonProps;
    toggle: ToggleProps;
    slider: SliderProps;
    select: SelectProps;
    textField: TextFieldProps;
    list: ListProps;
    listItem: ListItemProps;
    tabs: TabsProps;
    code: CodeProps;
    callout: CalloutProps;
    instructions: InstructionsProps;
    setting: SettingProps;
    video: VideoProps;
    richText: RichTextProps;
    mediaGallery: MediaGalleryProps;
    card: CardProps;
    chips: ChipsProps;
    skeleton: SkeletonProps;
    tags: TagsProps;
    field: FieldProps;
  }
}
