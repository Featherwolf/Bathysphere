// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The Quick Access tab (§7.3, goal 1): one chain-safe wrapper around the Quick Access menu
// renderer (the pack's `qam.browserView` and `qam.embedded`; Decky's TabsHook patches the same
// components). The wrapper calls whatever is installed (Steam's renderer, or another tool's
// wrapper), finds the tabs host in the output (`qam.tabsHost`, the element receiving `tabs`,
// `activeTab`, `onFocusNavDeactivated`), and adds one tab per enabled `quickAccessTabs` mount,
// shaped like Steam's own entries (`key`, `title`, `tab`, `panel`; `qam.tabPanel` reads them).
// The panel renders inside Steam's own tree, so its Focusable joins the menu's focus tree
// natively; text fields open Steam's TextField (bridge.ts). On unmount the original is restored,
// or, when something wrapped on top of us since, our wrapper turns into a pass-through.
//
// A tab is open while the menu is shown with that tab selected: `surface.open` then, and
// `surface.close` when the menu hides or another tab is selected. The wrapper only records what it
// saw during Steam's render; opening and closing happen in a later task, never during the render.
import { componentFunctions, walk, type Fiber } from "../fiber";
import type { Health } from "../health";
import type { Media } from "../media";
import type { SteamReact, El } from "../react";
import type { SlotKit } from "../render/slot";
import { liveType, type Resolution } from "../resolver";
import { mainDocument } from "../steamwin";
import type { Mount, SurfaceInstance, Surfaces } from "../surfaces";
import { rootFiberOfDoc } from "./gamepage";
import { get, isBag, isObject, safely, type Clock, type Log } from "../util";

const TAB_PREFIX = "bathysphere-l3:";
const WRAPPED = Symbol.for("bathysphere.l3.qamWrapper");

export interface QamDeps {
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

type AnyFn = (...a: unknown[]) => unknown;
interface Wrap {
  /** The object whose `type` (memo) or the fiber whose `type` we replaced. */
  target: Record<string, unknown>;
  prev: AnyFn;
  fn: AnyFn & { [WRAPPED]?: { live: boolean } };
}

interface Tab {
  mount: Mount;
  key: string;
  surface: SurfaceInstance | null;
  panel: El;
  icon: string | null;
}

/** Search a React element tree (render output) for an element matching `pred`, bounded. */
export function findElement(tree: unknown, pred: (el: Record<string, unknown>) => boolean, budget = 4000): Record<string, unknown> | null {
  const stack: unknown[] = [tree];
  let n = 0;
  while (stack.length && n++ < budget) {
    const x = stack.pop();
    if (Array.isArray(x)) {
      for (let i = x.length - 1; i >= 0; i--) stack.push(x[i]);
      continue;
    }
    if (!isObject(x)) continue;
    const props = get(x, "props");
    if (!isObject(props)) continue;
    if (pred(x)) return x;
    stack.push(get(props, "children"));
  }
  return null;
}

/** Menu renders without the tabs host before the Quick Access point pauses itself. */
export const QAM_HOST_MISSES = 3;

export class QamPoint {
  private wraps: Wrap[] = [];
  private tabs = new Map<string, Tab>();
  private mounts: Mount[] = [];
  private stopped = false;
  private failedReason: string | null = null;
  private pending: { visible: boolean; active: unknown } | null = null;
  private flushTimer: unknown = null;
  private scanTimer: unknown = null;
  private sawTabsHost = false;
  /** Consecutive menu renders, with our tabs to add, in which the tabs host was not found. */
  private missedHost = 0;
  readonly stats = { renders: 0, decorated: 0, opens: 0, closes: 0 };

  constructor(private readonly d: QamDeps) {}

