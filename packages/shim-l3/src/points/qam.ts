// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The Quick Access tab (§7.3, goal 1): one chain-safe wrapper around the Quick Access menu
// renderer (the pack's `qam.browserView` and `qam.embedded`; Decky's TabsHook patches the same
// components). The wrapper calls whatever is installed (Steam's renderer, or another tool's
// wrapper). In its output, under a portal into the menu's own view, is the menu body
// (`qam.tabsHost`), which builds the tab list itself and hands it to its parts as `tabs`: the
// body's element gets a stand-in that adds one Bathysphere tab to that list while any
// `quickAccessTabs` mount is enabled (and takes it out again when none is, or once stopped),
// shaped like Steam's own entries (`key`, `title`, `tab`, `panel`; `qam.tabPanel` reads them). Its title and icon are the host's. Its panel lists the plugins with a Quick Access
// panel; choosing one shows that panel in its place (in the renderer's own root, as before), and B
// that the plugin's tree leaves unused goes back to the list. The panel renders inside Steam's own
// tree, so its Focusables join the menu's focus tree natively; text fields open Steam's TextField
// (bridge.ts). On unmount the original is restored, or, when something wrapped on top of us since,
// our wrapper turns into a pass-through; a body still drawn by the stand-in drops our tab.
//
// Another loader may have replaced the renderer's type before us (its wrapper hides the markers):
// the renderer is then found from the menu's tab panels (`drawn`), and its body's element may carry
// that loader's stand-in. Our wrapper acts only while it is the renderer's type (outermost), and
// every 2 s the point wraps again on top of whatever replaced it (`watch`).
//
// A plugin's panel is open while the menu is shown with the Bathysphere tab selected and that
// plugin chosen: `surface.open` then, and `surface.close` when the menu hides, another tab is
// selected or B goes back to the list. The wrapper only records what it saw during Steam's render;
// opening and closing happen in a later task, never during the render.
import { ancestors, TAG, walk, type Fiber } from "../fiber";
import { focusFirstStop } from "../focusutil";
import type { Health } from "../health";
import type { Media } from "../media";
import type { SteamReact, El } from "../react";
import { installOverrides } from "../render/bridge";
import type { SlotKit } from "../render/slot";
import { liveType, type Resolution } from "../resolver";
import { mainDocument } from "../steamwin";
import type { Mount, SurfaceInstance, Surfaces } from "../surfaces";
import { rootFiberOfDoc } from "./gamepage";
import { get, hasOwn, isBag, isObject, safely, type Clock, type Log } from "../util";

/** The Bathysphere tab's key and title (the host's, never a plugin's). */
export const TAB_KEY = "bathysphere-l3";
export const TAB_TITLE = "Bathysphere";
const WRAPPED = Symbol.for("bathysphere.l3.qamWrapper");
/**
 * On a menu body's stand-in (of any injection): the body it draws. Versioned with the stand-in's hooks (one `useState`,
 * then the body): a stand-in of another shape is never swapped for ours, which would break React's hook order.
 */
const BODY = Symbol.for("bathysphere.l3.qamBody.1");
/** Mark `fn` as a stand-in drawing `body`; not enumerable, so a patcher copying a function's properties leaves it. */
export function markBody(fn: AnyFn, body: unknown): void {
  Object.defineProperty(fn, BODY, { value: body });
}
/** The body a stand-in of ours draws (Steam's, or another loader's): ours are never stacked. */
export const bodyBase = (t: unknown): unknown => {
  while (typeof t === "function" && (t as { [BODY]?: unknown })[BODY]) t = (t as { [BODY]?: unknown })[BODY];
  return t;
};
const REACT_PORTAL = Symbol.for("react.portal");
/** The menu renderers' lookups, found by their own markers. */
const RENDERERS = ["qam.browserView", "qam.embedded"];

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

