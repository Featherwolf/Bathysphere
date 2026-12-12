// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The route point (§7.3): a plugin's route as a full page in Steam's main window, at
// `/bathysphere/<plugin id>/<route id>`.
//
// - `route.open {plugin, id}` (hostd sends it for `ui.navigate`, §5.6) pushes that path on
//   react-router's history, found in the contexts above Steam's top-level route switch
//   (`route.switch`): Steam navigates as it does to its own pages, and its switch draws nothing
//   for a path it does not know.
// - While the location is a page's path, the page is drawn from timers and the history listener,
//   never from inside Steam's render: a host-owned element in the switch's container, in its own
//   React root (Steam's React, `core.reactDomClient`) with every context above the container
//   re-provided, so its Focusables join Steam's focus tree there. No router or render patching,
//   no portal.
// - A bar drawn by the host, outside the plugin's renderer, carries the plugin's icon, its name and
//   "Bathysphere plugin"; the plugin's `route` surface fills the rest, clipped below the bar.
// - B leaves the page the way it leaves Steam's own pages: the renderer leaves a B it does not use
//   to Steam, whose root handler goes back. `route.close {plugin, id}` (the plugin's
//   `Navigation.NavigateBack`) goes back the same way while Steam shows that page.
// - Steam's side menus close when a page opens, and on `sideMenus.close` (the plugin's
//   `Navigation.CloseSideMenus`), through `SteamUIStore.CloseSideMenus`, once the live
//   `SteamUIStore` has the shape of `route.sideMenus`.
// - Self-tests: `SteamUIStore` matches `route.sideMenus` at start; one switch with a container
//   element and a router history above it when a page opens; within 3 s of a page's path, the
//   nav-node capture (the node is an ancestor of the page and, after mount, has a child inside it)
//   and elementFromPoint at the centre of the bar hitting the bar. A failure reports
//   `l3.health {point: "route", ok: false}`, goes back from an open page and stops the point:
//   hostd opens routes in Home from then on.
import { hostNode, providersAbove, walk, type Fiber } from "../fiber";
import { focusFirstStop } from "../focusutil";
import type { Health } from "../health";
import type { Media } from "../media";
import { captureNavFromElement, contextsAt, isCaptureLive, navNodeCheck, type NavCapture } from "../navbridge";
import type { Root, SteamReact } from "../react";
import type { SlotKit } from "../render/slot";
import type { Resolution } from "../resolver";
import { mainDocument, mainWindows } from "../steamwin";
import type { Mount, SurfaceInstance, Surfaces } from "../surfaces";
import { get, safely, type Clock, type Log } from "../util";
import { rootFiberOfDoc } from "./gamepage";

export const ROUTE_ATTR = "data-bathysphere-l3-route";
export const OPEN_WINDOW_MS = 3000;
const POLL_MS = 250;
const RETRY_MS = [0, 16, 50, 120, 250, 500, 1000, 2000, 3100];

/** Where a route's page lives in Steam's router. */
export const pagePath = (m: { plugin: string; id: string }): string => `/bathysphere/${m.plugin}/${m.id}`;

type AnyFn = (...a: unknown[]) => unknown;

/** react-router's history: a context value that is one, or has one (`{history, location, match}`). */
export function historyOf(v: unknown): object | null {
  for (const h of [get(v, "history"), v]) {
    if (["push", "goBack", "listen"].every((k) => typeof get(h, k) === "function") && typeof get(get(h, "location"), "pathname") === "string") return h as object;
  }
  return null;
}

export interface RouteDeps {
  root: unknown;
  clock: Clock;
  res: Resolution;
  R: SteamReact;
  kit: SlotKit;
  surfaces: Surfaces;
  media: Media;
  health: Health;
  log: Log;
}