  start(): void {
    const pt = this.d.res.point("quickAccessTab");
    if (!pt.ok) return this.fail(pt.reason ?? "lookups failed");
    this.install();
    if (this.wraps.length) this.d.health.set("quickAccessTab", true);
    else {
      // The menu renderer may be found only in the live page (Vite: not exported); keep looking
      // for 10 s before giving up.
      let tries = 0;
      this.scanTimer = this.d.clock.setInterval(() => {
        tries++;
        this.install();
        if (this.wraps.length) {
          this.d.clock.clearInterval(this.scanTimer);
          this.scanTimer = null;
          this.d.health.set("quickAccessTab", true);
        } else if (tries >= 40) {
          this.d.clock.clearInterval(this.scanTimer);
          this.scanTimer = null;
          this.fail("the Quick Access menu renderer was not found");
        }
      }, 250);
    }
  }

  get failed(): string | null {
    return this.failedReason;
  }

  private fail(reason: string): void {
    if (this.failedReason) return;
    this.failedReason = reason;
    this.d.log.add(`quickAccessTab paused: ${reason}`);
    this.d.health.set("quickAccessTab", false, reason);
    this.stop();
  }

  /** The menu renderers to wrap: module values, else (Vite, live fallback) the live fiber types. */
  private targets(): unknown[] {
    const out: unknown[] = [];
    for (const id of ["qam.browserView", "qam.embedded"]) {
      const r = this.d.res.get(id);
      if (!r) continue;
      if (r.status === "resolved") out.push(r.value);
      else if (r.status === "live" && typeof r.value === "function") {
        const doc = mainDocument(this.d.root);
        const lt = doc ? liveType(rootFiberOfDoc(doc), r.value as (t: unknown) => boolean) : { error: "missing" as const, count: 0 };
        if ("value" in lt) out.push(lt.value);
      }
    }
    return out;
  }

  private install(): void {
    for (const t of this.targets()) {
      if (this.wraps.some((w) => w.target === t)) continue;
      // memo/observer wrappers: replace the inner `type` (what Decky's TabsHook patches)
      if (isBag(t) && typeof get(t, "type") === "function") this.wrap(t as Record<string, unknown>, "type");
    }
    this.refreshLiveFibers();
  }

  private wrap(target: Record<string, unknown>, prop: "type"): void {
    const prev = get(target, prop) as AnyFn;
    if ((prev as { [WRAPPED]?: unknown })[WRAPPED]) return; // another instance's wrapper (it is being torn down)
    const point = this;
    const state = { live: true };
    const fn = function (this: unknown, ...args: unknown[]): unknown {
      const out = Reflect.apply(prev, this, args);
      if (!state.live || point.stopped) return out;
      try {
        return point.decorate(out, args[0]);
      } catch (e) {
        point.d.clock.setTimeout(() => point.fail(`the wrapper failed: ${String((e as Error)?.message ?? e)}`), 0);
        return out;
      }
    } as AnyFn & { [WRAPPED]?: { live: boolean } };
    fn[WRAPPED] = state;
    // keep what React and other tools read from the function
    for (const k of ["displayName", "contextTypes", "defaultProps", "propTypes"]) {
      const v = get(prev, k);
      if (v !== undefined) safely(() => Object.defineProperty(fn, k, { value: v, configurable: true }));
    }
    try {
      target[prop] = fn;
    } catch {
      return;
    }
    if (target[prop] !== fn) return;
    this.wraps.push({ target, prev, fn });
  }

  /** Already-rendered menus keep their old fiber type until React re-creates them: update those fibers. */
  private refreshLiveFibers(): void {
    const doc = mainDocument(this.d.root);
    if (!doc || !this.wraps.length) return;
    walk(rootFiberOfDoc(doc), (f: Fiber) => {
      const et = get(f, "elementType");
      const w = this.wraps.find((x) => x.target === et);
      if (w && get(f, "type") === w.prev) {
        safely(() => {
          (f as Record<string, unknown>)["type"] = w.fn;
          const alt = get(f, "alternate");
          if (isBag(alt) && get(alt, "type") === w.prev) (alt as Record<string, unknown>)["type"] = w.fn;
        });
      }
    });
  }

