// SPDX-License-Identifier: GPL-2.0-or-later
// In Chromium: a checked element tree drawn as plain elements (Steam's components and slots as `div`s) in a mount as
// shim-l3 makes one (§6.8 rule 10), with the plugin's checked CSS, under shim-l3's paint budget (§6.8 rule 15).
import { confine } from "../../../packages/shim-l3/src/elements";
import { budget, type Drop } from "../../../packages/shim-l3/src/render/budget";

type Node = { text?: string; tag?: string; props?: Record<string, unknown>; children?: Node[] };

function draw(n: Node, svg: boolean): globalThis.Node {
  if (n.text !== undefined) return document.createTextNode(n.text);
  const tag = n.tag && !/^[A-Z]/.test(n.tag) ? n.tag : "div";
  const inSvg = svg || tag === "svg";
  const e = inSvg ? document.createElementNS("http://www.w3.org/2000/svg", tag) : document.createElement(tag);
  for (const [k, v] of Object.entries(n.props ?? {})) {
    if (k === "style" && v && typeof v === "object") for (const [p, x] of Object.entries(v)) (e as HTMLElement).style.setProperty(p, `${x}`);
    else if (typeof v === "number" || v === true || (typeof v === "string" && !/^h:\d+$/.test(v))) {
      try {
        e.setAttribute(k === "className" ? "class" : k, v === true ? "" : `${v}`);
      } catch {
        // a component prop that is no attribute name
      }
    }
  }
  for (const c of n.children ?? []) e.append(draw(c, inSvg));
  return e;
}

(window as unknown as Record<string, unknown>)["__draw"] = (tree: { children: Node[] }, sheets: string[], plugin: string, width: number): Drop[] => {
  document.head.replaceChildren(...sheets.map((s) => Object.assign(document.createElement("style"), { textContent: s })));
  const mount = document.createElement("div");
  confine(mount);
  mount.style.width = `${width}px`;
  const inner = mount.appendChild(document.createElement("div"));
  inner.setAttribute("data-bs-plugin", plugin);
  inner.append(...tree.children.map((c) => draw(c, false)));
  document.body.replaceChildren(mount);
  const drops: Drop[] = [];
  budget(mount, () => [...document.styleSheets], (d) => drops.push(...d))();
  return drops;
};
