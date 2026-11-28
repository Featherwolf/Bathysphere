// SPDX-License-Identifier: GPL-2.0-or-later
// The plugin-callable allowlist of SPEC §7.2 (what `steam.call` and `steam.store.get` accept) and the
// never-list by name (bathys-proto crates/bathys-proto/src/callable.rs). The allowlist is read from
// packages/shim/src/plugin-callable.json when the repository is around (BATHYS_PLUGIN_CALLABLE
// overrides the path), else the copy below is used; test/callable.test.ts keeps the copy equal to
// the file and the never-list equal to packages/shim/src/never-list.json and host-internal.json.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export interface CallableAllowlist {
  methods: Record<string, { permission: string }>;
  stores: Record<string, Record<string, { permission: string }>>;
}

/** The v1.1 allowlist (packages/shim/src/plugin-callable.json, schema bathysphere.plugin-callable/1). */
export const BUILTIN_CALLABLE: CallableAllowlist = {
  methods: {
    "Apps.GetMyAchievementsForApp": { permission: "steam.apps.read" },
    "Apps.GetPlaytime": { permission: "steam.apps.read" },
    "Apps.GetSoundtrackDetails": { permission: "steam.apps.read" },
    "Settings.GetCurrentLanguage": { permission: "steam.apps.read" },
    "System.GetOSType": { permission: "system.info" },
    "System.GetSystemInfo": { permission: "system.info" },
    "UI.GetUIMode": { permission: "steam.apps.read" },
  },
  stores: {
    SteamUIStore: { m_runningAppIDs: { permission: "steam.apps.read" }, m_mainInstanceUIMode: { permission: "steam.apps.read" } },
  },
};

export const NEVER_WORDS = ["Secret", "Token", "Password", "Credential", "SteamGuard", "Cookie", "AuthSession", "AccountName", "Login", "Email", "Phone", "Wallet", "Payment", "Purchase", "Machine"];
export const NEVER_NAMESPACES = ["Console", "Auth", "Messaging", "WebChat", "Parental"];
export const NEVER_METHODS = [
  "User.GetLoginUsers", "Browser.OpenDevTools", "URL.ExecuteSteamURL", "Apps.AddShortcut", "Apps.RemoveShortcut", "Apps.SetAppLaunchOptions",
  "Apps.GetLaunchOptionsForApp", "Apps.CreateDesktopShortcutForApp", "Apps.InstallFlatpakAppAndCreateShortcut",
];
export const NEVER_METHOD_PREFIXES = ["Apps.SetShortcut", "RemotePlay.Install"];
/** Namespaces whose writes are never callable (callable.rs NEVER_WRITES_IN, never-list.json writesIn). */
export const NEVER_WRITES_IN = ["User", "Updates", "FamilySharing", "InstallFolder", "Downloads", "Settings"];
export const SYSTEM_POWER_WORDS = ["Shutdown", "Restart", "Reboot", "Suspend", "Format", "Power", "Sleep"];
/** A method whose name contains this (any namespace, ASCII case-insensitively) is an OS-branch method. */
export const OS_BRANCH_WORD = "OSBranch";
/** Words matched (ASCII case-insensitively) against store paths besides NEVER_WORDS (never-list.json keyWords). */
export const KEY_WORDS = ["LaunchOption"];
export const NEVER_STORE = "securitystore";
export const READ_PREFIXES = ["Get", "Is", "Has", "BIs", "BHas", "BCan"];
export const HOST_INTERNAL_METHODS = [
  "Apps.SetAppLaunchOptions", "Apps.RegisterForAppDetails", "GameSessions.RegisterForAppLifetimeNotifications",
  "System.RegisterForOnSuspendRequest", "System.RegisterForOnResumeFromSuspend",
];
export const HOST_INTERNAL_STORES = ["g_PopupManager"];

let cached: { file: string | null; list: CallableAllowlist } | null = null;

