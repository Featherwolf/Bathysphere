// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The home suggestion (§7.3): one game a plugin chose (`steam.home.suggest`) first in the recent-games row of Steam's
// home screen, with the plugin's line under it. The row (the pack's `home.recentGames`, met live in the main window
// when home shows) is drawn by a section that is a wrapped component (a MobX observer): the section's component is
// wrapped, every draw of it then hands the row it returns to a component of ours, which puts the game first and gives Steam's carousel a label for it. Steam draws
// the card itself (art, Play or Install). The wrap applies from the section's next draw. Anything of ours that fails
// while it draws leaves Steam's row as Steam made it and pauses the point; stopped, the section's own component is
// put back.
import type { Health } from "../health";
import type { SteamReact, El } from "../react";
import type { Resolution } from "../resolver";
import { mainDocument } from "../steamwin";
import type { Mount } from "../surfaces";
import { ancestors, ret, walk, type Fiber } from "../fiber";
import { get, isBag, safely, type Clock, type Log } from "../util";
import { rootFiberOfDoc } from "./gamepage";

/** The section's own component, kept on its wrapper object: shared by every injection, so a later one unwraps first. */
const ORIGINAL = Symbol.for("bathysphere.l3.homeOriginal");
/** Marks the host's wrappers, of this injection or an earlier one. */
const WRAPPER = Symbol.for("bathysphere.l3.homeWrapper");
const isWrapper = (t: unknown): boolean => typeof t === "function" && (t as unknown as Record<symbol, unknown>)[WRAPPER] === true;
/** At most this many looks for the row while home shows, and so many fibers above it for the section. */
const FINDS = 20;
const ABOVE = 8;
/** Draws of the wrapped component without the row before the point pauses: it wrapped something else. */
const MISSES = 3;

export interface HomeDeps {
  root: unknown;
  clock: Clock;
  res: Resolution;
  R: SteamReact;
  health: Health;
  log: Log;
}

type AnyFn = (...a: unknown[]) => unknown;
type Owner = { type: AnyFn; [ORIGINAL]?: AnyFn };
type Typed = { type: unknown };

/** Props of the recent-games row: its games, a focus callback and whether the first is featured; no name of its own. */
export const isRow = (p: unknown): boolean =>
  isBag(p) && Array.isArray(get(p, "games")) && "onItemFocus" in p && "showFeaturedItem" in p && !("name" in p);

/** The row's games with `appid` first, or after the running game and its separator (a 0) when the row starts with them. */
export function withFirst(games: unknown[], appid: number): unknown[] {
  const rest = games.filter((g) => g !== appid);
  return rest[1] === 0 && games[0] !== appid ? [rest[0], 0, appid, ...rest.slice(2)] : [appid, ...rest];
}

export class HomePoint {
  private mount: Mount | null = null;
  private owner: Owner | null = null;
  private wrapper: AnyFn | null = null;
  private original: AnyFn | null = null;
  private fibers: Typed[] = [];
  private finds = 0;
  private misses = 0;
  private observer: MutationObserver | null = null;
  private pending = false;
  private stopped = false;
  private failedReason: string | null = null;
  private readonly redraws = new Set<() => void>();
  readonly stats = { drawn: 0 };

  constructor(private readonly d: HomeDeps) {}

  start(): void {
    const pt = this.d.res.point("homeSuggestion", ["home.recentGames"]);
    if (!pt.ok) return this.fail(pt.reason ?? "lookups failed");
    if (typeof this.d.R.Component !== "function" || typeof get(this.d.R.react, "cloneElement") !== "function") return this.fail("Steam's React lacks Component or cloneElement");
    this.d.health.set("homeSuggestion", true);
    const doc = mainDocument(this.d.root);
    const MO = (doc?.defaultView as (Window & typeof globalThis) | null | undefined)?.MutationObserver;
    if (!doc || !MO) return;
    this.observer = new MO(() => this.soon(doc));
    this.observer.observe(doc.body ?? doc.documentElement, { childList: true, subtree: true });
    this.soon(doc);
  }

  get failed(): string | null {
    return this.failedReason;
  }

