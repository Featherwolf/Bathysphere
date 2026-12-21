// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The in-Steam renderer: packages/renderer draws every §6 node (all of Phase A and B, the gate,
// host dialogs, select popups, galleries, video, richText), and this bridge joins it to Steam's
// focus tree. Each surface is ONE Steam focus node (a Steam Focusable, slot.ts); while Steam's
// focus is on it, Steam's button events go to the renderer's focus engine synchronously and the
// bridge says whether the press was consumed:
//
// - a direction moves between the renderer's stops; at the surface's edge it is not consumed and
//   Steam's own navigation moves on to the next Steam node (the handler returns false);
// - sliders and gallery heroes keep left/right; an open host layer (dialog, popup, fullscreen)
//   keeps every direction (prototype A's declarative strategy: no round trip, no event
//   consumption decided asynchronously, because the renderer runs in the same thread);
// - A, X, Y, LB/RB go to the renderer when the focused stop has that action; B closes the
//   renderer's top layer, else is left to Steam (back);
// - A on a text field opens Steam's TextField in a Steam modal, so the on-screen keyboard works.
//
// The renderer's own keyboard and Gamepad API input are off (Steam owns input), its footer
// legend is hidden (Steam draws the legend from the Focusable's action descriptions), and its
// stops never take DOM focus (the Steam node's element keeps it; a blur would clear Steam's nav
// focus): their tabindex is removed after every change. A stop is centred when it takes focus
// (EnhancedGV CENTER_ON_FOCUS, inside the renderer).
import { adoptStyles, createRenderer, type Renderer, type RendererEvent, type InstructionData, type MediaKind } from "@bathysphere/renderer";
import { preprocess, type TextFieldInfo } from "./preprocess";

export type Dir = "up" | "down" | "left" | "right";
export type Btn = "a" | "b" | "x" | "y" | "lb" | "rb";

export interface Legend {
  a?: string;
  b?: string;
  x?: string;
  y?: string;
}

export interface BridgeOptions {
  pluginName: string;
  media(ref: string, kind: MediaKind): string | null;
  canPlayVideo(url: string): boolean;
  instructions(id: string): InstructionData | undefined;
  onEvent(e: RendererEvent): void;
  /** Open Steam's text entry for a field; false when it cannot (the renderer edits in place then). */
  textEntry?(field: TextFieldInfo, done: (value: string | null) => void): boolean;
  tokens?: Record<string, string>;
  /** The renderer threw: the surface is paused by its owner. */
  onError?(e: unknown): void;
  /**
   * Draw `code` Copy buttons. Only when the owner handles the renderer's `copy` event: it writes
   * the clipboard in SharedJSContext and sends `copy.done {plugin}` (§6.2). Default false.
   */
  copy?: boolean;
}

const CSS_ATTR = "data-bathysphere-l3-css";
const SLOT_ATTR = "data-bathysphere-l3-render";
const FOCUSED_ATTR = "data-bathysphere-l3-focused";
const OVERRIDES = `
[${SLOT_ATTR}] .bs-legend { display: none !important; }
[${SLOT_ATTR}] .bs-root { background: transparent; min-height: 0; height: auto; }
[${SLOT_ATTR}]:not([${FOCUSED_ATTR}]) .bs-stop.bs-focused { outline: none !important; box-shadow: none !important; }
[${SLOT_ATTR}]:not([${FOCUSED_ATTR}]) .bs-read.bs-focused { background: transparent; }
.bathysphere-l3-slot:focus, .bathysphere-l3-qam:focus { outline: none; }
/* a host dialog's or popup's layer covers the screen: the renderer's root, a size container, would keep it to the
   tree's own height (in Steam's Chromium a size container contains its fixed descendants) */
[${SLOT_ATTR}] .bs-root:has(> .bs-layer) { position: fixed; inset: 0; }
/* a Quick Access tab's sheet is its Steam modal's content, in its flow and with no backdrop of its own: Steam's dialog
   has a transform, which holds a fixed layer to its own box */
.bathysphere-l3-sheet .bs-root, .bathysphere-l3-sheet .bs-layer { position: static !important; inset: auto !important; background: transparent !important; }
/* in flow, its layer no longer bounds it: a tall sheet scrolls in itself, so Steam's dialog stays within the screen */
.bathysphere-l3-sheet .bs-sheet { max-height: 75vh; }
/* a page's element tree is as tall as the page or its content, so a percentage height in it has something to fill */
.bathysphere-l3-route-body, .bathysphere-l3-route-body > .bathysphere-l3-slot, .bathysphere-l3-route-body > .bathysphere-l3-slot > div { display: grid; grid-template: 1fr / minmax(0, 1fr); }
/* (a host dialog's slot lies over the tree's, in no row of its own) */
.bathysphere-l3-route-body > .bathysphere-l3-slot { grid-area: 1 / 1; }
.bathysphere-l3-qam-heading { display: flex; align-items: center; gap: 8px; }
:where(.bathysphere-l3-qam-heading) { font-size: 22px; font-weight: 700; color: #fff; padding: 6px 16px 0; }
.bathysphere-l3-qam-back { flex: none; cursor: pointer; opacity: .8; }
`;

