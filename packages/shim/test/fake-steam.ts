// SPDX-License-Identifier: GPL-2.0-or-later
// A fake of the parts of Steam's SharedJSContext the shim touches: SteamClient (every contract
// method as a stub, a few with behaviour), the core stores with MobX-style observable members,
// g_PopupManager with a main window, and CLSTAMP. Used by the unit tests (on a fake global
// object) and by the browser test's fake page (on the real window).
import { CONTRACT } from "../src/contract.generated";

type Fn = (...a: unknown[]) => unknown;
type Bag = Record<string, unknown>;

export interface Timers {
  setTimeout(fn: () => void, ms: number): unknown;
}

export interface Overview {
  appid: number;
  display_name: string;
  app_type: number;
  installed?: boolean;
  size_on_disk?: string;
  rt_last_time_played?: number;
  minutes_playtime_forever?: number;
}

/** Make `o` look like a MobX observable object (MobX keeps its administration under this symbol). */
export function markObservable<T extends object>(o: T): T {
  Object.defineProperty(o, Symbol("mobx administration"), { value: {}, enumerable: false });
  return o;
}

/** An own accessor property, the way MobX's makeObservable installs observable fields. */
export function observableField(o: object, key: string, get: () => unknown): void {
  Object.defineProperty(o, key, { get, set() {}, enumerable: true, configurable: true });
}

export interface FakeOptions {
  /** Contract methods to leave out of SteamClient. */
  missing?: string[];
  /** `var CLSTAMP` (non-configurable, webpack era) instead of `globalThis.CLSTAMP =` (vite). */
  clstampDeclared?: boolean;
  clstamp?: string | null;
  timers: Timers;
}

export class FakeSteam {
  readonly calls: { key: string; args: unknown[] }[] = [];
  readonly lifetime = new Set<Fn>();
  readonly suspendCbs = new Set<Fn>();
  readonly resumeCbs = new Set<Fn>();
  readonly downloadCbs = new Set<Fn>();
  readonly detailsCbs = new Map<number, Set<Fn>>();
  readonly launchOptions = new Map<number, string>([[570, "-novid %command%"]]);
  detailsMode: "async" | "sync" | "never" | "noField" = "async";
  readonly apps = new Map<number, Overview>();
  running: number[] = [];
  personaName = "Wolf";
  steamId: string | null = "76561198000000001";
  hugeLanguage = false;
  readonly client: Bag = {};
  readonly stores: Bag = {};
  readonly mainWindow: { location: { pathname: string }; navigation: EventTarget };

  constructor(private readonly opt: FakeOptions) {
    for (const [id, name, type] of [
      [570, "Dota 2", 1],
      [620, "Portal 2", 1],
      [413150, "Stardew Valley", 1],
      [3000000001, "Emulator \ud800 shortcut", 1073741824],
    ] as const) {
      this.apps.set(id, {
        appid: id,
        display_name: name,
        app_type: type,
        installed: id !== 620,
        size_on_disk: id === 570 ? "40000000000" : "1000",
        rt_last_time_played: id === 570 ? 1764000000 : 0,
        minutes_playtime_forever: 90,
      });
    }
    this.mainWindow = { location: { pathname: "/about:blank" }, navigation: new EventTarget() };
    this.buildClient();
    this.buildStores();
  }

  /** How many Steam callbacks the shim holds registered right now. */
  activeRegistrations(): number {
    let n = this.lifetime.size + this.suspendCbs.size + this.resumeCbs.size + this.downloadCbs.size;
    for (const s of this.detailsCbs.values()) n += s.size;
    return n;
  }

  callsOf(key: string): unknown[][] {
    return this.calls.filter((c) => c.key === key).map((c) => c.args);
  }

  // ----------------------------------------------------------------- triggers

  notifyLifetime(unAppID: number, nInstanceID: number, bRunning: boolean): void {
    if (bRunning && unAppID > 0 && !this.running.includes(unAppID)) this.running.unshift(unAppID);
    if (!bRunning && unAppID > 0) this.running = this.running.filter((x) => x !== unAppID);
    for (const cb of [...this.lifetime]) cb({ unAppID, nInstanceID, bRunning });
  }