/** The allowlist: from the repository's JSON file when found (read-only), else the built-in copy. */
export function callableAllowlist(env: NodeJS.ProcessEnv = process.env): CallableAllowlist {
  const file = findCallableFile(env);
  if (cached && cached.file === file) return cached.list;
  let list = BUILTIN_CALLABLE;
  if (file) {
    try {
      const j = JSON.parse(fs.readFileSync(file, "utf8")) as { schema?: string; methods?: Record<string, { permission?: string }>; stores?: Record<string, Record<string, { permission?: string }>> };
      if (j.schema === "bathysphere.plugin-callable/1") {
        const methods: CallableAllowlist["methods"] = {};
        for (const [k, v] of Object.entries(j.methods ?? {})) if (typeof v?.permission === "string") methods[k] = { permission: v.permission };
        const stores: CallableAllowlist["stores"] = {};
        for (const [s, members] of Object.entries(j.stores ?? {})) {
          stores[s] = {};
          for (const [k, v] of Object.entries(members ?? {})) if (typeof v?.permission === "string") stores[s]![k] = { permission: v.permission };
        }
        list = { methods, stores };
      }
    } catch { /* unreadable: keep the built-in copy */ }
  }
  cached = { file, list };
  return list;
}

function findCallableFile(env: NodeJS.ProcessEnv): string | null {
  if (env.BATHYS_PLUGIN_CALLABLE) return env.BATHYS_PLUGIN_CALLABLE;
  let dir = path.dirname(fileURLToPath(import.meta.url));
  for (let i = 0; i < 8; i++) {
    const cand = path.join(dir, "packages", "shim", "src", "plugin-callable.json");
    if (fs.existsSync(cand)) return cand;
    const parent = path.dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return null;
}

const containsCi = (hay: string, needle: string) => hay.toLowerCase().includes(needle.toLowerCase());

const isReadName = (name: string) => READ_PREFIXES.some((p) => name.startsWith(p) && /[A-Z]/.test(name[p.length] ?? ""));

/**
 * Why a `steam.call` method can never be called by a plugin, or null: high for the never-list,
 * host-internal methods and credential-like names (probing), medium for writes (the read-only rule).
 * The order and the case rules are bathys-proto callable.rs `method_never`: a name without a dot
 * has no namespace (proto: not on the never-list; the allowlist refuses it), namespaces and listed
 * methods compare exactly, the word rules (System power words, OSBranch, LaunchOption, NEVER_WORDS)
 * ASCII case-insensitively.
 */
export function neverCallable(method: string): { severity: "high" | "medium"; why: string } | null {
  const high = (why: string) => ({ severity: "high" as const, why });
  const dot = method.indexOf(".");
  if (dot === -1) return null;
  const ns = method.slice(0, dot), name = method.slice(dot + 1);
  if (NEVER_NAMESPACES.includes(ns)) return high(`in the never-listed ${ns} namespace`);
  if (NEVER_METHODS.includes(method) || NEVER_METHOD_PREFIXES.some((p) => method.startsWith(p))) return high("on the §7.2 never-list");
  if (NEVER_WRITES_IN.includes(ns) && !isReadName(name)) return high(`a write in the ${ns} namespace, whose writes are never-listed`);
  if (ns === "System" && SYSTEM_POWER_WORDS.some((x) => containsCi(name, x))) return high("a power, format or reboot method");
  if (containsCi(method, OS_BRANCH_WORD)) return high("an OS-branch method");
  if (containsCi(method, "LaunchOption")) return high("a launch-option method (only hostd reads and writes launch options)");
  if (HOST_INTERNAL_METHODS.includes(method)) return high("a host-internal method the shim uses only for hostd");
  const w = NEVER_WORDS.find((x) => containsCi(method, x));
  if (w) return high(`named like credential or account data ("${w}")`);
  if (!isReadName(name)) return { severity: "medium", why: "not a read (callable methods start with Get, Is, Has, BIs, BHas or BCan); it would change Steam's state" };
  return null;
}

/** Why a `steam.store.get` store/path can never be read, or null (callable.rs `member_never`, plus the path syntax). */
export function neverStoreRead(store: string, p: string): string | null {
  if (store === NEVER_STORE) return "the security store is never readable";
  if (HOST_INTERNAL_STORES.includes(store)) return "a store the shim reads only for hostd";
  const sw = NEVER_WORDS.find((x) => containsCi(store, x));
  if (sw) return `store "${store}" is named like credential or account data ("${sw}")`;
  for (const seg of p.split(".")) {
    if (["__proto__", "prototype", "constructor"].includes(seg)) return `path segment "${seg}" is refused`;
    const w = NEVER_WORDS.find((x) => containsCi(seg, x));
    if (w) return `path segment "${seg}" is named like credential or account data ("${w}")`;
    const k = KEY_WORDS.find((x) => containsCi(seg, x));
    if (k) return `path segment "${seg}" names launch options (only hostd reads them)`;
  }
  return null;
}
