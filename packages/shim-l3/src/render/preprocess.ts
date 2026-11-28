// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// What the in-Steam renderer draws differently from the other renderers (§6.5, §6.2, §7.3):
// - `textField {secret: true}` is not drawn: the host line "Enter this in Bathysphere Home"
//   takes its place (hostd never sends a secret field's value to the shim anyway);
// - `setting` nodes are host lines "Change this in Bathysphere Home": `when` toggles must be
//   (§6.2), and SPEC v1.1 gives shim-l3 no op to read any setting's manifest label, type or
//   value, so no setting control can be drawn on L3 (README "Deviations");
// - `code` has no Copy button: §7.1 has no clipboard op for the shim (README "Deviations").
// Each replacement is a readable stop, so no focusable content disappears (§6.5).
// It also indexes the plain text fields by the renderer's stop id, so A on one opens Steam's
// TextField (the on-screen keyboard works only there, §7.3).

export const HOST_LINE_SECRET = "Enter this in Bathysphere Home";
export const HOST_LINE_SETTING = "Change this in Bathysphere Home";

export interface TextFieldInfo {
  label: string;
  value: string;
  placeholder?: string;
  onChange?: string;
  onSubmit?: string;
}

type Node = Record<string, unknown> & { type?: unknown; key?: unknown; children?: unknown };

function hostLine(text: string, key: unknown): Node {
  const n: Node = { type: "text", text, variant: "muted", focusStop: true, wrap: true };
  if (typeof key === "string") n.key = key;
  return n;
}

/**
 * The L3 form of a delivered tree and the index of its text fields by stop id (`k:<key>` or
 * `p:<path>`, the renderer's restore identity, packages/renderer src/view.ts `stopId`).
 * Anything that is not a plain object is returned as is (the renderer's gate reports it).
 */
export function preprocess(tree: unknown): { tree: unknown; fields: Map<string, TextFieldInfo> } {
  const fields = new Map<string, TextFieldInfo>();
  const visit = (n: unknown, path: string, depth: number): unknown => {
    if (typeof n !== "object" || n === null || Array.isArray(n) || depth > 40) return n;
    const node = n as Node;
    if (node.type === "textField") {
      if (node.secret === true) return hostLine(HOST_LINE_SECRET, node.key);
      const id = typeof node.key === "string" ? `k:${node.key}` : `p:${path}`;
      const info: TextFieldInfo = { label: String(node.label ?? ""), value: String(node.value ?? "") };
      if (typeof node.placeholder === "string") info.placeholder = node.placeholder;
      if (typeof node.onChange === "string") info.onChange = node.onChange;
      if (typeof node.onSubmit === "string") info.onSubmit = node.onSubmit;
      fields.set(id, info);
      return node;
    }
    if (node.type === "setting") return hostLine(HOST_LINE_SETTING, undefined);
    let out: Node = node;
    if (node.type === "code" && node.copy !== false) out = { ...node, copy: false };
    if (Array.isArray(node.children)) {
      const kids = node.children.map((c, i) => visit(c, `${path}/children/${i}`, depth + 1));
      if (kids.some((k, i) => k !== (node.children as unknown[])[i])) out = { ...out, children: kids };
    }
    return out;
  };
  return { tree: visit(tree, "", 0), fields };
}

/** A placeholder tree shown before the plugin's first tree arrives: one readable stop. */
export function placeholderTree(title: string, loading = "Loading"): unknown {
  return {
    type: "panel",
    children: [
      { type: "text", text: title.length ? `${loading} ${title}` : loading, variant: "muted", focusStop: true },
      { type: "skeleton", shape: "lines", count: 2 },
    ],
  };
}

/** A paused sub-slot (its error boundary tripped). */
export function pausedTree(title: string): unknown {
  return {
    type: "panel",
    children: [{ type: "callout", tone: "warn", text: `${title}: paused on this Steam build. It is still available in Bathysphere Home.`, focusStop: true }],
  };
}
