// SPDX-License-Identifier: GPL-2.0-or-later
import { call } from "./adapter";

export function connect(token: string): WebSocket {
  const ws = new WebSocket(`ws://127.0.0.1:33771/api/ws?token=${encodeURIComponent(token)}`);
  ws.addEventListener("message", (ev) => {
    const msg = JSON.parse(String(ev.data));
    if (msg.op === "launch") call("Apps.RunGame", String(msg.appid), "", -1, 100);
  });
  return ws;
}

export function currentApp(): { appid: number } | null {
  const app = (window as any).SteamUIStore?.MainRunningApp;
  return app ? { appid: Number(app.appid) } : null;
}

export function onButton(cb: (button: number) => void): void {
  document.addEventListener("vgp_onbuttondown", (e: Event) => cb((e as CustomEvent).detail?.button));
}