/** Install the overrides once per document (a constructed stylesheet; no inline styles). */
export function installOverrides(doc: Document): void {
  const anyDoc = doc as Document & { adoptedStyleSheets?: CSSStyleSheet[] };
  const win = doc.defaultView as (Window & typeof globalThis) | null;
  if (!anyDoc.adoptedStyleSheets || !win || typeof win.CSSStyleSheet !== "function") return;
  if (anyDoc.adoptedStyleSheets.some((s) => (s as CSSStyleSheet & { [CSS_ATTR]?: boolean })[CSS_ATTR])) return;
  const sheet = new win.CSSStyleSheet() as CSSStyleSheet & { [CSS_ATTR]?: boolean };
  sheet.replaceSync(OVERRIDES);
  sheet[CSS_ATTR] = true;
  anyDoc.adoptedStyleSheets = [...anyDoc.adoptedStyleSheets, sheet];
}

const isAfter = (el: Element, ref: Element): boolean => {
  try {
    return el.isConnected && ref.isConnected && !!(ref.compareDocumentPosition(el) & 4) && !ref.contains(el);
  } catch {
    return false;
  }
};

export class RendererBridge {
  /** The element the renderer draws into (owned by us). */
  readonly el: HTMLElement;
  readonly renderer: Renderer;
  private fields = new Map<string, TextFieldInfo>();
  private steamFocused = false;
  private legendFns = new Set<(l: Legend) => void>();
  private lastLegend = "";
  private hasTree = false;
  private destroyed = false;
  private observer: MutationObserver | null = null;
  /** Unexpected Steam button values seen (resolver self-test: GamepadButton values). */
  oddButtons = 0;

  constructor(
    private readonly doc: Document,
    private readonly opts: BridgeOptions,
  ) {
    installOverrides(doc);
    this.el = doc.createElement("div");
    this.el.setAttribute(SLOT_ATTR, "");
    this.renderer = createRenderer(this.el, {
      pluginName: opts.pluginName,
      onEvent: (e) => this.opts.onEvent(e),
      media: (ref, kind) => this.opts.media(ref, kind),
      canPlayVideo: (url) => this.opts.canPlayVideo(url),
      instructions: (id) => this.opts.instructions(id),
      linksEnabled: true,
      input: { keyboard: false, gamepad: false, pointer: true },
      autoFocus: false,
      // DOM focus stays on Steam's Focusable (SlotFocus): the renderer must never move it to a
      // stop. (It did on every re-render: the restored stop got focus(), our observer then took
      // its tabindex away, the browser blurred it to <body> and the slot lost Steam's focus.)
      domFocus: false,
      theme: { mode: "dark", tokens: opts.tokens ?? {} },
      // hostd hands an opened page to Steam (§5.3)
      strings: { openUrl: "Open in Steam browser" },
    });
    const MO = (doc.defaultView as (Window & typeof globalThis) | null)?.MutationObserver;
    if (MO) {
      this.observer = new MO(() => this.after());
      this.observer.observe(this.el, { subtree: true, childList: true, attributes: true, attributeFilter: ["tabindex"] });
    }
  }

