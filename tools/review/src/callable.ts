// SPDX-License-Identifier: GPL-2.0-or-later
// The plugin-callable allowlist of SPEC §7.2 (what `steam.call` and `steam.store.get` accept) and the
// never-list by name (bathys-proto crates/bathys-proto/src/callable.rs). The allowlist is the one
// hostd compiles in, crates/bathys-steam/plugin-callable.json: it is read from that file when the
// repository is around (BATHYS_PLUGIN_CALLABLE overrides the path), else from bathys-proto's wasm
// (`tables`, the same file compiled in), else the copy below is used. test/spec-tables.test.ts keeps
// the copy equal to the file and the never-list equal to packages/shim/src/never-list.json.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { findProtoWasm, protoTables } from "./proto-wasm.js";

/** What a method does (§7.2): its name rule, and what `steam.call` of it does. */
export type Kind = "read" | "write" | "register";

export interface CallableAllowlist {
  methods: Record<string, { permission: string; kind: Kind }>;
  stores: Record<string, Record<string, { permission: string }>>;
}

/** The shipped allowlist (crates/bathys-steam/plugin-callable.json, schema bathysphere.plugin-callable/1), permissions and kinds. */
export const BUILTIN_CALLABLE: CallableAllowlist = {
  methods: {
    "Apps.RegisterForGameActionEnd": { permission: "steam.apps.read", kind: "register" },
    "Apps.RegisterForGameActionStart": { permission: "steam.apps.read", kind: "register" },
    "Apps.SetAppResolutionOverride": { permission: "steam.apps.read", kind: "write" },
    "Downloads.RegisterForDownloadItems": { permission: "steam.apps.read", kind: "register" },
    "GameSessions.RegisterForAppLifetimeNotifications": { permission: "steam.apps.read", kind: "register" },
    "InstallFolder.GetInstallFolders": { permission: "steam.apps.read", kind: "read" },
    "Settings.GetCurrentLanguage": { permission: "steam.apps.read", kind: "read" },
    "User.RegisterForPrepareForSystemSuspendProgress": { permission: "system.info", kind: "register" },
    "User.RegisterForResumeSuspendedGamesProgress": { permission: "system.info", kind: "register" },
    "User.RegisterForShutdownStart": { permission: "system.info", kind: "register" },
  },
  stores: {},
};

export const NEVER_WORDS = ["Secret", "Token", "Password", "Credential", "SteamGuard", "Cookie", "AuthSession", "AccountName", "Login", "Email", "Phone", "Wallet", "Payment", "Purchase", "Machine"];
export const NEVER_NAMESPACES = ["Console", "Auth", "Messaging", "WebChat", "Parental"];
export const NEVER_METHODS = [
  "User.GetLoginUsers", "Browser.OpenDevTools", "URL.ExecuteSteamURL", "Apps.AddShortcut", "Apps.RemoveShortcut", "Apps.SetAppLaunchOptions",
  "Apps.GetLaunchOptionsForApp", "Apps.CreateDesktopShortcutForApp", "Apps.InstallFlatpakAppAndCreateShortcut",
  "Apps.ClearCustomLogoPositionForApp", "Apps.SetCustomLogoPositionForApp",
];
export const NEVER_METHOD_PREFIXES = ["Apps.SetShortcut", "RemotePlay.Install"];
/** Namespaces whose writes are never callable (callable.rs NEVER_WRITES_IN, never-list.json writesIn). */
export const NEVER_WRITES_IN = ["User", "Updates", "FamilySharing", "InstallFolder", "Downloads", "Settings"];
/** A registration whose name has one of these, or in `Input`, reports input (callable.rs NEVER_REGISTER_WORDS). */
export const NEVER_REGISTER_WORDS = ["Input", "Keyboard", "Mouse", "Touch", "Text"];
export const SYSTEM_POWER_WORDS = ["Shutdown", "Restart", "Reboot", "Suspend", "Format", "Power", "Sleep"];
/** A method whose name contains this (any namespace, ASCII case-insensitively) is an OS-branch method. */
export const OS_BRANCH_WORD = "OSBranch";
/** Words matched (ASCII case-insensitively) against store paths besides NEVER_WORDS (never-list.json keyWords). */
export const KEY_WORDS = ["LaunchOption"];
export const NEVER_STORE = "securitystore";
export const READ_PREFIXES = ["Get", "Is", "Has", "BIs", "BHas", "BCan"];
export const HOST_INTERNAL_METHODS = [
  "Apps.SetAppLaunchOptions", "Apps.ClearCustomLogoPositionForApp", "Apps.SetCustomLogoPositionForApp", "Apps.RegisterForAppDetails", "GameSessions.RegisterForAppLifetimeNotifications",
  "User.RegisterForPrepareForSystemSuspendProgress", "User.RegisterForResumeSuspendedGamesProgress",
];
/** callable.rs HOST_INTERNAL_STORES: store members the shim reads only for hostd (a member, or a path below one). */
export const HOST_INTERNAL_STORES: Readonly<Record<string, readonly string[]>> = {
  g_PopupManager: ["GetPopups", "GetName", "window.location", "window.navigation"],
  SteamUIStore: ["MainRunningAppID", "m_runningAppIDs"],
  appStore: ["GetAppOverviewByAppID", "allApps", "GetLocalizationForStoreTag", "GetVerticalCapsuleURLForApp"],
  collectionStore: ["GetCollection"],
};

