// SPDX-License-Identifier: GPL-2.0-or-later
// The running app (SPEC §5.2 app.started / app.stopped, §5.3 steam.apps.current from L2
// game-session notifications).
//
// GameSessions.RegisterForAppLifetimeNotifications reports {unAppID, nInstanceID, bRunning}.
// Steam leaves unAppID 0 for non-Steam shortcuts, so for those (and for apps that were already
// running when the shim was injected) the running set is reconciled with SteamUIStore's running
// appids. hostd removes Home's shortcut (§8.3) and dedupes against its own running set.
import type { Adapter } from "./adapter";
import { ShimError } from "./errors";
import { invoke, isBag, items, member, num, path } from "./probe";
import type { Registry } from "./registry";
import { toAppId } from "./wire";

export interface Timers {
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(h: unknown): void;
}

/** The appids Steam's UI store reports as running, or null when the store cannot tell. */
export function storeRunningAppIds(adapter: Adapter): number[] | null {
  const ui = adapter.store("SteamUIStore");
  if (!isBag(ui)) return null;
  const raw = member(ui, "m_runningAppIDs");
  if (raw !== undefined && raw !== null) {
    const ids = items(raw, 256).map(toAppId).filter((x): x is number => x !== null);
    return [...new Set(ids)];
  }
  const main = member(ui, "MainRunningAppID");
  if (main === undefined) return null;
  const id = toAppId(main);
  return id === null ? [] : [id];
}

/** `app.name`: Steam's name of an app in the library, installed or not; `""` when Steam has none. */
export function appName(adapter: Adapter, appid: number): { name: string } {
  const store = adapter.store("appStore");
  const get = member(store, "GetAppOverviewByAppID");
  if (typeof get !== "function") throw new ShimError("ENOTSUP", "no app overviews on this Steam build");
  const name = member(get.call(store, appid), "display_name");
  return { name: typeof name === "string" ? name.slice(0, 256) : "" };
}

const GAME = 1;
const PAGE = 500;
const ids = (v: unknown, cap: number) => new Set(items(v, cap).map((a) => toAppId(isBag(a) ? member(a, "appid") : a)));
const secs = (v: unknown) => (typeof v === "number" && Number.isSafeInteger(v) && v > 0 ? v : undefined);
const text = (v: unknown, max: number) => (typeof v === "string" ? [...v.replace(/[\p{Cc}\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff]/gu, "")].slice(0, max).join("") : "");
/** A cover hostd takes (bathys_proto `is_steam_cover`): https, a host of Steam's image server, printable ASCII. */
const COVER = /^https:\/\/[a-z0-9.-]+\.steamstatic\.com\/[\x21-\x7e]{1,480}$/;

/**
 * `library.read`: the signed-in user's games from app id `from` on, as Steam's client holds them (SPEC §5.3
 * `steam.apps.library`), at most 500, with the names of their tags.
 */
export function libraryRead(adapter: Adapter, from: number): Record<string, unknown> {
  const store = adapter.store("appStore");
  const all = items(member(store, "allApps"), 100_000).filter((a) => member(a, "app_type") === GAME);
  if (!isBag(store) || all.length === 0) throw new ShimError("ENOTSUP", "Steam has not loaded the library");
  const byId = new Map<number, unknown>();
  for (const a of all) {
    const id = toAppId(member(a, "appid"));
    if (id !== null && id >= from) byId.set(id, a);
  }
  const order = [...byId.keys()].sort((a, b) => a - b);
  const hidden = ids(path(invoke(adapter.store("collectionStore"), "GetCollection", "hidden"), "allApps"), 100_000);
  const tagNames: Record<string, string> = {};
  const games = order.slice(0, PAGE).map((appid) => {
    const a = byId.get(appid);
    const tags = items(member(a, "store_tag"), 32).filter((t): t is number => Number.isInteger(t) && (t as number) >= 0 && (t as number) < 2 ** 32);
    for (const t of tags) tagNames[t] ??= text(invoke(store, "GetLocalizationForStoreTag", t), 64);
    // Steam leaves the percentage 0 for a game with no score.
    const review = num(member(a, "review_score_with_bombs")) ? num(member(a, "review_percentage_with_bombs")) : undefined;
    const deck = num(member(a, "steam_deck_compat_category"));
    const cover = [invoke(store, "GetVerticalCapsuleURLForApp", a)].flat().find((u) => typeof u === "string" && u.length <= 512 && COVER.test(u));
    return {
      appid,
      name: text(member(a, "display_name"), 256),
      installed: path(a, "local_per_client_data", "installed") === true || member(a, "installed") === true,
      tags,
      ...(review !== undefined && review >= 0 && review <= 100 && { reviewPct: Math.round(review) }),
      deck: deck !== undefined && [0, 1, 2, 3].includes(deck) ? deck : 0,
      vrOnly: member(a, "vr_only") === true,
      shared: invoke(a, "BIsBorrowed") === true,
      hidden: hidden.has(appid),
      ...opt("added", secs(member(a, "rt_purchased_time"))),
      ...opt("lastPlayed", secs(member(a, "rt_last_time_played"))),
      ...opt("playtimeMinutes", secs(member(a, "minutes_playtime_forever"))),
      ...opt("cover", cover),
    };
  });
  for (const [k, v] of Object.entries(tagNames)) if (v === "") delete tagNames[k];
  return {
    games,
    tagNames,
    ...(order.length > PAGE && { next: order[PAGE - 1] }),
  };
}