  /**
   * Its element went into `doc`, another window's (a Quick Access dialog drawn in a modal of the
   * main window): the renderer's stylesheet and the overrides go there too, each once per document.
   */
  adopt(doc: Document): void {
    if (doc === this.doc) return;
    adoptStyles(doc);
    installOverrides(doc);
  }

  /** Remove the renderer's tabindex from its stops and refresh the legend. */
  private after(): void {
    if (this.destroyed) return;
    for (const s of Array.from(this.el.querySelectorAll("[data-bs-stop][tabindex]"))) s.removeAttribute("tabindex");
    this.pushLegend();
  }

  private guard<T>(fn: () => T, fallback: T): T {
    if (this.destroyed) return fallback;
    try {
      return fn();
    } catch (e) {
      this.opts.onError?.(e);
      return fallback;
    }
  }

  /** Draw a tree: a new instance (`reset`) or a re-render of the same one. */
  show(tree: unknown, reset: boolean): void {
    this.guard(() => {
      const p = preprocess(tree, { copy: this.opts.copy === true });
      this.fields = p.fields;
      const hadStops = this.renderer.test.stops().length > 0;
      const placeholderFocused = this.steamFocused && (!this.hasTree || !hadStops);
      if (reset) this.renderer.render(p.tree);
      else this.renderer.update(p.tree);
      this.after();
      if (this.steamFocused && (reset || placeholderFocused || this.renderer.test.focusedId() === null)) {
        // Content replaced a focused placeholder: focus the first real stop in the next frame.
        const win = this.el.ownerDocument.defaultView;
        const go = (): void => {
          this.guard(() => this.focusEdge(false), false);
        };
        if (win && typeof win.requestAnimationFrame === "function") win.requestAnimationFrame(go);
        else go();
      }
    }, undefined);
  }

  /** The real tree arrived (placeholders are shown with `show(..., true)` first). */
  setTree(tree: unknown, reset: boolean): void {
    this.hasTree = true;
    this.show(tree, reset);
  }

  private focusEdge(last: boolean): boolean {
    const stops = this.renderer.test.stops();
    const s = last ? stops[stops.length - 1] : stops[0];
    if (!s) return false;
    this.renderer.test.focus(s.id);
    this.after();
    return true;
  }

  canTakeFocus(): boolean {
    return this.guard(() => this.renderer.test.stops().length > 0, false);
  }

  /** Steam focus entered the surface's node; `prev` is the element that had focus. */
  enter(prev: Element | null): void {
    this.guard(() => {
      const already = this.steamFocused;
      this.steamFocused = true;
      this.el.setAttribute(FOCUSED_ATTR, "");
      // a host dialog or popup keeps the focus it opened with (its first stops may be text, where A does nothing)
      if (this.renderer.test.focusedId() !== null && (already || this.layered)) return void (already || this.centre());
      const fromBelow = !!prev && isAfter(prev, this.el);
      this.focusEdge(fromBelow);
      this.centre();
    }, undefined);
  }

  leave(): void {
    this.steamFocused = false;
    this.el.removeAttribute(FOCUSED_ATTR);
  }

  get focused(): boolean {
    return this.steamFocused;
  }

  /** Is a renderer layer (a host dialog, a popup) open? */
  get layered(): boolean {
    return this.guard(() => this.renderer.test.layers().length > 1, false);
  }

  /** Centre the focused stop (Steam's fnScrollIntoViewHandler). */
  centre(): boolean {
    const id = this.renderer.test.focusedId();
    const el = id ? Array.from(this.el.querySelectorAll("[data-bs-stop]")).find((s) => s.getAttribute("data-bs-stop") === id) : null;
    if (!el || typeof (el as HTMLElement).scrollIntoView !== "function") return false;
    (el as HTMLElement).scrollIntoView({ block: "center", behavior: "auto" });
    return true;
  }

  /** A Steam direction event; true when the renderer consumed it. */
  direction(dir: Dir): boolean {
    return this.guard(() => {
      const r = this.renderer.test;
      if (r.layers().length > 1) {
        this.renderer.press(dir);
        this.after();
        return true;
      }
      const f = r.focused();
      if (!f) return this.focusEdge(dir === "up" || dir === "left");
      if ((dir === "left" || dir === "right") && (f.type === "slider" || f.type === "mediaGallery")) {
        this.renderer.press(dir);
        this.after();
        return true;
      }
      const before = f.id;
      this.renderer.press(dir);
      this.after();
      return r.focusedId() !== before;
    }, false);
  }

