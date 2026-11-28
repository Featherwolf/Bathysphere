// SPDX-License-Identifier: MIT
/** View plumbing shared by every node renderer: the context, the base class and child reconciling. */
import type { ActionSpec, FocusEngine, StopSpec } from "./focus.js";
import type { Actions, DeliveredNode, Details } from "./nodes.js";
import type { MediaKind, RendererEvent, RendererOptions, SettingDescriptor, Strings, InstructionData } from "./types.js";
import type { VideoCoordinator } from "./video.js";
import { iconSvg } from "./icons.js";

export interface PopupOption {
  value: string;
  label: string;
}

export interface TabsLike {
  el: Element;
  step(delta: number): void;
}

/** What views may use of the renderer core. */
export interface CoreApi {
  readonly doc: Document;
  readonly win: (Window & typeof globalThis) | null;
  readonly opts: RendererOptions;
  readonly strings: Strings;
  readonly focus: FocusEngine;
  readonly headless: boolean;
  /** Per-surface UI state that outlives a view (open sections, optimistic values, gallery index). */
  readonly state: Map<string, unknown>;
  readonly videos: VideoCoordinator;
  readonly tabs: Set<TabsLike>;
  media(ref: string, kind: MediaKind): string | null;
  /**
   * Point `attr` of `el` at a URL from {@link media}: at once, or through `mediaFetch` as a `blob:`
   * URL when the host fetches media; `onError` runs when that fetch fails.
   */
  setSrc(el: Element, attr: "src" | "poster", url: string, onError?: () => void): void;
  canPlayVideo(url: string): boolean;
  setting(key: string): SettingDescriptor | undefined;
  instruction(id: string): InstructionData | undefined;
  openDetails(details: Details, ctx: Ctx): void;
  openSelect(title: string, options: PopupOption[], value: string, choose: (value: string) => void, returnTo: Element): void;
  openLinks(links: { href: string; text: string }[], ctx: Ctx, returnTo: Element): void;
  openInstructions(id: string, steps: number[] | undefined, ctx: Ctx, returnTo: Element): void;
  openZoom(src: string, alt: string, returnTo: Element): void;
  /** Enter fullscreen with `el` (a host top layer inside the renderer, never requestFullscreen). */
  enterFullscreen(el: Element, onExit: () => void): void;
  exitFullscreen(el: Element): void;
  isFullscreen(el: Element): boolean;
  copy(text: string, ctx: Ctx): void;
  refreshLegend(): void;
  /** Calls `cb` with whether `el` is at least `ratio` visible (and the surface is shown). */
  observeVisibility(el: Element, ratio: number, cb: (visible: boolean) => void, rootMargin?: string): () => void;
}

export interface Ctx {
  readonly core: CoreApi;
  readonly doc: Document;
  readonly modalId: string | undefined;
  /**
   * The stop id of the view mounted with this context, instead of its node's own: a `setting`'s
   * control keeps the setting's identity `s:<key>` (setting keys and node keys are different names).
   */
  readonly stopId?: string;
  emit(e: RendererEvent): void;
  /** Run a plugin handler (`ui.event`). */
  fire(handler: string | undefined, value?: unknown): void;
}

export interface View {
  readonly el: Element;
  readonly type: string;
  ident: string;
  /** Update in place; `false` asks the parent to build a new view. */
  update(node: DeliveredNode, path: string): boolean;
  destroy(): void;
}

export type Child = Node | string | null | undefined | false;

/** Create an element. `class` sets className; `true` sets an empty attribute; nullish/false is skipped. */
export function h<K extends keyof HTMLElementTagNameMap>(
  doc: Document,
  tag: K,
  attrs?: Record<string, string | number | boolean | null | undefined> | null,
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const el = doc.createElement(tag);
  if (attrs) {
    for (const [k, v] of Object.entries(attrs)) {
      if (v === undefined || v === null || v === false) continue;
      if (k === "class") el.className = String(v);
      else el.setAttribute(k, v === true ? "" : String(v));
    }
  }
  append(el, children);
  return el;
}

export function append(el: Element, children: Child[]): void {
  for (const c of children) {
    if (c === null || c === undefined || c === false) continue;
    el.appendChild(typeof c === "string" ? el.ownerDocument.createTextNode(c) : c);
  }
}

/** Set a CSS custom property or property through the CSSOM (allowed under `style-src 'self'`). */
export function css(el: Element, prop: string, value: string | null): void {
  const s = (el as HTMLElement).style;
  if (!s) return;
  if (value === null) s.removeProperty(prop);
  else s.setProperty(prop, value);
}

/** The restore identity of a node: its key, else its path. */
export function stopId(node: DeliveredNode, path: string): string {
  if (node.type === "setting") return `s:${node.key}`;
  return node.key !== undefined ? `k:${node.key}` : `p:${path}`;
}

/** Identity of a child among its siblings for reconciling (key, else type and position among unkeyed of that type). */
function identities(children: DeliveredNode[]): string[] {
  const counts = new Map<string, number>();
  return children.map((c) => {
    if (c.type !== "setting" && c.key !== undefined) return `k:${c.key}`;
    const n = counts.get(c.type) ?? 0;
    counts.set(c.type, n + 1);
    return `${c.type}#${n}`;
  });
}

export type Mount = (ctx: Ctx, node: DeliveredNode, path: string) => View;

/** A container's children, reconciled by identity on every update. */
export class ChildList {
  views: View[] = [];

  constructor(
    private host: Element,
    private ctx: Ctx,
    private mount: Mount,
    /** Children go after this node (a container's fixed header), else from the start. */
    private after?: () => Node | null,
  ) {}

