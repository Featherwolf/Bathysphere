// SPDX-License-Identifier: MIT
/**
 * The renderer core: the layer stack (surface, modals, host dialogs, select popups, fullscreen
 * viewers), input dispatch (SPEC §6.6), the footer legend, toasts, theming and the public handle.
 */
import { later } from "./timer.js";
import cssText from "./renderer.css";
import { FocusEngine, type FocusHost, type Rect, type StopSpec } from "./focus.js";
import { checkDeliveredTree, type GateError } from "./gate.js";
import { iconSvg } from "./icons.js";
import { Input, type InputSink } from "./input.js";
import type { Block, DeliveredNode, Details, Inline, PanelNode } from "./nodes.js";
import { qrSvg } from "./qr.js";
import { groupBlocks } from "./richtext.js";
import { codeBanners } from "./shell.js";
import { fill } from "./text.js";
import type {
  Button,
  Direction,
  HostDialog,
  InstructionData,
  LegendEntry,
  MediaKind,
  Renderer,
  RendererEvent,
  RendererOptions,
  SettingDescriptor,
  StopInfo,
  Strings,
  TestApi,
  Theme,
} from "./types.js";
import { VideoCoordinator } from "./video.js";
import { css, h, type CoreApi, type Ctx, type PopupOption, type TabsLike } from "./view.js";
import { PanelView } from "./views.js";

export const DEFAULT_STRINGS: Strings = {
  back: "Back",
  close: "Close",
  cancel: "Cancel",
  ok: "OK",
  select: "Select",
  choose: "Choose",
  toggle: "Toggle",
  details: "Details",
  edit: "Edit",
  done: "Done",
  copy: "Copy",
  copied: "Copied text from {plugin}. It is not a reviewed instruction.",
  open: "Open",
  view: "View",
  expand: "Expand",
  collapse: "Collapse",
  showMore: "Show more",
  showLess: "Show less",
  openLink: "Open link",
  links: "Links",
  play: "Play",
  pause: "Pause",
  mute: "Mute",
  unmute: "Unmute",
  fullscreen: "Fullscreen",
  exitFullscreen: "Exit fullscreen",
  browse: "Browse",
  seek: "Seek",
  adjust: "Adjust",
  position: "{i} / {n}",
  previewUnavailable: "Preview unavailable",
  imageUnavailable: "Image unavailable",
  notAvailable: "Not available here",
  switchTab: "Switch tab",
  error: "Error",
  errorAt: "at",
  loading: "Loading",
  admin: "Administrator command",
  runsCode: "Downloads or runs code",
  runYourself: "Run this yourself",
  neverRuns: "Bathysphere never runs these for you.",
  openUrl: "Open in new tab",
  openUrlWarning: "This opens a page outside Bathysphere. Check the address before you open it.",
  qrCode: "QR code of {url}",
  from: "From {plugin}",
  secretField: "Hidden value",
};

type LayerKind = "surface" | "modal" | "dialog" | "popup" | "fullscreen";

interface Layer {
  kind: LayerKind;
  root: Element;
  /** Removed from the DOM when the layer closes (null: the layer lives on an existing element). */
  el: Element | null;
  bLabel: string;
  onB: () => void;
  memory: string | null;
  returnTo: Element | null;
  inputUntil: number;
  id?: string;
  over?: string;
  cleanup: (() => void)[];
}

export interface CoreEnv {
  headless?: boolean;
  rectOf?: (el: Element) => Rect | null;
}

const sheets = new WeakMap<Document, CSSStyleSheet>();

/** CSS functions a theme token may use: colours and arithmetic, nothing that loads a resource. */
const TOKEN_FUNCTIONS = new Set(["rgb", "rgba", "hsl", "hsla", "hwb", "lab", "lch", "oklab", "oklch", "color", "color-mix", "calc", "min", "max", "clamp", "var"]);

/**
 * Whether a theme token value is plain: no escapes, declarations, blocks, at-rules or markup, and
 * no function outside {@link TOKEN_FUNCTIONS} (so no `url()`, `image-set()`, `src()`, `element()`).
 */
