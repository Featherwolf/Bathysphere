// SPDX-License-Identifier: MIT
/**
 * Turns an authored tree (handlers are functions) into a wire tree (handlers are `"h:<n>"` ids)
 * and checks it against every rule of SPEC §6 ({@link validateWireTree}, the host's own rules), so
 * a plugin gets a precise error instead of the host's generic error card.
 *
 * While converting:
 * - handler props (`onClick`, `onChange`, `onSubmit`, `onToggle`, `onIndexChange`) and the
 *   `handler` of each `actions` entry become ids;
 * - `undefined` and `null` props are left out (`<Button icon={cond ? "x" : null}>`), except
 *   `progress.value`, where `null` means "busy";
 * - lone UTF-16 surrogates (e.g. from `.slice()` through an emoji) become U+FFFD: the host's JSON
 *   parser rejects them, which would lose the whole message.
 */
import { isPlainObject, utf8Length } from "../internal/json.js";
import { describe, flattenChildren, isElementLike, isNodeType, toContainerChildren } from "./create.js";
import type { Element, HandlerId, WireNode } from "./nodes.js";
import { FRAGMENT } from "./nodes.js";
import { LIMITS, TreeError, validateWireTree, type TreeContext } from "./validate.js";

export { LIMITS, TreeError, validateWireTree };

/** A handler function as stored by the SDK. */
export type AnyHandler = (value?: unknown) => unknown;

export interface SerializedTree {
  tree: WireNode;
  /** Handler ids used in `tree` and their functions. */
  handlers: Map<HandlerId, AnyHandler>;
  /** Number of nodes. */
  nodes: number;
  /** UTF-8 size of `JSON.stringify(tree)`. */
  bytes: number;
}

const HANDLER_PROP = /^on[A-Z]/;
const MAX_PROP_NESTING = 16;
const HAS_SURROGATE = /[\uD800-\uDFFF]/;

/** `s` with lone surrogates replaced by U+FFFD (what ES2024 `String.prototype.toWellFormed` does). */
export function toWellFormed(s: string): string {
  if (!HAS_SURROGATE.test(s)) return s;
  let out = "";
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff) {
      const d = i + 1 < s.length ? s.charCodeAt(i + 1) : 0;
      if (d >= 0xdc00 && d <= 0xdfff) {
        out += s[i]! + s[i + 1]!;
        i++;
      } else out += "�";
    } else if (c >= 0xdc00 && c <= 0xdfff) out += "�";
    else out += s[i]!;
  }
  return out;
}

let fallbackCounter = 0;

/**
 * Serializes `root`. Each distinct handler function gets a fresh id from `nextId` (the same
 * function used twice in one tree shares one id; each use still counts toward the 500 handler
 * props). A root fragment must hold exactly one node, and the root must be a `panel`. `context`
 * (the plugin's manifest, see `treeContextFromManifest`) enables the `instructions` and `setting`
 * checks; the SDK passes it when rendering. Throws {@link TreeError}.
 */