export class RoutePoint {
  private mounts: Mount[] = [];
  private history: object | null = null;
  private unlisten: (() => void) | null = null;
  private sw: { fiber: Fiber; container: HTMLElement } | null = null;
  private host: HTMLElement | null = null;
  private reactRoot: Root | null = null;
  private page: { mount: Mount; surface: SurfaceInstance } | null = null;
  private node: HTMLElement | null = null;
  private cap: NavCapture | null = null;
  private contexts: { context: unknown; value: unknown }[] = [];
  private since = 0;
  private checked = false;
  private focused = false;
  private stopped = false;
  private failedReason: string | null = null;
  private poll: unknown = null;
  private burst: unknown[] = [];
  readonly stats = { opens: 0, renders: 0 };

  constructor(private readonly d: RouteDeps) {}

  start(): void {
    const pt = this.d.res.point("route");
    if (!pt.ok) return this.fail(pt.reason ?? "lookups failed");
    if (!this.d.res.value("core.reactDomClient")) return this.fail("the pack has no core.reactDomClient (react-dom/client createRoot) for the page's own root");
    const menus = this.d.res.get("route.sideMenus")?.value;
    if (typeof menus !== "function" || !menus(get(this.d.root, "SteamUIStore"))) return this.fail("SteamUIStore does not have the shape of route.sideMenus");
    this.d.health.set("route", true);
    this.poll = this.d.clock.setInterval(() => this.sync(), POLL_MS);
    this.sync();
  }

  setMounts(all: Mount[]): void {
    this.mounts = all.filter((m) => m.point === "route");
    this.schedule();
  }

  /** `route.open {plugin, id}`: go to the page's path. */
  open(p: unknown): void {
    if (this.stopped) return;
    const m = this.mounts.find((x) => x.plugin === get(p, "plugin") && x.id === get(p, "id"));
    if (!m) return void this.d.log.add(`route.open ${String(get(p, "plugin"))}/${String(get(p, "id"))}: not mounted`);
    const h = this.findHistory();
    if (typeof h === "string") return this.fail(h);
    this.stats.opens++;
    this.closeSideMenus();
    if (this.path() !== pagePath(m)) Reflect.apply(get(h, "push") as AnyFn, h, [pagePath(m)]);
    this.schedule();
  }

  /** `route.close {plugin, id}`: go back from that page while Steam shows it, as B does. */
  close(p: unknown): void {
    const m = this.page?.mount;
    if (!this.stopped && m && m.plugin === get(p, "plugin") && m.id === get(p, "id") && this.path() === pagePath(m)) {
      safely(() => Reflect.apply(get(this.history, "goBack") as AnyFn, this.history, []));
    }
  }

  /** Close Steam's side menus (the main menu, Quick Access), unless the point is paused. */
  closeSideMenus(): void {
    const store = get(this.d.root, "SteamUIStore");
    if (!this.stopped) safely(() => Reflect.apply(get(store, "CloseSideMenus") as AnyFn, store, []));
  }

  /** The plugin's media arrived: draw its icon. */
  refresh(plugin: string): void {
    if (this.page?.mount.plugin === plugin) this.render();
  }

  get failed(): string | null {
    return this.failedReason;
  }

  private path(): string | null {
    const p = get(get(this.history, "location"), "pathname");
    return typeof p === "string" ? p : null;
  }

  /** Steam's top-level route switch in the main window and its container element. */
  private findSwitch(): { fiber: Fiber; container: HTMLElement } | string {
    if (this.sw?.container.isConnected) return this.sw;
    this.sw = null;
    const doc = mainDocument(this.d.root);
    const matches = this.d.res.get("route.switch")?.value;
    if (!doc || typeof matches !== "function") return "route.switch is not available";
    const found: Fiber[] = [];
    walk(rootFiberOfDoc(doc), (f) => {
      if (!matches(get(f, "elementType")) && !matches(get(f, "type"))) return true;
      found.push(f);
      return false;
    });
    if (found.length !== 1) return found.length ? `${found.length} top-level route switches` : "no top-level route switch in the main window";
    let container: HTMLElement | null = null;
    walk(found[0]!, (f) => !(container ??= hostNode(f) as HTMLElement | null), 400);
    if (!container) return "the top-level route switch has no container element";
    return (this.sw = { fiber: found[0]!, container });
  }

