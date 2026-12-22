// SPDX-License-Identifier: GPL-2.0-or-later
// A store-page section's element tree (§6.8, §7.4), drawn display only: the plugin's own elements, inline styles and
// class names under `data-bs-plugin`, which its checked CSS (§6.9) is scoped to, and its `style` elements. hostd
// checked the tree; this draws it again as defence in depth: no handler, link, media, form or URL attribute, and
// Steam's components (not on a store page) as a `div` around their children.

interface ElNode {
  key?: string;
  tag?: string;
  text?: string;
  slot?: unknown;
  props?: Record<string, unknown>;
  children?: ElNode[];
}

const SVG = "http://www.w3.org/2000/svg";
/** Never drawn, in any case of letters: anything that runs, loads, submits, plays or animates. */
const BLOCKED = new Set(["script", "iframe", "frame", "frameset", "object", "embed", "link", "meta", "base", "template", "noscript", "portal", "math", "html", "head", "body", "title", "foreignobject", "image", "img", "video", "audio", "source", "track", "picture", "canvas", "form", "input", "textarea", "select", "button", "use", "animate", "animatemotion", "animatetransform", "set", "feimage", "slot", "dialog"]);
/** Attributes never set: handlers, URL attributes and the host's own. */
const UNSAFE = /^(on|dangerously|formaction$|action$|srcset$|srcdoc$|src$|href$|poster$|xlink|data-bathysphere|data-bs-|ref$|key$|style$)/i;
/** Steam's §6.8 rule 10 confinement of a mount: nothing it draws reaches outside its box. */
const CONFINE = "display:block!important;contain:layout paint!important;isolation:isolate!important;position:relative!important;overflow:hidden!important";

/** CSS text with every string that names host media (`asset:`, `data-sha256:`) emptied: a store page has none. */
export const noMedia = (css: string): string =>
  css.replace(/\\[\s\S]|"((?:[^"\\]|\\[\s\S])*)"/g, (all, s: string | undefined) => (s !== undefined && /^(?:asset:|data-sha256:)/.test(s) ? '"about:invalid"' : all));

/** Draw `children` of an element tree into `into`, a fresh element under the plugin's `data-bs-plugin`. */
function drawElements(into: Element, children: ElNode[] | undefined, svg = false): void {
  for (const n of children ?? []) {
    if (n.slot !== undefined) continue;
    if (n.text !== undefined) {
      into.append(n.text);
      continue;
    }
    let tag = n.tag ?? "div";
    if (/^[A-Z]/.test(tag) && !svg) tag = "div";
    // No custom element (a hyphen) and no name the browser would read as a blocked one.
    if (!/^[a-zA-Z][a-zA-Z0-9]*$/.test(tag) || BLOCKED.has(tag.toLowerCase())) continue;
    const inSvg = svg || tag === "svg";
    if (tag.toLowerCase() === "a") tag = "span";
    const el = inSvg ? document.createElementNS(SVG, tag) : document.createElement(tag);
    const p = n.props ?? {};
    for (const [k, v] of Object.entries(p)) {
      if (UNSAFE.test(k) || !/^[a-zA-Z_:][-a-zA-Z0-9_:.]*$/.test(k)) continue;
      if (v === true || v === "") el.setAttribute(k, "");
      else if (typeof v === "string" || typeof v === "number") el.setAttribute(k, `${v}`);
    }
    const style = p["style"];
    if (style && typeof style === "object") {
      for (const [k, v] of Object.entries(style as Record<string, unknown>)) {
        if (typeof v !== "string" && typeof v !== "number") continue;
        const name = k.startsWith("--") ? k : k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);
        (el as HTMLElement).style.setProperty(name, noMedia(`${v}`));
      }
    }
    if (tag.toLowerCase() === "style") el.textContent = noMedia((n.children ?? []).map((c) => c.text ?? "").join(""));
    else drawElements(el, n.children, inSvg);
    into.append(el);
  }
}

/**
 * Where a section's element tree is drawn: a closed shadow root of its own on a confined host, holding the plugin's
 * checked stylesheets and its elements under `data-bs-plugin`. Neither the store's nor the section's CSS reaches it, and
 * nothing in it is drawn outside its box (`position: fixed` included).
 */
export class Mount {
  private readonly sheet = document.createElement("style");
  private readonly inner = document.createElement("div");

  constructor(into: Element, plugin: string) {
    const host = into.appendChild(document.createElement("div"));
    host.setAttribute("style", CONFINE);
    const root = host.attachShadow({ mode: "closed" });
    this.inner.setAttribute("data-bs-plugin", plugin);
    root.append(this.sheet, this.inner);
  }

  draw(children: ElNode[] | undefined, sheets: string): void {
    this.inner.replaceChildren();
    drawElements(this.inner, children);
    this.style(sheets);
  }

  style(sheets: string): void {
    this.sheet.textContent = sheets;
  }
}