  /** A non-Steam shortcut starting or stopping: Steam reports unAppID 0 and updates its store. */
  shortcut(appid: number, running: boolean): void {
    if (running) this.running.unshift(appid);
    else this.running = this.running.filter((x) => x !== appid);
    for (const cb of [...this.lifetime]) cb({ unAppID: 0, nInstanceID: 7, bRunning: running });
  }

  suspend(): void {
    for (const cb of [...this.suspendCbs]) cb({ eState: 1 });
    for (const cb of [...this.suspendCbs]) cb({ eState: 2 });
  }

  resume(): void {
    for (const cb of [...this.resumeCbs]) cb({ nProgress: 0 });
    for (const cb of [...this.resumeCbs]) cb({ nProgress: 100 });
  }

  // ----------------------------------------------------------------- install

  install(root: object): void {
    const g = root as Bag;
    g.SteamClient = this.client;
    for (const [k, v] of Object.entries(this.stores)) g[k] = v;
    const stamp = this.opt.clstamp === undefined ? "11272995" : this.opt.clstamp;
    if (stamp !== null) {
      Object.defineProperty(root, "CLSTAMP", {
        value: stamp,
        writable: true,
        enumerable: true,
        configurable: !this.opt.clstampDeclared,
      });
    }
  }

  // ----------------------------------------------------------------- SteamClient

  private reg(set: Set<Fn>, cb: unknown): { unregister(): void } {
    const f = cb as Fn;
    set.add(f);
    return { unregister: () => void set.delete(f) };
  }

  private buildClient(): void {
    const missing = new Set(this.opt.missing ?? []);
    const special: Record<string, Fn> = {
      "GameSessions.RegisterForAppLifetimeNotifications": (cb) => this.reg(this.lifetime, cb),
      "User.RegisterForPrepareForSystemSuspendProgress": (cb) => this.reg(this.suspendCbs, cb),
      "User.RegisterForResumeSuspendedGamesProgress": (cb) => this.reg(this.resumeCbs, cb),
      // Calls back at once with the queue, inside the registering call, as Steam does.
      "Downloads.RegisterForDownloadItems": (cb) => {
        const h = this.reg(this.downloadCbs, cb);
        (cb as Fn)(true, [{ appid: 570, strToken: "x" }]);
        return h;
      },
      "Apps.RegisterForAppDetails": (appid, cb) => {
        const id = appid as number;
        let set = this.detailsCbs.get(id);
        if (set === undefined) this.detailsCbs.set(id, (set = new Set()));
        const f = cb as Fn;
        set.add(f);
        const handle = { unregister: () => void set!.delete(f) };
        const details = () => {
          if (!set!.has(f)) return;
          f(this.detailsMode === "noField" ? { unAppID: id } : { unAppID: id, strLaunchOptions: this.launchOptions.get(id) ?? "" });
        };
        if (this.detailsMode === "sync" || this.detailsMode === "noField") details();
        else if (this.detailsMode === "async") this.opt.timers.setTimeout(details, 10);
        return handle;
      },
      "Apps.SetAppLaunchOptions": (appid, text) => {
        this.launchOptions.set(appid as number, text as string);
        return undefined;
      },
      "Apps.GetMyAchievementsForApp": (appid) =>
        appid === 1
          ? // A large result: about 18,000 values and 200 KB, serialised over several slices.
            Promise.resolve({ appid, rgAchievements: Array.from({ length: 6000 }, (_, i) => ({ strID: `ACH_${i}`, bAchieved: i % 2 === 0 })) })
          : Promise.resolve({ appid, nAchieved: 3, nTotal: 10, strToken: "do-not-leak", rgAchievements: [{ strID: "A1", bAchieved: true }] }),
      "Apps.GetSoundtrackDetails": (appid) => {
        if (appid === 13) throw new Error("no soundtrack");
        if (appid === 999) return new Promise(() => {});
        if (appid === 14) return Promise.reject(new Error("rejected"));
        return Promise.resolve({ appid, tracks: ["Intro", "Theme"] });
      },
      "System.GetSystemInfo": () =>
        Promise.resolve({ sOSName: "SteamOS", sKernelVersion: "6.11", sMachineName: "steamdeck", nSteamVersion: 1764000000 }),
      "System.GetOSType": () => 1,
      "UI.GetUIMode": () => Promise.resolve(4),
      "Settings.GetCurrentLanguage": () => (this.hugeLanguage ? "x".repeat(300 * 1024) : "english"),
    };
    // A JS function whose declared parameters disagree with the contract's arity {1,1}.
    special["Apps.GetPlaytime"] = function (this: unknown, _a: unknown, _b: unknown, _c: unknown) {
      return { appid: _a, nPlaytimeForever: 90 };
    } as Fn;
    const methods = CONTRACT.METHODS as Record<string, unknown>;
    for (const key of Object.keys(methods)) {
      if (missing.has(key)) continue;
      const [ns, m] = key.split(".") as [string, string];
      const nsObj = (this.client[ns] ??= {}) as Bag;
      const impl = special[key];
      // Stubs take no declared parameters, like CEF's native bindings (length 0).
      nsObj[m] = impl !== undefined ? this.wrap(key, impl) : this.wrap(key, () => undefined);
    }
  }