  private findHistory(): object | string {
    if (this.history) return this.history;
    const sw = this.findSwitch();
    if (typeof sw === "string") return sw;
    const h = providersAbove(sw.fiber).map((c) => historyOf(c.value)).find((x) => x) ?? null;
    if (!h) return "no router history above the top-level route switch";
    this.history = h;
    try {
      const un = Reflect.apply(get(h, "listen") as AnyFn, h, [() => this.schedule()]);
      if (typeof un === "function") this.unlisten = un as () => void;
    } catch {
      // the poll still follows the location
    }
    return h;
  }

  /** A burst of tries off the current stack (a navigation settles over a few frames). */
  private schedule(): void {
    if (this.stopped) return;
    for (const t of this.burst.splice(0)) this.d.clock.clearTimeout(t);
    for (const ms of RETRY_MS) this.burst.push(this.d.clock.setTimeout(() => this.sync(), ms));
  }

  sync(): void {
    if (this.stopped) return;
    try {
      this.syncInner();
    } catch (e) {
      this.fail(`internal error: ${String((e as Error)?.message ?? e)}`);
    }
  }

  private syncInner(): void {
    // Until a page was opened, only a page path in the location (a new injection over an open
    // page) needs the switch: the main window's, or SharedJSContext's, where Steam's router lives
    // (its main window itself is at about:blank).
    if (!this.history) {
      const at = (w: unknown): unknown => get(get(w, "location"), "pathname");
      if (![mainWindows(this.d.root)[0], this.d.root].some((w) => String(at(w)).includes("/bathysphere/"))) return;
      const h = this.findHistory();
      if (typeof h === "string") return this.fail(h);
    }
    const m = this.mounts.find((x) => pagePath(x) === this.path());
    if (!m) {
      // the location left the page, or the page's mount went away while it was open: then go back
      const gone = !!this.page && pagePath(this.page.mount) === this.path();
      this.since = 0;
      this.teardown();
      if (gone) safely(() => Reflect.apply(get(this.history, "goBack") as AnyFn, this.history, []));
      return;
    }
    const now = this.d.clock.now();
    if (!this.page || pagePath(this.page.mount) !== pagePath(m)) {
      this.teardown();
      this.since = now;
    }
    const sw = this.findSwitch();
    if (typeof sw === "string") return this.fail(sw);
    const doc = sw.container.ownerDocument;
    if (!this.host) {
      const host = doc.createElement("div");
      host.setAttribute(ROUTE_ATTR, "");
      // Below Steam's top bar and above its footer, as Steam's web views are: Steam sets both
      // heights on its root as these variables.
      const inset = "var(--basicui-header-height, 0px) 0 var(--gamepadui-current-footer-height, 0px)";
      Object.assign(host.style, { position: "absolute", inset, display: "flex", flexDirection: "column", overflow: "hidden" });
      this.host = host;
      const surface = this.d.surfaces.create(m, "route", {}, doc, (why) => this.d.log.add(`route page ${m.plugin}/${m.id} paused: ${why}`));
      this.page = { mount: m, surface };
      void surface.start();
    }
    if (this.host.parentElement !== sw.container) {
      // a new page, or Steam rebuilt the switch: the host (and its root) go into its container
      sw.container.appendChild(this.host);
      this.cap = null;
      this.checked = false;
      this.since = now;
    }
    if (!this.cap || !isCaptureLive(this.cap)) {
      const navMatch = this.d.res.get("nav.focusNode")?.value;
      this.cap = captureNavFromElement(sw.container, typeof navMatch === "function" ? (navMatch as (v: unknown) => boolean) : undefined);
      this.contexts = contextsAt(sw.container);
      if (this.cap && this.reactRoot) this.render();
    }
    if (!this.cap) return this.late(now, "no focus node captured for the page");
    if (!this.reactRoot) {
      this.reactRoot = this.d.R.createRoot(this.host);
      if (!this.reactRoot) return this.fail("createRoot failed for the page");
      this.render();
    }
    this.d.clock.frame(() => this.check());
  }

