// SPDX-License-Identifier: GPL-2.0-or-later
// shim-store (SPEC §7.4): hostd evaluates this bundle in an isolated world of a game's store page. It draws the
// sections hostd names in `store.sections` with @bathysphere/renderer inside a closed shadow root, so the page's own
// scripts can neither read nor change them, and talks to hostd only through the injection's binding, which only
// this world sees.
//
// Store page → host (one JSON object per binding call): `{nonce, id?, op, p}` with op `hello {}` (answered), and for
// each section `surface.open`, `surface.close`, `ui.event`.
// Host → store page: responses `{id, ok, v|e}` and pushes `{ev, p}`: `store.sections {appid, sections}`, the
// sections' `surface.tree`, `modal.open`, `modal.closed`, and `styles {plugin, sheets}`: the checked CSS of a plugin
// with the element look, scoped to its sections (§6.9), whose element trees are drawn display only (./elements.ts). The page's own scripts can cover or hide what is drawn, so
// hostd sends no dialog here and takes no press here as a user activation; links are off.
import { createRenderer, RENDERER_CSS, type Renderer, type RendererEvent } from "@bathysphere/renderer";
import { Mount, noMedia } from "./elements";

type Position = "topLeft" | "topCenter" | "topRight" | "bottomLeft" | "bottomCenter" | "bottomRight";
export interface Section {
  plugin: string;
  pluginName: string;
  id: string;
  title: string;
  position: Position;
}
export interface Handler {
  receive(m: unknown): void;
  stop(): void;
}
type Obj = Record<string, unknown>;

const POSITIONS: readonly Position[] = ["topLeft", "topCenter", "topRight", "bottomLeft", "bottomCenter", "bottomRight"];

// Fixed boxes at six places; no transform and no clipping while a section shows a modal, which the renderer draws as
// a fixed layer that has to cover the page. Input is pointer and touch only: no controller legend, no focus on open.
const CSS = `:host{all:initial}
.pos{position:fixed;z-index:2147483646;display:flex;flex-direction:column;gap:8px;width:max-content;
max-width:min(480px,calc(100vw - 32px));max-height:40vh;overflow:auto}
.pos:empty{display:none}
.pos:has(.bs-layer){max-height:none;overflow:visible}
.pos[data-pos^=top]{top:56px}.pos[data-pos^=bottom]{bottom:16px}
.pos[data-pos$=Left]{left:16px}.pos[data-pos$=Right]{right:16px}
.pos[data-pos$=Center]{left:0;right:0;margin-inline:auto}
.section{background:#171d25;border:1px solid #2a3442;border-radius:6px;color:#dcdedf;
font:14px Arial,Helvetica,sans-serif}
.bar{padding:3px 8px;background:#0e141b;color:#8f98a0;font-size:11px}
.body .bs-root:has(> .bs-layer){position:fixed;inset:0}
.body .bs-legend{display:none}
${RENDERER_CSS}`;

/** Start one instance; inert when the binding is not there (an unreplaced placeholder, or page code took it). */
export function startStore(binding: string, nonce: string): Handler {
  const g = globalThis as unknown as Obj;
  const send = g[binding];
  if (typeof send !== "function") return { receive() {}, stop() {} };
  delete g[binding];
  const store = new Store((s) => (send as (s: string) => void)(s), nonce);
  return { receive: (m) => store.receive(m), stop: () => store.stop() };
}

class Store {
  private seq = 0;
  private readonly pending = new Map<number, { resolve(v: unknown): void; reject(e: Error): void }>();
  private readonly views = new Map<string, View>();
  // A plain element: a page cannot make it a custom element of its own and so reach the closed shadow root.
  private readonly host = document.createElement("div");
  private readonly boxes = new Map<Position, HTMLElement>();
  /** Each plugin's checked stylesheets, which its element-look sections draw with (./elements.ts). */
  readonly sheets = new Map<string, string>();
  private readonly watch: MutationObserver;
  private stopped = false;

  constructor(
    private readonly send: (s: string) => void,
    private readonly nonce: string,
  ) {
    const root = this.host.attachShadow({ mode: "closed" });
    const style = document.createElement("style");
    style.textContent = CSS;
    root.append(style);
    for (const p of POSITIONS) {
      const box = document.createElement("div");
      box.className = "pos";
      box.dataset["pos"] = p;
      root.append(box);
      this.boxes.set(p, box);
    }
    document.documentElement.append(this.host);
    // The page may remove the host or replace its document element; put the host back.
    this.watch = new MutationObserver(() => {
      if (!this.stopped && !this.host.isConnected) document.documentElement?.append(this.host);
    });
    this.watch.observe(document, { childList: true, subtree: true });
    void this.call("hello", {});
  }

