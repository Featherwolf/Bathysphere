// SPDX-License-Identifier: GPL-2.0-or-later
// The running app (SPEC §5.2 app.started / app.stopped, §5.3 steam.apps.current from L2
// game-session notifications) and the store reads behind the shim.internal apps.* / user.current
// extension.
//
// GameSessions.RegisterForAppLifetimeNotifications reports {unAppID, nInstanceID, bRunning}.
// Steam leaves unAppID 0 for non-Steam shortcuts, so for those (and for apps that were already
// running when the shim was injected) the running set is reconciled with SteamUIStore's running
// appids. hostd removes Home's shortcut (§8.3) and dedupes against its own running set.
import type { Adapter } from "./adapter";
import { ShimError } from "./errors";
import { invoke, isBag, items, member, num, path, register, str } from "./probe";
import { isAppId, toAppId } from "./wire";

/** Non-Steam shortcuts' app_type (k_EAppTypeShortcut). */
const APP_TYPE_SHORTCUT = 1073741824;
/** Upper bound on library entries read for apps.list. */
const MAX_LIBRARY = 50_000;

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
  start(guard: <A extends unknown[]>(fn: (...a: A) => void) => (...a: A) => void): boolean {
    this.dispose = register(
      this.adapter,
      "GameSessions.RegisterForAppLifetimeNotifications",
      guard((n: unknown) => this.onNotification(n)),
    );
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

// ---------------------------------------------------------------- store reads (extension ops)

function overview(adapter: Adapter, appid: number): unknown {
  const store = adapter.store("appStore");
  const ov = invoke(store, "GetAppOverviewByAppID", appid);
  return isBag(ov) ? ov : null;
}

function isShortcut(ov: unknown): boolean {
  const b = invoke(ov, "BIsShortcut");
  if (typeof b === "boolean") return b;
  return num(member(ov, "app_type")) === APP_TYPE_SHORTCUT;
}

function installed(ov: unknown): boolean {
  const own = member(ov, "installed");
  if (typeof own === "boolean") return own;
  const local = member(ov, "local_per_client_data");
  const li = member(local, "installed");
  if (typeof li === "boolean") return li;
  const per = items(member(ov, "per_client_data"), 16);
  return per.some((c) => member(c, "installed") === true);
}

function name(ov: unknown): string {
  return str(member(ov, "display_name")) ?? str(member(ov, "name")) ?? "";
}

export interface AppEntry {
  appid: number;
  name: string;
  installed: boolean;
  isShortcut: boolean;
  sizeOnDisk?: number;
  lastPlayed?: number;
  playtimeMinutes?: number;
}

function entry(appid: number, ov: unknown): AppEntry {
  const e: AppEntry = { appid, name: name(ov), installed: installed(ov), isShortcut: isShortcut(ov) };
  const size = num(member(ov, "size_on_disk"));
  if (size !== undefined && size >= 0) e.sizeOnDisk = Math.floor(size);
  const played = num(member(ov, "rt_last_time_played"));
  if (played !== undefined && played > 0) e.lastPlayed = Math.floor(played);
  const minutes = num(member(ov, "minutes_playtime_forever"));
  if (minutes !== undefined && minutes >= 0) e.playtimeMinutes = Math.floor(minutes);
  return e;
}

/** `apps.current`: `{appid, name}` of the app Steam reports as running, or null. */
export function appsCurrent(adapter: Adapter, running: RunningApps | null): { appid: number; name: string } | null {
  const ui = adapter.store("SteamUIStore");
  const main = toAppId(member(ui, "MainRunningAppID"));
  const ids = storeRunningAppIds(adapter) ?? [];
  const appid = main ?? ids[0] ?? running?.current()[0] ?? null;
  if (appid === null) return null;
  return { appid, name: name(overview(adapter, appid)) };
}

/** `apps.list {installedOnly?}`: the library from appStore, sorted by appid. */
export function appsList(adapter: Adapter, installedOnly: boolean): AppEntry[] {
  const store = adapter.store("appStore");
  if (!isBag(store)) throw new ShimError("ENOTSUP", "appStore is missing on this Steam build");
  const all = member(store, "allApps");
  if (all === undefined || all === null) throw new ShimError("ENOTSUP", "appStore.allApps is missing on this Steam build");
  const seen = new Map<number, AppEntry>();
  for (const ov of items(all, MAX_LIBRARY)) {
    const appid = toAppId(member(ov, "appid"));
    if (appid === null || seen.has(appid)) continue;
    const e = entry(appid, ov);
    if (installedOnly && !e.installed) continue;
    seen.set(appid, e);
  }
  return [...seen.values()].sort((a, b) => a.appid - b.appid);
}

export interface AppDetails extends AppEntry {
  buildId?: number;
  lastUpdated?: number;
}

/** `apps.details {appid}`: ENOENT for an app Steam does not know. */
export function appsDetails(adapter: Adapter, appid: number): AppDetails {
  if (!isAppId(appid)) throw new ShimError("EINVAL", "appid must be an integer 1..4294967295");
  const ov = overview(adapter, appid);
  if (ov === null) throw new ShimError("ENOENT", "Steam does not know this app");
  const d: AppDetails = entry(appid, ov);
  const det = invoke(adapter.store("appDetailsStore"), "GetAppDetails", appid);
  if (isBag(det)) {
    const build = num(member(det, "nBuildID"));
    if (build !== undefined && build >= 0) d.buildId = Math.floor(build);
    const upd = num(member(det, "rtLastUpdated"));
    if (upd !== undefined && upd > 0) d.lastUpdated = Math.floor(upd);
    const bytes = num(member(det, "lDiskUsageBytes"));
    if (d.sizeOnDisk === undefined && bytes !== undefined && bytes >= 0) d.sizeOnDisk = Math.floor(bytes);
  }
  return d;
}

/** `user.current`: `{steamid, persona}` of the logged-in user, or null. */
export function userCurrent(adapter: Adapter): { steamid: string; persona: string } | null {
  const isSteamId64 = (s: unknown): s is string => typeof s === "string" && /^[0-9]{17}$/.test(s);
  let steamid: unknown = path(adapter.store("App"), "m_CurrentUser", "strSteamID");
  const friends = adapter.store("friendStore");
  if (!isSteamId64(steamid)) steamid = invoke(member(friends, "currentUserSteamID"), "ConvertTo64BitString");
  if (!isSteamId64(steamid)) return null;
  const self = path(friends, "m_FriendsUIFriendStore", "self");
  const persona = str(member(self, "display_name")) ?? str(path(self, "persona", "m_strPlayerName")) ?? "";
  return { steamid, persona };
}