  private wrap(key: string, impl: Fn): Fn {
    const calls = this.calls;
    const keep = impl.length === 3 ? impl : null;
    const f = function (this: unknown, ...args: unknown[]) {
      calls.push({ key, args });
      return Reflect.apply(impl, this, args);
    };
    if (keep !== null) {
      // Keep the declared length (3) so the contract probe sees the mismatch.
      return Object.defineProperty(f, "length", { value: keep.length }) as Fn;
    }
    return Object.defineProperty(f, "length", { value: 0 }) as Fn;
  }

  // ----------------------------------------------------------------- stores

  private buildStores(): void {
    const self = this;
    class UIStore {
      get MainRunningAppID(): number | undefined {
        return self.running[0];
      }
      get RunningApps(): Overview[] {
        return self.running.map((id) => self.apps.get(id)).filter((x): x is Overview => x !== undefined);
      }
    }
    const ui = markObservable(new UIStore());
    observableField(ui, "m_runningAppIDs", () => [...self.running]);
    observableField(ui, "m_mainInstanceUIMode", () => 4);
    Object.defineProperty(ui, "m_strPassword", { value: "hunter2", enumerable: true });
    // A plain (non-MobX) accessor holder: its getters must read as null.
    const plain = {};
    Object.defineProperty(plain, "computed", { get: () => "ran", enumerable: true });
    Object.defineProperty(ui, "m_plain", { value: plain, enumerable: true });

    class AppStore {
      GetAppOverviewByAppID(id: number): Overview | null {
        return self.apps.get(id) ?? null;
      }
      get allApps(): Overview[] {
        return [...self.apps.values()];
      }
    }
    class AppDetailsStore {
      GetAppDetails(id: number): Bag | null {
        return self.apps.has(id) ? { unAppID: id, nBuildID: 1234, rtLastUpdated: 1763000000, lDiskUsageBytes: 5 } : null;
      }
    }
    const app = {
      get m_CurrentUser() {
        return self.steamId === null ? undefined : { strSteamID: self.steamId, strAccountName: "wolf_login" };
      },
    };
    const friendStore = {
      m_FriendsUIFriendStore: {
        get self() {
          return { display_name: self.personaName };
        },
      },
    };
    const main = this.mainWindow;
    const popupManager = {
      GetPopups(): IterableIterator<unknown> {
        return new Map<string, unknown>([
          ["SP Overlay: 570", { GetName: () => "SP Overlay: 570", window: { location: { pathname: "/library/app/1" } } }],
          ["SP BPM_uid4242", { GetName: () => "SP BPM_uid4242", window: main }],
        ]).values();
      },
    };
    Object.assign(this.stores, {
      SteamUIStore: ui,
      appStore: new AppStore(),
      appDetailsStore: new AppDetailsStore(),
      App: app,
      friendStore,
      g_PopupManager: popupManager,
      securitystore: { m_strSecret: "x" },
      uiStore: markObservable({}),
    });
  }
}
