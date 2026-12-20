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
import { isBag, items, member, num } from "./probe";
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

/** `app.artworkChanged`: Steam's address of an app's custom images holds this time, so it loads them again where it next draws them. */
export function artworkChanged(adapter: Adapter, appid: number, now: number): Record<string, never> {
  const store = adapter.store("appStore");
  const get = member(store, "GetAppOverviewByAppID");
  const o = typeof get === "function" ? get.call(store, appid) : undefined;
  if (!isBag(o)) throw new ShimError("ENOTSUP", "Steam has no overview of this app");
  o["rt_custom_image_mtime"] = Math.floor(now / 1000);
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
