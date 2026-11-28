// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// Stand-ins for Steam's globals in a converted plugin: `SteamClient`, Decky's `Router`/`Navigation` and the
// stores on `window`. Bathysphere plugins never run inside Steam (SPEC §0): the few things a plugin may know
// about Steam come from broker methods (§5.3: steam.apps.*, the §7.2 allowlist through steam.call) and events
// (§5.2). What maps is wired up by features/steam-*.ts; everything else rejects with ENOTSUP or does nothing.
import { host, HostError } from "@bathysphere/sdk";
import { closeModal, features, ignore, navigate, warnOnce } from "./compat";

type AnyFn = (...args: any[]) => any;

/** Steam app-details fields Decky plugins read, filled from `steam.apps.details` (SPEC §5.3). */
export function appDetailsFromHost(d: Record<string, unknown>): Record<string, unknown> {
  const appid = Number(d.appid);
  return {
    unAppID: appid,
    strDisplayName: String(d.name ?? ""),
    bIsShortcut: !!d.isShortcut,
    iInstallFolder: d.installed ? 0 : -1,
    strInstallDir: typeof d.installDir === "string" ? d.installDir : "",
    lDiskUsageBytes: typeof d.sizeOnDisk === "number" ? d.sizeOnDisk : 0,
    nBuildID: typeof d.buildId === "number" ? d.buildId : 0,
    rtLastUpdated: typeof d.lastUpdated === "number" ? d.lastUpdated : 0,
    strCompatToolName: (d.compatTool as { name?: string } | undefined)?.name ?? "",
    eCloudStatus: 0,
  };
}

const registration = (): { unregister: () => void } => ({ unregister() {} });

const IMPLEMENTED: Record<string, AnyFn> = {
  "Apps.RegisterForAppDetails": (appid: unknown, cb: unknown) => {
    const steam = features.steam;
    let live = true;
    if (!steam?.details) {
      warnOnce("RegisterForAppDetails", "SteamClient.Apps.RegisterForAppDetails needs permission steam.apps.read (features/steam-apps.ts)");
    } else if (typeof cb === "function") {
      steam.details(Number(appid)).then(
        (d) => {
          if (live) cb(appDetailsFromHost(d));
        },
        (e) => warnOnce(`details:${String(appid)}`, `steam.apps.details(${String(appid)}) failed: ${String(e)}`),
      );
    }
    return { unregister: () => (live = false) };
  },
  "GameSessions.RegisterForAppLifetimeNotifications": (cb: unknown) => {
    const steam = features.steam;
    if (!steam?.onApp || typeof cb !== "function") {
      warnOnce("lifetime", "SteamClient.GameSessions.RegisterForAppLifetimeNotifications needs permission steam.apps.read (features/steam-apps.ts)");
      return registration();
    }
    const off = steam.onApp((appid, running) => cb({ unAppID: appid, nInstanceID: 0, bRunning: running }));
    return { unregister: off };
  },
  "System.RegisterForOnSuspendRequest": (cb: unknown) => {
    if (typeof cb !== "function") return registration();
    const off = host.events.on("session.suspend", () => cb());
    return { unregister: off };
  },
  "System.RegisterForOnResumeFromSuspend": (cb: unknown) => {
    if (typeof cb !== "function") return registration();
    const off = host.events.on("session.resume", () => cb());
    return { unregister: off };
  },
  "Apps.RunGame": async (gameId: unknown) => {
    if (!features.steam?.launch) throw new HostError("ENOTSUP", "SteamClient.Apps.RunGame needs permission steam.apps.launch (features/steam-launch.ts)");
    await features.steam.launch(Number(gameId));
  },
  "URL.ExecuteSteamURL": async (url: unknown) => {
    throw new HostError("ENOTSUP", `SteamClient.URL.ExecuteSteamURL(${String(url)}) is never available to plugins (SPEC §7.2)`);
  },
};

/** Read-only methods on the plugin-callable allowlist (SPEC §7.2), served through `steam.call`. */
export const CALLABLE = new Set([
  "Apps.GetMyAchievementsForApp",
  "Apps.GetPlaytime",
  "Apps.GetSoundtrackDetails",
  "Settings.GetCurrentLanguage",
  "System.GetOSType",
  "System.GetSystemInfo",
  "UI.GetUIMode",
]);

