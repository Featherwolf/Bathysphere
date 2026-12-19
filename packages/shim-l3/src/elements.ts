// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The `elements` point (SPEC §6.8, §6.9, §7.3): what element trees are drawn with in Steam.
//
// - Steam's components by name, from the pack's `elements` lookups (`component.<name>`, the
//   `renderer.*` ones where they match): a component, or for the dialog parts Steam makes with a
//   factory that leaves no markers, the readable class its component draws a `div` with. A lookup
//   that does not resolve pauses nothing: that component draws as a `div` with its children.
// - Decky's class maps (`classes.<map>`, whole maps): a token `bs-<map>-<key>` in a `class` or in a
//   class selector of plugin CSS becomes Steam's class; one that does not resolve stays as written.
//   Where Steam bundles a map's rules into several modules (merged by the resolver), it becomes each
//   of their classes: all of them in a `class`, `:is(.a, .b)` in a selector (its most specific variant's specificity).
// - Plugin CSS (`styles {plugin, sheets}`, already checked and `@scope`d by hostd): `style`
//   elements of shim-l3's own in each document that holds one of the plugin's mounts, with class
//   tokens mapped and host media given their `blob:` URLs.
// - The self-test (hidden test mount in Steam's main window): a scoped rule applies inside it and
//   not beside it, a `position: fixed` child's box stays inside it, and the Popover API and `inert`
//   are there. Health names what draws as a `div` and which maps stay as written.
import type { Health } from "./health";
import type { Resolution } from "./resolver";
import { get, isObject } from "./util";

export const CLASS_MAPS = [
  "staticClasses",
  "gamepadDialogClasses",
  "quickAccessMenuClasses",
  "appDetailsClasses",
  "quickAccessControlsClasses",
  "appDetailsHeaderClasses",
  "scrollPanelClasses",
  "gamepadSliderClasses",
  "gamepadContextMenuClasses",
  "gamepadTabbedPageClasses",
  "mainMenuAppRunningClasses",
  "libraryAssetImageClasses",
  "achievementClasses",
  "basicAppDetailsSectionStylerClasses",
  "playSectionClasses",
] as const;

/** Steam's components (§6.8 rule 9; Menu and MenuItem drawn in Steam's context menu, MenuGroup host-written). */
export const STEAM_COMPONENTS = [
  "Focusable", "DialogButton", "DialogButtonPrimary", "DialogButtonSecondary", "Field", "ToggleField", "Toggle", "DialogCheckbox",
  "SliderField", "Dropdown", "DropdownItem", "TextField", "Spinner", "SteamSpinner", "ProgressBar", "ProgressBarWithInfo",
  "ProgressBarItem", "Marquee", "Tabs", "SidebarNavigation", "ScrollPanelGroup", "DialogBody", "DialogBodyText", "DialogHeader",
  "DialogSubHeader", "DialogFooter", "DialogControlsSection", "DialogControlsSectionHeader", "ModalRoot", "ConfirmModal", "Menu",
  "MenuItem",
] as const;

/** Modal components: drawn by Steam's modal manager (a `Menu` by its context menu) first in a modal's tree, elsewhere as a `div`. */
export const MODALS = new Set(["ModalRoot", "ConfirmModal", "SimpleModal", "ModalPosition", "Menu"]);

/** The lookup of a component, where it is not `component.<name>`. */
const LOOKUP: Record<string, string> = {
  Focusable: "renderer.focusable",
  DialogButton: "renderer.dialogButton",
  DialogButtonSecondary: "renderer.dialogButton",
  ModalRoot: "renderer.modalRoot",
  TextField: "renderer.textField",
  ProgressBarItem: "component.progressBarWithInfo",
  MenuItem: "contextMenu.menuItem",
};
export const lookupOf = (name: string): string => LOOKUP[name] ?? `component.${name[0]!.toLowerCase()}${name.slice(1)}`;

const TOKEN = /^bs-([A-Za-z]+)-([A-Za-z0-9_]+)$/;
const SCOPE_TEST = "bathysphere.selftest";

/** The point's resolution: components, class maps, plugin CSS. */
export class Elements {
  /** Name → Steam's component, or the readable class its component draws a `div` with. */
  readonly steam = new Map<string, unknown>();
  readonly maps = new Map<string, Record<string, unknown>>();
  readonly styles: Styles;

  constructor(
    res: Resolution,
    readonly showModal: unknown,
    media: (plugin: string, ref: string) => string | null,
    /** Steam's function that opens a context menu (`contextMenu.show`). */
    readonly showContextMenu: unknown = null,
  ) {
    for (const n of STEAM_COMPONENTS) {
      const v = res.value(lookupOf(n));
      if (typeof v === "function" || (typeof v === "object" && v !== null) || typeof v === "string") this.steam.set(n, v);
    }
    for (const m of CLASS_MAPS) {
      const v = res.value(`classes.${m}`);
      if (isObject(v)) this.maps.set(m, v);
    }
    this.styles = new Styles((plugin, text) => this.css(text, (ref) => media(plugin, ref)));
  }

