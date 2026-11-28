// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * A small DOM builder. Everything the web UI draws is made of elements and text nodes created
 * here: no HTML string is ever parsed (no innerHTML or other HTML sinks), and no inline style
 * attribute is written (the page's CSP is `style-src 'self'`).
 */
import { ICON_PATHS } from "@bathysphere/renderer";

export type Child = Node | string | number | false | null | undefined | Child[];

export interface Props {
  class?: string | (string | false | null | undefined)[];
  text?: string;
  /** Attributes (`aria-*`, `role`, `type`, `href` …); `false`/`null`/`undefined` omit one. */
  attrs?: Record<string, string | number | boolean | null | undefined>;
  data?: Record<string, string>;
  on?: { [K in keyof HTMLElementEventMap]?: (ev: HTMLElementEventMap[K]) => void };
}

function append(el: Node, c: Child): void {
  if (c === null || c === undefined || c === false) return;
  if (Array.isArray(c)) {
    for (const x of c) append(el, x);
    return;
  }
  if (typeof c === "string" || typeof c === "number") el.appendChild(document.createTextNode(String(c)));
  // Anything else that is not a node (a hostd value of the wrong type reaching a view) is left out.
  else if (c instanceof Node) el.appendChild(c);
}

export function h<K extends keyof HTMLElementTagNameMap>(tag: K, props?: Props | null, ...children: Child[]): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (props) {
    const cls = Array.isArray(props.class) ? props.class.filter(Boolean).join(" ") : props.class;
    if (cls) el.className = cls;
    if (props.text !== undefined) el.textContent = props.text;
    if (props.attrs) {
      for (const [k, v] of Object.entries(props.attrs)) {
        if (v === false || v === null || v === undefined) continue;
        if (/^on/i.test(k) || k === "style" || k === "srcdoc") throw new Error(`attribute ${k} is not allowed`);
        el.setAttribute(k, v === true ? "" : String(v));
      }
    }
    if (props.data) for (const [k, v] of Object.entries(props.data)) el.dataset[k] = v;
    if (props.on) {
      for (const [ev, fn] of Object.entries(props.on)) if (fn) el.addEventListener(ev, fn as EventListener);
    }
  }
  for (const c of children) append(el, c);
  return el;
}

/** Replace all children of `el`. */
export function mount(el: Element, ...children: Child[]): void {
  el.replaceChildren();
  for (const c of children) append(el, c);
}

const SVG = "http://www.w3.org/2000/svg";

/** One of the §6.7 icons (path data from the renderer; plugins cannot supply SVG). */
export function icon(name: string, label?: string): SVGSVGElement {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("class", "icon");
  if (label) {
    svg.setAttribute("role", "img");
    svg.setAttribute("aria-label", label);
  } else {
    svg.setAttribute("aria-hidden", "true");
  }
  const d = (ICON_PATHS as Record<string, string | string[]>)[name];
  for (const pd of Array.isArray(d) ? d : d ? [d] : []) {
    const path = document.createElementNS(SVG, "path");
    path.setAttribute("d", pd);
    svg.appendChild(path);
  }
  return svg;
}

export type Tone = "neutral" | "good" | "warn" | "bad";

export function badge(text: string, tone: Tone = "neutral", extra?: string): HTMLSpanElement {
  return h("span", { class: ["badge", `tone-${tone}`, extra] }, text);
}

export function button(
  label: Child,
  onClick: (ev: MouseEvent) => void,
  opts: { variant?: "primary" | "secondary" | "danger" | "ghost"; disabled?: boolean; title?: string; testid?: string; type?: "button" | "submit" } = {},
): HTMLButtonElement {
  return h(
    "button",
    {
      class: ["btn", `btn-${opts.variant ?? "secondary"}`],
      attrs: { type: opts.type ?? "button", disabled: opts.disabled, title: opts.title, "data-testid": opts.testid },
      on: { click: onClick },
    },
    label,
  );
}

/** A labelled switch (a checkbox with `role="switch"`). */
export function switchControl(opts: {
  id: string;
  label: string;
  description?: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}): HTMLElement {
  const input = h("input", {
    attrs: { type: "checkbox", role: "switch", id: opts.id, checked: opts.checked, disabled: opts.disabled },
    on: { change: () => opts.onChange(input.checked) },
  });
  input.checked = opts.checked;
  return h(
    "div",
    { class: ["field", "field-switch", opts.disabled && "is-disabled"] },
    h("label", { attrs: { for: opts.id }, class: "field-label" }, opts.label, opts.description ? h("span", { class: "field-hint" }, opts.description) : null),
    h("span", { class: "switch" }, input, h("span", { class: "switch-track", attrs: { "aria-hidden": "true" } })),
  );
}

export function emptyState(title: string, body?: Child, action?: Child): HTMLElement {
  return h("div", { class: "empty" }, h("p", { class: "empty-title" }, title), body ? h("p", { class: "empty-body" }, body) : null, action ?? null);
}

export function spinner(label = "Loading"): HTMLElement {
  return h("div", { class: "loading", attrs: { role: "status" } }, h("span", { class: "spinner", attrs: { "aria-hidden": "true" } }), h("span", null, label));
}

/** A notice box (errors, the "confirm on your handheld" state …). */
export function notice(tone: Tone, title: string, ...body: Child[]): HTMLElement {
  return h("div", { class: ["notice", `tone-${tone}`], attrs: { role: tone === "bad" ? "alert" : "status" } }, h("p", { class: "notice-title" }, title), ...body);
}

/** Count Unicode scalar values (SPEC conventions). */
export function chars(s: string): number {
  return [...s].length;
}