export function safeTokenValue(v: unknown): v is string {
  if (typeof v !== "string" || v.length > 512 || /[\\;{}@<>!]/.test(v)) return false;
  // A CSS function token is a name directly followed by "(" (escapes are refused above).
  for (const m of v.matchAll(/([a-zA-Z_-][a-zA-Z0-9_-]*)\s*\(/g)) if (!TOKEN_FUNCTIONS.has(m[1]!.toLowerCase())) return false;
  return true;
}

/** Install the stylesheet in `doc` (a constructed stylesheet), once per document. */
export function adoptStyles(doc: Document): void {
  const anyDoc = doc as Document & { adoptedStyleSheets?: CSSStyleSheet[] };
  const win = doc.defaultView as (Window & typeof globalThis) | null;
  if (!anyDoc.adoptedStyleSheets || !win || typeof win.CSSStyleSheet !== "function") return;
  let sheet = sheets.get(doc);
  if (!sheet) {
    sheet = new win.CSSStyleSheet();
    sheet.replaceSync(cssText);
    sheets.set(doc, sheet);
  }
  if (!anyDoc.adoptedStyleSheets.includes(sheet)) anyDoc.adoptedStyleSheets = [...anyDoc.adoptedStyleSheets, sheet];
}

/** The stylesheet, for hosts that serve it themselves (`renderer.css`). */
export const RENDERER_CSS: string = cssText;

/** The error card the host draws instead of an invalid tree (§6.3): plugin name, first error, pointer. */
export function errorTree(pluginName: string | undefined, err: GateError, s: Strings): PanelNode {
  return {
    type: "panel",
    title: pluginName ?? s.error,
    children: [
      { type: "badge", text: s.error, tone: "bad", icon: "error" },
      { type: "text", text: `${err.message}\n${s.errorAt} ${err.pointer === "" ? "/" : err.pointer} (${err.code})`, variant: "mono", wrap: true },
    ],
  };
}

class TreeRoot {
  view: PanelView | null = null;
  error: GateError | null = null;

  constructor(
    private core: Core,
    readonly host: Element,
    readonly ctx: Ctx,
  ) {}

  set(tree: unknown, reset: boolean): void {
    const err = checkDeliveredTree(tree);
    const t = (err ? errorTree(this.core.opts.pluginName, err, this.core.strings) : tree) as PanelNode;
    if (!this.view || reset || !!err !== !!this.error) {
      this.view?.destroy();
      this.view = new PanelView(this.ctx, t, "");
      this.host.replaceChildren(this.view.el);
      if (err) this.view.el.classList.add("bs-error");
    } else {
      this.view.update(t as DeliveredNode, "");
    }
    this.error = err;
  }

  destroy(): void {
    this.view?.destroy();
    this.view = null;
    this.host.replaceChildren();
  }
}

/** How long a toast shows when its push gives no `durationMs` (§5.3 `toasts.show`). */
const TOAST_MS = 4000;

/** Object URLs kept for fetched media (§8.1, `mediaFetch`); the least recently used is revoked first. */
const MAX_BLOB_URLS = 256;

export class Core implements CoreApi, FocusHost, InputSink {
  readonly doc: Document;
  readonly win: (Window & typeof globalThis) | null;
  readonly strings: Strings;
  readonly focus: FocusEngine;
  readonly headless: boolean;
  readonly state = new Map<string, unknown>();
  readonly videos = new VideoCoordinator();
  readonly tabs = new Set<TabsLike>();
  readonly root: HTMLElement;
  private surfaceEl: HTMLElement;
  private legendEl: HTMLElement;
  private toastsEl: HTMLElement;
  private layers: Layer[] = [];
  private surface: TreeRoot;
  private modals = new Map<string, { layer: Layer; tree: TreeRoot }>();
  private dialogs = new Map<string, Layer>();
  private fullscreens = new Map<Element, { layer: Layer; onExit: () => void }>();
  private input: Input | null = null;
  private legendQueued = false;
  /** The surface is shown (setVisible / page visibility). */
  visible = true;
  private destroyed = false;
  /** Media URL → `blob:` URL of its fetched body (with `mediaFetch`), least recently used first. */
  private blobs = new Map<string, Promise<string | null>>();
  private env: CoreEnv;
  private cleanups: (() => void)[] = [];

  constructor(
    container: Element,
    readonly opts: RendererOptions,
    env: CoreEnv = {},
  ) {
    this.env = env;
    this.doc = container.ownerDocument;
    this.win = (this.doc.defaultView as (Window & typeof globalThis) | null) ?? null;
    this.headless = env.headless === true;
    this.strings = { ...DEFAULT_STRINGS, ...(opts.strings ?? {}) };
    this.focus = new FocusEngine(this);
    if (!this.headless && opts.styles !== "none") adoptStyles(this.doc);
    const doc = this.doc;
    this.surfaceEl = h(doc, "div", { class: "bs-surface", role: "main" });
    this.legendEl = h(doc, "div", { class: "bs-legend", "aria-hidden": "true" });
    this.toastsEl = h(doc, "div", { class: "bs-toasts", role: "status", "aria-live": "polite" });
    this.root = h(doc, "div", { class: "bs-root" }, this.surfaceEl, this.legendEl, this.toastsEl);
    this.setTheme(opts.theme ?? "dark");
    container.appendChild(this.root);
    const surfaceCtx = this.ctxFor(undefined);
    this.surface = new TreeRoot(this, this.surfaceEl, surfaceCtx);
    this.layers.push(this.layer("surface", this.surfaceEl, null, () => this.opts.onClose?.(), this.strings.back));
    const inputOpts = opts.input ?? {};
    if (!this.headless) {
      this.input = new Input(this, this.win, {
        keyboard: inputOpts.keyboard ?? true,
        gamepad: inputOpts.gamepad ?? true,
      });
      if (this.win) {
        const onVis = (): void => this.setVisible(this.doc.visibilityState !== "hidden");
        this.doc.addEventListener("visibilitychange", onVis);
        this.cleanups.push(() => this.doc.removeEventListener("visibilitychange", onVis));
      }
    } else {
      this.input = new Input(this, null, { keyboard: false, gamepad: false });
    }
  }

  // ------------------------------------------------------------------- CoreApi

  ctxFor(modalId: string | undefined): Ctx {
    const core = this;
    return {
      core,
      doc: this.doc,
      modalId,
      emit: (e: RendererEvent) => core.emit(e),
      fire: (handler: string | undefined, value?: unknown) => {
        if (!handler) return;
        const ev: RendererEvent = { kind: "ui.event", handler, ...(value !== undefined ? { value } : {}), ...(modalId ? { modalId } : {}) };
        core.emit(ev);
      },
    };
  }

  emit(e: RendererEvent): void {
    if (this.destroyed) return;
    try {
      this.opts.onEvent(e);
    } catch (err) {
      // A host callback error must not break the renderer.
      if (typeof console !== "undefined") console.error("bathysphere renderer: onEvent threw", err);
    }
  }

  media(ref: string, kind: MediaKind): string | null {
    if (!this.opts.media) return null;
    try {
      const u = this.opts.media(ref, kind);
      return typeof u === "string" && u.length > 0 ? u : null;
    } catch {
      return null;
    }
  }

  setSrc(el: Element, attr: "src" | "poster", url: string, onError?: () => void): void {
    const fetcher = this.opts.mediaFetch;
    if (!fetcher) {
      el.setAttribute(attr, url);
      return;
    }
    let p = this.blobs.get(url);
    if (p) {
      // Most recently used last: the oldest is revoked first.
      this.blobs.delete(url);
    } else {
      p = (async () => {
        try {
          const blob = await fetcher(url);
          return blob ? URL.createObjectURL(blob) : null;
        } catch {
          return null;
        }
      })();
    }
    this.blobs.set(url, p);
    while (this.blobs.size > MAX_BLOB_URLS) {
      const [old, op] = this.blobs.entries().next().value as [string, Promise<string | null>];
      this.blobs.delete(old);
      void op.then((u) => u && URL.revokeObjectURL(u));
    }
    const mine = p;
    void p.then((obj) => {
      if (this.destroyed) return;
      if (obj) {
        el.setAttribute(attr, obj);
        return;
      }
      // A failed fetch is not kept: hostd serves media only while a tree shows it, so a later
      // tree may succeed.
      if (this.blobs.get(url) === mine) this.blobs.delete(url);
      onError?.();
    });
  }

  canPlayVideo(url: string): boolean {
    if (!url.startsWith("https://") || !this.opts.canPlayVideo) return false;
    try {
      return this.opts.canPlayVideo(url) === true;
    } catch {
      return false;
    }
  }

  setting(key: string): SettingDescriptor | undefined {
    return this.opts.settings?.(key);
  }

  instruction(id: string): InstructionData | undefined {
    return this.opts.instructions?.(id);
  }

  observeVisibility(el: Element, ratio: number, cb: (visible: boolean) => void, rootMargin?: string): () => void {
    const IO = (this.win as (Window & { IntersectionObserver?: typeof IntersectionObserver }) | null)?.IntersectionObserver;
    if (this.headless || !IO) {
      let live = true;
      queueMicrotask(() => live && cb(true));
      return () => {
        live = false;
      };
    }
    const io = new IO(
      (entries) => {
        const e = entries[entries.length - 1];
        if (!e) return;
        cb(e.isIntersecting && e.intersectionRatio >= ratio - 1e-3);
      },
      { threshold: ratio > 0 ? [0, ratio, 1] : [0], ...(rootMargin ? { rootMargin } : {}) },
    );
    io.observe(el);
    return () => io.disconnect();
  }

  copy(text: string, ctx: Ctx): void {
    this.emit({ kind: "copy", text, ...(ctx.modalId ? { modalId: ctx.modalId } : {}) });
    this.toast(fill(this.strings.copied, { plugin: this.opts.pluginName ?? "the plugin" }));
  }

  refreshLegend(): void {
    if (this.legendQueued) return;
    this.legendQueued = true;
    queueMicrotask(() => {
      this.legendQueued = false;
      this.drawLegend();
    });
  }

  // ------------------------------------------------------------------- FocusHost

  rectOf(el: Element): Rect | null {
    if (this.env.rectOf) return this.env.rectOf(el);
    const r = (el as HTMLElement).getBoundingClientRect?.();
    if (!r) return null;
    const out = { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
    // A stop inside a clamped block (richText clamp, card clampLines) is only as tall as what shows.
    for (let p = el.parentElement; p && p !== this.root; p = p.parentElement) {
      if (!p.classList.contains("bs-clamp")) continue;
      const c = p.getBoundingClientRect();
      out.top = Math.max(out.top, c.top);
      out.bottom = Math.max(out.top, Math.min(out.bottom, c.bottom));
      out.left = Math.max(out.left, c.left);
      out.right = Math.max(out.left, Math.min(out.right, c.right));
    }
    return out;
  }

  scopeRoot(): Element {
    return this.top().root;
  }

  bLabel(): string {
    return this.top().bLabel;
  }

  hasTabs(): boolean {
    const scope = this.scopeRoot();
    for (const t of this.tabs) if (scope.contains(t.el)) return true;
    return false;
  }

  pointerEnabled(): boolean {
    return !this.headless && this.opts.input?.pointer !== false;
  }

  domFocusEnabled(): boolean {
    return this.opts.domFocus !== false;
  }

  onPointerActivate(el: Element, spec: StopSpec): void {
    if (!this.scopeRoot().contains(el)) return;
    const top = this.top();
    if (top.inputUntil > Date.now()) return;
    this.focus.focus(el, { scroll: false, anchor: true });
    if (!spec.readable) spec.onA?.();
    this.refreshLegend();
  }

  focusChanged(): void {
    this.refreshLegend();
  }

  // ------------------------------------------------------------------- InputSink

  editingInput(): HTMLInputElement | null {
    const el = this.focus.editing;
    if (!el) return null;
    const find = (n: Element): HTMLInputElement | null => {
      if (n.tagName === "INPUT") return n as HTMLInputElement;
      for (let c = n.firstElementChild; c; c = c.nextElementSibling) {
        const f = find(c);
        if (f) return f;
      }
      return null;
    };
    return find(el);
  }

  stopEditing(): void {
    const el = this.focus.editing;
    if (el) this.focus.spec(el)?.onB?.();
  }

  rootEl(): Element {
    return this.root;
  }

  active(): boolean {
    return !this.destroyed;
  }

  dispatch(b: Button, repeat: boolean): void {
    if (this.destroyed) return;
    const top = this.top();
    if (b !== "b" && top.inputUntil > Date.now()) return;
    const f = this.focus;
    let el = f.focused && top.root.contains(f.focused) ? f.focused : null;
    if (!el && b !== "b") {
      f.ensure();
      this.refreshLegend();
      return;
    }
    const spec = f.spec(el);
    switch (b) {
      case "up":
      case "down":
      case "left":
      case "right": {
        const dir = b as Direction;
        if (spec?.onDir?.(dir, repeat)) break;
        f.move(dir);
        break;
      }
      case "a":
        if (spec && spec.onA) spec.onA();
        break;
      case "x":
        spec?.x?.()?.run();
        break;
      case "y":
        spec?.y?.()?.run();
        break;
      case "b":
        if (spec?.onB?.()) break;
        top.onB();
        break;
      case "lb":
      case "rb": {
        const scope = top.root;
        const inScope = [...this.tabs].filter((t) => scope.contains(t.el));
        if (!inScope.length) break;
        el = f.focused;
        // The strip holding focus, else the first one drawn.
        const owner = inScope.find((t) => el && t.el.contains(el)) ?? inScope[0];
        owner?.step(b === "lb" ? -1 : 1);
        break;
      }
    }
    this.refreshLegend();
  }

  // ------------------------------------------------------------------- layers

  private top(): Layer {
    return this.layers[this.layers.length - 1]!;
  }

  private layer(kind: LayerKind, root: Element, el: Element | null, onB: () => void, bLabel: string): Layer {
    return { kind, root, el, onB, bLabel, memory: null, returnTo: null, inputUntil: 0, cleanup: [] };
  }

  private pushLayer(layer: Layer, initial?: Element | null): void {
    const below = this.top();
    below.memory = this.focus.focusedId;
    if (!layer.returnTo && this.focus.focused) layer.returnTo = this.focus.focused;
    this.input?.stopRepeats();
    this.layers.push(layer);
    if (layer.el && !layer.el.parentNode) this.root.appendChild(layer.el);
    const target = initial && layer.root.contains(initial) ? initial : this.focus.stops(layer.root)[0];
    if (target) this.focus.focus(target, { anchor: true, scroll: layer.kind !== "fullscreen" });
    else {
      this.focus.focused?.classList.remove("bs-focused");
      this.focus.focused = null;
      this.focus.focusedId = null;
    }
    this.refreshLegend();
  }

  private removeLayer(layer: Layer): void {
    const i = this.layers.indexOf(layer);
    if (i <= 0) return;
    const wasTop = i === this.layers.length - 1;
    this.layers.splice(i, 1);
    for (const c of layer.cleanup.splice(0)) c();
    layer.el?.parentNode?.removeChild(layer.el);
    this.input?.stopRepeats();
    if (wasTop) {
      const top = this.top();
      const back = layer.returnTo && layer.returnTo.isConnected && top.root.contains(layer.returnTo) && this.focus.idOf(layer.returnTo) ? layer.returnTo : null;
      if (back) this.focus.focus(back, { scroll: false });
      else {
        const byId = top.memory ? this.focus.elById(top.memory) : null;
        if (byId && top.root.contains(byId)) this.focus.focus(byId, { scroll: false });
        else this.focus.ensure();
      }
    }
    this.refreshLegend();
  }

  private sheet(kind: "dialog" | "popup" | "modal", title: string | null, pluginName?: string): { layerEl: HTMLElement; sheet: HTMLElement } {
    const doc = this.doc;
    const uid = `bs-dlg-${Math.random().toString(36).slice(2, 10)}`;
    const sheet = h(doc, "div", { class: "bs-sheet", role: "dialog", "aria-modal": "true", "aria-labelledby": title ? uid : undefined });
    if (pluginName) sheet.appendChild(h(doc, "div", { class: "bs-sheet-from" }, iconSvg(doc, "info"), fill(this.strings.from, { plugin: pluginName })));
    if (title) sheet.appendChild(h(doc, "h2", { class: "bs-sheet-title", id: uid }, title));
    const layerEl = h(doc, "div", { class: "bs-layer", "data-kind": kind }, sheet);
    return { layerEl, sheet };
  }

  private button(layer: Layer, parent: Element, id: string, label: string, run: () => void, variant: "primary" | "secondary" | "danger" = "secondary"): HTMLElement {
    const b = h(this.doc, "div", { class: "bs-btn", role: "button", "data-variant": variant }, label);
    parent.appendChild(b);
    layer.cleanup.push(this.focus.register(b, { id, type: "dialog-button", a: () => label, onA: run }));
    return b;
  }

  /** A local details dialog (§6.2 `details`): Y opens it, B or Close closes it. */
  openDetails(details: Details, ctx: Ctx): void {
    const { layerEl, sheet } = this.sheet("dialog", details.title, ctx.modalId ? undefined : this.opts.pluginName);
    const layer = this.layer("dialog", sheet, layerEl, () => this.removeLayer(layer), this.strings.close);
    this.dialogBody(layer, sheet, details.body, details.lines);
    const row = h(this.doc, "div", { class: "bs-sheet-buttons", "data-bs-flow": "row" });
    sheet.appendChild(row);
    const close = this.button(layer, row, "dialog/close", this.strings.close, () => this.removeLayer(layer), "primary");
    this.pushLayer(layer, close);
  }

  /** A dialog's body and lines, in readable stops of at most 600 chars cut as richText's are: the D-pad reaches all of a tall one. */
  private dialogBody(layer: Layer, sheet: Element, body: string | undefined, lines: string[] | undefined): void {
    const doc = this.doc;
    // line breaks are `br`s, which the cut prefers; a stop never starts or ends with one
    const text = (b: Block): string => (b.t === "p" ? b.inl.map((x) => (x.t === "text" ? x.s : x.t === "br" ? "\n" : "")).join("").replace(/^\n+|\n+$/g, "") : "");
    const blocks: Block[] = [];
    if (body) blocks.push({ t: "p", inl: body.split("\n").flatMap((s, i): Inline[] => (i ? [{ t: "br" }, { t: "text", s }] : [{ t: "text", s }])) });
    if (lines?.length) blocks.push({ t: "ul", items: lines.map((l) => [{ t: "p", inl: [{ t: "text", s: l }] }]) });
    groupBlocks(blocks, 600).forEach((g, i) => {
      const stop = h(doc, "div", { class: "bs-sheet-text" });
      for (const b of g) {
        if (b.t === "p") stop.appendChild(h(doc, "p", { class: "bs-sheet-body" }, text(b)));
        else if (b.t === "ul") stop.appendChild(h(doc, "ul", { class: "bs-sheet-lines" }, ...b.items.map((it) => h(doc, "li", null, it.map(text).join("")))));
      }
      sheet.appendChild(stop);
      layer.cleanup.push(this.focus.register(stop, { id: `dialog/text:${i}`, type: "dialog-text", readable: true }));
    });
  }

  openSelect(title: string, options: PopupOption[], value: string, choose: (value: string) => void, returnTo: Element): void {
    const doc = this.doc;
    const { layerEl, sheet } = this.sheet("popup", title);
    const list = h(doc, "div", { class: "bs-options", role: "listbox", "aria-label": title });
    sheet.appendChild(list);
    let done = false;
    const layer = this.layer(
      "popup",
      sheet,
      layerEl,
      () => {
        if (!done) {
          done = true;
          choose(value);
        }
        this.removeLayer(layer);
      },
      this.strings.close,
    );
    layer.returnTo = returnTo;
    let initial: Element | null = null;
    for (const o of options) {
      const selected = o.value === value;
      const opt = h(doc, "div", { class: "bs-option", role: "option", "aria-selected": String(selected) }, iconSvg(doc, "check"), h(doc, "span", null, o.label));
      list.appendChild(opt);
      layer.cleanup.push(
        this.focus.register(opt, {
          id: `popup/option:${o.value}`,
          type: "option",
          a: () => this.strings.select,
          onA: () => {
            done = true;
            this.removeLayer(layer);
            choose(o.value);
          },
        }),
      );
      if (selected) initial = opt;
    }
    this.pushLayer(layer, initial);
  }

  openLinks(links: { href: string; text: string }[], ctx: Ctx, returnTo: Element): void {
    const doc = this.doc;
    const { layerEl, sheet } = this.sheet("dialog", this.strings.links);
    const layer = this.layer("dialog", sheet, layerEl, () => this.removeLayer(layer), this.strings.close);
    layer.returnTo = returnTo;
    const list = h(doc, "div", { class: "bs-options", role: "list" });
    sheet.appendChild(list);
    links.forEach((l, i) => {
      const item = h(doc, "div", { class: "bs-option", role: "link" }, iconSvg(doc, "external-link"), h(doc, "span", null, h(doc, "span", null, l.text), h(doc, "br"), h(doc, "span", { class: "bs-step-meta" }, l.href)));
      list.appendChild(item);
      layer.cleanup.push(
        this.focus.register(item, {
          id: `links/${i}`,
          type: "link",
          a: () => this.strings.openLink,
          onA: () => {
            this.removeLayer(layer);
            ctx.emit({ kind: "link.open", href: l.href, ...(ctx.modalId ? { modalId: ctx.modalId } : {}) });
          },
        }),
      );
    });
    this.pushLayer(layer);
  }

  /** The "Run this yourself" card (§8.3), built from the installed manifest, never from the tree. */
  openInstructions(id: string, steps: number[] | undefined, ctx: Ctx, returnTo: Element): void {
    const data = this.instruction(id);
    if (!data) return;
    const doc = this.doc;
    const { layerEl, sheet } = this.sheet("dialog", data.title, this.opts.pluginName);
    const layer = this.layer("dialog", sheet, layerEl, () => this.removeLayer(layer), this.strings.close);
    layer.returnTo = returnTo;
    sheet.insertBefore(h(doc, "div", { class: "bs-sheet-from" }, iconSvg(doc, "terminal"), this.strings.runYourself), sheet.firstChild);
    if (data.admin) sheet.appendChild(h(doc, "div", { class: "bs-banner", role: "note" }, iconSvg(doc, "lock"), this.strings.admin));
    const chosen = steps ? [...new Set(steps)].sort((a, b) => a - b).filter((i) => i >= 0 && i < data.steps.length) : data.steps.map((_, i) => i);
    const list = h(doc, "ol", { class: "bs-steps" });
    sheet.appendChild(list);
    for (const i of chosen) {
      const st = data.steps[i]!;
      const li = h(doc, "li", { class: "bs-step" }, h(doc, "span", null, st.text));
      if (st.command !== undefined) {
        const runs = st.runsCode ?? codeBanners(st.command).runsCode;
        if (runs) li.appendChild(h(doc, "div", { class: "bs-banner", role: "note" }, iconSvg(doc, "warning"), this.strings.runsCode));
        const code = h(doc, "div", { class: "bs-code" }, h(doc, "pre", null, h(doc, "code", null, st.command)));
        li.appendChild(code);
        const cmd = st.command;
        const copy = h(doc, "div", { class: "bs-btn", role: "button" }, iconSvg(doc, "copy"), h(doc, "span", null, this.strings.copy));
        code.appendChild(copy);
        layer.cleanup.push(this.focus.register(copy, { id: `instructions/${i}/copy`, type: "dialog-button", a: () => this.strings.copy, onA: () => this.copy(cmd, ctx) }));
      }
      if (st.url) {
        li.appendChild(h(doc, "div", { class: "bs-url" }, st.url));
        const qr = qrSvg(doc, st.url, fill(this.strings.qrCode, { url: st.url }));
        if (qr) li.appendChild(qr);
      }
      if (st.sha256) li.appendChild(h(doc, "div", { class: "bs-step-meta" }, `SHA-256 ${st.sha256}`));
      list.appendChild(li);
    }
    sheet.appendChild(h(doc, "p", { class: "bs-footnote" }, this.strings.neverRuns));
    const row = h(doc, "div", { class: "bs-sheet-buttons", "data-bs-flow": "row" });
    sheet.appendChild(row);
    const close = this.button(layer, row, "dialog/close", this.strings.close, () => this.removeLayer(layer), "primary");
    this.pushLayer(layer, close);
  }

  openZoom(src: string, alt: string, returnTo: Element): void {
    const doc = this.doc;
    const url = this.media(src, "full");
    const view = h(doc, "div", { class: "bs-zoom", role: "dialog", "aria-modal": "true", "aria-label": alt || this.strings.view });
    const placeholder = (): Element => h(doc, "div", { class: "bs-ph", role: "img", "aria-label": alt }, alt || this.strings.imageUnavailable);
    if (url) {
      const img = h(doc, "img", { alt, decoding: "async" });
      const fail = (): void => void img.parentNode?.replaceChild(placeholder(), img);
      img.addEventListener("error", fail);
      this.setSrc(img, "src", url, fail);
      view.appendChild(img);
    } else view.appendChild(placeholder());
    const layer = this.layer("fullscreen", view, view, () => this.removeLayer(layer), this.strings.close);
    layer.returnTo = returnTo;
    layer.cleanup.push(this.focus.register(view, { id: "zoom", type: "zoom", readable: true }));
    this.pushLayer(layer, view);
  }

  enterFullscreen(el: Element, onExit: () => void): void {
    if (this.fullscreens.has(el)) return;
    el.classList.add("bs-fs");
    const layer = this.layer("fullscreen", el, null, () => this.exitFullscreen(el), this.strings.exitFullscreen);
    layer.returnTo = el;
    this.fullscreens.set(el, { layer, onExit });
    this.pushLayer(layer, el);
  }

  exitFullscreen(el: Element): void {
    const f = this.fullscreens.get(el);
    if (!f) return;
    this.fullscreens.delete(el);
    el.classList.remove("bs-fs");
    this.removeLayer(f.layer);
    f.onExit();
    const html = el as HTMLElement;
    if (html.isConnected && typeof html.scrollIntoView === "function") html.scrollIntoView({ block: "center", behavior: "instant" as ScrollBehavior });
  }

  isFullscreen(el: Element): boolean {
    return this.fullscreens.has(el);
  }

  // ------------------------------------------------------------------- legend and toasts

  private drawLegend(): void {
    if (this.destroyed) return;
    const doc = this.doc;
    const entries = this.focus.legend();
    const items = entries.map((e) => {
      const glyphs =
        e.button === "lb/rb"
          ? [h(doc, "span", { class: "bs-glyph", "data-shoulder": "" }, "LB"), h(doc, "span", { class: "bs-glyph", "data-shoulder": "" }, "RB")]
          : [h(doc, "span", { class: "bs-glyph" }, e.button === "dpad" ? "✥" : e.button.toUpperCase())];
      return h(doc, "span", { class: "bs-legend-item", "data-button": e.button }, ...glyphs, h(doc, "span", null, e.label));
    });
    this.legendEl.replaceChildren(...items);
  }

  /** Show a toast for `durationMs` (a `toast` push's, §5.3: 1,000–10,000 ms, default 4,000). */
  toast(title: string, body?: string, durationMs?: number): void {
    const doc = this.doc;
    const t = h(doc, "div", { class: "bs-toast" }, h(doc, "div", { class: "bs-toast-title" }, title), body ? h(doc, "div", { class: "bs-toast-body" }, body) : null);
    this.toastsEl.appendChild(t);
    while (this.toastsEl.childElementCount > 3) this.toastsEl.firstElementChild?.remove();
    const ms = typeof durationMs === "number" && Number.isFinite(durationMs) ? Math.min(10_000, Math.max(1000, durationMs)) : TOAST_MS;
    later(() => t.parentNode?.removeChild(t), ms);
  }

  // ------------------------------------------------------------------- public operations

  setTheme(theme: Theme): void {
    const o = typeof theme === "string" ? { mode: theme } : theme;
    this.root.setAttribute("data-bs-theme", o.mode ?? "dark");
    for (const [k, v] of Object.entries(o.tokens ?? {})) if (/^--bs-[a-z0-9-]+$/.test(k) && safeTokenValue(v)) css(this.root, k, v);
    if (o.scale !== undefined && Number.isFinite(o.scale) && o.scale > 0) css(this.root, "--bs-scale", String(o.scale));
  }

  setVisible(v: boolean): void {
    this.visible = v;
    this.videos.surfaceVisible(v);
  }

  render(tree: unknown): void {
    // A new surface instance: close everything above the surface and forget its UI state.
    for (const l of [...this.layers].reverse()) if (l.kind !== "surface") this.removeLayer(l);
    this.modals.clear();
    this.dialogs.clear();
    this.fullscreens.clear();
    this.state.clear();
    this.focus.focused = null;
    this.focus.focusedId = null;
    this.surface.set(tree, true);
    if (this.opts.autoFocus !== false) this.focus.ensure();
    this.refreshLegend();
  }

  update(tree: unknown): void {
    const onTop = this.top().kind === "surface";
    const snap = onTop ? this.focus.takeSnapshot() : null;
    this.surface.set(tree, false);
    if (snap) this.focus.repair(snap, false);
    this.refreshLegend();
  }

  openModal(modalId: string, tree: unknown, pluginName?: string): void {
    const existing = this.modals.get(modalId);
    if (existing) {
      this.updateModal(modalId, tree);
      return;
    }
    const { layerEl, sheet } = this.sheet("modal", null, pluginName ?? this.opts.pluginName);
    const host = h(this.doc, "div", { class: "bs-modal-surface" });
    sheet.appendChild(host);
    const tr = new TreeRoot(this, host, this.ctxFor(modalId));
    const layer = this.layer(
      "modal",
      sheet,
      layerEl,
      () => {
        this.emit({ kind: "modal.close", modalId });
        this.closeModal(modalId);
      },
      this.strings.close,
    );
    layer.id = modalId;
    layer.cleanup.push(() => tr.destroy());
    this.modals.set(modalId, { layer, tree: tr });
    tr.set(tree, true);
    this.pushLayer(layer);
  }

  updateModal(modalId: string, tree: unknown): void {
    const m = this.modals.get(modalId);
    if (!m) return;
    const onTop = this.top() === m.layer;
    const snap = onTop ? this.focus.takeSnapshot() : null;
    m.tree.set(tree, false);
    if (snap) this.focus.repair(snap, false);
    this.refreshLegend();
  }

  closeModal(modalId: string): void {
    const m = this.modals.get(modalId);
    if (!m) return;
    this.modals.delete(modalId);
    for (const [id, d] of [...this.dialogs]) if (d.over === modalId) this.closeDialog(id);
    // Popups and viewers inside the modal go with it.
    const i = this.layers.indexOf(m.layer);
    for (const l of this.layers.slice(i + 1).reverse()) if (m.layer.root.contains(l.root) || l.kind === "popup") this.removeLayer(l);
    this.removeLayer(m.layer);
  }

  openDialog(d: HostDialog): void {
    if (this.dialogs.has(d.dialogId)) return;
    // A host dialog goes above popups and viewers, which close (B order: viewer, popup, dialog, modal).
    for (const l of [...this.layers].reverse()) if (l.kind === "popup" || (l.kind === "fullscreen" && !this.isFsLayer(l))) this.removeLayer(l);
    for (const [el] of [...this.fullscreens]) this.exitFullscreen(el);
    const doc = this.doc;
    const { layerEl, sheet } = this.sheet("dialog", d.title, d.pluginName ?? this.opts.pluginName);
    let answered = false;
    const answer = (value: boolean | null): void => {
      if (answered) return;
      answered = true;
      this.emit({ kind: "dialog.answer", dialogId: d.dialogId, value });
      this.closeDialog(d.dialogId);
    };
    const isDetails = d.kind === "details";
    const layer = this.layer("dialog", sheet, layerEl, () => answer(isDetails ? null : false), isDetails ? this.strings.close : (d.cancel ?? this.strings.cancel));
    layer.id = d.dialogId;
    if (d.over !== undefined) layer.over = d.over;
    if (d.kind === "openUrl" && d.url) {
      const url = d.url;
      const urlEl = h(doc, "div", { class: "bs-url" });
      const dom = d.domain ?? "";
      let at = -1;
      try {
        const host = new URL(url).host;
        const hostStart = url.indexOf(host);
        at = dom && hostStart >= 0 ? url.indexOf(dom, hostStart) : -1;
        if (at >= 0 && at + dom.length > hostStart + host.length) at = -1;
      } catch {
        at = -1;
      }
      if (at >= 0) urlEl.append(url.slice(0, at), h(doc, "b", null, dom), url.slice(at + dom.length));
      else urlEl.append(url);
      sheet.appendChild(urlEl);
      const qr = qrSvg(doc, url, fill(this.strings.qrCode, { url }));
      if (qr) sheet.appendChild(qr);
      // the address and its QR code are readable stops too: the D-pad brings them into view in a tall sheet
      for (const [el, id] of [[urlEl, "dialog/url"], [qr, "dialog/qr"]] as const) if (el) layer.cleanup.push(this.focus.register(el, { id, type: "dialog-text", readable: true }));
      if (d.confirm) {
        sheet.appendChild(h(doc, "p", { class: "bs-warning" }, this.strings.openUrlWarning));
        // The confirm ignores input for its first second (§5.3).
        layer.inputUntil = Date.now() + 1000;
      }
      this.dialogBody(layer, sheet, d.body, d.lines);
      const row = h(doc, "div", { class: "bs-sheet-buttons", "data-bs-flow": "row" });
      sheet.appendChild(row);
      const close = this.button(layer, row, "dialog/close", this.strings.close, () => answer(false), "secondary");
      this.button(layer, row, "dialog/open", this.strings.openUrl, () => answer(true), "primary");
      this.dialogs.set(d.dialogId, layer);
      this.pushLayer(layer, close);
      return;
    }
    this.dialogBody(layer, sheet, d.body, d.lines);
    const row = h(doc, "div", { class: "bs-sheet-buttons", "data-bs-flow": "row" });
    sheet.appendChild(row);
    let initial: Element;
    if (isDetails) {
      initial = this.button(layer, row, "dialog/close", this.strings.close, () => answer(null), "primary");
    } else {
      const cancel = this.button(layer, row, "dialog/cancel", d.cancel ?? this.strings.cancel, () => answer(false), "secondary");
      const ok = this.button(layer, row, "dialog/ok", d.ok ?? this.strings.ok, () => answer(true), d.destructive ? "danger" : "primary");
      initial = d.destructive ? cancel : ok;
    }
    this.dialogs.set(d.dialogId, layer);
    this.pushLayer(layer, initial);
  }

  private isFsLayer(l: Layer): boolean {
    for (const f of this.fullscreens.values()) if (f.layer === l) return true;
    return false;
  }

  closeDialog(dialogId: string): void {
    const l = this.dialogs.get(dialogId);
    if (!l) return;
    this.dialogs.delete(dialogId);
    this.removeLayer(l);
  }

  destroy(): void {
    if (this.destroyed) return;
    for (const l of [...this.layers].reverse()) if (l.kind !== "surface") this.removeLayer(l);
    this.surface.destroy();
    this.input?.destroy();
    for (const c of this.cleanups.splice(0)) c();
    for (const p of [...this.videos.players]) p.destroy();
    this.destroyed = true;
    for (const p of this.blobs.values()) void p.then((u) => u && URL.revokeObjectURL(u));
    this.blobs.clear();
    this.root.parentNode?.removeChild(this.root);
  }

  // ------------------------------------------------------------------- test API

  readonly test: TestApi = {
    focusedId: () => (this.focus.focused && this.focus.focused.isConnected ? this.focus.focusedId : null),
    focused: (): StopInfo | null => (this.focus.focused && this.focus.focused.isConnected ? this.focus.info(this.focus.focused) : null),
    stops: (): StopInfo[] => this.focus.stops().map((el) => this.focus.info(el)),
    legend: (): LegendEntry[] => this.focus.legend(),
    layers: (): string[] => this.layers.map((l) => l.kind),
    press: (b: Button) => {
      this.input?.down(b, "test");
      this.input?.up(b, "test");
    },
    hold: (b: Button) => this.input?.down(b, "test-hold"),
    release: (b: Button) => this.input?.up(b, "test-hold"),
    focus: (id: string) => {
      const el = this.focus.elById(id);
      if (!el || !this.scopeRoot().contains(el)) return false;
      this.focus.focus(el, { anchor: true });
      return true;
    },
    error: () => {
      const e = this.surface.error;
      return e ? { pointer: e.pointer, code: e.code, message: e.message } : null;
    },
    editing: () => this.focus.editing !== null,
    text: () => {
      const parts: string[] = [];
      const walk = (n: Node): void => {
        if (n.nodeType === 3) parts.push((n as Text).data);
        else if (n.nodeType === 1 && !(n as Element).hasAttribute("hidden")) for (let c = n.firstChild; c; c = c.nextSibling) walk(c);
      };
      walk(this.root);
      return parts.join(" ").replace(/\s+/g, " ").trim();
    },
  };

  /** The public handle. */
  handle(): Renderer {
    return {
      render: (t) => this.render(t),
      update: (t) => this.update(t),
      destroy: () => this.destroy(),
      openModal: (id, t, name) => this.openModal(id, t, name),
      updateModal: (id, t) => this.updateModal(id, t),
      closeModal: (id) => this.closeModal(id),
      openDialog: (d) => this.openDialog(d),
      closeDialog: (id) => this.closeDialog(id),
      toast: (title, body, durationMs) => this.toast(title, body, durationMs),
      setTheme: (t) => this.setTheme(t),
      setVisible: (v) => this.setVisible(v),
      press: (b) => this.test.press(b),
      test: this.test,
    };
  }
}
