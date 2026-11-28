// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// What the in-Steam renderer draws differently from the other renderers (§6.5, §6.2, §7.3):
// - `textField {secret: true}` is not drawn: the host line "Enter this in Bathysphere Home"
//   takes its place (hostd never sends a secret field's value to the shim anyway);
// - a `setting` that hostd delivered with its control (label, control, current value, §6.2) is
//   drawn as that control and a change is `ui.setting`; one marked `homeOnly` (a `when` toggle,
//   which shim-l3 may not change) and a bare `{type, key}` from a hostd that does not expand
//   settings are host lines "Change this in Bathysphere Home";
// - `code` has no Copy button unless the host enables it (`copy: true`): it can write the clipboard
//   in SharedJSContext and reports each Copy with the shim op `copy.done` (§6.2, D-COPY-PATH);
//   until a device run shows the clipboard works there, it stays off.
// Each replacement is a readable stop, so no focusable content disappears (§6.5).
// It also indexes the plain text fields and text settings by the renderer's stop id, so A on one
// opens Steam's TextField (the on-screen keyboard works only there, §7.3).

export const HOST_LINE_SECRET = "Enter this in Bathysphere Home";
export const HOST_LINE_SETTING = "Change this in Bathysphere Home";

export interface TextFieldInfo {
  label: string;
  value: string;
  placeholder?: string;
  onChange?: string;
  onSubmit?: string;
  /** A `text` setting: the entered value is a `ui.setting` for this key, not a plugin handler. */
  setting?: string;
}

type Node = Record<string, unknown> & { type?: unknown; key?: unknown; children?: unknown };

function hostLine(text: string, key: unknown): Node {
  const n: Node = { type: "text", text, variant: "muted", focusStop: true, wrap: true };
  if (typeof key === "string") n.key = key;
  return n;
}

export interface PreprocessOptions {
  /** Keep `code` Copy buttons (the host copies and sends `copy.done`). Default false. */
  copy?: boolean;
}

/**
 * The L3 form of a delivered tree and the index of its text fields by stop id (`k:<key>`,
 * `p:<path>` or a text setting's `s:<key>`, the renderer's restore identity, packages/renderer
 * src/view.ts `stopId`). Anything that is not a plain object is returned as is (the renderer's
 * gate reports it).
 */
export function preprocess(tree: unknown, opts: PreprocessOptions = {}): { tree: unknown; fields: Map<string, TextFieldInfo> } {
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
    if (node.type === "setting") {
      if (typeof node.control !== "string" || node.homeOnly === true) return hostLine(HOST_LINE_SETTING, undefined);
      // The renderer draws a text setting as a text field with the setting's stop id `s:<key>`.
      if (node.control === "text" && typeof node.key === "string") {
        fields.set(`s:${node.key}`, { label: String(node.label ?? ""), value: String(node.value ?? ""), setting: node.key });
      }
      return node;
    }
    let out: Node = node;
    if (node.type === "code" && node.copy !== false && opts.copy !== true) out = { ...node, copy: false };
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