/** callable.rs `is_host_internal_member`. */
export function isHostInternalMember(store: string, p: string): boolean {
  return (HOST_INTERNAL_STORES[store] ?? []).some((m) => p === m || (p.startsWith(m) && p[m.length] === "."));
}

let cached: { file: string | null; list: CallableAllowlist } | null = null;

export type RawAllowlist = { schema?: string; methods?: Record<string, { permission?: string; kind?: string }>; stores?: Record<string, Record<string, { permission?: string }>> };

/** A list's permissions and kinds (a method's kind by its name when the entry has none). */
export function fromRaw(j: RawAllowlist | null | undefined): CallableAllowlist | null {
  if (!j || j.schema !== "bathysphere.plugin-callable/1") return null;
  const methods: CallableAllowlist["methods"] = {};
  for (const [k, v] of Object.entries(j.methods ?? {})) {
    const kind = ["read", "write", "register"].includes(v?.kind ?? "") ? (v!.kind as Kind) : kindOf(k);
    if (typeof v?.permission === "string") methods[k] = { permission: v.permission, kind };
  }
  const stores: CallableAllowlist["stores"] = {};
  for (const [s, members] of Object.entries(j.stores ?? {})) {
    stores[s] = {};
    for (const [k, v] of Object.entries(members ?? {})) if (typeof v?.permission === "string") stores[s]![k] = { permission: v.permission };
  }
  return { methods, stores };
}

/**
 * The allowlist: from crates/bathys-steam/plugin-callable.json when found (read-only), else from
 * bathys-proto's wasm (the list hostd compiles in), else the built-in copy.
 */
export function callableAllowlist(env: NodeJS.ProcessEnv = process.env): CallableAllowlist {
  const file = findCallableFile(env);
  if (cached && cached.file === file) return cached.list;
  let list: CallableAllowlist | null = null;
  if (file) {
    try {
      list = fromRaw(JSON.parse(fs.readFileSync(file, "utf8")) as RawAllowlist);
    } catch { /* unreadable: try the wasm, then the built-in copy */ }
  }
  if (!list) {
    const wasm = findProtoWasm(env);
    if (wasm) {
      try {
        list = fromRaw(protoTables(wasm).pluginCallable as RawAllowlist | null | undefined);
      } catch { /* an older or broken module: the built-in copy */ }
    }
  }
  cached = { file, list: list ?? BUILTIN_CALLABLE };
  return cached.list;
}

function findCallableFile(env: NodeJS.ProcessEnv): string | null {
  if (env.BATHYS_PLUGIN_CALLABLE) return env.BATHYS_PLUGIN_CALLABLE;
  let dir = path.dirname(fileURLToPath(import.meta.url));
  for (let i = 0; i < 8; i++) {
    const cand = path.join(dir, "crates", "bathys-steam", "plugin-callable.json");
    if (fs.existsSync(cand)) return cand;
    const parent = path.dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return null;
}

const containsCi = (hay: string, needle: string) => hay.toLowerCase().includes(needle.toLowerCase());

/** A read by the §7.2 name rule (callable.rs `is_read_only_name`), for the part of a method after the namespace. */
export const isReadName = (name: string) => READ_PREFIXES.some((p) => name.startsWith(p) && /[A-Z]/.test(name[p.length] ?? ""));

/** The kind a `Namespace.Method` name says it is (callable.rs `Kind::of`). */
export function kindOf(method: string): Kind {
  const name = method.slice(method.indexOf(".") + 1);
  return isReadName(name) ? "read" : method.includes(".") && name.startsWith("Register") ? "register" : "write";
}

/**
 * Why a `steam.call` method can never be called by a plugin, or null: high for the never-list,
 * host-internal methods no entry lists and credential-like names (probing), medium for writes and
 * registrations no entry lists (a listed write still needs the manifest's `steamWrites`).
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
  const kind = kindOf(method);
  if (NEVER_WRITES_IN.includes(ns) && kind === "write") return high(`a write in the ${ns} namespace, whose writes are never-listed`);
  if (kind === "register" && (ns === "Input" || NEVER_REGISTER_WORDS.some((x) => containsCi(name, x)))) return high("a registration that reports input, keyboard or text entry");
  if (ns === "System" && SYSTEM_POWER_WORDS.some((x) => containsCi(name, x))) return high("a power, format or reboot method");
  if (containsCi(method, OS_BRANCH_WORD)) return high("an OS-branch method");
  if (containsCi(method, "LaunchOption")) return high("a launch-option method (only hostd reads and writes launch options)");
  const listed = callableAllowlist().methods[method]?.kind === kind;
  if (HOST_INTERNAL_METHODS.includes(method) && !listed) return high("a host-internal method the shim uses only for hostd");
  const w = NEVER_WORDS.find((x) => containsCi(method, x));
  if (w) return high(`named like credential or account data ("${w}")`);
  if (kind !== "read" && !listed) return { severity: "medium", why: `a ${kind} no reviewed entry lists; it would change Steam's state or report it` };
  return null;
}

/** Why a `steam.store.get` store/path can never be read, or null (callable.rs `member_never`, plus the path syntax). */
export function neverStoreRead(store: string, p: string): string | null {
  if (store === NEVER_STORE) return "the security store is never readable";
  if (isHostInternalMember(store, p)) return "a store member the shim reads only for hostd";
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
