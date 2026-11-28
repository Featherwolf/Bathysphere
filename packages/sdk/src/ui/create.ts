// SPDX-License-Identifier: MIT
/**
 * Node construction shared by `ui.*`, the components and the JSX runtime, so all three produce
 * identical nodes:
 * - `undefined` props are dropped, `key` is stringified;
 * - children are flattened (arrays and fragments spliced, `null`/`undefined`/booleans dropped);
 * - in containers, runs of strings/numbers become one `text` node;
 * - in text-like nodes (`text`, `badge`, `button`, `listItem`, `code`, `callout`, `richText`) children
 *   are joined into the text prop (`text`, `label` or `html`);
 * - `list` accepts only `listItem` children; leaf nodes accept no children.
 */
import type { Element, FragmentNode, Key, NodeType, UINode } from "./nodes.js";
import { FRAGMENT } from "./nodes.js";

type ChildMode = "container" | "list" | "textual" | "none";

const MODE: Readonly<Record<NodeType, ChildMode>> = {
  panel: "container",
  section: "container",
  row: "container",
  column: "container",
  tabs: "container",
  card: "container",
  list: "list",
  text: "textual",
  badge: "textual",
  button: "textual",
  listItem: "textual",
  code: "textual",
  callout: "textual",
  richText: "textual",
  image: "none",
  divider: "none",
  spacer: "none",
  progress: "none",
  toggle: "none",
  slider: "none",
  select: "none",
  textField: "none",
  instructions: "none",
  setting: "none",
  video: "none",
  mediaGallery: "none",
  chips: "none",
  skeleton: "none",
  tags: "none",
  field: "none",
};

const TEXT_PROP: Readonly<Partial<Record<NodeType, "text" | "label" | "html">>> = {
  text: "text",
  badge: "text",
  button: "label",
  listItem: "label",
  code: "text",
  callout: "text",
  richText: "html",
};

const MAX_CHILD_NESTING = 64;

export function isNodeType(value: unknown): value is NodeType {
  return typeof value === "string" && Object.prototype.hasOwnProperty.call(MODE, value);
}

/** True for any object with a string `type` (a node or fragment, possibly of an unknown type). */
export function isElementLike(value: unknown): value is { type: string } & Record<string, unknown> {
  return (
    typeof value === "object" &&
    value !== null &&
    !Array.isArray(value) &&
    typeof (value as { type?: unknown }).type === "string"
  );
}

export function isFragment(value: unknown): value is FragmentNode {
  return isElementLike(value) && value.type === FRAGMENT;
}

/** True for a UI node or fragment. */
export function isElement(value: unknown): value is Element {
  return isElementLike(value) && (value.type === FRAGMENT || isNodeType(value.type));
}

export function normalizeKey(key: unknown): string {
  if (typeof key === "string") return key;
  if (typeof key === "number" && Number.isFinite(key)) return String(key);
  throw new TypeError(`key must be a string or a finite number, got ${describe(key)}`);
}

export function describe(value: unknown): string {
  if (value === null) return "null";
  if (Array.isArray(value)) return "an array";
  if (isElementLike(value)) return `a "${value.type}" node`;
  if (typeof value === "string") return `the string ${JSON.stringify(value.length > 40 ? value.slice(0, 40) + "…" : value)}`;
  return typeof value === "object" ? "an object" : `a ${typeof value}`;
}

/**
 * Flattens children into nodes and strings. Fragments and arrays are spliced, numbers become
 * strings, `null`/`undefined`/booleans are dropped. Throws on anything else.
 */