function steamMethod(ns: string, method: string): AnyFn {
  const key = `${ns}.${method}`;
  const impl = IMPLEMENTED[key];
  if (impl) return impl;
  if (CALLABLE.has(key)) {
    return async (...args: unknown[]) => {
      if (!features.steam?.call) throw new HostError("ENOTSUP", `SteamClient.${key} needs permission steam.shim (features/steam-call.ts)`);
      return features.steam.call(key, args);
    };
  }
  if (/^(Register|Unregister)/.test(method)) {
    return () => {
      warnOnce(`steam:${key}`, `SteamClient.${key}: Steam's callbacks do not reach Bathysphere plugins; nothing will be reported`);
      return registration();
    };
  }
  return (..._args: unknown[]) => {
    warnOnce(`steam:${key}`, `SteamClient.${key} is not available to Bathysphere plugins`);
    return Promise.reject(new HostError("ENOTSUP", `SteamClient.${key} is not available to Bathysphere plugins (see BATHYSPHERE-PORT.md)`));
  };
}

function namespace(ns: string): unknown {
  const cache = new Map<string, AnyFn>();
  return new Proxy({}, {
    get(_t, prop) {
      if (typeof prop === "symbol" || prop === "then") return undefined;
      let f = cache.get(prop);
      if (!f) cache.set(prop, (f = steamMethod(ns, prop)));
      return f;
    },
  });
}

const namespaces = new Map<string, unknown>();

/** `SteamClient` (also `window.SteamClient`). */
export const SteamClient: any = new Proxy({}, {
  get(_t, prop) {
    if (typeof prop === "symbol" || prop === "then") return undefined;
    let ns = namespaces.get(prop);
    if (!ns) namespaces.set(prop, (ns = namespace(prop)));
    return ns;
  },
});

const ROUTER: Record<string, unknown> = {
  Navigate: (path: unknown) => navigate(path),
  NavigateToExternalWeb: (url: unknown) => {
    if (features.openUrl) void features.openUrl(String(url)).catch(ignore);
    else warnOnce("openUrl", "Navigation.NavigateToExternalWeb needs permission ui.openUrl (features/openurl.ts)");
  },
  NavigateToSteamWeb: (url: unknown) => {
    const u = String(url);
    const full = /^https:\/\//.test(u) ? u : `https://store.steampowered.com${u.startsWith("/") ? "" : "/"}${u}`;
    if (features.openUrl) void features.openUrl(full).catch(ignore);
    else warnOnce("openUrl", "Navigation.NavigateToSteamWeb needs permission ui.openUrl (features/openurl.ts)");
  },
  NavigateBack: () => void closeModal(),
  CloseSideMenus: () => undefined,
  OpenSideMenu: () => undefined,
  OpenQuickAccessMenu: () => undefined,
  OpenMainMenu: () => undefined,
};

/** Decky's `Router` / `Navigation`. */
export const Router: any = new Proxy({}, {
  get(_t, prop) {
    if (typeof prop === "symbol" || prop === "then") return undefined;
    if (prop === "MainRunningApp") {
      const app = features.steam?.cachedCurrent?.();
      if (features.steam?.cachedCurrent === undefined) warnOnce("MainRunningApp", "Router.MainRunningApp needs permission steam.apps.read (features/steam-apps.ts); it reads as undefined");
      return app ? { appid: String(app.appid), display_name: app.name } : undefined;
    }
    if (prop === "RunningApps") {
      return (features.steam?.running?.() ?? []).map((appid) => ({ appid: String(appid), display_name: "" }));
    }
    if (Object.prototype.hasOwnProperty.call(ROUTER, prop)) return ROUTER[prop];
    if (/^(Navigate|Open|Close)/.test(prop)) {
      return () => warnOnce(`router:${prop}`, `Router.${prop}: Steam's navigation is not available to Bathysphere plugins`);
    }
    return undefined;
  },
});

function store(name: string): unknown {
  return new Proxy({}, {
    get(_t, prop) {
      if (typeof prop === "symbol" || prop === "then") return undefined;
      warnOnce(`store:${name}`, `${name}: Steam's stores are not available; use host.steam.* (SPEC §5.3) or steam.store.get for allowlisted members (§7.2)`);
      return undefined;
    },
  });
}

/** Steam's globals on `window` (`appStore`, `collectionStore`, …): read as empty objects. */
export const steamGlobals: Record<string, unknown> = Object.fromEntries(
  [
    "SteamUIStore",
    "App",
    "uiStore",
    "settingsStore",
    "appStore",
    "collectionStore",
    "appDetailsStore",
    "g_PopupManager",
    "LocalizationManager",
    "friendStore",
    "appAchievementProgressCache",
    "securitystore",
    "FocusNavController",
    "GamepadNavTree",
    "DeckyPluginLoader",
    "DFL",
    "SP_REACT",
    "SP_REACTDOM",
  ].map((n) => [n, store(n)]),
);
