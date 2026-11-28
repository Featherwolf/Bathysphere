// SPDX-License-Identifier: GPL-2.0-or-later
// Route watch for gamePage.opened and gamePage.closed (SPEC §5.2, §7, §7.1): the `location` of
// Steam's main window, found through g_PopupManager. Only observation: no router or history
// patching, no DOM queries. `gamePage.closed {appid}` (host-internal) says the route left
// `/library/app/<appid>`, before the `gamePage.opened` of the next game page if there is one.
//
// The main window is the popup g_PopupManager tracks as "SP BPM" (gamepad UI) or "SP Desktop"
// (with "_uid<pid>" and, in VR, "-Desktop" appended). In current builds Steam's router is
// react-router's BrowserRouter created in SharedJSContext, so the route can also live in this
// realm's own location: the watch takes the first of the two that is a game page.
//
// Changes are seen through the Navigation API's `currententrychange` (same-document navigations
// included), `popstate`, and a 250 ms poll as the backstop.
import type { Adapter } from "./adapter";
import { invoke, isBag, items, member } from "./probe";
import { toAppId } from "./wire";

/** `/library/app/<appid>` (after any basename such as `/routes`). */
const GAME_PAGE = /\/library\/app\/([0-9]{1,10})(?=$|[/?#])/;
const MAIN_WINDOW = /^SP (?:BPM|Desktop)(?:-Desktop)?(?:_uid[0-9]+)?$/;
export const ROUTE_POLL_MS = 250;

type Listener = (ev: Event) => void;
interface Target {
  addEventListener(t: string, f: Listener): void;
  removeEventListener(t: string, f: Listener): void;
}

export function appidFromPath(p: unknown): number | null {
  if (typeof p !== "string") return null;
  const m = GAME_PAGE.exec(p);
  return m === null ? null : toAppId(m[1]);
}

function pathname(win: unknown): string | null {
  const loc = member(win, "location");
  const p = member(loc, "pathname");
  return typeof p === "string" ? p : null;
}

/** Steam's main window(s) from g_PopupManager, gamepad UI first. */
export function mainWindows(adapter: Adapter): unknown[] {
  const pm = adapter.store("g_PopupManager");
  if (!isBag(pm)) return [];
  const found: { rank: number; win: unknown }[] = [];
  for (const popup of items(invoke(pm, "GetPopups"), 64)) {
    const n = invoke(popup, "GetName") ?? member(popup, "m_strName");
    if (typeof n !== "string" || !MAIN_WINDOW.test(n)) continue;
    const win = member(popup, "window") ?? member(popup, "m_popup");
    if (isBag(win)) found.push({ rank: n.startsWith("SP BPM") ? 0 : 1, win });
  }
  return found.sort((a, b) => a.rank - b.rank).map((x) => x.win);
}

export interface RouteTimers {
  setInterval(fn: () => void, ms: number): unknown;
  clearInterval(h: unknown): void;
}

/**
 * Watches the route; calls `opened(appid)` once each time a game page comes on screen, and
 * `closed(appid)` once when the route leaves it (first, when it goes straight to another one).
 */
export class RouteWatch {
  private current: number | null = null;
  private timer: unknown = null;
  private readonly attached: { t: Target; type: string; f: Listener }[] = [];
  private readonly watchedWindows = new Set<unknown>();
  private stopped = false;
  private readonly onChange: Listener;

  constructor(
    private readonly adapter: Adapter,
    private readonly self: unknown,
    private readonly t: RouteTimers,
    private readonly opened: (appid: number) => void,
    private readonly closed: (appid: number) => void,
    guard: (fn: () => void) => () => void,
  ) {
    this.onChange = guard(() => this.check());
  }

  start(): void {
    this.listen(this.self);
    this.timer = this.t.setInterval(this.onChange as () => void, ROUTE_POLL_MS);
    this.check();
  }

  stop(): void {
    this.stopped = true;
    if (this.timer !== null) this.t.clearInterval(this.timer);
    this.timer = null;
    for (const a of this.attached.splice(0)) {
      try {
        a.t.removeEventListener(a.type, a.f);
      } catch {
        // The window is gone.
      }
    }
    this.watchedWindows.clear();
  }

  /** The appid of the game page on screen, or null. */
  routeAppid(): number | null {
    for (const win of mainWindows(this.adapter)) {
      this.listen(win);
      const id = appidFromPath(pathname(win));
      if (id !== null) return id;
    }
    return appidFromPath(pathname(this.self));
  }

  check(): void {
    if (this.stopped) return;
    const id = this.routeAppid();
    if (id === this.current) return;
    const left = this.current;
    this.current = id;
    if (left !== null) this.closed(left);
    if (id !== null) this.opened(id);
  }

  private listen(win: unknown): void {
    if (this.watchedWindows.has(win) || this.watchedWindows.size > 8) return;
    this.watchedWindows.add(win);
    const on = (t: unknown, type: string): void => {
      if (!isBag(t) || typeof member(t, "addEventListener") !== "function") return;
      try {
        (t as unknown as Target).addEventListener(type, this.onChange);
        this.attached.push({ t: t as unknown as Target, type, f: this.onChange });
      } catch {
        // Not an event target after all.
      }
    };
    on(member(win, "navigation"), "currententrychange");
    on(win, "popstate");
  }
}
