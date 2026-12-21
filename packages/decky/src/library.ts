// SPDX-License-Identifier: MIT
/**
 * Steam's library as plugins read it (SPEC §5.6), for a manifest with `steam.apps.read`: `appStore` and
 * `collectionStore` over a copy of `steam.apps.list` and `steam.apps.library`, read before the plugin's modules run and
 * again when a surface opens, and the app details of `steam.apps.details`. They have the fields named here, as the
 * host knows them; Steam's others are undefined.
 */
import { bg, bridge, broker, opt } from "./renderer.js";

type App = { appid: number; name: string; installed: boolean; isShortcut?: boolean; sizeOnDisk?: number; lastPlayed?: number; playtimeMinutes?: number };
type Game = App & { tags: number[]; reviewPct?: number; deck: number; vrOnly: boolean; shared: boolean; hidden: boolean; added?: number; cover?: string };
const apps = new Map<number, object>();
const hidden = new Set<number>();
let tagNames: Record<string, string> = {};
const asked = new Set<number>();
/** An app's overview; for one the library does not list, Steam's name is asked for the next look. */
const byAppID = (appid: number) => {
  const id = Number(appid);
  if (!apps.has(id) && Number.isInteger(id) && id > 0 && !asked.has(id)) {
    asked.add(id);
    bg(broker("steam.apps.details", { appid: id }).then(know, () => asked.delete(id)));
  }
  return apps.get(id);
};
const appStore = {
  GetAppOverviewByAppID: byAppID,
  /** A non-Steam game's id holds its app id in the upper half. */
  GetAppOverviewByGameID: (id: number | string) => byAppID(Number(id) < 2 ** 32 ? Number(id) : Math.floor(Number(id) / 2 ** 32)),
  get allApps() {
    return [...apps.values()];
  },
  GetLocalizationForStoreTag: (tag: number) => tagNames[tag],
  GetVerticalCapsuleURLForApp: (app: { cover?: string }) => app?.cover,
};
const hiddenApps = { id: "hidden", get allApps() { return [...hidden].flatMap((id) => apps.get(id) ?? []); }, get apps() { return new Set(hidden); } };
const collectionStore = {
  GetCollection: (id: string) => (id === "hidden" ? hiddenApps : undefined),
  BIsHidden: (appid: number) => hidden.has(Number(appid)),
};

/** Adds an app or updates its overview, which stays the same object, as Steam's does. */
export function know({ appid, name, installed, isShortcut = appid >= 2 ** 31, ...a }: App) {
  const overview = {
    appid,
    display_name: name || (apps.get(appid) as any)?.display_name || "", // a game page's is empty for a game not installed
    app_type: isShortcut ? 2 ** 30 : 1,
    installed,
    ...opt("size_on_disk", a.sizeOnDisk !== undefined && `${a.sizeOnDisk}`),
    ...opt("rt_last_time_played", a.lastPlayed),
    ...opt("minutes_playtime_forever", a.playtimeMinutes),
    local_per_client_data: { installed },
    BIsShortcut: () => isShortcut,
    BIsModOrShortcut: () => isShortcut,
  };
  apps.set(appid, Object.assign(apps.get(appid) ?? {}, overview));
}

let readAt = 0;
/** Reads the library, at most once a minute. */
export async function loadLibrary() {
  if (!bridge().manifest.permissions?.includes("steam.apps.read") || Date.now() - readAt < 60_000) return;
  readAt = Date.now();
  Object.assign(globalThis, { appStore, collectionStore });
  const list = (await broker("steam.apps.list", {})) as App[];
  const now = new Set(list.map((a) => a.appid));
  // A non-Steam game is always installed; the list leaves them out without steam.shortcuts.read.
  for (const [appid, o] of apps) if (!now.has(appid) && appid < 2 ** 31) Object.assign(o, { installed: false, local_per_client_data: { installed: false } });
  list.forEach(know);
  // The rest of the library only Steam's client holds: without it, the games installed or played here.
  const games: Game[] = [];
  const names: Record<string, string> = {};
  try {
    // At most 100 pages (50,000 games), each after the last.
    for (let after: number | undefined, n = 0; n < 100; n++) {
      const page = (await broker("steam.apps.library", after === undefined ? {} : { after })) as { games: Game[]; tagNames: Record<string, string>; next?: number };
      games.push(...page.games);
      Object.assign(names, page.tagNames);
      if (page.next === undefined || page.next <= (after ?? 0)) break;
      after = page.next;
    }
  } catch {
    return;
  }
  tagNames = names;
  hidden.clear();
  for (const g of games) {
    know(g);
    if (g.hidden) hidden.add(g.appid);
    Object.assign(apps.get(g.appid)!, {
      store_tag: g.tags,
      steam_deck_compat_category: g.deck,
      vr_only: g.vrOnly,
      BIsBorrowed: () => g.shared,
      ...opt("review_percentage_with_bombs", g.reviewPct),
      ...opt("rt_purchased_time", g.added),
      ...opt("cover", g.cover),
    });
  }
}

/** `SteamClient.Apps.RegisterForAppDetails`: one callback with the details as they are now, none for an app the host does not know. */
export function appDetails(appid: number, callback: (details: object) => unknown) {
  let live = true;
  const read = async () => {
    const d = await broker("steam.apps.details", { appid });
    if (!live) return;
    callback({
      unAppID: d.appid,
      strDisplayName: d.name,
      iInstallFolder: d.installed && !d.isShortcut ? 0 : -1,
      strCompatToolName: d.compatTool?.name ?? "",
      ...(d.shortcut && { strShortcutExe: d.shortcut.exe, strShortcutStartDir: d.shortcut.startDir, strShortcutLaunchOptions: d.shortcut.launchOptions }),
    });
  };
  bg(read());
  return { unregister: () => void (live = false) };
}