  sync(children: DeliveredNode[] | undefined, basePath: string): void {
    const list = children ?? [];
    const ids = identities(list);
    const old = new Map<string, View>();
    for (const v of this.views) old.set(v.ident, v);
    const next: View[] = [];
    list.forEach((node, i) => {
      const path = `${basePath}/children/${i}`;
      const ident = ids[i]!;
      let v = old.get(ident);
      if (v) {
        old.delete(ident);
        if (v.type !== node.type || !v.update(node, path)) {
          // Unregister the old view's stops first so the new view takes over their ids.
          v.destroy();
          const fresh = this.mount(this.ctx, node, path);
          if (v.el.parentNode === this.host) this.host.replaceChild(fresh.el, v.el);
          v = fresh;
        }
      } else {
        v = this.mount(this.ctx, node, path);
      }
      v.ident = ident;
      next.push(v);
    });
    for (const v of old.values()) {
      v.destroy();
      v.el.parentNode?.removeChild(v.el);
    }
    // Put the elements in order with as few moves as possible.
    const head = this.after?.() ?? null;
    let ref: Node | null = head && head.parentNode === this.host ? head.nextSibling : this.host.firstChild;
    for (const v of next) {
      if (v.el === ref) {
        ref = ref.nextSibling;
        continue;
      }
      this.host.insertBefore(v.el, ref);
    }
    this.views = next;
  }

  destroy(): void {
    for (const v of this.views) v.destroy();
    this.views = [];
  }
}

/** Base class of node views. */
export abstract class BaseView<N extends DeliveredNode> implements View {
  abstract readonly el: Element;
  ident = "";
  protected disposers: (() => void)[] = [];

  constructor(
    protected ctx: Ctx,
    public node: N,
    public path: string,
  ) {}

  get type(): string {
    return this.node.type;
  }

  get id(): string {
    return this.ctx.stopId ?? stopId(this.node, this.path);
  }

  update(_node: DeliveredNode, _path: string): boolean {
    return false;
  }

  /** The stop id a view of `node` at `path` would have in this view's context. */
  protected idFor(node: DeliveredNode, path: string): string {
    return this.ctx.stopId ?? stopId(node, path);
  }

  destroy(): void {
    for (const d of this.disposers.splice(0)) d();
  }

  protected get doc(): Document {
    return this.ctx.doc;
  }

  protected get s(): Strings {
    return this.ctx.core.strings;
  }

  protected stop(el: Element, spec: StopSpec): void {
    this.disposers.push(this.ctx.core.focus.register(el, spec));
  }

  /** X and Y for nodes with `actions` and `details` (§6.2): X runs secondary, Y runs options or opens details. */
  protected xy(get: () => { actions?: Actions; details?: Details }): Pick<StopSpec, "x" | "y"> {
    return {
      x: (): ActionSpec | null => {
        const a = get().actions?.secondary;
        return a ? { label: a.label, run: () => this.ctx.fire(a.handler) } : null;
      },
      y: (): ActionSpec | null => {
        const n = get();
        if (n.details) {
          const d = n.details;
          return { label: this.s.details, run: () => this.ctx.core.openDetails(d, this.ctx) };
        }
        const o = n.actions?.options;
        return o ? { label: o.label, run: () => this.ctx.fire(o.handler) } : null;
      },
    };
  }
}

/** A value the user changes before the plugin's next tree confirms it (optimistic, echo-suppressed). */
export class Controlled<T> {
  local: T;
  private sent: T[] = [];

  constructor(value: T) {
    this.local = value;
  }

  /** A tree arrived with `value`: an echo of a value we sent keeps the local one, anything else wins. */
  incoming(value: T): void {
    const i = this.sent.findIndex((v) => Object.is(v, value));
    if (i >= 0) this.sent.splice(0, i + 1);
    else {
      this.local = value;
      this.sent = [];
    }
  }

  set(value: T): void {
    this.local = value;
    this.sent.push(value);
    if (this.sent.length > 256) this.sent.shift();
  }

  get pending(): boolean {
    return this.sent.length > 0;
  }
}

/** The {@link Controlled} value of a stop, kept in the core's state across re-renders. */
export function controlled<T>(ctx: Ctx, id: string, treeValue: T): Controlled<T> {
  const key = `ctl:${ctx.modalId ?? ""}:${id}`;
  let c = ctx.core.state.get(key) as Controlled<T> | undefined;
  if (!c) {
    c = new Controlled(treeValue);
    ctx.core.state.set(key, c);
  } else c.incoming(treeValue);
  return c;
}

/** Per-surface state helper. */
export function stateOf<T>(ctx: Ctx, key: string, init: () => T): { get(): T; set(v: T): void } {
  const k = `st:${ctx.modalId ?? ""}:${key}`;
  if (!ctx.core.state.has(k)) ctx.core.state.set(k, init());
  return {
    get: () => ctx.core.state.get(k) as T,
    set: (v: T) => void ctx.core.state.set(k, v),
  };
}

/** An icon: a §6.7 name (SVG) or an `asset:` raster through the media resolver. */
export function iconEl(ctx: Ctx, icon: string | undefined): Element | null {
  if (!icon) return null;
  if (icon.startsWith("asset:")) {
    const url = ctx.core.media(icon, "icon");
    if (!url) return null;
    const img = h(ctx.doc, "img", { class: "bs-icon", alt: "", "aria-hidden": "true", decoding: "async" });
    const fail = (): void => void img.parentNode?.removeChild(img);
    img.addEventListener("error", fail);
    ctx.core.setSrc(img, "src", url, fail);
    return img;
  }
  return iconSvg(ctx.doc, icon);
}