  setMounts(all: Mount[]): void {
    this.mounts = all.filter((m) => m.point === "quickAccessTab");
    const keys = new Set(this.mounts.map((m) => tabKey(m)));
    for (const [k, t] of this.tabs) {
      if (!keys.has(k)) {
        t.surface?.close();
        if (t.icon) this.d.media.release(t.mount.plugin);
        this.tabs.delete(k);
      }
    }
    for (const m of this.mounts) {
      const k = tabKey(m);
      if (this.tabs.has(k)) continue;
      const tab: Tab = { mount: m, key: k, surface: null, panel: null, icon: null };
      tab.panel = this.d.R.h(this.panelComponent, { tabKey: k, key: k });
      this.tabs.set(k, tab);
    }
  }

  private readonly subs = new Map<string, Set<() => void>>();

  private notify(key: string): void {
    for (const f of this.subs.get(key) ?? []) safely(f);
  }

  /**
   * The tab panel: a Steam Focusable with the tab's renderer. Surfaces are created and closed
   * outside Steam's render (flush); the panel only reads them and re-renders when told.
   */
  private readonly panelComponent = (props: { tabKey: string }): El => {
    const R = this.d.R;
    const useState = R.hook<(i: unknown) => [unknown, (f: (n: number) => number) => void]>("useState");
    const useEffect = R.hook<(f: () => unknown, d: unknown[]) => void>("useEffect");
    const [, force] = useState(0);
    useEffect(() => {
      const set = this.subs.get(props.tabKey) ?? new Set<() => void>();
      const f = (): void => force((n) => n + 1);
      set.add(f);
      this.subs.set(props.tabKey, set);
      // a surface made before this panel subscribed: draw it now
      if (this.tabs.get(props.tabKey)?.surface) f();
      // the panel is on screen: make sure the tab's surface is open (after this commit)
      this.d.clock.setTimeout(() => this.flush(), 0);
      return () => set.delete(f);
    }, [props.tabKey]);
    const s = this.tabs.get(props.tabKey)?.surface ?? null;
    if (!s) return null;
    return R.h(
      this.d.kit.Boundary,
      { onError: (e: unknown) => this.d.clock.setTimeout(() => s.pause(`error boundary: ${String((e as Error)?.message ?? e)}`), 0) },
      R.h(this.d.kit.SlotFocus, { bridge: s.bridge, className: "bathysphere-l3-qam" }),
    );
  };

  /** Inside Steam's render: add our tabs to the tabs host's list (no side effects beyond that). */
  decorate(out: unknown, props: unknown): unknown {
    this.stats.renders++;
    if (!this.tabs.size) return out;
    const host = this.d.res.get("qam.tabsHost");
    const matches = host && host.status === "live" && typeof host.value === "function" ? (host.value as (t: unknown) => boolean) : null;
    const el = findElement(out, (x) => {
      const p = get(x, "props");
      if (!Array.isArray(get(p, "tabs"))) return false;
      return matches ? matches(get(x, "type")) || componentFunctions(get(x, "type")).some((f) => matches(f)) : true;
    });
    if (!el) {
      // Self-test (§7.3): the menu rendered and our tabs had nowhere to go. A few renders in a
      // row without the tabs host means this build's menu is not what the pack describes: pause
      // the point (outside Steam's render) so its tabs fall back to L1, rather than stay "healthy"
      // while drawing nothing.
      if (++this.missedHost >= QAM_HOST_MISSES && !this.stopped) {
        this.d.clock.setTimeout(() => this.fail("the Quick Access tabs host (qam.tabsHost) was not found in the menu's render"), 0);
      }
      return out;
    }
    this.missedHost = 0;
    this.sawTabsHost = true;
    const p = get(el, "props") as Record<string, unknown>;
    const list = p["tabs"] as unknown[];
    for (const t of this.tabs.values()) {
      if (list.some((x) => get(x, "key") === t.key)) continue;
      list.push({ key: t.key, title: t.mount.title, tab: this.iconFor(t), panel: t.panel, bathysphere: true });
    }
    this.stats.decorated++;
    const visible = get(props, "visible");
    this.pending = { visible: visible === undefined ? true : visible === true, active: p["activeTab"] };
    if (this.flushTimer === null) this.flushTimer = this.d.clock.setTimeout(() => this.flush(), 0);
    return out;
  }

