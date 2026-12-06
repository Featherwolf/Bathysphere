// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Steam's main window: the popup `g_PopupManager` tracks as "SP BPM" (gamepad UI) or
// "SP Desktop". Steam's JavaScript runs in SharedJSContext, but the UI is rendered into that
// popup's document, so DOM work and React roots go there. The route lives either in the popup's
// location or (react-router created in SharedJSContext) in SharedJSContext's own; the first that
// matches the game-page route wins, as in the L2 shim's route watch (packages/shim src/route.ts).
import { matchRoute } from "./resolver";
import { get, isBag } from "./util";

const MAIN_WINDOW = /^SP (?:BPM|Desktop)(?:-Desktop)?(?:_uid[0-9]+)?$/;

/** Steam's main window(s), gamepad UI first. Falls back to SharedJSContext's own window. */
export function mainWindows(root: unknown): Window[] {
  const pm = get(root, "g_PopupManager");
  const out: { rank: number; win: Window }[] = [];
  const getPopups = get(pm, "GetPopups");
  let popups: unknown = null;
  if (typeof getPopups === "function") {
    try {
      popups = Reflect.apply(getPopups, pm, []);
    } catch {
      popups = null;
    }
  }
  // An array, a Map, or (Steam 2025: `m_mapPopups.values()`) an iterator.
  const list: unknown[] = [];
  try {
    const values = !Array.isArray(popups) && get(popups, "values");
    const all = (typeof values === "function" ? Reflect.apply(values, popups, []) : popups) as Iterable<unknown>;
    for (const p of all) {
      list.push(p);
      if (list.length >= 64) break;
    }
  } catch {
    // ignore
  }
  for (const popup of list) {
    const gn = get(popup, "GetName");
    let name: unknown = null;
    if (typeof gn === "function") {
      try {
        name = Reflect.apply(gn, popup, []);
      } catch {
        name = null;
      }
    }
    if (typeof name !== "string") name = get(popup, "m_strName");
    if (typeof name !== "string" || !MAIN_WINDOW.test(name)) continue;
    const win = get(popup, "window") ?? get(popup, "m_popup");
    if (isBag(win) && isBag(get(win, "document"))) out.push({ rank: name.startsWith("SP BPM") ? 0 : 1, win: win as unknown as Window });
  }
  out.sort((a, b) => a.rank - b.rank);
  const wins = out.map((x) => x.win);
  if (wins.length === 0 && isBag(get(root, "document"))) wins.push(root as Window);
  return wins;
}

/** The main window's document (where Steam's UI is drawn). */
export function mainDocument(root: unknown): Document | null {
  const w = mainWindows(root)[0];
  const d = w ? get(w, "document") : null;
  return isBag(d) ? (d as unknown as Document) : null;
}

function pathname(win: unknown): string | null {
  const p = get(get(win, "location"), "pathname");
  return typeof p === "string" ? p : null;
}

/** The appid of the game page on screen per the route pattern, or null. */
export function routeAppid(root: unknown, segments: string[]): number | null {
  const tryWin = (w: unknown): number | null => {
    const p = pathname(w);
    if (p === null) return null;
    const m = matchRoute(segments, p);
    if (!m) return null;
    const v = Object.values(m)[0];
    if (v === undefined || !/^[0-9]{1,10}$/.test(v)) return null;
    const n = Number(v);
    return n >= 1 && n <= 4294967295 ? n : null;
  };
  for (const w of mainWindows(root)) {
    const id = tryWin(w);
    if (id !== null) return id;
  }
  return tryWin(root);
}