  /** A self-test that has not passed yet fails once the page has had 3 s. */
  private late(now: number, reason: string): void {
    if (now - this.since > OPEN_WINDOW_MS) this.fail(reason);
  }

  /** After mount: focus moves into the page once, then the nav node and bar self-tests. */
  private check(): void {
    if (this.stopped || !this.host?.isConnected || this.checked) return;
    if (this.node?.isConnected && !this.focused) {
      this.focused = true;
      focusFirstStop(this.node);
    }
    const nav = navNodeCheck(this.cap, this.host, true);
    if (nav) return this.late(this.d.clock.now(), nav);
    const bar = this.host.querySelector(".bathysphere-l3-route-bar");
    const r = bar?.getBoundingClientRect();
    const hit = r && r.width >= 1 && r.height >= 1 ? this.host.ownerDocument.elementFromPoint((r.left + r.right) / 2, (r.top + r.bottom) / 2) : null;
    if (!bar || !hit || !bar.contains(hit)) return this.late(this.d.clock.now(), "elementFromPoint at the centre of the page's bar does not hit the bar");
    this.checked = true;
  }

  private render(): void {
    const pg = this.page;
    if (!this.reactRoot || !pg) return;
    const { R, kit } = this.d;
    const m = pg.mount;
    const icon = m.icon ? this.d.media.resolve(m.plugin, m.icon) : null;
    const bar = R.h(
      "div",
      { className: "bathysphere-l3-route-bar", style: { display: "flex", alignItems: "center", gap: "12px", padding: "12px 24px", flex: "none", background: "rgba(0, 0, 0, 0.4)" } },
      icon ? R.h("img", { src: icon, alt: "", width: 32, height: 32 }) : null,
      R.h("span", { style: { fontSize: "20px", fontWeight: 700 } }, m.pluginName),
      R.h("span", { style: { opacity: 0.7 } }, "Bathysphere plugin"),
    );
    const body = R.h(
      "div",
      { className: "bathysphere-l3-route-body", style: { flex: "1 1 auto", minHeight: 0, overflow: "auto", contain: "paint", padding: "16px 24px" } },
      R.h(
        kit.Boundary,
        { onError: (e: unknown) => this.d.clock.setTimeout(() => pg.surface.pause(`error boundary: ${String((e as Error)?.message ?? e)}`), 0) },
        R.h(kit.SurfaceView, { surface: pg.surface, className: "bathysphere-l3-slot", onNode: (el: Element | null) => (this.node = el as HTMLElement | null) }),
      ),
    );
    this.stats.renders++;
    this.reactRoot.render(R.provide(this.contexts, R.h("div", { style: { display: "flex", flexDirection: "column", height: "100%" } }, bar, body)));
  }

  /** The page is gone: its surface closed, its root unmounted, its host removed. */
  private teardown(): void {
    this.page?.surface.close();
    this.page = null;
    const r = this.reactRoot;
    this.reactRoot = null;
    if (r) safely(() => r.unmount());
    this.host?.remove();
    this.host = null;
    this.node = null;
    this.cap = null;
    this.checked = false;
    this.focused = false;
  }

  private fail(reason: string): void {
    if (this.failedReason) return;
    this.failedReason = reason;
    this.d.log.add(`route paused: ${reason}`);
    this.d.health.set("route", false, reason);
    const h = this.history;
    if (h && this.mounts.some((x) => pagePath(x) === this.path())) safely(() => Reflect.apply(get(h, "goBack") as AnyFn, h, []));
    this.stop();
  }

  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    if (this.poll !== null) this.d.clock.clearInterval(this.poll);
    for (const t of this.burst.splice(0)) this.d.clock.clearTimeout(t);
    if (this.unlisten) safely(this.unlisten);
    this.teardown();
  }

  /** For tests. */
  get debug(): { host: HTMLElement | null; node: unknown; path: string | null } {
    return { host: this.host, node: this.cap?.node ?? null, path: this.path() };
  }
}