export function serializeTree(
  root: Element | null | undefined,
  nextId: () => number = () => ++fallbackCounter,
  context?: TreeContext,
): SerializedTree {
  const handlers = new Map<HandlerId, AnyHandler>();
  const ids = new Map<AnyHandler, HandlerId>();
  let nodes = 0;

  const handlerId = (fn: AnyHandler, path: string): HandlerId => {
    const existing = ids.get(fn);
    if (existing) return existing;
    if (handlers.size >= LIMITS.maxHandlers) {
      throw new TreeError(`more than ${LIMITS.maxHandlers} handlers`, path, "too-many-handlers");
    }
    const id: HandlerId = `h:${nextId()}`;
    ids.set(fn, id);
    handlers.set(id, fn);
    return id;
  };

  const checkString = (s: string, path: string, max: number): void => {
    // Cheap length test first: UTF-8 bytes >= UTF-16 units and <= 3 per unit.
    if (s.length * 3 > max && utf8Length(s) > max) {
      throw new TreeError(`string longer than ${max} bytes (${utf8Length(s)})`, path, "string-too-long");
    }
  };

  /** Image data URLs and `richText.html` have their own limits (§6.3); the wire check is exact. */
  const stringLimit = (s: string, html: boolean): number =>
    html ? LIMITS.maxRichTextBytes : s.startsWith("data:image/") ? LIMITS.maxImageDataBytes : LIMITS.maxStringBytes;

  const cloneValue = (v: unknown, path: string, depth: number, html = false): unknown => {
    if (depth > MAX_PROP_NESTING) throw new TreeError("prop value nested too deeply", path);
    switch (typeof v) {
      case "string": {
        const w = toWellFormed(v);
        checkString(w, path, stringLimit(w, html));
        return w;
      }
      case "number":
        if (!Number.isFinite(v)) throw new TreeError(`${String(v)} is not a valid number`, path);
        return v;
      case "boolean":
        return v;
      case "object": {
        if (v === null) return null;
        if (Array.isArray(v)) return v.map((x, i) => cloneValue(x, `${path}[${i}]`, depth + 1));
        if (!isPlainObject(v)) throw new TreeError("prop values must be plain JSON data", path);
        const out: Record<string, unknown> = {};
        for (const k of Object.keys(v)) {
          const x = v[k];
          if (x === undefined) continue;
          checkString(k, path, LIMITS.maxStringBytes);
          out[toWellFormed(k)] = cloneValue(x, `${path}.${k}`, depth + 1);
        }
        return out;
      }
      case "function":
        throw new TreeError(
          "functions are only allowed as handler props (onClick, onChange, onSubmit, onToggle, onIndexChange) and actions handlers",
          path,
        );
      default:
        throw new TreeError(`a ${typeof v} cannot be sent`, path);
    }
  };

  /** `actions: {secondary?: {label, handler}, options?: {label, handler}}` with function handlers. */
  const cloneActions = (v: unknown, path: string): unknown => {
    if (!isPlainObject(v)) return cloneValue(v, path, 0);
    const out: Record<string, unknown> = {};
    for (const slot of Object.keys(v)) {
      const a = v[slot];
      if (a === undefined || a === null) continue;
      if (!isPlainObject(a)) {
        out[toWellFormed(slot)] = cloneValue(a, `${path}.${slot}`, 1);
        continue;
      }
      const entry: Record<string, unknown> = {};
      for (const k of Object.keys(a)) {
        const x = a[k];
        if (x === undefined) continue;
        entry[toWellFormed(k)] =
          k === "handler" && typeof x === "function" ? handlerId(x as AnyHandler, `${path}.${slot}.handler`) : cloneValue(x, `${path}.${slot}.${k}`, 2);
      }
      out[toWellFormed(slot)] = entry;
    }
    return out;
  };

  const walk = (node: unknown, depth: number, path: string): Record<string, unknown> => {
    if (!isElementLike(node) || !isNodeType(node.type)) {
      throw new TreeError(
        isElementLike(node) ? `unknown node type "${node.type}"` : `expected a UI node, got ${describe(node)}`,
        path,
        isElementLike(node) ? "unknown-type" : isPlainObject(node) ? "missing-type" : "not-an-object",
      );
    }
    const type = node.type;
    if (depth > LIMITS.maxDepth) throw new TreeError(`deeper than ${LIMITS.maxDepth} levels`, path, "too-deep");
    nodes++;
    if (nodes > LIMITS.maxNodes) throw new TreeError(`more than ${LIMITS.maxNodes} nodes`, path, "too-many-nodes");
    const out: Record<string, unknown> = { type };
    for (const name of Object.keys(node)) {
      if (name === "type") continue;
      const v = node[name];
      if (v === undefined) continue;
      if (v === null && !(type === "progress" && name === "value")) continue;
      if (name === "children") {
        out.children = walkChildren(type, v, depth, path);
        continue;
      }
      if (typeof v === "function") {
        if (!HANDLER_PROP.test(name)) {
          throw new TreeError(
            `prop "${name}" is a function; only handler props (onClick, onChange, onSubmit, onToggle, onIndexChange) may be`,
            path,
          );
        }
        out[name] = handlerId(v as AnyHandler, `${path}.${name}`);
        continue;
      }
      if (name === "key" && typeof v !== "string") throw new TreeError("key must be a string", path, "invalid-prop");
      if (name === "actions") {
        out.actions = cloneActions(v, `${path}.actions`);
        continue;
      }
      out[toWellFormed(name)] = cloneValue(v, `${path}.${name}`, 0, type === "richText" && name === "html");
    }
    return out;
  };

  const walkChildren = (parentType: string, children: unknown, depth: number, path: string): unknown[] => {
    if (!Array.isArray(children)) throw new TreeError("children must be an array", path, "invalid-prop");
    let items;
    try {
      items = flattenChildren(children);
    } catch (e) {
      throw new TreeError(e instanceof Error ? e.message : String(e), path);
    }
    const out: unknown[] = [];
    let i = 0;
    for (const child of items) {
      const childPath = `${path}/${typeof child === "string" ? "text" : child.type}[${i}]`;
      if (typeof child === "string") {
        throw new TreeError("bare strings are not nodes; use ui.text()", childPath, "not-an-object");
      }
      if (parentType === "list" && child.type !== "listItem") {
        throw new TreeError(`list children must be listItem nodes, got "${child.type}"`, childPath, "invalid-child");
      }
      out.push(walk(child, depth + 1, childPath));
      i++;
    }
    return out;
  };

  let start: unknown = root;
  if (root === null || root === undefined) {
    throw new TreeError("render returned nothing; return a UI node such as ui.panel(...)", "");
  }
  if (isElementLike(root) && root.type === FRAGMENT) {
    let kids;
    try {
      kids = toContainerChildren(flattenChildren(root));
    } catch (e) {
      throw new TreeError(e instanceof Error ? e.message : String(e), "");
    }
    if (kids.length !== 1) {
      throw new TreeError(`the root must be a single node, got a fragment with ${kids.length} nodes`, "");
    }
    start = kids[0];
  }
  if (isElementLike(start) && isNodeType(start.type) && start.type !== "panel") {
    throw new TreeError(
      `the root must be a panel, got "${start.type}"; wrap the tree in ui.panel(...) or <Panel>`,
      "",
      "root-not-panel",
      "",
    );
  }
  const rootType = isElementLike(start) ? start.type : "root";
  const tree = walk(start, 1, rootType) as unknown as WireNode;
  // Everything the host checks (sizes, known props, types, enums, ranges, keys, handler props
  // counted per use, ...): same rules, codes and pointers as bathys-proto.
  const stats = validateWireTree(tree, context);
  return { tree, handlers, nodes, bytes: stats.bytes };
}