  /** A Steam button event; true when the renderer consumed it. */
  button(b: Btn): boolean {
    return this.guard(() => {
      const r = this.renderer.test;
      const layered = r.layers().length > 1;
      const f = r.focused();
      const legend = r.legend();
      const hasEntry = (k: string): boolean => legend.some((e) => e.button === k);
      switch (b) {
        case "a": {
          if (!f) return false;
          if (!layered && f.type === "textField" && !r.editing()) {
            const field = this.fields.get(f.id);
            if (field && this.opts.textEntry) {
              const opened = this.opts.textEntry(field, (v) => {
                if (v === null || this.destroyed) return;
                if (field.setting !== undefined) this.opts.onEvent({ kind: "ui.setting", key: field.setting, value: v });
                if (field.onChange) this.opts.onEvent({ kind: "ui.event", handler: field.onChange, value: v });
                if (field.onSubmit) this.opts.onEvent({ kind: "ui.event", handler: field.onSubmit, value: v });
              });
              if (opened) return true;
            }
          }
          this.renderer.press("a");
          this.after();
          return true;
        }
        case "b":
          if (layered || r.editing()) {
            this.renderer.press("b");
            this.after();
            return true;
          }
          return false;
        case "x":
        case "y":
          if (!hasEntry(b)) return layered;
          this.renderer.press(b);
          this.after();
          return true;
        case "lb":
        case "rb":
          if (!hasEntry("lb/rb")) return false;
          this.renderer.press(b);
          this.after();
          return true;
      }
    }, false);
  }

  /** The legend for Steam's footer (A, X, Y; B only while a renderer layer or edit is open). */
  legend(): Legend {
    return this.guard(() => {
      const r = this.renderer.test;
      const out: Legend = {};
      for (const e of r.legend()) {
        if (e.button === "a") out.a = e.label;
        else if (e.button === "x") out.x = e.label;
        else if (e.button === "y") out.y = e.label;
        else if (e.button === "b" && (r.layers().length > 1 || r.editing())) out.b = e.label;
      }
      return out;
    }, {});
  }

  onLegend(fn: (l: Legend) => void): () => void {
    this.legendFns.add(fn);
    return () => this.legendFns.delete(fn);
  }

  private pushLegend(): void {
    if (!this.legendFns.size) return;
    const l = this.legend();
    const k = JSON.stringify(l);
    if (k === this.lastLegend) return;
    this.lastLegend = k;
    for (const fn of this.legendFns) fn(l);
  }

  /** Re-render the current tree (media became available). */
  refresh(tree: unknown): void {
    this.show(tree, false);
  }

  openModal(id: string, tree: unknown, name: string): void {
    this.guard(() => {
      this.renderer.openModal(id, preprocess(tree, { copy: this.opts.copy === true }).tree, name);
      this.after();
    }, undefined);
  }
  updateModal(id: string, tree: unknown): void {
    this.guard(() => {
      this.renderer.updateModal(id, preprocess(tree, { copy: this.opts.copy === true }).tree);
      this.after();
    }, undefined);
  }
  closeModal(id: string): void {
    this.guard(() => {
      this.renderer.closeModal(id);
      this.after();
    }, undefined);
  }
  openDialog(d: Parameters<Renderer["openDialog"]>[0]): void {
    this.guard(() => {
      this.renderer.openDialog(d);
      this.after();
    }, undefined);
  }
  closeDialog(id: string): void {
    this.guard(() => {
      this.renderer.closeDialog(id);
      this.after();
    }, undefined);
  }

  setVisible(v: boolean): void {
    this.guard(() => this.renderer.setVisible(v), undefined);
  }

  destroy(): void {
    if (this.destroyed) return;
    this.observer?.disconnect();
    try {
      this.renderer.destroy();
    } catch {
      // ignore
    }
    this.destroyed = true;
    this.el.remove();
    this.legendFns.clear();
  }
}
