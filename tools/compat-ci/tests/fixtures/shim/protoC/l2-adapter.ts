// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L2-adapter
// Example L2 adapter: the in-Steam shim's whole view of Steam, restricted to
// measured-stable seams. Every capability is probed at runtime (Valve's own web
// code does the same `typeof` check), and every call checks its arity against the
// contract the CI replay keeps current. Nothing here depends on class names,
// module ids, React internals or render patching.
type Probe = { ok: boolean; missing: string[] };

const CONTRACT_ARITY: Record<string, number> = {
  // filled from contract-ci.json at build time; CI fails when Valve's own call
  // sites change arity (e.g. Downloads.QueueAppUpdate 1 -> 2 on 2026-04-30)
  "Apps.RunGame": 4,
  "Apps.TerminateApp": 2,
  "Downloads.QueueAppUpdate": 2,
};

function fn(ns: string, method: string): ((...a: unknown[]) => unknown) | null {
  const sc = (globalThis as any).SteamClient;
  const f = sc?.[ns]?.[method];
  return typeof f === "function" ? f.bind(sc[ns]) : null;
}

export function probe(): Probe {
  const missing: string[] = [];
  for (const k of Object.keys(CONTRACT_ARITY)) {
    const [ns, m] = k.split(".");
    if (!fn(ns, m)) missing.push(k);
  }
  const w = globalThis as any;
  for (const s of ["appStore", "collectionStore", "SteamUIStore", "FocusNavController"]) if (!w[s]) missing.push(s);
  return { ok: missing.length === 0, missing };
}

// State: read through core stores, never through React trees.
export function currentApp(): { appid: number; name: string } | null {
  const ui = (globalThis as any).SteamUIStore;
  const app = ui?.MainRunningApp ?? null;            // member probed, may be renamed: health-check reports it
  return app ? { appid: Number(app.appid), name: String(app.display_name ?? "") } : null;
}

// Actions: SteamClient with arity guard.
export function call(key: keyof typeof CONTRACT_ARITY, ...args: unknown[]) {
  const [ns, m] = key.split(".");
  const f = fn(ns, m);
  if (!f) throw new Error(`capability ${key} unavailable on this Steam build`);
  if (args.length !== CONTRACT_ARITY[key]) throw new Error(`${key}: expected ${CONTRACT_ARITY[key]} args, got ${args.length}`);
  return f(...args);
}

// Gamepad contract only: listen, never patch.
export function onGamepad(el: HTMLElement, cb: (button: number) => void) {
  el.addEventListener("vgp_onbuttondown", (e: Event) => cb((e as CustomEvent).detail?.button));
}
