// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The game-page section slot (§7.3, goal 1).
//
// - One host container, before the visible page anchor (the pack's `gamePage.anchor`: the element
//   wrapping the page's tabs, below Play), with one sub-slot per plugin and an error boundary per
//   sub-slot. Each section is one Steam focus node drawn by the in-Steam renderer.
// - A placeholder focus stop is drawn before the sandbox answers; when content replaces a
//   focused placeholder, focus moves to the first real stop in the next frame (bridge.ts).
// - The appid read from the page's fiber (`overview`) must equal the route appid.
// - No router or render patching: the slot is found and placed from timers, the route watch and
//   MutationObservers, never from inside Steam's render, and it renders in its own React root
//   (Steam's React, `core.reactDomClient`) with every context of the page re-provided, so its
//   Focusables register under the page's FocusNavNode (EnhancedGV's nav bridge).
// - The slot is reattached after a page rebuild within a 2 s grace (EnhancedGV hostReattach), and
//   presses made before it existed are replayed within 2.5 s (EnhancedGV earlyNav).
// - Self-tests: exactly one visible anchor within 3 s on a game-page route; appid match; nav-node
//   capture (the node is an ancestor of the slot and, after mount, has a child inside it);
//   elementFromPoint at the centre of the slot's visible part hits the slot and the content above
//   it (Play) is not covered; more than 3 failed reattaches in 30 s pauses the point. A failed
//   test reports `l3.health {point: "gamePage", ok: false}` and the point unmounts itself.
import { MOUNT_ATTR } from "../constants";
import { EarlyNav } from "../earlynav";
import { focusFirstStop } from "../focusutil";
import { ancestors, fiberOf, hostAncestor, ret, rootFiberOf, walk, type Fiber } from "../fiber";
import type { Health } from "../health";
import { appidFromElement, captureNavFromElement, contextsAt, isCaptureLive, navNodeCheck, type NavCapture } from "../navbridge";
import type { DomAnchorFind } from "../pack";
import type { Root, SteamReact } from "../react";
import { placeHost, watchHostDetach, type Place } from "../reattach";
import type { SlotKit } from "../render/slot";
import type { Resolution } from "../resolver";
import { mainDocument, routeAppid } from "../steamwin";
import type { Mount, SurfaceInstance, Surfaces } from "../surfaces";
import { get, hasOwn, isBag, safely, type Clock, type Log } from "../util";

export const HOST_ATTR = "data-bathysphere-l3-gamepage";
export const ANCHOR_WINDOW_MS = 3000;
export const REBUILD_GRACE_MS = 2000;
export const REATTACH_WINDOW_MS = 30_000;
export const MAX_FAILED_REATTACHES = 3;
const RETRY_MS = [0, 16, 40, 80, 140, 220, 340, 500, 750, 1100, 1600, 2200, 3100];
const POLL_MS = 250;

export interface GamePageDeps {
  root: unknown;
  clock: Clock;
  res: Resolution;
  R: SteamReact;
  kit: SlotKit;
  surfaces: Surfaces;
  health: Health;
  log: Log;
}

interface Section {
  mount: Mount;
  surface: SurfaceInstance;
  node: Element | null;
}

/** Find the React root fiber of a document (Steam's popup body or #root). */
export function rootFiberOfDoc(doc: Document): Fiber | null {
  const own = doc.getElementById("root");
  const byId = own ? rootFiberOf(own) : null;
  if (byId) return byId;
  // Steam draws its windows through portals from one root (`#root` in SharedJSContext): climb
  // from this document's React nodes, passing over small roots of their own (tooltips, drag
  // images) for the one whose container is a `#root`.
  const all = doc.body ? doc.body.getElementsByTagName("*") : [];
  let first: Fiber | null = null;
  for (let i = 0; i < all.length && i < 512; i++) {
    let f = fiberOf(all[i]);
    for (let n = 0; f && ret(f) && n < 10_000; n++) f = ret(f);
    const top = f ? rootFiberOf(get(get(f, "stateNode"), "containerInfo")) : null;
    if (!top) continue;
    if (get(get(get(top, "stateNode"), "containerInfo"), "id") === "root") return top;
    first ??= top;
  }
  return first;
}

