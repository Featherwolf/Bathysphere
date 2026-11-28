// SPDX-License-Identifier: GPL-2.0-or-later
// The fake SharedJSContext page's script: installs the fake Steam on the real window, with
// Steam's main window as a same-origin iframe registered in g_PopupManager as "SP BPM_uid4242",
// and exposes test controls as `window.__fakeSteam` (test pages only; the shim never reads it).
import { FakeSteam } from "../fake-steam";

const fake = new FakeSteam({ timers: { setTimeout: (fn, ms) => window.setTimeout(fn, ms) }, clstamp: null });
fake.install(window);

const frame = (): HTMLIFrameElement | null => document.getElementById("main") as HTMLIFrameElement | null;
(fake.stores.g_PopupManager as { GetPopups(): IterableIterator<unknown> }).GetPopups = () =>
  new Map<string, unknown>([
    ["SP Overlay: 570", { GetName: () => "SP Overlay: 570", window: { location: { pathname: "/routes/library/app/1" } } }],
    ["SP BPM_uid4242", { GetName: () => "SP BPM_uid4242", window: frame()?.contentWindow ?? null }],
  ]).values();
(window as unknown as Record<string, unknown>).g_PopupManager = fake.stores.g_PopupManager;

(window as unknown as Record<string, unknown>).__fakeSteam = {
  lifetime: (appid: number, inst: number, running: boolean) => fake.notifyLifetime(appid, inst, running),
  shortcut: (appid: number, running: boolean) => fake.shortcut(appid, running),
  suspend: () => fake.suspend(),
  resume: () => fake.resume(),
  registrations: () => fake.activeRegistrations(),
  calls: (key: string) => fake.callsOf(key),
  launchOptions: (appid: number) => fake.launchOptions.get(appid) ?? null,
  detailsMode: (m: "async" | "sync" | "never" | "noField") => (fake.detailsMode = m),
  setRunning: (ids: number[]) => (fake.running = ids),
  /** Navigate Steam's main window (the iframe) the way its router does: history.pushState. */
  route: (path: string) => frame()!.contentWindow!.history.pushState({}, "", path),
  /** Navigate SharedJSContext's own history. */
  ownRoute: (path: string) => window.history.pushState({}, "", path),
};
