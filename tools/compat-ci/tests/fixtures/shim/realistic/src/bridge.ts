// SPDX-License-Identifier: GPL-2.0-or-later
import { call, probe, ContractError } from "./adapter";
import type { ContractMethod } from "./contract.generated";

interface ShimCall { id: number; method: ContractMethod; args: unknown[] }
type Pending = Map<number, (v: unknown) => void>;

const RETRY_MS = [1000, 5000, 30000];

export function start(token: string, steamBuild: string | null): () => void {
  let ws: WebSocket | null = null;
  let attempt = 0;
  let stopped = false;
  const ctrl = new AbortController();
  const pending: Pending = new Map();

  const open = () => {
    ws = new WebSocket(`ws://127.0.0.1:33771/api/ws?token=${encodeURIComponent(token)}`);
    ws.addEventListener("open", () => {
      attempt = 0;
      ws?.send(JSON.stringify({ op: "hello", p: { client: "shim", steamBuild, contract: probe() } }));
    }, { signal: ctrl.signal });
    ws.addEventListener("message", async (ev: MessageEvent) => {
      const msg = JSON.parse(String(ev.data)) as { ev?: string; p?: ShimCall };
      if (msg.ev !== "shim.call" || !msg.p) return;
      const { id, method, args } = msg.p;
      try {
        const v = await call(method, ...args);
        ws?.send(JSON.stringify({ op: "shim.result", p: { id, ok: true, v } }));
      } catch (e) {
        const code = e instanceof ContractError ? e.code : "EINTERNAL";
        ws?.send(JSON.stringify({ op: "shim.result", p: { id, ok: false, e: { code, message: String(e) } } }));
      }
    });
    ws.addEventListener("close", () => {
      if (stopped) return;
      setTimeout(open, RETRY_MS[Math.min(attempt++, RETRY_MS.length - 1)]);
    });
  };
  open();
  const onButton = (e: Event) => ws?.send(JSON.stringify({ op: "shim.event", p: { name: "button", payload: (e as CustomEvent).detail } }));
  window.addEventListener("vgp_onbuttondown", onButton);
  document.addEventListener("visibilitychange", () => {
    ws?.send(JSON.stringify({ op: "shim.event", p: { name: document.hidden ? "steam.suspend" : "steam.resume" } }));
  });
  return () => {
    stopped = true;
    ctrl.abort();
    window.removeEventListener("vgp_onbuttondown", onButton);
    for (const [k, resolve] of pending) { resolve(null); pending.delete(k); }
    ws?.close();
  };
}

export function currentApp(): { appid: number; name: string } | null {
  const ui = (window as any).SteamUIStore;
  const app = ui?.MainRunningApp ?? null;
  return app ? { appid: Number(app.appid), name: String(app.display_name ?? "") } : null;
}

export function localize(key: string): string {
  const lm = (window as any).LocalizationManager;
  return typeof lm?.LocalizeString === "function" ? lm.LocalizeString(key) : key;
}

export function settingsSnapshot(o: Record<string, unknown>) {
  const out: Record<string, unknown> = {};
  for (const k in o) out[k] = o[k];
  return Object.assign({}, out, Object.fromEntries(Object.entries(o)));
}
// Mention in a message: SteamClient is missing on this page.
export const MISSING = "SteamClient is missing";
export const isSteam = () => typeof SteamClient !== "undefined";