const visible = (el: Element): boolean => (el as HTMLElement).offsetParent !== null;

export class GamePagePoint {
  private mounts: Mount[] = [];
  private host: HTMLElement | null = null;
  private reactRoot: Root | null = null;
  private hostAppid: number | null = null;
  private cap: NavCapture | null = null;
  private contexts: { context: unknown; value: unknown }[] = [];
  private sections = new Map<string, Section>();
  private pausedPlugins = new Set<string>();
  private unwatch: (() => void) | null = null;
  private droppedAt = 0;
  private failures: number[] = [];
  private routeId: number | null = null;
  private routeSince = 0;
  private mountedAt = 0;
  private anchorOk = false;
  private hitOk = false;
  private stopped = false;
  private failedReason: string | null = null;
  private poll: unknown = null;
  private burst: unknown[] = [];
  private graceTimer: unknown = null;
  private readonly early: EarlyNav;
  /** Counters for tests and diagnostics. */
  readonly stats = { mounts: 0, reattached: 0, rebuilt: 0, replays: 0, renders: 0 };

  constructor(private readonly d: GamePageDeps) {
    this.early = new EarlyNav(() => d.clock.now());
  }

  private get anchorFind(): DomAnchorFind | null {
    const lk = this.d.res.lookups.get("gamePage.anchor");
    return lk && lk.kind === "domAnchor" ? lk.find : null;
  }

  start(): void {
    const pt = this.d.res.point("gamePageSection");
    if (!pt.ok) return this.fail(pt.reason ?? "lookups failed");
    if (!this.anchorFind) return this.fail("the pack has no gamePage.anchor");
    if (!this.d.res.value("core.reactDomClient")) return this.fail("the pack has no core.reactDomClient (react-dom/client createRoot) for the slot's own root");
    this.d.health.set("gamePage", true);
    this.poll = this.d.clock.setInterval(() => this.sync(), POLL_MS);
    this.listen();
    this.sync();
  }

  private listen(): void {
    // The route watch: the Navigation API and popstate of SharedJSContext and the main window.
    const wins = [this.d.root, get(mainDocument(this.d.root), "defaultView")];
    for (const w of wins) {
      const nav = get(w, "navigation");
      for (const [t, ev] of [
        [nav, "currententrychange"],
        [w, "popstate"],
      ] as const) {
        const add = get(t, "addEventListener");
        if (typeof add !== "function") continue;
        const fn = (): void => this.schedule();
        try {
          Reflect.apply(add, t, [ev, fn]);
          this.cleanups.push(() => safely(() => Reflect.apply(get(t, "removeEventListener") as (...a: unknown[]) => void, t, [ev, fn])));
        } catch {
          // not an event target
        }
      }
    }
  }
  private cleanups: (() => void)[] = [];

  setMounts(all: Mount[]): void {
    const next = all.filter((m) => m.point === "gamePage");
    this.mounts = next;
    if (this.stopped) return;
    // sections whose mount went away close now
    for (const [k, s] of this.sections) {
      if (!next.some((m) => key(m) === k)) {
        s.surface.close();
        this.sections.delete(k);
      }
    }
    this.schedule();
  }

  /** A burst of tries off the current stack (route renders settle over a few frames). */
  private schedule(): void {
    if (this.stopped) return;
    for (const t of this.burst.splice(0)) this.d.clock.clearTimeout(t);
    for (const ms of RETRY_MS) this.burst.push(this.d.clock.setTimeout(() => this.sync(), ms));
  }

  private fail(reason: string): void {
    if (this.failedReason) return;
    this.failedReason = reason;
    this.d.log.add(`gamePage paused: ${reason}`);
    this.d.health.set("gamePage", false, reason);
    this.stop();
  }

  get failed(): string | null {
    return this.failedReason;
  }

