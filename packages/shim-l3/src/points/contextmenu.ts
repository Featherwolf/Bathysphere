// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Library context-menu entries (§7.3): the library app context menu (the pack's
// `contextMenu.libraryApp`, a class component that draws its `additionalActions` prop, as Steam's
// downloads page uses it) gets our entries in that prop, through a `props` accessor on its
// prototype, every time it gets props. So they are in every draw, also when Steam's MobX observer
// draws it again. The exported component that draws the menu (`contextMenu.libraryAppOpener`),
// run once at start, gives the class. Without that, it is met the first time the menu opens (a
// MutationObserver on the main window's document, stopped as soon as the class is found), and that
// one menu lacks the entries. Entries are Steam's own menu item class (`contextMenu.menuItem`),
// labelled with the mount's title, and run `menu.run {plugin, id, ctx: {appid}}`. Once stopped the
// accessor passes props through.
import { ancestors, fiberOf } from "../fiber";
import type { Health } from "../health";
import type { Host } from "../host";
import type { SteamReact, El } from "../react";
import type { Resolution } from "../resolver";
import { mainDocument } from "../steamwin";
import type { Mount } from "../surfaces";
import { get, isBag, safely, type Clock, type Log } from "../util";

/** Where an instance keeps its props: shared by every injection, so a later one reads the earlier one's. */
const PROPS = Symbol.for("bathysphere.l3.menuProps");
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

type AnyFn = (...a: unknown[]) => unknown;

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
  private proto: object | null = null;
  private observer: MutationObserver | null = null;
  private stopped = false;
  private failedReason: string | null = null;
  readonly stats = { added: 0, runs: 0 };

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
    if (!isBag(proto)) return;
    const point = this;
    try {
      Object.defineProperty(proto, "props", {
        configurable: true,
        get(this: Record<symbol, unknown>) {
          return this[PROPS];
        },
        set(this: Record<symbol, unknown>, p: unknown) {
          let out = p;
          try {
            out = point.withEntries(p);
          } catch (e) {
            point.d.clock.setTimeout(() => point.fail(`the entries failed: ${String((e as Error)?.message ?? e)}`), 0);
          }
          this[PROPS] = out;
        },
      });
    } catch {
      return this.fail("the context menu's props cannot be reached");
    }
    this.proto = proto;
    this.observer?.disconnect();
    this.observer = null;
  }

  /** A menu's props with our entries after its `additionalActions`. */
  withEntries(props: unknown): unknown {
    const appid = menuAppid(props);
    if (this.stopped || !this.mounts.length || appid === null || !isBag(props)) return props;
    const Item = this.d.res.value("contextMenu.menuItem");
    const entries = this.mounts.map((m) => this.d.R.h(Item, { key: `${ITEM_KEY}${m.plugin}:${m.id}`, onSelected: () => this.run(m, appid) }, m.title) as El);
    this.stats.added++;
    return { ...props, additionalActions: [get(props, "additionalActions"), ...entries] };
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
  }

  get installed(): boolean {
    return this.proto !== null;
  }
}
