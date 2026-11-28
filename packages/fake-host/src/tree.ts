// SPDX-License-Identifier: MIT
/** Helpers for UI trees (§6): finding nodes, their handlers, and readable text. */

export type WireNode = { type: string; key?: string; children?: WireNode[]; [prop: string]: unknown };

/** What identifies a node in a test: a handler id, a label/text, or a query. */
export type NodeQuery =
  | string
  | RegExp
  | { label?: string | RegExp; text?: string | RegExp; key?: string; type?: string; title?: string | RegExp }
  | ((node: WireNode) => boolean);

const HANDLER_ID = /^h:(0|[1-9][0-9]*)$/;

export function isHandlerId(s: unknown): s is string {
  return typeof s === "string" && HANDLER_ID.test(s);
}

/** Every node of `tree`, depth first, with its JSON pointer. */
export function walk(tree: unknown, visit: (node: WireNode, pointer: string) => void, pointer = ""): void {
  if (tree === null || typeof tree !== "object" || Array.isArray(tree)) return;
  const n = tree as WireNode;
  visit(n, pointer);
  (Array.isArray(n.children) ? n.children : []).forEach((c, i) => walk(c, visit, `${pointer}/children/${i}`));
}

const textOf = (v: unknown, q: string | RegExp): boolean => typeof v === "string" && (typeof q === "string" ? v === q : q.test(v));

/** Does `node` match `q` (a label, text or title; or a query object; or a predicate)? */
export function matches(node: WireNode, q: Exclude<NodeQuery, string> | string): boolean {
  if (typeof q === "function") return q(node);
  if (typeof q === "string" || q instanceof RegExp) {
    if (typeof q === "string" && isHandlerId(q)) return handlersOf(node).some((h) => h.id === q);
    return textOf(node.label, q) || textOf(node.text, q) || textOf(node.title, q);
  }
  if (q.type !== undefined && node.type !== q.type) return false;
  if (q.key !== undefined && node.key !== q.key) return false;
  if (q.label !== undefined && !textOf(node.label, q.label)) return false;
  if (q.text !== undefined && !textOf(node.text, q.text)) return false;
  if (q.title !== undefined && !textOf(node.title, q.title)) return false;
  return true;
}

export function findAll(tree: unknown, q: NodeQuery): WireNode[] {
  const out: WireNode[] = [];
  walk(tree, (n) => {
    if (matches(n, q as never)) out.push(n);
  });
  return out;
}

export function find(tree: unknown, q: NodeQuery): WireNode | undefined {
  return findAll(tree, q)[0];
}

/** Handler props of one node: `[{prop, id}]`, `prop` being `onClick` … or `actions.secondary`. */
export function handlersOf(node: WireNode): Array<{ prop: string; id: string }> {
  const out: Array<{ prop: string; id: string }> = [];
  for (const prop of ["onClick", "onChange", "onSubmit", "onToggle", "onIndexChange"]) {
    const v = node[prop];
    if (isHandlerId(v)) out.push({ prop, id: v });
  }
  const actions = node.actions as Record<string, { handler?: unknown }> | undefined;
  if (actions && typeof actions === "object") {
    for (const k of ["secondary", "options"]) {
      const h = actions[k]?.handler;
      if (isHandlerId(h)) out.push({ prop: `actions.${k}`, id: h });
    }
  }
  return out;
}

/** The node carrying handler `id` in `tree`, and the prop it is on. */
export function locateHandler(tree: unknown, id: string): { node: WireNode; prop: string } | undefined {
  let hit: { node: WireNode; prop: string } | undefined;
  walk(tree, (n) => {
    if (hit) return;
    const h = handlersOf(n).find((x) => x.id === id);
    if (h) hit = { node: n, prop: h.prop };
  });
  return hit;
}

/** Readable text of a tree: titles, labels, texts and values, one per line (for assertions and logs). */
export function textContent(tree: unknown): string {
  const lines: string[] = [];
  walk(tree, (n) => {
    for (const p of ["title", "label", "text", "description", "value", "trailing", "subtitle"]) {
      const v = n[p];
      if (typeof v === "string" && v !== "") lines.push(v);
      else if (typeof v === "number" || typeof v === "boolean") lines.push(`${p}=${String(v)}`);
    }
  });
  return lines.join("\n");
}