  call(op: string, p: Obj): Promise<unknown> {
    const id = ++this.seq;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.send(JSON.stringify({ nonce: this.nonce, id, op, p }));
    });
  }

  receive(m: unknown): void {
    if (this.stopped || typeof m !== "string") return;
    let msg: Obj;
    try {
      msg = JSON.parse(m) as Obj;
    } catch {
      return;
    }
    if (typeof msg["ev"] === "string") return this.push(msg["ev"], (msg["p"] ?? {}) as Obj);
    const waiting = typeof msg["id"] === "number" ? this.pending.get(msg["id"]) : undefined;
    if (!waiting) return;
    this.pending.delete(msg["id"] as number);
    if (msg["ok"] === true) waiting.resolve(msg["v"]);
    else waiting.reject(new Error(String((msg["e"] as Obj | undefined)?.["message"] ?? "refused")));
  }

  /** Stop for good: hostd ends the injection (its instances close with the connection). */
  stop(): void {
    this.stopped = true;
    this.watch.disconnect();
    for (const v of this.views.values()) v.close(false);
    this.views.clear();
    for (const w of this.pending.values()) w.reject(new Error("stopped"));
    this.pending.clear();
    this.host.remove();
  }

  private push(ev: string, p: Obj): void {
    if (ev === "store.sections") return this.setSections(p["appid"] as number, (p["sections"] ?? []) as Section[]);
    const plugin = p["plugin"];
    if (ev === "styles" && typeof plugin === "string" && Array.isArray(p["sheets"])) {
      this.sheets.set(plugin, noMedia(p["sheets"].filter((s): s is string => typeof s === "string").join("\n")));
      for (const v of this.views.values()) if (v.s.plugin === plugin) v.restyle();
      return;
    }
    for (const v of this.views.values()) if (v.s.plugin === plugin) v.push(ev, p);
  }

  /** Draw exactly these sections: close the others, open the new ones. */
  private setSections(appid: number, sections: Section[]): void {
    const key = (s: Section) => `${appid} ${s.plugin} ${s.id}`;
    const want = new Map(sections.filter((s) => this.boxes.has(s.position)).map((s) => [key(s), s]));
    for (const [k, v] of this.views) {
      if (!want.has(k)) {
        v.close();
        this.views.delete(k);
      }
    }
    for (const [k, s] of want) {
      if (this.views.has(k)) continue;
      const v = new View(this, s, appid, this.boxes.get(s.position)!);
      this.views.set(k, v);
      void v.open();
    }
  }

}

/** One section: like the web UI's surface host (§8.2), without media, links, dialogs or settings. */
class View {
  private inst: number | null = null;
  private renderer: Renderer | null = null;
  private readonly el = document.createElement("div");
  private readonly body = document.createElement("div");
  private readonly modals = new Set<string>();
  private closed = false;

  constructor(
    private readonly store: Store,
    readonly s: Section,
    private readonly appid: number,
    box: HTMLElement,
  ) {
    const bar = document.createElement("div");
    bar.className = "bar";
    bar.textContent = `${s.pluginName} · Bathysphere plugin`;
    this.el.className = "section";
    this.body.className = "body";
    this.el.append(bar, this.body);
    box.append(this.el);
  }

  async open(): Promise<void> {
    const { plugin, id } = this.s;
    let r: Obj;
    try {
      r = (await this.store.call("surface.open", { plugin, surface: "storePageSection", id, ctx: { appid: this.appid } })) as Obj;
    } catch {
      this.el.remove();
      return;
    }
    if (this.closed) {
      void this.store.call("surface.close", { plugin, surface: "storePageSection", id, inst: r["inst"] }).catch(() => undefined);
      return;
    }
    this.inst = r["inst"] as number;
    if ((r["tree"] as Obj | undefined)?.["type"] === "elements") return this.drawTree(r["tree"] as Obj);
    this.renderer = createRenderer(this.body, {
      onEvent: (e) => this.onEvent(e),
      theme: "dark",
      styles: "none",
      autoFocus: false,
      input: { keyboard: false, gamepad: false, pointer: true },
      pluginName: this.s.pluginName,
      media: () => null,
      linksEnabled: false,
    });
    this.renderer.render(r["tree"] as never);
  }

  close(tell = true): void {
    this.closed = true;
    if (tell && this.inst !== null) {
      const { plugin, id } = this.s;
      void this.store.call("surface.close", { plugin, surface: "storePageSection", id, inst: this.inst }).catch(() => undefined);
    }
    this.renderer?.destroy();
    this.renderer = null;
    this.el.remove();
  }

  private mount: Mount | null = null;
  /** An element tree, drawn again whole (display only, with no state of its own to keep), in a mount of its own. */
  private drawTree(tree: Obj): void {
    this.mount ??= new Mount(this.body, this.s.plugin);
    this.mount.draw(tree["children"] as never, this.store.sheets.get(this.s.plugin) ?? "");
  }

  restyle(): void {
    this.mount?.style(this.store.sheets.get(this.s.plugin) ?? "");
  }

  push(ev: string, p: Obj): void {
    const mine = p["surface"] === "storePageSection" && p["id"] === this.s.id && p["inst"] === this.inst;
    if (ev === "surface.tree" && mine && (p["tree"] as Obj | undefined)?.["type"] === "elements") return this.drawTree(p["tree"] as Obj);
    const r = this.renderer;
    if (!r) return;
    switch (ev) {
      case "surface.tree":
        if (p["surface"] === "modal" && this.modals.has(p["id"] as string)) r.updateModal(p["id"] as string, p["tree"] as never);
        else if (mine) r.update(p["tree"] as never);
        return;
      case "modal.open":
        if (!mine) return;
        this.modals.add(p["modalId"] as string);
        r.openModal(p["modalId"] as string, p["tree"] as never, p["pluginName"] as string);
        return;
      case "modal.closed":
        if (this.modals.delete(p["modalId"] as string)) r.closeModal(p["modalId"] as string);
        return;
    }
  }

  private head(modalId?: string): Obj {
    const { plugin, id } = this.s;
    return modalId ? { plugin, surface: "modal", id: modalId } : { plugin, surface: "storePageSection", id, inst: this.inst };
  }

  private onEvent(e: RendererEvent): void {
    const send = (op: string, p: Obj) => void this.store.call(op, p).catch(() => undefined);
    switch (e.kind) {
      case "ui.event":
        return send("ui.event", { ...this.head(e.modalId), handler: e.handler, ...(e.value !== undefined ? { value: e.value } : {}) });
      case "modal.close":
        this.modals.delete(e.modalId);
        return send("surface.close", this.head(e.modalId));
      default:
        return;
    }
  }
}