  /** The anchor(s): the gamePage.anchor element of every gamePage.overview fiber, visible ones only. */
  findAnchors(doc: Document): { anchors: Element[]; error?: string } {
    const res = this.d.res;
    const find = this.anchorFind!;
    const matches = res.get(find.component)?.value as ((t: unknown) => boolean) | undefined;
    if (typeof matches !== "function") return { anchors: [], error: `${find.component} is not available` };
    const isOverview = (f: Fiber): boolean => matches(get(f, "elementType")) || matches(get(f, "type"));
    const overviews = new Set<Fiber>();
    const types = new Set<unknown>();
    const cls = res.value<string>("gamePage.containerClass");
    if (typeof cls === "string") {
      // Steam's own: a plugin's element in an element-tree mount may carry the class too
      for (const el of Array.from(doc.querySelectorAll(`.${cls}`)).filter((e) => !e.closest(`[${MOUNT_ATTR}]`)).slice(0, 64)) {
        for (const f of ancestors(fiberOf(el), 120)) {
          if (isOverview(f)) {
            overviews.add(f);
            types.add(get(f, "elementType") ?? get(f, "type"));
            break;
          }
        }
      }
    } else {
      walk(rootFiberOfDoc(doc), (f) => {
        if (isOverview(f)) {
          overviews.add(f);
          types.add(get(f, "elementType") ?? get(f, "type"));
          return false;
        }
        return true;
      });
    }
    if (types.size > 1) return { anchors: [], error: `${find.component} is ambiguous (${types.size} component types)` };
    const anchors = new Set<Element>();
    for (const ov of overviews) {
      walk(
        ov,
        (f) => {
          const mp = get(f, "memoizedProps");
          if (isBag(mp) && hasOwn(mp, find.prop)) {
            const el = hostAncestor(f);
            if (el) anchors.add(el);
            return false;
          }
          return true;
        },
        20_000,
      );
    }
    const vis = [...anchors].filter(visible);
    if (typeof cls === "string" && vis.some((a) => !a.classList.contains(cls))) {
      return { anchors: [], error: "the anchor does not carry gamePage.containerClass" };
    }
    return { anchors: vis };
  }

  /** One pass: route, anchor, placement, capture, render, self-tests. */
  sync(): void {
    if (this.stopped) return;
    try {
      this.syncInner();
    } catch (e) {
      this.fail(`internal error: ${String((e as Error)?.message ?? e)}`);
    }
  }