export function flattenChildren(children: unknown, out: Array<UINode | string> = [], depth = 0): Array<UINode | string> {
  if (depth > MAX_CHILD_NESTING) throw new TypeError("children are nested too deeply (cyclic array?)");
  if (children === null || children === undefined || typeof children === "boolean") return out;
  if (typeof children === "string") {
    out.push(children);
    return out;
  }
  if (typeof children === "number") {
    out.push(String(children));
    return out;
  }
  if (Array.isArray(children)) {
    for (const c of children) flattenChildren(c, out, depth + 1);
    return out;
  }
  if (isElementLike(children)) {
    if (children.type === FRAGMENT) {
      flattenChildren((children as unknown as FragmentNode).children, out, depth + 1);
      return out;
    }
    if (!isNodeType(children.type)) {
      throw new TypeError(`unknown UI node type "${children.type}"`);
    }
    out.push(children as unknown as UINode);
    return out;
  }
  throw new TypeError(`invalid child: ${describe(children)}`);
}

/** Container children: adjacent strings merged into one `text` node each. */
export function toContainerChildren(items: ReadonlyArray<UINode | string>): UINode[] {
  const out: UINode[] = [];
  let pending: string[] | undefined;
  const flush = (): void => {
    if (pending) {
      out.push({ type: "text", text: pending.join("") });
      pending = undefined;
    }
  };
  for (const item of items) {
    if (typeof item === "string") {
      (pending ??= []).push(item);
    } else {
      flush();
      out.push(item);
    }
  }
  flush();
  return out;
}

/** Creates a fragment holding the flattened children. */
export function createFragment(children: unknown): FragmentNode {
  return { type: FRAGMENT, children: flattenChildren(children) };
}

/**
 * Creates a node of `type` from props (and children in `props.children`). `key` overrides
 * `props.key`. Throws `TypeError` for unknown types and invalid children.
 */
export function createNode(type: string, props?: Readonly<Record<string, unknown>> | null, key?: Key | null): UINode {
  if (!isNodeType(type)) {
    throw new TypeError(`unknown UI node type "${String(type)}"`);
  }
  if (props !== null && props !== undefined && (typeof props !== "object" || Array.isArray(props))) {
    throw new TypeError(`props of <${type}> must be an object`);
  }
  const node: Record<string, unknown> = { type };
  let hasChildren = false;
  let children: unknown;
  let k: unknown = key ?? undefined;
  if (props) {
    for (const name of Object.keys(props)) {
      const v = props[name];
      if (name === "children") {
        hasChildren = true;
        children = v;
      } else if (name === "key") {
        if (k === undefined && v !== null) k = v;
      } else if (name === "type") {
        if (v !== undefined && v !== type) throw new TypeError(`<${type}> got a conflicting "type" prop (${String(v)})`);
      } else if (v !== undefined) {
        node[name] = v;
      }
    }
  }
  if (k !== undefined) node.key = normalizeKey(k);

  const items = hasChildren ? flattenChildren(children) : [];
  switch (MODE[type]) {
    case "container": {
      const kids = toContainerChildren(items);
      if (kids.length > 0) node.children = kids;
      break;
    }
    case "list": {
      for (const item of items) {
        if (typeof item === "string" || item.type !== "listItem") {
          throw new TypeError(`<list> children must be <listItem> nodes, got ${describe(item)}`);
        }
      }
      if (items.length > 0) node.children = items;
      break;
    }
    case "textual": {
      const prop = TEXT_PROP[type]!;
      for (const item of items) {
        if (typeof item !== "string") {
          throw new TypeError(`<${type}> children must be text, got ${describe(item)}`);
        }
      }
      if (hasChildren) {
        if (node[prop] !== undefined) {
          throw new TypeError(`<${type}>: give the ${prop} either as the "${prop}" prop or as children, not both`);
        }
        node[prop] = items.join("");
      } else if (node[prop] === undefined && !(type === "text" && (node.date !== undefined || node.number !== undefined))) {
        throw new TypeError(`<${type}> needs a "${prop}" prop or text children${type === "text" ? ' (or a "date" or "number")' : ""}`);
      }
      break;
    }
    case "none":
      if (items.length > 0) throw new TypeError(`<${type}> does not take children`);
      break;
  }
  return node as unknown as UINode;
}