/** One plugin's Quick Access panel in the Bathysphere tab's list. */
interface Tab {
  mount: Mount;
  key: string;
  surface: SurfaceInstance | null;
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
    // a portal (createPortal: Steam draws the menu into its own view) keeps its children itself
    if (get(x, "$$typeof") === REACT_PORTAL) stack.push(get(x, "children"));
    const props = get(x, "props");
    if (!isObject(props)) continue;
    if (pred(x)) return x;
    stack.push(get(props, "children"));
  }
  return null;
}

/** Keep on a stand-in what React and other tools read from the function it stands in for. */
function keepStatics(from: unknown, to: AnyFn): void {
  for (const k of ["displayName", "contextTypes", "defaultProps", "propTypes"]) {
    const v = get(from, k);
    if (v !== undefined) safely(() => Object.defineProperty(to, k, { value: v, configurable: true }));
  }
}

/** The live scan's tick `n` (one per 250 ms): look at each for 10 s, then at every 8th (2 s), and
 * at the last, 3 minutes in. */
export function scanTick(n: number): "look" | "wait" | "last" {
  if (n >= 720) return "last";
  return n <= 40 || n % 8 === 0 ? "look" : "wait";
}

/** Menu renders without the tabs host before the Quick Access point pauses itself. */
export const QAM_HOST_MISSES = 3;
/** Wraps again in a minute past which the point pauses (a loader that wraps again whenever displaced). */
export const QAM_REWRAPS = 10;

export class QamPoint {
  private wraps: Wrap[] = [];
  private tabs = new Map<string, Tab>();
  private mounts: Mount[] = [];
  /** The list entry whose panel is shown in the tab, or null for the list. */
  private chosen: string | null = null;
  /** The entry to focus when the list is drawn again (B went back from it). */
  private refocus: string | null = null;
  /** Focus moves into the chosen panel once it is drawn (A chose it). */
  private focusPanel = false;
  private listEl: HTMLElement | null = null;
  /** The document the menu is drawn in (Steam: its own view, not the main window's). */
  private panelDoc: Document | null = null;
  /** The element Steam's focus last had in a plugin's panel, and how to stop following it in each document. */
  private lastStop: HTMLElement | null = null;
  private readonly followed = new Map<Document, () => void>();
  private stopped = false;
  private failedReason: string | null = null;
  private pending: { visible: boolean; active: unknown } | null = null;
  private flushTimer: unknown = null;
  private scanTimer: unknown = null;
  private sawTabsHost = false;
  /** Consecutive menu renders, with our tab to add, in which the tabs host was not found. */
  private missedHost = 0;
  /** Our tab is in the list the menu drew last (reported as health after that render). */
  private shown = false;
  /** How our newest wrapper's renderer was found, when not by its marker (health's detail). */
  private how: string | undefined;
  readonly stats = { renders: 0, decorated: 0, opens: 0, closes: 0 };

  constructor(private readonly d: QamDeps) {}

  start(): void {
    // A renderer whose markers another loader's wrapper hides is found from the tab panels instead.
    const pt = this.d.res.point("quickAccessTab", RENDERERS);
    if (!pt.ok) return this.fail(pt.reason ?? "lookups failed");
    // The menu renderer may be found only in the live page (Vite: not exported), once Steam's main
    // window is up, which can take a while after Steam starts: look for it for 3 minutes. Health is
    // ok once the menu has drawn our tab (putTab, flush).
    this.install();
    if (this.wraps.length) return this.watch();
    let tries = 0;
    this.scanTimer = this.d.clock.setInterval(() => {
      const step = scanTick(++tries);
      if (step === "wait") return;
      this.install();
      if (!this.wraps.length && step !== "last") return;
      this.d.clock.clearInterval(this.scanTimer);
      if (this.wraps.length) this.watch();
      else this.fail("the Quick Access menu renderer was not found");
    }, 250);
  }

