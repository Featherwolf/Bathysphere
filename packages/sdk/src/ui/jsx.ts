// SPDX-License-Identifier: MIT
/**
 * JSX factory functions (automatic runtime `jsx`/`jsxs`/`jsxDEV`, classic `createElement`) and
 * `Fragment`. Components are evaluated eagerly: there is no reconciliation, the result is a plain
 * UI tree.
 */
import { createFragment, createNode, isElementLike, isNodeType, normalizeKey } from "./create.js";
import type { Child, Element, FragmentNode, Key } from "./nodes.js";
import { FRAGMENT } from "./nodes.js";

/** A function component: takes props, returns nodes (or anything that is a valid child). */
export type Component<P = any> = (props: P) => Child;

/** `<>…</>` / `<Fragment>…</Fragment>`: groups children without a wrapper node. */
export function Fragment(props: { children?: Child }): FragmentNode {
  return createFragment(props?.children);
}

function fromComponentResult(result: unknown, key: Key | null | undefined): Element {
  if (isElementLike(result)) {
    if (result.type === FRAGMENT) return result as unknown as FragmentNode;
    if (!isNodeType(result.type)) throw new TypeError(`component returned unknown UI node type "${result.type}"`);
    // Keep the element's key on the node the component produced, so renderers can restore focus.
    if (key !== undefined && key !== null && result.key === undefined) {
      return { ...result, key: normalizeKey(key) } as unknown as Element;
    }
    return result as unknown as Element;
  }
  return createFragment(result);
}

/**
 * Automatic-runtime factory. `type` is an intrinsic tag (`"panel"`, `"textField"`, …) or a
 * component function; `props.children` holds the children; `key` comes separately.
 */
export function jsx(type: string | Component, props: Record<string, unknown> | null | undefined, key?: Key | null): Element {
  if (typeof type === "string") return createNode(type, props, key);
  if (typeof type === "function") return fromComponentResult(type(props ?? {}), key);
  throw new TypeError(`invalid JSX element type: ${type === null ? "null" : typeof type}`);
}

/** Same as {@link jsx} (static children). */
export const jsxs = jsx;

/** Development-mode factory; the extra arguments (source location) are ignored. */
export function jsxDEV(
  type: string | Component,
  props: Record<string, unknown> | null | undefined,
  key?: Key | null,
  _isStaticChildren?: boolean,
  _source?: unknown,
  _self?: unknown,
): Element {
  return jsx(type, props, key);
}

/**
 * Classic factory: `createElement(type, props, ...children)`. Also used by the automatic runtime
 * when a `key` follows a spread (`<row {...p} key="k" />`).
 */
export function createElement(
  type: string | Component,
  config?: Record<string, unknown> | null,
  ...children: unknown[]
): Element {
  const props: Record<string, unknown> = {};
  let key: Key | undefined;
  if (config) {
    for (const name of Object.keys(config)) {
      if (name === "key") {
        const k = config[name];
        if (k !== undefined && k !== null) key = k as Key;
      } else {
        props[name] = config[name];
      }
    }
  }
  if (children.length === 1) props.children = children[0];
  else if (children.length > 1) props.children = children;
  return jsx(type, props, key);
}