  private syncInner(): void {
    const now = this.d.clock.now();
    const segs = this.d.res.value<string[]>("gamePage.route") ?? [];
    const appid = routeAppid(this.d.root, segs);
    const doc = mainDocument(this.d.root);
    if (appid !== this.routeId) {
      this.routeId = appid;
      this.routeSince = now;
      this.anchorOk = false;
      this.hitOk = false;
      if (appid === null) this.early.reset();
      else this.early.arm(doc, String(appid));
      this.schedule();
    }
    if (appid === null || !doc) {
      if (this.host && !this.withinGrace(now)) this.teardown();
      return;
    }
    const found = this.findAnchors(doc);
    if (found.error) return this.fail(found.error);
    if (found.anchors.length !== 1) {
      if (this.host && this.withinGrace(now)) return; // rebuilt page not laid out yet
      if (!this.anchorOk && now - this.routeSince > ANCHOR_WINDOW_MS) {
        return this.fail(found.anchors.length === 0 ? "no visible game-page anchor within 3 s" : `${found.anchors.length} visible game-page anchors`);
      }
      return;
    }
    const anchor = found.anchors[0]!;
    const pageAppid = appidFromElement(anchor);
    if (pageAppid !== appid) {
      if (now - this.routeSince > ANCHOR_WINDOW_MS) return this.fail(`appid mismatch: the page shows ${pageAppid ?? "no app"}, the route ${appid}`);
      return;
    }
    this.anchorOk = true;
    const want = this.mounts.filter((m) => !this.pausedPlugins.has(m.plugin));
    if (want.length === 0) {
      if (this.host) this.teardown();
      return;
    }
    const place = this.anchorFind!.place as Place;
    let changed = false;
    if (this.host && this.hostAppid === appid && !this.host.isConnected && this.droppedAt > 0) {
      // Same game, rebuilt page: the host goes back with its root still mounted.
      if (placeHost(this.host, anchor, place, HOST_ATTR)) {
        this.droppedAt = 0;
        this.clearGrace();
        this.stats.reattached++;
        this.mountedAt = now;
        this.cap = null;
        this.hitOk = false;
        this.d.log.add(`slot reattached for ${appid}`);
      } else return;
    } else if (!this.host || this.hostAppid !== appid || !this.host.isConnected) {
      this.teardown();
      const host = doc.createElement("div");
      host.setAttribute(HOST_ATTR, "");
      host.style.width = "100%";
      host.style.boxSizing = "border-box";
      host.style.padding = "0 24px";
      host.style.margin = "10px 0 4px";
      if (!placeHost(host, anchor, place, HOST_ATTR)) return this.fail("could not insert the slot next to the anchor");
      this.host = host;
      this.hostAppid = appid;
      this.cap = null;
      this.hitOk = false;
      changed = true;
      this.mountedAt = now;
      this.stats.mounts++;
    } else if (!placeHost(this.host, anchor, place, HOST_ATTR)) {
      return this.fail("the slot left its place next to the anchor");
    }
    if (!this.unwatchHost) this.watch();
    const parent = place === "before" || place === "after" ? this.host!.parentElement : anchor;
    if (!this.cap || !isCaptureLive(this.cap)) {
      const navMatch = this.d.res.get("nav.focusNode")?.value as ((v: unknown) => boolean) | undefined;
      const c = captureNavFromElement(parent, typeof navMatch === "function" ? navMatch : undefined);
      if (c) {
        if (c.node !== this.cap?.node) changed = true;
        this.cap = c;
        this.contexts = contextsAt(parent);
      } else if (!this.cap) {
        if (now - this.routeSince > ANCHOR_WINDOW_MS) return this.fail("no focus node captured for the slot");
        return;
      }
    }
    const pre = navNodeCheck(this.cap, this.host!, false);
    if (pre) return this.fail(pre);
    // sections for this app
    for (const m of want) {
      const k = key(m);
      const s = this.sections.get(k);
      if (s && s.surface.ctx.appid === appid) continue;
      s?.surface.close();
      const surface = this.d.surfaces.create(m, "gamePageSection", { appid }, doc, (why) => this.pausePlugin(m.plugin, why));
      this.sections.set(k, { mount: m, surface, node: null });
      void surface.start();
      changed = true;
    }
    if (!this.reactRoot) {
      this.reactRoot = this.d.R.createRoot(this.host!);
      if (!this.reactRoot) return this.fail("createRoot failed for the slot");
      changed = true;
    }
    if (changed) this.render();
    // Self-tests after mount, in the next frame (layout and Steam's registration have run).
    this.d.clock.frame(() => this.postMountTests());
    // Replay a press that crossed the slot before it existed, once the slot's first node is
    // mounted (its root renders asynchronously).
    const ready = [...this.sections.values()].some((s) => s.node?.isConnected);
    if (ready && this.host!.isConnected && this.cap && this.early.consumeCrossing(this.host!)) {
      this.d.clock.setTimeout(() => this.focusFirst(), 0);
    }
  }

  private unwatchHost = false;
  private navRetry = false;
  private hitRetry = false;
  private watch(): void {
    if (!this.host) return;
    this.unwatch?.();
    this.unwatch = watchHostDetach(this.host, () => this.onDropped());
    this.unwatchHost = true;
  }

  private onDropped(): void {
    this.unwatch = null;
    this.unwatchHost = false;
    this.droppedAt = this.d.clock.now();
    this.stats.rebuilt++;
    this.clearGrace();
    this.graceTimer = this.d.clock.setTimeout(() => this.graceOver(), REBUILD_GRACE_MS + 50);
    this.sync();
    if (this.host && !this.host.isConnected) this.schedule();
    else if (this.host) this.watch();
  }

  private withinGrace(now: number): boolean {
    return !!this.host && !this.host.isConnected && this.droppedAt > 0 && now - this.droppedAt < REBUILD_GRACE_MS && this.routeId === this.hostAppid;
  }

  private clearGrace(): void {
    if (this.graceTimer !== null) this.d.clock.clearTimeout(this.graceTimer);
    this.graceTimer = null;
  }

