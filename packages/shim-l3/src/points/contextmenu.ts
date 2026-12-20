// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Library context-menu entries (§7.3): one chain-safe wrapper around the render method of the
// library app context menu (the pack's `contextMenu.libraryApp`, a class component; the approach of
// the GabeCubeAura and SteamGridDB plugins). The exported component that draws it
// (`contextMenu.libraryAppOpener`), run once at start, gives the class. Without that, it is met the
// first time the menu opens (a MutationObserver on the main window's document, stopped as soon as
// the class is found), and that one menu lacks the entries: Steam's menu is a MobX observer, whose
// first render fixes its own `render` for the later ones. A menu Steam draws again while it is open
// loses them for the same reason. Entries are Steam's own menu item class (`contextMenu.menuItem`),
// labelled with the mount's title, and run `menu.run {plugin, id, ctx: {appid}}`. On unmount the
// original render is restored, or our wrapper becomes a pass-through when something wrapped on top
// of it.
import { ancestors, fiberOf } from "../fiber";
import type { Health } from "../health";
import type { Host } from "../host";
import type { SteamReact, El } from "../react";
import type { Resolution } from "../resolver";
import { mainDocument } from "../steamwin";
import type { Mount } from "../surfaces";
import { get, isBag, isObject, safely, type Clock, type Log } from "../util";

const WRAPPED = Symbol.for("bathysphere.l3.menuWrapper");
const ITEM_KEY = "bathysphere-l3:";

export interface MenuDeps {
  root: unknown;
  clock: Clock;
  res: Resolution;
  R: SteamReact;
  host: Host;
  health: Health;
  log: Log;
}

type AnyFn = ((...a: unknown[]) => unknown) & { [WRAPPED]?: { live: boolean } };

/** The appid of a library context menu from its props. */
export function menuAppid(props: unknown): number | null {
  for (const v of [get(get(props, "overview"), "appid"), get(get(props, "app"), "appid"), get(props, "appid")]) {
    const n = Number(v);
    if (Number.isInteger(n) && n > 0 && n <= 4294967295) return n;
  }
  return null;
}

export class ContextMenuPoint {
  private mounts: Mount[] = [];
  private proto: Record<string, unknown> | null = null;
  private prev: AnyFn | null = null;
  private fn: AnyFn | null = null;
  private observer: MutationObserver | null = null;
  private stopped = false;
  private failedReason: string | null = null;
  readonly stats = { renders: 0, added: 0, runs: 0 };

  constructor(private readonly d: MenuDeps) {}

  start(): void {
    const pt = this.d.res.point("libraryContextMenu", ["contextMenu.libraryAppOpener"]);
    if (!pt.ok) return this.fail(pt.reason ?? "lookups failed");
    if (typeof this.d.res.value("contextMenu.menuItem") !== "function") return this.fail("contextMenu.menuItem is not a class");
    this.d.health.set("contextMenu", true);
    const doc = mainDocument(this.d.root);
    if (!doc) return;
    this.scan(doc.body ? [doc.body] : []);
    if (this.proto) return;
    const MO = (doc.defaultView as (Window & typeof globalThis) | null)?.MutationObserver;
    if (!MO) return;
    this.observer = new MO((records) => {
      const added: Element[] = [];
      for (const r of records) for (const n of Array.from(r.addedNodes)) if ((n as Element).nodeType === 1 && added.length < 24) added.push(n as Element);
      if (added.length) this.scan(added);
    });
    this.observer.observe(doc.body ?? doc.documentElement, { childList: true, subtree: true });
    this.meet(doc);
  }

  /** The class from the component that draws it, run in a root of our own that draws nothing. */
  private meet(doc: Document): void {
    const open = this.d.res.value<AnyFn>("contextMenu.libraryAppOpener");
    const root = open && this.d.R.createRoot(doc.createElement("div"));
    if (!root) return;
    const Meet = (): null => {
      safely(() => this.installIf(get(open({ overview: {} }), "type")));
      return null;
    };
    root.render(this.d.R.h(Meet));
    this.d.clock.setTimeout(() => root.unmount(), 1000);
  }

  get failed(): string | null {
    return this.failedReason;
  }

  private fail(reason: string): void {
    if (this.failedReason) return;
    this.failedReason = reason;
    this.d.log.add(`contextMenu paused: ${reason}`);
    this.d.health.set("contextMenu", false, reason);
    this.stop();
  }

  setMounts(all: Mount[]): void {
    this.mounts = all.filter((m) => m.point === "contextMenu");
  }