  private iconFor(t: Tab): El {
    const ref = t.mount.icon;
    if (!ref) return null;
    if (!t.icon) {
      this.d.media.retain(t.mount.plugin);
      t.icon = ref;
    }
    const url = this.d.media.resolve(t.mount.plugin, ref);
    return url ? this.d.R.h("img", { src: url, alt: "", className: "bathysphere-l3-tab-icon", width: 24, height: 24 }) : null;
  }

  /** After the render: open the selected tab's surface, close the others. */
  private flush(): void {
    this.flushTimer = null;
    const st = this.pending ?? this.lastSeen;
    this.pending = null;
    if (!st || this.stopped) return;
    this.lastSeen = st;
    const doc = mainDocument(this.d.root);
    for (const t of this.tabs.values()) {
      const shown = st.visible && st.active === t.key;
      const s = t.surface;
      if (shown) {
        if (!s || (!s.open && !s.paused)) {
          if (!doc) continue;
          s?.close();
          const fresh = this.d.surfaces.create(t.mount, "quickAccessTab", {}, doc, (why) => this.d.log.add(`tab ${t.key} paused: ${why}`));
          t.surface = fresh;
          this.stats.opens++;
          void fresh.start();
          this.notify(t.key);
        }
        t.surface?.bridge.setVisible(true);
      } else if (s) {
        if (s.open) this.stats.closes++;
        s.close();
        t.surface = null;
        this.notify(t.key);
      }
    }
  }
  private lastSeen: { visible: boolean; active: unknown } | null = null;

  /** Did the wrapper ever find the tabs host (self-test after the menu's first render)? */
  get tabsHostSeen(): boolean {
    return this.sawTabsHost;
  }

  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    if (this.scanTimer !== null) this.d.clock.clearInterval(this.scanTimer);
    if (this.flushTimer !== null) this.d.clock.clearTimeout(this.flushTimer);
    // restore: put the original back where our wrapper is still the installed one; otherwise
    // (something wrapped on top of us) our wrapper becomes a pass-through.
    for (const w of this.wraps.splice(0)) {
      const state = w.fn[WRAPPED];
      if (state) state.live = false;
      safely(() => {
        if (w.target["type"] === w.fn) w.target["type"] = w.prev;
      });
    }
    const doc = mainDocument(this.d.root);
    if (doc) {
      walk(rootFiberOfDoc(doc), (f: Fiber) => {
        const t = get(f, "type") as { [WRAPPED]?: unknown } | undefined;
        if (typeof t === "function" && t[WRAPPED]) {
          const et = get(f, "elementType");
          const inner = get(et, "type");
          if (typeof inner === "function") safely(() => ((f as Record<string, unknown>)["type"] = inner));
        }
      });
    }
    for (const t of this.tabs.values()) {
      t.surface?.close();
      if (t.icon) this.d.media.release(t.mount.plugin);
    }
    this.tabs.clear();
  }

  /** For tests. */
  get debug(): { wraps: number; tabs: string[]; open: string[] } {
    return { wraps: this.wraps.length, tabs: [...this.tabs.keys()], open: [...this.tabs.values()].filter((t) => t.surface?.open).map((t) => t.key) };
  }
}

const tabKey = (m: Mount): string => `${TAB_PREFIX}${m.plugin}:${m.id}`;