  /** What draws as a `div` and which maps stay as written (health). */
  missing(): string | undefined {
    const comps = STEAM_COMPONENTS.filter((n) => !this.steam.has(n));
    const maps = CLASS_MAPS.filter((m) => !this.maps.has(m));
    const parts = [comps.length ? `drawn as a div: ${comps.join(", ")}` : "", maps.length ? `class tokens as written: ${maps.join(", ")}` : ""];
    return parts.filter(Boolean).join("; ") || undefined;
  }

  /** Steam's classes for a token `bs-<map>-<key>`: one value, or one per module that bundles the map; none for another token. */
  variants(t: string): string[] {
    const m = TOKEN.exec(t);
    const v = m ? get(this.maps.get(m[1]!), m[2]!) : undefined;
    return (Array.isArray(v) ? v : [v]).filter((x): x is string => typeof x === "string" && !!x);
  }

  /** A `class` value with its tokens mapped: each variant's classes, else the token itself (it matches nothing of Steam's). */
  classes(v: unknown): string | undefined {
    return typeof v === "string" ? v.split(/\s+/).filter(Boolean).map((t) => this.variants(t).join(" ") || t).join(" ") : undefined;
  }

  /**
   * Checked CSS (a stylesheet, or an inline value) as shim-l3 applies it: class selectors' tokens
   * mapped (outside strings), and each string that is a host media reference (`asset:`,
   * `data-sha256:`, what hostd rewrote `url()`s to) its `blob:` URL, or `about:invalid` until it
   * arrives (an unknown scheme would load nothing either; the plugin's surfaces draw again then).
   */
  css(text: string, media: (ref: string) => string | null): string {
    // an escape outside a string (`\"` in an ident) is passed over whole, so it never starts a string
    return text.replace(/\\[\s\S]|"((?:[^"\\]|\\[\s\S])*)"|\.(bs-[A-Za-z]+-[A-Za-z0-9_]+)(?![\w-])/g, (all, str: string | undefined, tok: string | undefined) => {
      if (str === undefined && tok === undefined) return all;
      if (tok !== undefined) {
        // a composed value `a b` is `.a.b`; several modules' values are `:is(…)`, as specific as its most specific one
        const vs = this.variants(tok).map((v) => v.split(/\s+/).filter(Boolean).map((c) => `.${cssEscape(c)}`).join(""));
        return !vs.length ? all : vs.length > 1 ? `:is(${vs.join(", ")})` : vs[0]!;
      }
      if (!/^(?:asset:[^"\\]+|data-sha256:[0-9a-f]{64})$/.test(str!)) return all;
      return `"${(media(str!) ?? "about:invalid").replace(/["\\\n]/g, "")}"`;
    });
  }
}

function cssEscape(s: string): string {
  const C = (globalThis as { CSS?: { escape?(s: string): string } }).CSS;
  return C?.escape ? C.escape(s) : s.replace(/[^\w-]/g, (c) => `\\${c}`);
}

/** How long (ms) work for a plugin that took `ms` waits before it runs again (§6.8 rule 15): ten times that, at least `least`. */
export const pause = (ms: number, least: number): number => Math.max(least, 10 * ms);

/**
 * Plugin CSS in Steam's documents: one host `style` element per plugin in each document that holds
 * one of its mounts, while one is there (§6.9 rule 5).
 */
export class Styles {
  private readonly sheets = new Map<string, string[]>();
  private readonly docs = new Map<Document, Map<string, { n: number; el: HTMLStyleElement }>>();
  /** When each plugin's elements may be written again, and the write that waits for it. */
  private readonly next = new Map<string, number>();
  private readonly waiting = new Map<string, ReturnType<typeof setTimeout>>();

  constructor(private readonly text: (plugin: string, css: string) => string) {}

  /** `styles {plugin, sheets}`. */
  set(plugin: string, sheets: string[]): void {
    this.sheets.set(plugin, sheets);
    this.refresh(plugin);
  }

  /** The sheets changed, or host media arrived (`refs`; null: any): write the plugin's elements again if they use it. */
  refresh(plugin: string, refs: Set<string> | null = null): void {
    const css = (this.sheets.get(plugin) ?? []).join("\n");
    if (refs && ![...refs].some((r) => css.includes(r))) return;
    // each write recalculates the document's styles and layout: the next waits ten times as long, at least 100 ms
    if (this.waiting.has(plugin)) return;
    const wait = (this.next.get(plugin) ?? 0) - performance.now();
    if (wait > 0) {
      this.waiting.set(plugin, setTimeout(() => (this.waiting.delete(plugin), this.refresh(plugin)), wait));
      return;
    }
    const t0 = performance.now();
    for (const m of this.docs.values()) {
      const e = m.get(plugin);
      if (!e) continue;
      e.el.textContent = this.text(plugin, (this.sheets.get(plugin) ?? []).join("\n"));
      void e.el.offsetHeight; // the recalculation, now: it counts
    }
    this.next.set(plugin, performance.now() + pause(performance.now() - t0, 100));
  }