const opt = (k: string, v: unknown) => (v === undefined ? {} : { [k]: v });

/**
 * `app.artworkChanged`: Steam looks at an app's custom images again when its logo position is written, so the app's is
 * written as it is: `logo`, or none.
 */
export function artworkChanged(adapter: Adapter, appid: number, logo?: string): Record<string, never> {
  if (logo === undefined) adapter.call("Apps.ClearCustomLogoPositionForApp", appid);
  else adapter.call("Apps.SetCustomLogoPositionForApp", appid, logo);
  return {};
}

export interface LifetimeHooks {
  started(appid: number): void;
  stopped(appid: number): void;
}

/** Tracks running apps from lifetime notifications and the UI store; emits each change once. */
export class RunningApps {
  private readonly byNotification = new Map<number, Set<number>>();
  private readonly fromStore = new Set<number>();
  private readonly reported = new Set<number>();
  private readonly timers = new Set<unknown>();
  private dispose: (() => void) | null = null;
  private stopped = false;

  constructor(
    private readonly adapter: Adapter,
    private readonly t: Timers,
    private readonly hooks: LifetimeHooks,
  ) {}

  /** Register for notifications and report what already runs. False when Steam lacks the seam. */
  start(registry: Registry): boolean {
    this.dispose = registry.listen("GameSessions.RegisterForAppLifetimeNotifications", (n: unknown) => this.onNotification(n));
    this.reconcile();
    return this.dispose !== null;
  }

  stop(): void {
    this.stopped = true;
    for (const h of this.timers) this.t.clearTimeout(h);
    this.timers.clear();
    const d = this.dispose;
    this.dispose = null;
    if (d !== null) d();
  }

  /** Running appids in the order they were reported. */
  current(): number[] {
    return [...this.reported];
  }

  onNotification(n: unknown): void {
    if (this.stopped || !isBag(n)) return;
    const running = member(n, "bRunning");
    if (typeof running !== "boolean") return;
    const raw = member(n, "unAppID");
    const inst = num(member(n, "nInstanceID")) ?? 0;
    const appid = toAppId(raw);
    if (appid === null) {
      // unAppID 0: a non-Steam shortcut. The UI store knows which one; it may lag a little.
      this.later(250);
      this.later(2000);
      return;
    }
    if (running) {
      let set = this.byNotification.get(appid);
      if (set === undefined) this.byNotification.set(appid, (set = new Set()));
      set.add(inst);
      this.report(appid);
    } else {
      const set = this.byNotification.get(appid);
      set?.delete(inst);
      if (set === undefined || set.size === 0) {
        this.byNotification.delete(appid);
        this.fromStore.delete(appid);
        this.unreport(appid);
      }
    }
  }

  /** Bring the running set in line with the UI store (shortcuts and apps running before injection). */
  reconcile(): void {
    if (this.stopped) return;
    const ids = storeRunningAppIds(this.adapter);
    if (ids === null) return;
    const now = new Set(ids);
    for (const id of ids) {
      if (!this.reported.has(id)) {
        this.fromStore.add(id);
        this.report(id);
      }
    }
    for (const id of [...this.fromStore]) {
      if (!now.has(id) && !this.byNotification.has(id)) {
        this.fromStore.delete(id);
        this.unreport(id);
      }
    }
  }

  private later(ms: number): void {
    const h = this.t.setTimeout(() => {
      this.timers.delete(h);
      this.reconcile();
    }, ms);
    this.timers.add(h);
  }

  private report(appid: number): void {
    if (this.reported.has(appid)) return;
    this.reported.add(appid);
    this.hooks.started(appid);
  }

  private unreport(appid: number): void {
    if (!this.reported.delete(appid)) return;
    this.hooks.stopped(appid);
  }
}