  /**
   * For the rest of the injection, every 2 s, read each wrapped renderer's `type`: another loader may
   * replace it after us (Decky reloads its frontend at runtime). Wrap again on top, more than
   * QAM_REWRAPS times a minute pauses the point; the fibers are walked only then.
   */
  private watch(): void {
    const times: number[] = [];
    this.scanTimer = this.d.clock.setInterval(() => {
      const moved = [...new Set(this.wraps.map((w) => w.target))].filter((t) => get(t, "type") !== this.newest(t)?.fn);
      if (!moved.length) return;
      const now = this.d.clock.now();
      while (times.length && now - times[0]! >= 60_000) times.shift();
      times.push(...moved.map(() => now));
      if (times.length > QAM_REWRAPS) return this.fail(`another loader replaced the Quick Access menu renderer more than ${QAM_REWRAPS} times in a minute`);
      for (const t of moved) this.wrap(t, "wrapped again over another loader's wrapper");
      this.refreshLiveFibers();
      // ok no longer holds until the menu draws our tab again
      if (this.d.health.get("quickAccessTab")?.ok) this.d.health.set("quickAccessTab", true, "another loader replaced the menu renderer: wrapped again, the tab is back at the menu's next render");
    }, 2000);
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
    for (const id of RENDERERS) {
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

  /**
   * The menu renderers drawn on the page, found from their tab panels (`qam.tabPanel`, Steam's own):
   * up past the body's fiber, which keeps the body's props (`onFocusNavDeactivated`) whatever
   * function another loader gives it, the nearest memo is the renderer, whatever its type now is.
   * Below the body are memos of Steam's own: one per tab, and the modal manager's root.
   */
  private drawn(): unknown[] {
    const r = this.d.res.get("qam.tabPanel");
    const doc = mainDocument(this.d.root);
    if (r?.status !== "live" || typeof r.value !== "function" || !doc) return [];
    const isPanel = r.value as (t: unknown) => boolean;
    const out = new Set<unknown>();
    walk(rootFiberOfDoc(doc), (f) => {
      if (!isPanel(get(f, "type"))) return;
      let past = false;
      for (const x of ancestors(f)) {
        const tag = get(x, "tag");
        if (past && (tag === TAG.MemoComponent || tag === TAG.SimpleMemoComponent)) {
          out.add(get(x, "elementType"));
          break;
        }
        past ||= hasOwn(get(x, "memoizedProps"), "onFocusNavDeactivated");
      }
      return false;
    });
    return [...out];
  }

  private install(): void {
    const own = this.targets();
    for (const t of new Set([...own, ...this.drawn()])) {
      // memo/observer wrappers: replace the inner `type` (what Decky's TabsHook patches)
      if (isBag(t) && typeof get(t, "type") === "function" && !this.newest(t)) this.wrap(t as Record<string, unknown>, own.includes(t) ? undefined : "found from its tab panels: another loader's wrapper hides its marker");
    }
    this.refreshLiveFibers();
  }

  /** Our newest wrapper on a renderer. */
  private newest(target: unknown): Wrap | undefined {
    return this.wraps.findLast((w) => w.target === target);
  }

  /** What `fn` comes to without our wrappers on top (never one of ours). */
  private base(fn: unknown): unknown {
    for (let w = this.wraps.find((x) => x.fn === fn); w; w = this.wraps.find((x) => x.fn === fn)) fn = w.prev;
    return fn;
  }

  /** Is `fn` Steam's own menu renderer (it holds a renderer lookup's markers), not another loader's wrapper? */
  private steams(fn: unknown): boolean {
    return RENDERERS.some((id) => {
      const lk = this.d.res.lookups.get(id);
      return lk?.kind === "component" && this.d.res.componentMatches(lk, fn);
    });
  }

  private wrap(target: Record<string, unknown>, how: string | undefined): void {
    const prop = "type";
    const prev = this.base(get(target, prop)) as AnyFn; // a loader may have put an older one of ours back
    if ((prev as { [WRAPPED]?: unknown })[WRAPPED]) return; // another instance's wrapper (it is being torn down)
    const point = this;
    const state = { live: true };
    const foreign = !this.steams(prev);
    const fn = function (this: unknown, ...args: unknown[]): unknown {
      const out = Reflect.apply(prev, this, args);
      // Only while ours is the renderer's type (outermost): a loader that wrapped ours meets the body
      // as Steam made it, and `watch` wraps ours on top again.
      if (!state.live || point.stopped || get(target, prop) !== fn) return out;
      try {
        return point.decorate(out, foreign);
      } catch (e) {
        point.d.clock.setTimeout(() => point.fail(`the wrapper failed: ${String((e as Error)?.message ?? e)}`), 0);
        return out;
      }
    } as AnyFn & { [WRAPPED]?: { live: boolean } };
    fn[WRAPPED] = state;
    keepStatics(prev, fn);
    try {
      target[prop] = fn;
    } catch {
      return;
    }
    if (target[prop] !== fn) return;
    this.wraps.push({ target, prev, fn });
    this.how = how;
  }

  /**
   * Already-rendered menus keep their old fiber type until React re-creates them: move those fibers,
   * on what our newest wrapper wraps or on an older one of ours, to our newest wrapper. A menu body
   * still drawn through an earlier injection's stand-in gets ours (with the same hooks first): Steam
   * draws the body again when the menu opens without drawing the renderer, so that stand-in, its
   * injection stopped, would keep our tab out (as after hostd restarts).
   */
  private refreshLiveFibers(): void {
    const doc = mainDocument(this.d.root);
    if (!doc || !this.wraps.length) return;
    walk(rootFiberOfDoc(doc), (f: Fiber) => {
      const t = get(f, "type");
      const base = bodyBase(t);
      if (base !== t && this.bodies.get(base as AnyFn) !== t) {
        // `type` only: the element Steam draws again still names that stand-in, which `elementType` must match
        const mine = this.bodyOf(base as AnyFn);
        safely(() => {
          for (const x of [f, get(f, "alternate")]) if (isBag(x) && get(x, "type") === t) (x as Record<string, unknown>)["type"] = mine;
        });
        return;
      }
      const w = this.newest(get(f, "elementType"));
      if (!w || t === w.fn || (t !== w.prev && !this.wraps.some((x) => x.fn === t))) return;
      safely(() => {
        (f as Record<string, unknown>)["type"] = w.fn;
        const alt = get(f, "alternate");
        if (isBag(alt) && get(alt, "type") === t) (alt as Record<string, unknown>)["type"] = w.fn;
      });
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
      if (!this.tabs.has(k)) this.tabs.set(k, { mount: m, key: k, surface: null, icon: null });
    }
    if (this.chosen && !this.tabs.has(this.chosen)) this.chosen = null;
    this.notify();
  }

  private readonly subs = new Set<() => void>();

  private notify(): void {
    for (const f of this.subs) safely(f);
  }

  /** A plugin's media arrived: draw the list's icons again. */
  refresh(plugin: string): void {
    if ([...this.tabs.values()].some((t) => t.mount.plugin === plugin)) this.notify();
  }

  /** Show `key`'s panel in the tab, or the list (null); the surfaces follow after this render. */
  private choose(key: string | null): void {
    this.refocus = key ? null : this.chosen;
    this.focusPanel = key !== null;
    this.chosen = key;
    this.notify();
    this.later();
  }

  private readonly later = (): void => void (this.flushTimer ??= this.d.clock.setTimeout(() => this.flush(), 0));

  /** The tab's panel element (one per menu render; a Steam component that reads this point). */
  private readonly panel = (): El => this.d.R.h(this.panelComponent, { key: TAB_KEY });

  /**
   * The tab's title, as Steam's own tabs give theirs: in its Quick Access title class (Steam draws a tab's title as
   * given; a bare string came out small, grey and flush left). "Bathysphere" over the list; over a plugin's panel, a
   * back control, the plugin's icon and name.
   */
  private readonly titleComponent = (): El => {
    const { R } = this.d;
    const [, force] = R.hook<(i: unknown) => [unknown, (f: (n: number) => number) => void]>("useState")(0);
    R.hook<(f: () => unknown, d?: unknown[]) => void>("useEffect")(() => {
      const f = (): void => force((n) => n + 1);
      this.subs.add(f);
      return () => this.subs.delete(f);
    }, []);
    const steam = get(this.d.res.value("classes.quickAccessMenuClasses"), "Title");
    // the host style (and the fallback where the pack has no class map) in the menu's document, panel or not
    const heading = { className: `bathysphere-l3-qam-heading${typeof steam === "string" ? ` ${steam}` : ""}`, ref: (el: Element | null) => el && installOverrides(el.ownerDocument) };
    const t = this.chosen ? this.tabs.get(this.chosen) : undefined;
    if (!t) return R.h("div", heading, TAB_TITLE);
    const back = { className: "bathysphere-l3-qam-back", role: "button", "aria-label": "Back", onClick: () => this.choose(null) };
    return R.h(
      "div",
      heading,
      R.h("svg", { ...back, viewBox: "0 0 24 24", width: 22, height: 22, fill: "none", stroke: "currentColor", strokeWidth: 2.5 }, R.h("path", { d: "M15 5l-7 7 7 7" })),
      this.icon(t, 22),
      R.h("span", { className: "bathysphere-l3-qam-title" }, t.mount.pluginName),
    );
  };

  /**
   * The tab's panel: the list of plugins, or the chosen plugin's renderer in a Steam Focusable.
   * Surfaces are created and closed outside Steam's render (flush); the panel only reads them and
   * re-renders when told.
   */
  private readonly panelComponent = (): El => {
    const { R, kit } = this.d;
    const useState = R.hook<(i: unknown) => [unknown, (f: (n: number) => number) => void]>("useState");
    const useEffect = R.hook<(f: () => unknown, d?: unknown[]) => void>("useEffect");
    const [, force] = useState(0);
    useEffect(() => {
      const f = (): void => force((n) => n + 1);
      this.subs.add(f);
      // the panel is on screen: make sure the chosen panel's surface is open (after this commit)
      this.d.clock.setTimeout(() => this.flush(), 0);
      return () => this.subs.delete(f);
    }, []);
    useEffect(() => {
      // back from a plugin's panel: focus its entry in the list (Steam's focus follows DOM focus)
      const at = !this.chosen && this.refocus ? [...this.tabs.keys()].indexOf(this.refocus) : -1;
      if (at < 0) return;
      this.refocus = null;
      this.d.clock.setTimeout(() => (this.listEl?.querySelectorAll(".bathysphere-l3-qam-entry")[at] as HTMLElement | undefined)?.focus(), 0);
    });
    const t = this.chosen ? this.tabs.get(this.chosen) : undefined;
    if (t) {
      const s = t.surface;
      const focus = (el: Element | null): void => {
        if (el) this.follow(el.ownerDocument);
        if (el && this.focusPanel) focusFirstStop(el);
        if (el) this.focusPanel = false;
      };
      return R.h(
        "div",
        { className: "bathysphere-l3-qam" },
        s
          ? R.h(
              kit.Boundary,
              { key: t.key, onError: (e: unknown) => this.d.clock.setTimeout(() => s.pause(`error boundary: ${String((e as Error)?.message ?? e)}`), 0) },
              R.h(kit.SurfaceView, { surface: s, className: "bathysphere-l3-qam-slot", onBack: () => this.choose(null), onNode: focus }),
            )
          : null,
      );
    }
    const several = (p: string): boolean => this.mounts.filter((m) => m.plugin === p).length > 1;
    // Each plugin is one of Steam's own buttons, so it looks and takes focus like Steam's entries;
    // where the pack meets the button only in the live page (no value to draw with), a Focusable.
    const btn = this.d.res.value("renderer.dialogButton");
    const [type, act] = btn ? [btn, "onClick"] : [this.d.res.value("renderer.focusable"), "onActivate"];
    return R.h(
      "div",
      { className: "bathysphere-l3-qam-list", ref: (el: HTMLElement | null) => (this.listEl = el) && (this.panelDoc = el.ownerDocument) },
      [...this.tabs.values()].map((x) =>
        R.h(
          type,
          { key: x.key, className: "bathysphere-l3-qam-entry", focusable: true, [act]: () => this.choose(x.key), "data-label": `bathysphere:${x.key}` },
          this.icon(x, 24),
          several(x.mount.plugin) ? `${x.mount.pluginName}: ${x.mount.title}` : x.mount.pluginName,
        ),
      ),
    );
  };

  /**
   * Inside Steam's render of the menu renderer: its output holds the menu body (`qam.tabsHost`,
   * under a portal into the menu's own view), which builds the tab list itself. The body's element
   * gets a stand-in, the same function every time, that adds our tab to what the body renders.
   * `foreign`: our wrapper calls another loader's, which may have put a stand-in of its own on the
   * body's element; that element still has the body's props (`onFocusNavDeactivated`).
   */
  decorate(out: unknown, foreign = false): unknown {
    this.stats.renders++;
    if (out == null) return out; // the renderer draws nothing yet (its view is not up): not a miss
    const host = this.d.res.get("qam.tabsHost");
    const matches = host && host.status === "live" && typeof host.value === "function" ? (host.value as (t: unknown) => boolean) : null;
    // Steam may hand back the element an earlier injection gave its stand-in: matched through it
    const body =
      matches &&
      (findElement(out, (x) => matches(bodyBase(get(x, "type")))) ??
        (foreign ? findElement(out, (x) => typeof get(x, "type") === "function" && hasOwn(get(x, "props"), "onFocusNavDeactivated")) : null));
    const type = body ? bodyBase(get(body, "type")) : null;
    if (typeof type === "function") safely(() => ((body as Record<string, unknown>)["type"] = this.bodyOf(type as AnyFn)));
    if (!body || get(body, "type") === type) this.missed();
    return out;
  }

  /** Self-test (§7.3): the menu rendered and our tab had nowhere to go. A few renders in a row
   * means this build's menu is not what the pack describes: pause the point (outside Steam's
   * render) so its panels fall back to L1, rather than stay "healthy" while drawing nothing. */
  private missed(): void {
    if (++this.missedHost >= QAM_HOST_MISSES && !this.stopped) {
      this.d.clock.setTimeout(() => this.fail("the Quick Access tabs host (qam.tabsHost) was not found in the menu's render"), 0);
    }
  }

  private readonly bodies = new WeakMap<AnyFn, AnyFn>();

  /**
   * The stand-in for a menu body: renders it, then puts our tab in its list (no side effects
   * beyond that). The body picks its tab from the list before we add ours (the stored tab only if
   * the list holds it, else the first), so when the list changed it renders once more, through a
   * state hook of its own that it always calls first.
   */
  private bodyOf(type: AnyFn): AnyFn {
    let fn = this.bodies.get(type);
    if (fn) return fn;
    const point = this;
    const useState = this.d.R.hook<(i: number) => [number, (f: (n: number) => number) => void]>("useState");
    let again = false;
    fn = function (this: unknown, ...args: unknown[]): unknown {
      const [, render] = useState(0);
      const out = Reflect.apply(type, this, args);
      try {
        const changed = point.putTab(out, args[0]) && !again;
        again = changed;
        if (changed) render((n) => n + 1);
      } catch (e) {
        point.d.clock.setTimeout(() => point.fail(`the wrapper failed: ${String((e as Error)?.message ?? e)}`), 0);
      }
      return out;
    };
    keepStatics(type, fn);
    markBody(fn, type);
    this.bodies.set(type, fn);
    return fn;
  }

  /**
   * The body's render: the first element given the tab list as `tabs` gets the Bathysphere tab, or
   * loses it once the point stopped or no plugin has a tab. A tab an earlier injection left in the
   * list Steam keeps (its panel is that injection's) is replaced. Whether the list changed.
   */
  private putTab(out: unknown, props: unknown): boolean {
    const el = findElement(out, (x) => Array.isArray(get(get(x, "props"), "tabs")));
    if (!el) {
      this.missed();
      return false;
    }
    this.missedHost = 0;
    this.sawTabsHost = true;
    const p = get(el, "props") as Record<string, unknown>;
    const list = p["tabs"] as unknown[];
    const at = list.findIndex((x) => get(x, "key") === TAB_KEY);
    if (this.stopped || !this.tabs.size) return at >= 0 && list.splice(at, 1).length > 0;
    const mine = at >= 0 && get(list[at], "bathysphere") === this;
    if (!mine) list.splice(at < 0 ? list.length : at, 1, { key: TAB_KEY, title: this.d.R.h(this.titleComponent, null), tab: this.tabIcon(), panel: this.panel(), bathysphere: this });
    this.shown = true;
    this.stats.decorated++;
    const visible = get(props, "visible");
    this.pending = { visible: visible === undefined ? true : visible === true, active: p["activeTab"] };
    this.later();
    return !mine;
  }

  /** The Bathysphere tab's icon, drawn by the host: a sphere with a porthole. */
  private tabIcon(): El {
    const { R } = this.d;
    return R.h(
      "svg",
      { className: "bathysphere-l3-tab-icon", viewBox: "0 0 24 24", width: 24, height: 24, fill: "none", stroke: "currentColor", strokeWidth: 2 },
      R.h("circle", { cx: 12, cy: 13, r: 8 }),
      R.h("circle", { cx: 12, cy: 13, r: 3 }),
      R.h("path", { d: "M12 5V2" }),
    );
  }

  /** A plugin's icon in the list (fetched with media.get; drawn when it arrives). */
  private icon(t: Tab, size: number): El {
    const ref = t.mount.icon;
    if (!ref) return null;
    if (!t.icon) {
      this.d.media.retain(t.mount.plugin);
      t.icon = ref;
    }
    const url = this.d.media.resolve(t.mount.plugin, ref);
    return url ? this.d.R.h("img", { src: url, alt: "", className: "bathysphere-l3-tab-icon", width: size, height: size }) : null;
  }

  /** After the render: open the chosen plugin's surface while the tab is shown, close the others. */
  private flush(): void {
    this.flushTimer = null;
    const st = this.pending ?? this.lastSeen;
    this.pending = null;
    if (!st || this.stopped) return;
    // health: ok while the menu's last render, through our outermost wrapper, drew our tab
    if (this.shown) this.d.health.set("quickAccessTab", true, this.how);
    this.shown = false;
    this.lastSeen = st;
    const doc = this.panelDoc ?? mainDocument(this.d.root);
    for (const t of this.tabs.values()) {
      const shown = st.visible && st.active === TAB_KEY && this.chosen === t.key;
      const s = t.surface;
      if (shown) {
        if (!s || (!s.open && !s.paused)) {
          if (!doc) continue;
          s?.close();
          const fresh = this.d.surfaces.create(t.mount, "quickAccessTab", {}, doc, (why) => this.d.log.add(`tab ${t.key} paused: ${why}`));
          t.surface = fresh;
          // Steam shows Quick Access again about 100 ms after the last modal closes (the panel resumes then), and a press in
          // the modal may still lead to a host dialog: the hidden instance waits 3 s
          fresh.onLayersClosed = () => {
            this.hold(fresh);
            this.later();
          };
          this.stats.opens++;
          void fresh.start();
          this.notify();
        }
        // while its sheet is open the view stays hidden: Steam's focus stays in the sheet
        const was = t.surface?.away;
        t.surface?.setAway(t.surface.sheet !== null);
        // only after a sheet: an ordinary close and reopen starts where Steam's own tabs do
        if (was && t.surface && !t.surface.away && t.surface.hadSheet) this.giveFocusBack();
        if (t.surface && !t.surface.away) t.surface.hadSheet = false;
      } else if (s && !st.visible && this.keeps(s)) {
        s.setAway(true);
      } else if (s) {
        if (s.open) this.stats.closes++;
        s.close();
        t.surface = null;
        this.notify();
      }
    }
  }
  private lastSeen: { visible: boolean; active: unknown } | null = null;

  /** Note where Steam's focus is in a plugin's panel in `doc`. */
  private follow(doc: Document): void {
    if (this.followed.has(doc)) return;
    const f = (e: Event): void => {
      const el = e.target as HTMLElement | null;
      if (typeof el?.closest === "function" && el.closest(".bathysphere-l3-qam")) this.lastStop = el;
    };
    doc.addEventListener("focusin", f, true);
    this.followed.set(doc, () => doc.removeEventListener("focusin", f, true));
  }

  /**
   * The panel is shown again after it was away for a sheet: where Steam left its focus outside the panel (it gives a stack of modals'
   * focus back to the menu's tabs), the panel gets back the element it had, or its first stop once that is gone (Steam's
   * focus follows DOM focus).
   */
  private giveFocusBack(): void {
    this.d.clock.setTimeout(() => {
      const el = this.lastStop;
      const doc = el?.ownerDocument ?? this.panelDoc;
      if (this.stopped || !doc || doc.activeElement?.closest(".bathysphere-l3-qam")) return;
      if (el?.isConnected) el.focus();
      else focusFirstStop(doc.querySelector(".bathysphere-l3-qam"));
    }, 100);
  }

  /**
   * Quick Access is hidden: Steam hides it for a modal or menu of the panel or its sheet (drawn in its main window), or
   * it closed. The instance stays, its view hidden, while it has such a modal or its sheet, and for 3 s after Quick
   * Access hides or the last of them closes: a host dialog that a press in it leads to (in the 2 s a press counts for,
   * §5.3, with a second for the messages between) still finds it, as Decky plugins close Quick Access before they
   * open a link.
   */
  private keeps(s: SurfaceInstance): boolean {
    if (!s.away) this.hold(s);
    return s.elementModals.size > 0 || s.sheet !== null || s.holds > 0;
  }

  /** Keep the hidden instance at least 3 s more, and look again then. */
  private hold(s: SurfaceInstance): void {
    s.holds++;
    this.d.clock.setTimeout(() => {
      s.holds--;
      this.later();
    }, 3000);
  }

  /** Did the wrapper ever find the tabs host (self-test after the menu's first render)? */
  get tabsHostSeen(): boolean {
    return this.sawTabsHost;
  }

  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    for (const off of this.followed.values()) off();
    this.followed.clear();
    if (this.scanTimer !== null) this.d.clock.clearInterval(this.scanTimer);
    if (this.flushTimer !== null) this.d.clock.clearTimeout(this.flushTimer);
    // restore: put the original back where our wrapper is still the installed one (what it wraps is
    // never one of ours); otherwise (something wrapped on top of us) our wrapper becomes a pass-through.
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
  get debug(): { wraps: number; tabs: string[]; open: string[]; chosen: string | null } {
    return { wraps: this.wraps.length, tabs: [...this.tabs.keys()], open: [...this.tabs.values()].filter((t) => t.surface?.open).map((t) => t.key), chosen: this.chosen };
  }
}

const tabKey = (m: Mount): string => `${TAB_KEY}:${m.plugin}:${m.id}`;