  /** A dropped host did not get back in within the grace: count a failed reattach. */
  private graceOver(): void {
    this.graceTimer = null;
    if (this.stopped || !this.host || this.host.isConnected || this.droppedAt === 0) return;
    const now = this.d.clock.now();
    this.droppedAt = 0;
    this.failures = this.failures.filter((t) => now - t < REATTACH_WINDOW_MS);
    this.failures.push(now);
    this.d.log.add(`reattach failed (${this.failures.length} in 30 s)`);
    if (this.failures.length > MAX_FAILED_REATTACHES) return this.fail("more than 3 failed reattaches in 30 s");
    this.teardown();
    this.sync();
  }

  private postMountTests(): void {
    if (this.stopped || !this.host || !this.host.isConnected) return;
    const nav = navNodeCheck(this.cap, this.host, true);
    if (nav) {
      // The root renders asynchronously and Steam registers nodes in layout effects: give it
      // until 3 s after the slot was (re)mounted.
      if (this.d.clock.now() - this.mountedAt > ANCHOR_WINDOW_MS) this.fail(nav);
      else if (!this.navRetry) {
        this.navRetry = true;
        this.d.clock.setTimeout(() => {
          this.navRetry = false;
          this.postMountTests();
        }, 100);
      }
      return;
    }
    if (this.hitOk) return;
    const hit = slotHitTest(this.host);
    if (hit === "later") return;
    if (hit) {
      // Steam fades a page in while the one it leaves is still drawn over it, which can cover the
      // slot meanwhile: give it until 3 s after the slot was (re)mounted, as above.
      if (this.d.clock.now() - this.mountedAt > ANCHOR_WINDOW_MS) return this.fail(hit);
      if (!this.hitRetry) {
        this.hitRetry = true;
        this.d.clock.setTimeout(() => {
          this.hitRetry = false;
          this.postMountTests();
        }, 100);
      }
      return;
    }
    this.hitOk = true;
  }

  private render(): void {
    if (!this.reactRoot || !this.host) return;
    const { R, kit } = this.d;
    const byPlugin = new Map<string, Section[]>();
    for (const s of this.sections.values()) {
      if (this.pausedPlugins.has(s.mount.plugin)) continue;
      const l = byPlugin.get(s.mount.plugin) ?? [];
      l.push(s);
      byPlugin.set(s.mount.plugin, l);
    }
    const plugins = [...byPlugin.keys()].sort();
    const order = new Map(this.mounts.map((m, i) => [key(m), i]));
    const kids = plugins.map((p) =>
      R.h(
        kit.Boundary,
        { key: p, onError: (e: unknown) => this.pausePlugin(p, `error boundary: ${String((e as Error)?.message ?? e)}`) },
        R.h(
          "div",
          { "data-bathysphere-l3-plugin": p, className: "bathysphere-l3-subslot" },
          ...byPlugin
            .get(p)!
            .sort((a, b) => (order.get(key(a.mount)) ?? 0) - (order.get(key(b.mount)) ?? 0))
            .map((s) => R.h(kit.SurfaceView, { key: s.mount.id, surface: s.surface, onNode: (el: Element | null) => (s.node = el) })),
        ),
      ),
    );
    this.stats.renders++;
    this.reactRoot.render(R.provide(this.contexts, R.h("div", { className: "bathysphere-l3-gamepage" }, ...kids)));
  }

  /** An error boundary trip or renderer failure pauses only that plugin's sub-slot. */
  private pausePlugin(plugin: string, why: string): void {
    if (this.pausedPlugins.has(plugin)) return;
    this.pausedPlugins.add(plugin);
    this.d.log.add(`sub-slot ${plugin} paused: ${why}`);
    for (const [k, s] of this.sections) {
      if (s.mount.plugin !== plugin) continue;
      s.surface.close();
      this.sections.delete(k);
    }
    this.d.clock.setTimeout(() => {
      if (this.stopped) return;
      if (this.sections.size === 0) this.teardown();
      else this.render();
    }, 0);
  }

  /** Focus the slot's first stop (early-press replay). */
  focusFirst(): boolean {
    const first = [...this.sections.values()].find((s) => s.node?.isConnected);
    if (!first || !focusFirstStop(first.node)) return false;
    this.stats.replays++;
    return true;
  }

