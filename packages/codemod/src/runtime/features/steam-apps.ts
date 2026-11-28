// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// Router.MainRunningApp, Router.RunningApps, SteamClient.Apps.RegisterForAppDetails and
// GameSessions.RegisterForAppLifetimeNotifications -> host.steam.apps.current/details and the app.started,
// app.stopped and steam.apps.running events (permission steam.apps.read, SPEC §5.2, §5.3).
import { host } from "@bathysphere/sdk";
import { features, rerenderAll, warnOnce } from "../compat";

let current: { appid: number; name: string } | null = null;
let running: number[] = [];
const listeners = new Set<(appid: number, running: boolean) => void>();

function notify(appid: number, isRunning: boolean): void {
  for (const l of listeners) {
    try {
      l(appid, isRunning);
    } catch (e) {
      warnOnce("app-listener", `an app lifetime listener threw: ${String(e)}`);
    }
  }
}

async function refreshCurrent(): Promise<void> {
  try {
    current = await host.steam.apps.current();
  } catch (e) {
    warnOnce("steam.apps.current", `steam.apps.current failed: ${String(e)}`);
  }
  rerenderAll();
}

features.steam = {
  ...features.steam,
  current: () => host.steam.apps.current(),
  cachedCurrent: () => current,
  details: async (appid) => (await host.steam.apps.details(appid)) as unknown as Record<string, unknown>,
  running: () => running,
  onApp(cb) {
    listeners.add(cb);
    return () => listeners.delete(cb);
  },
};

features.activate!.push(async () => {
  host.events.on("app.started", ({ appid }) => {
    if (!running.includes(appid)) running = [...running, appid];
    notify(appid, true);
    void refreshCurrent();
  });
  host.events.on("app.stopped", ({ appid }) => {
    running = running.filter((a) => a !== appid);
    notify(appid, false);
    void refreshCurrent();
  });
  host.events.on("steam.apps.running", ({ appids }) => {
    running = [...appids];
  });
  await refreshCurrent();
});