  setMounts(all: Mount[]): void {
    const m = all.find((x) => x.point === "homeSuggestion") ?? null;
    if (m?.id === this.mount?.id && m?.title === this.mount?.title) return;
    this.mount = m;
    for (const f of [...this.redraws]) f();
  }

  /** The suggested game and its line, if any. */
  current(): { appid: number; text: string } | null {
    const appid = Number(this.mount?.id);
    return this.mount && Number.isInteger(appid) && appid > 0 ? { appid, text: this.mount.title } : null;
  }

  /** Look for the section once the page settles, while home shows and it is not wrapped yet. */
  private soon(doc: Document): void {
    if (this.pending || this.owner || this.stopped) return;
    if (this.finds >= FINDS) {
      this.observer?.disconnect();
      this.observer = null;
      return;
    }
    if (!String(get(get(doc.defaultView, "location"), "pathname") ?? "").includes("/library/home")) return;
    this.pending = true;
    this.d.clock.setTimeout(() => {
      this.pending = false;
      safely(() => this.find(doc));
    }, 300);
  }

  private find(doc: Document): void {
    if (this.owner || this.stopped) return;
    this.finds++;
    const matches = this.d.res.get("home.recentGames")?.value;
    if (typeof matches !== "function") return this.fail("home.recentGames is not a live matcher");
    const rows = new Set<Fiber>();
    walk(rootFiberOfDoc(doc), (f) => {
      if (!(matches as (t: unknown) => boolean)(get(f, "type"))) return true;
      rows.add(f);
      return false;
    }, 40_000);
    if (rows.size !== 1) {
      if (rows.size > 1) this.fail(`home.recentGames is ambiguous (${rows.size})`);
      return;
    }
    // Up to the wrapped component that draws the row (its type is a function under a memo or observer object).
    for (const f of ancestors(ret([...rows][0]!), ABOVE)) {
      const owner = get(f, "elementType");
      if (isBag(owner) && typeof get(owner, "type") === "function") return this.wrap(owner as Owner, f);
    }
    this.fail("no wrapped component draws home.recentGames");
  }

  /** Wrap the section's component; the section on screen (`f` and its alternate) draws with the wrapper too. */
  private wrap(owner: Owner, f: Fiber): void {
    // Over an earlier injection's wrapper, the component it wrapped; over another loader's, that one.
    const original = isWrapper(owner.type) && owner[ORIGINAL] ? owner[ORIGINAL] : owner.type;
    const point = this;
    const wrapped = function (this: unknown, ...args: unknown[]): unknown {
      const out = Reflect.apply(original, this, args);
      if (point.stopped || !point.current()) return out;
      try {
        const ours = point.adopt(out, 0);
        if (ours !== out) point.misses = 0;
        else if (++point.misses >= MISSES) point.later("the wrapped component draws no recent-games row");
        return ours;
      } catch (e) {
        point.later(`the section failed: ${String((e as Error)?.message ?? e)}`);
        return out;
      }
    };
    (wrapped as unknown as Record<symbol, unknown>)[WRAPPER] = true;
    owner[ORIGINAL] = original;
    owner.type = wrapped;
    this.fibers = [f, get(f, "alternate")].filter(isBag) as Typed[];
    for (const x of this.fibers) if (x.type === original || isWrapper(x.type)) x.type = wrapped;
    this.owner = owner;
    this.wrapper = wrapped;
    this.original = original;
    this.observer?.disconnect();
    this.observer = null;
  }

  /** A copy of what the section drew, with its row handed to ours; `el` itself when there is no row in it. */
  adopt(el: unknown, depth: number): unknown {
    const props = get(el, "props");
    if (!isBag(props) || depth > 6) return el;
    if (isRow(props)) return this.d.R.h(this.fence(), { key: "bathysphere-home", el }, this.d.R.h(this.row(), { el }));
    const kids = get(props, "children");
    const before = Array.isArray(kids) ? kids : [kids];
    const after = before.map((k) => this.adopt(k, depth + 1));
    return after.some((k, i) => k !== before[i]) ? this.clone(el, undefined, ...after) : el;
  }

  private clone(el: unknown, props?: Record<string, unknown>, ...children: unknown[]): El {
    return Reflect.apply(get(this.d.R.react, "cloneElement") as AnyFn, this.d.R.react, [el, props, ...children]);
  }