  /** Unmount everything (surfaces closed, root unmounted, host removed). */
  private teardown(): void {
    this.clearGrace();
    this.unwatch?.();
    this.unwatch = null;
    this.unwatchHost = false;
    for (const s of this.sections.values()) s.surface.close();
    this.sections.clear();
    const r = this.reactRoot;
    this.reactRoot = null;
    if (r) safely(() => r.unmount());
    this.host?.remove();
    this.host = null;
    this.hostAppid = null;
    this.cap = null;
    this.droppedAt = 0;
  }

  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    if (this.poll !== null) this.d.clock.clearInterval(this.poll);
    for (const t of this.burst.splice(0)) this.d.clock.clearTimeout(t);
    for (const c of this.cleanups.splice(0)) c();
    this.early.stop();
    this.teardown();
  }

  /** For tests: the host element and the captured node. */
  get debug(): { host: HTMLElement | null; node: unknown; sections: number; failures: number } {
    return { host: this.host, node: this.cap?.node ?? null, sections: this.sections.size, failures: this.failures.length };
  }
}

const key = (m: Mount): string => `${m.plugin}\u0000${m.id}`;

/** An element for a self-test's reason: tag, id, first classes, and whether it holds the slot. */
function describe(el: Element | null, host: HTMLElement): string {
  if (!el) return "nothing";
  const cls = Array.from(el.classList).slice(0, 3).map((c) => `.${c}`).join("");
  return `${el.tagName.toLowerCase()}${el.id ? `#${el.id}` : ""}${cls}${el.contains(host) ? " (an ancestor of the slot)" : ""}`;
}

/**
 * The hit test (§7.3): `elementFromPoint` at the centre of the slot's visible part hits the slot,
 * and at the centre of every visible element before it in its parent (the header with Play) does
 * not hit the slot. The visible part is the slot's box clipped by the window and by every ancestor
 * below <body> that clips its overflow, such as the page's scroll container (the overflow of <body>
 * and <html> applies to the window), so a slot taller than its scroll container is tested where it
 * shows, scrolled or not. "later" when no part of it is on screen yet (tested again on the next
 * pass).
 */
export function slotHitTest(host: HTMLElement): string | null | "later" {
  const doc = host.ownerDocument;
  const win = doc.defaultView;
  if (!win) return "later";
  const r = host.getBoundingClientRect();
  // Steam's top bar and footer lie over the page (their heights are the variables Steam sets)
  const bar = (v: string): number => parseFloat(win.getComputedStyle(host).getPropertyValue(v)) || 0;
  let [left, top, right, bottom] = [Math.max(r.left, 0), Math.max(r.top, bar("--basicui-header-height")), Math.min(r.right, win.innerWidth), Math.min(r.bottom, win.innerHeight - bar("--gamepadui-current-footer-height"))];
  for (let a = host.parentElement; a && a !== doc.body; a = a.parentElement) {
    const s = win.getComputedStyle(a);
    const c = a.getBoundingClientRect();
    if (s.overflowX !== "visible") [left, right] = [Math.max(left, c.left), Math.min(right, c.right)];
    if (s.overflowY !== "visible") [top, bottom] = [Math.max(top, c.top), Math.min(bottom, c.bottom)];
  }
  if (right - left < 1 || bottom - top < 1) return "later";
  const hit = doc.elementFromPoint((left + right) / 2, (top + bottom) / 2);
  if (!hit || !host.contains(hit)) return `elementFromPoint at the centre of the slot's visible part hits ${describe(hit, host)}, not the slot`;
  for (let s = host.previousElementSibling; s; s = s.previousElementSibling) {
    const q = s.getBoundingClientRect();
    if (q.width < 1 || q.height < 1) continue;
    const x = (q.left + q.right) / 2;
    const y = (q.top + q.bottom) / 2;
    if (x < 0 || y < 0 || x >= win.innerWidth || y >= win.innerHeight) continue;
    const h = doc.elementFromPoint(x, y);
    if (h && host.contains(h)) return "the slot covers the content above it (Play)";
  }
  return null;
}