  /** A mount of `plugin` is in `doc`: its CSS is there until the last one leaves. */
  attach(plugin: string, doc: Document): () => void {
    let m = this.docs.get(doc);
    if (!m) this.docs.set(doc, (m = new Map()));
    let e = m.get(plugin);
    if (!e) {
      const el = doc.createElement("style");
      el.setAttribute("data-bathysphere-l3-styles", plugin);
      el.textContent = this.text(plugin, (this.sheets.get(plugin) ?? []).join("\n"));
      (doc.head ?? doc.documentElement).appendChild(el);
      m.set(plugin, (e = { n: 0, el }));
    }
    e.n++;
    let done = false;
    return () => {
      if (done) return;
      done = true;
      if (--e.n > 0) return;
      e.el.remove();
      m.delete(plugin);
      if (!m.size) this.docs.delete(doc);
      if (![...this.docs.values()].some((x) => x.has(plugin))) this.next.delete(plugin);
    };
  }

  /** The plugin's stylesheets in `doc`, the `styles` push's and its trees' `style` elements (the paint budget reads them, §6.8 rule 15). */
  sheetsIn(plugin: string, doc: Document): CSSStyleSheet[] {
    const els = [this.docs.get(doc)?.get(plugin)?.el, ...doc.querySelectorAll<HTMLStyleElement>(`[data-bs-plugin="${plugin}"] style`)];
    return els.flatMap((e) => (e?.sheet ? [e.sheet] : []));
  }

  /** Every host style element (teardown). */
  clear(): void {
    for (const t of this.waiting.values()) clearTimeout(t);
    this.waiting.clear();
    this.next.clear();
    for (const m of this.docs.values()) for (const e of m.values()) e.el.remove();
    this.docs.clear();
  }
}

/** A mount's host element: `contain: layout paint` and `isolation: isolate`, inline with `!important` (§6.8 rule 10). */
export function confine(el: HTMLElement): void {
  el.style.setProperty("contain", "layout paint", "important");
  el.style.setProperty("isolation", "isolate", "important");
}

/** The self-test (§7.3), in a hidden test mount of `doc`; null when it passed, else why not. */
export function selfTest(doc: Document): string | null {
  const win = doc.defaultView;
  if (!win || !doc.body) return "no document to test in";
  const proto = (win as unknown as { HTMLElement: { prototype: object } }).HTMLElement.prototype;
  if (typeof get(proto, "showPopover") !== "function" || !("inert" in proto)) return "the Popover API or inert is missing";
  const host = doc.createElement("div");
  Object.assign(host.style, { position: "fixed", left: "0", top: "0", width: "40px", height: "40px", visibility: "hidden", pointerEvents: "none" });
  confine(host);
  const inner = doc.createElement("div");
  inner.setAttribute("data-bs-plugin", SCOPE_TEST);
  const inside = doc.createElement("i");
  const fixed = doc.createElement("i");
  Object.assign(fixed.style, { position: "fixed", inset: "0", display: "block" });
  const beside = doc.createElement("i");
  inside.className = fixed.className = beside.className = "x";
  inner.append(inside, fixed);
  host.appendChild(inner);
  const style = doc.createElement("style");
  style.textContent = `@scope ([data-bs-plugin="${SCOPE_TEST}"]) { :scope .x { color: rgb(1, 2, 3); } }`;
  doc.body.append(style, host, beside);
  try {
    const color = (el: Element): string => win.getComputedStyle(el).color;
    if (color(inside) !== "rgb(1, 2, 3)" || color(beside) === "rgb(1, 2, 3)") return "a scoped rule does not keep to its mount";
    const a = host.getBoundingClientRect();
    const b = fixed.getBoundingClientRect();
    if (b.left < a.left - 0.5 || b.top < a.top - 0.5 || b.right > a.right + 0.5 || b.bottom > a.bottom + 0.5) return "a position: fixed element leaves its mount";
    return null;
  } finally {
    style.remove();
    host.remove();
    beside.remove();
  }
}

/** Report the point (§7.3): ok with what is missing named, or the self-test's failure. */
export function reportElements(health: Health, doc: Document, e: Elements): boolean {
  const why = selfTest(doc);
  health.set("elements", why === null, why ?? e.missing());
  return why === null;
}