  private rowType: AnyFn | null = null;
  /** Our row: Steam's, with the game first and its label. Draws again when the suggestion changes. */
  private row(): AnyFn {
    if (this.rowType) return this.rowType;
    const point = this;
    const { R } = this.d;
    const row = function BathysphereHomeRow({ el }: { el: unknown }): unknown {
      const [, force] = R.hook<(i: number) => [number, (f: (k: number) => number) => void]>("useState")(0);
      R.hook<(f: () => unknown, d: unknown[]) => void>("useEffect")(() => {
        const f = (): void => force((k) => k + 1);
        point.redraws.add(f);
        return () => void point.redraws.delete(f);
      }, []);
      const pick = point.stopped ? null : point.current();
      const props = get(el, "props") as Record<string, unknown>;
      const games = pick ? withFirst(get(props, "games") as unknown[], pick.appid) : get(props, "games");
      const type = get(el, "type");
      // The row only hands its props to Steam's carousel, which has the label slot: called in place to reach it, in
      // every draw, so hooks of the row's (none today) would keep their order.
      const carousel = typeof type === "function" && !get(get(type, "prototype"), "isReactComponent") ? Reflect.apply(type as AnyFn, undefined, [{ ...props, games }]) : null;
      if (!pick) return carousel ?? el;
      if (!isBag(get(carousel, "props")) || get(get(carousel, "props"), "fnGetLabel")) return point.clone(el, { games });
      point.stats.drawn++;
      const label = R.h("div", { "data-bathysphere": "home-suggestion", style: LABEL }, pick.text);
      return point.clone(carousel, {
        fnGetLabel: (appid: unknown) => (appid === pick.appid ? { label, strLabelText: pick.text } : { label: undefined, strLabelText: "" }),
      });
    };
    this.rowType = row as AnyFn;
    return this.rowType;
  }

  private fenceType: unknown = null;
  /** Should ours fail while it draws, Steam's row takes its place and the point pauses. */
  private fence(): unknown {
    if (this.fenceType) return this.fenceType;
    const point = this;
    const Base = this.d.R.Component as unknown as new (props: unknown) => { props: { el: unknown; children: unknown }; state: { failed: boolean } };
    this.fenceType = class BathysphereHomeFence extends Base {
      override state = { failed: false };
      static getDerivedStateFromError(): { failed: boolean } {
        return { failed: true };
      }
      componentDidCatch(e: unknown): void {
        point.later(`the row failed: ${String((e as Error)?.message ?? e)}`);
      }
      render(): unknown {
        return this.state.failed ? this.props.el : this.props.children;
      }
    };
    return this.fenceType;
  }

  private later(reason: string): void {
    this.d.clock.setTimeout(() => this.fail(reason), 0);
  }

  private fail(reason: string): void {
    if (this.failedReason || this.stopped) return;
    this.failedReason = reason;
    this.d.log.add(`homeSuggestion paused: ${reason}`);
    this.d.health.set("homeSuggestion", false, reason);
    this.stop();
  }

  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    this.observer?.disconnect();
    this.observer = null;
    // Only where the host's wrapper is still in place: another loader's later wrapper stays, and passes through ours.
    const o = this.owner;
    if (o && this.wrapper && this.original) {
      for (const x of this.fibers) if (x.type === this.wrapper) x.type = this.original;
      if (o.type === this.wrapper) {
        o.type = this.original;
        delete o[ORIGINAL];
      }
    }
    for (const f of [...this.redraws]) f();
  }

  get installed(): boolean {
    return this.owner !== null;
  }
}

/** Under the card, where Steam's carousel puts a game's label: Steam's blue, so it reads as a note on the card. */
const LABEL = {
  margin: "4px 0 0",
  padding: "2px 8px",
  background: "#1a9fff",
  color: "#fff",
  fontSize: "13px",
  fontWeight: 700,
  lineHeight: "17px",
  textAlign: "center",
  overflow: "hidden",
  display: "-webkit-box",
  WebkitBoxOrient: "vertical",
  WebkitLineClamp: 2,
};