  /** Look at new nodes' fibers for an instance of the library context menu class. */
  private scan(els: Element[]): void {
    if (this.proto || this.stopped) return;
    for (const el of els) {
      const nodes = [el, ...Array.from(el.querySelectorAll("*")).slice(0, 40)];
      for (const n of nodes) {
        for (const f of ancestors(fiberOf(n), 30)) {
          const inst = get(f, "stateNode");
          if (!isBag(inst) || typeof get(inst, "render") !== "function") continue;
          if (this.installIf(get(f, "type"))) return;
        }
      }
    }
  }

  /** Wrap `type` if it is the library context menu class. */
  private installIf(type: unknown): boolean {
    const matches = this.d.res.get("contextMenu.libraryApp")?.value;
    if (this.proto || this.stopped || typeof type !== "function" || typeof matches !== "function" || !matches(type)) return false;
    this.install(type as AnyFn);
    return true;
  }

  private install(cls: AnyFn): void {
    const proto = get(cls, "prototype");
    const prev = get(proto, "render");
    if (!isBag(proto) || typeof prev !== "function" || (prev as AnyFn)[WRAPPED]) return;
    const point = this;
    const state = { live: true };
    const fn = function (this: unknown, ...args: unknown[]): unknown {
      const out = Reflect.apply(prev as AnyFn, this, args);
      if (!state.live || point.stopped) return out;
      try {
        return point.decorate(out, get(this, "props"));
      } catch (e) {
        point.d.clock.setTimeout(() => point.fail(`the wrapper failed: ${String((e as Error)?.message ?? e)}`), 0);
        return out;
      }
    } as AnyFn;
    fn[WRAPPED] = state;
    try {
      (proto as Record<string, unknown>)["render"] = fn;
    } catch {
      return this.fail("the context menu's render cannot be wrapped");
    }
    this.proto = proto as Record<string, unknown>;
    this.prev = prev as AnyFn;
    this.fn = fn;
    this.observer?.disconnect();
    this.observer = null;
  }

  /** Inside Steam's render: append our entries to the menu's item list. */
  decorate(out: unknown, props: unknown): unknown {
    this.stats.renders++;
    if (!this.mounts.length) return out;
    const appid = menuAppid(props);
    if (appid === null) return out;
    const Item = this.d.res.value("contextMenu.menuItem");
    const R = this.d.R;
    const isItem = (x: unknown): boolean => isObject(x) && get(x, "type") === Item;
    const clone = get(R.react, "cloneElement") as ((el: unknown, props: unknown) => unknown) | undefined;
    if (typeof clone !== "function") return out;
    const entries = this.mounts.map((m) =>
      R.h(Item, { key: `${ITEM_KEY}${m.plugin}:${m.id}`, onSelected: () => this.run(m, appid) }, m.title) as El,
    );
    // Find the element whose children list holds Steam's menu items, then clone the path to it.
    const visit = (el: unknown, depth: number): unknown => {
      if (!isObject(el) || depth > 8) return el;
      const p = get(el, "props");
      const kids = get(p, "children");
      const list = Array.isArray(kids) ? kids.flat(2) : [kids];
      if (list.some(isItem)) {
        this.stats.added++;
        return Reflect.apply(clone, R.react, [el, { children: [...list, ...entries] }]);
      }
      for (let i = 0; i < list.length; i++) {
        const next = visit(list[i], depth + 1);
        if (next !== list[i]) {
          const copy = [...list];
          copy[i] = next;
          return Reflect.apply(clone, R.react, [el, { children: copy }]);
        }
      }
      return el;
    };
    const res = visit(out, 0);
    if (res === out) {
      this.d.clock.setTimeout(() => this.fail("no menu item list in the library context menu"), 0);
    }
    return res;
  }

  private run(m: Mount, appid: number): void {
    this.stats.runs++;
    void this.d.host.request("menu.run", { plugin: m.plugin, id: m.id, ctx: { appid } }).catch((e) => this.d.log.add(`menu.run failed: ${String(get(e, "code") ?? e)}`));
  }

  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    this.observer?.disconnect();
    this.observer = null;
    if (this.fn) {
      const st = this.fn[WRAPPED];
      if (st) st.live = false;
      const proto = this.proto;
      const prev = this.prev;
      safely(() => {
        if (proto && proto["render"] === this.fn) proto["render"] = prev;
      });
    }
  }

  get installed(): boolean {
    return this.proto !== null;
  }
}
