// SPDX-License-Identifier: MIT
/**
 * The plugin-callable allowlist rules of §7.2, ported from `bathys_proto::callable`: what
 * `steam.call` and `steam.store.get` may name. The allowlist itself
 * (`crates/bathys-steam/plugin-callable.json`) and the L2 contract are fixtures
 * (`fixtures.steam.callable`, `fixtures.steam.contract`).
 */
import { PROTO_TABLES } from "./tables.js";

export const READ_PREFIXES = PROTO_TABLES.callable.readPrefixes;
export const NEVER_WORDS = PROTO_TABLES.callable.neverWords;
export const CORE_STORES = PROTO_TABLES.callable.coreStores;
const NEVER_NAMESPACES = ["Console", "Auth", "Messaging", "WebChat", "Parental"];
const NEVER_WRITES_IN = ["User", "Updates", "FamilySharing", "InstallFolder", "Downloads", "Settings"];
const NEVER_REGISTER_WORDS = ["Input", "Keyboard", "Mouse", "Touch", "Text"];
const NEVER_METHODS = [
  "User.GetLoginUsers",
  "Browser.OpenDevTools",
  "URL.ExecuteSteamURL",
  "Apps.AddShortcut",
  "Apps.RemoveShortcut",
  "Apps.SetAppLaunchOptions",
  "Apps.GetLaunchOptionsForApp",
  "Apps.CreateDesktopShortcutForApp",
  "Apps.InstallFlatpakAppAndCreateShortcut",
  "Apps.ClearCustomLogoPositionForApp",
  "Apps.SetCustomLogoPositionForApp",
];
const NEVER_METHOD_PREFIXES = ["Apps.SetShortcut", "RemotePlay.Install"];
const SYSTEM_POWER_WORDS = ["Shutdown", "Restart", "Reboot", "Suspend", "Format", "Power", "Sleep"];
/** `bathys_proto::callable::HOST_INTERNAL_METHODS`: the shim uses them for hostd; plugins name one only as a listed registration. */
export const HOST_INTERNAL_METHODS: readonly string[] = [
  "Apps.SetAppLaunchOptions",
  "Apps.ClearCustomLogoPositionForApp",
  "Apps.SetCustomLogoPositionForApp",
  "Apps.RegisterForAppDetails",
  "GameSessions.RegisterForAppLifetimeNotifications",
  "User.RegisterForPrepareForSystemSuspendProgress",
  "User.RegisterForResumeSuspendedGamesProgress",
];
/** `bathys_proto::callable::HOST_INTERNAL_STORES`: the store members the shim reads for hostd. */
export const HOST_INTERNAL_STORES: Readonly<Record<string, readonly string[]>> = {
  g_PopupManager: ["GetPopups", "GetName", "window.location", "window.navigation"],
  SteamUIStore: ["MainRunningAppID", "m_runningAppIDs"],
  appStore: ["GetAppOverviewByAppID", "allApps", "GetLocalizationForStoreTag", "GetVerticalCapsuleURLForApp"],
  collectionStore: ["GetCollection"],
};
const FORBIDDEN_SEGMENTS = ["__proto__", "prototype", "constructor"];

const containsCi = (hay: string, needle: string): boolean => hay.toLowerCase().includes(needle.toLowerCase());

export function neverWord(name: string): string | undefined {
  return NEVER_WORDS.find((w) => containsCi(name, w));
}

export function isJsIdent(s: string): boolean {
  return /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(s);
}

/** `steam.store.get` `path` syntax: ≤ 8 dotted identifiers, none of `__proto__`, `prototype`, `constructor`. */
export function checkStorePathSyntax(path: string): string | undefined {
  const segs = path.split(".");
  if (segs.length > 8) return "`path` has at most 8 segments";
  if (!segs.every(isJsIdent)) return "`path` must be dotted identifiers";
  if (segs.some((s) => FORBIDDEN_SEGMENTS.includes(s))) return "`path` must not name __proto__, prototype or constructor";
  return undefined;
}

export function isReadOnlyName(method: string): boolean {
  const dot = method.indexOf(".");
  if (dot < 0) return false;
  const m = method.slice(dot + 1);
  return READ_PREFIXES.some((p) => m.startsWith(p) && /^[A-Z]/.test(m.slice(p.length)));
}

/** What a method does (§7.2), as its name says: a read, a `Register*` registration, else a write. */
export type Kind = "read" | "write" | "register";

export function kindOf(method: string): Kind {
  return isReadOnlyName(method) ? "read" : /^[^.]+\.Register/.test(method) ? "register" : "write";
}

/** Why a method is never callable, or `undefined`. */
export function methodNever(method: string): string | undefined {
  const dot = method.indexOf(".");
  if (dot < 0) return undefined;
  const ns = method.slice(0, dot);
  const m = method.slice(dot + 1);
  if (NEVER_NAMESPACES.includes(ns)) return `\`${ns}.*\` is never callable`;
  if (NEVER_METHODS.includes(method)) return `\`${method}\` is never callable`;
  const prefix = NEVER_METHOD_PREFIXES.find((p) => method.startsWith(p));
  if (prefix) return `\`${prefix}*\` is never callable`;
  if (NEVER_WRITES_IN.includes(ns) && kindOf(method) === "write") return `writes in \`${ns}.*\` are never callable`;
  if (kindOf(method) === "register" && (ns === "Input" || NEVER_REGISTER_WORDS.some((w) => containsCi(m, w)))) {
    return "registrations that report input, keyboard or text entry are never callable";
  }
  if (ns === "System" && SYSTEM_POWER_WORDS.some((w) => containsCi(m, w))) return "System power, format and reboot methods are never callable";
  if (containsCi(method, "OSBranch")) return "OS-branch methods are never callable";
  if (containsCi(method, "LaunchOption")) return "launch options are read only by the host";
  const w = neverWord(method);
  return w ? `names containing \`${w}\` are never callable` : undefined;
}

/** Why a store key is never shown, or `undefined`. */
export function keyNever(name: string): string | undefined {
  const w = neverWord(name);
  if (w) return `names containing \`${w}\` are never callable`;
  return containsCi(name, "LaunchOption") ? "launch options are read only by the host" : undefined;
}

/** Is `path` of `store` a host-internal member (one of `HOST_INTERNAL_STORES`, or a path below one)? */
export function isHostInternalMember(store: string, path: string): boolean {
  const members = Object.hasOwn(HOST_INTERNAL_STORES, store) ? HOST_INTERNAL_STORES[store]! : [];
  return members.some((m) => path === m || path.startsWith(m + "."));
}

export function memberNever(store: string, path: string): string | undefined {
  if (store === "securitystore") return "`securitystore` is never listed";
  const w = neverWord(store);
  if (w) return `names containing \`${w}\` are never callable`;
  if (isHostInternalMember(store, path)) return "host-internal; plugins cannot name it";
  for (const seg of path.split(".")) {
    const r = keyNever(seg);
    if (r) return r;
  }
  return undefined;
}

/** One argument's rule (§7.2): its type and an `enum`, a range or an anchored `pattern` (a boolean has none). */
export interface ArgRule {
  type: "integer" | "number" | "string" | "boolean" | "appid";
  enum?: unknown[];
  min?: number;
  max?: number;
  pattern?: string;
}

/** Does `v` keep to `rule`? */
export function argAllowed(rule: ArgRule, v: unknown): boolean {
  const typed =
    rule.type === "appid"
      ? Number.isInteger(v) && (v as number) >= 1 && (v as number) <= 4294967295
      : rule.type === "integer"
        ? Number.isInteger(v)
        : rule.type === "number"
          ? Number.isFinite(v)
          : typeof v === rule.type;
  return (
    typed &&
    (rule.enum === undefined || rule.enum.includes(v)) &&
    (rule.min === undefined || (v as number) >= rule.min) &&
    (rule.max === undefined || (v as number) <= rule.max) &&
    (rule.pattern === undefined || new RegExp(`^(?:${rule.pattern})$`).test(v as string))
  );
}

/** `bathysphere.plugin-callable/1`. `kind` defaults to what the name says; `args` rules a write's or registration's arguments. */
export interface PluginCallable {
  schema?: string;
  methods: Record<string, { reason?: string; since?: string; permission: string; kind?: Kind; plugins?: string[]; args?: ArgRule[] }>;
  stores: Record<string, Record<string, { reason?: string; since?: string; permission: string }>>;
}

/**
 * Serialise a Steam value the way the shim does (§5.3): own properties only, functions and
 * `undefined` as `null`, never-list keys left out, depth ≤ 8 (deeper as `null`), cycles as `null`,
 * at most 20,000 values and 256 KiB (else `EQUOTA`).
 */
export function serialiseSteamValue(v: unknown): { ok: true; value: unknown } | { ok: false; message: string } {
  let visited = 0;
  const seen = new Set<object>();
  const walk = (x: unknown, depth: number): unknown => {
    visited++;
    if (visited > 20_000) throw new RangeError("visited more than 20,000 values");
    if (x === undefined || typeof x === "function" || typeof x === "symbol") return null;
    if (typeof x === "bigint") return null;
    if (typeof x === "number") return Number.isFinite(x) ? x : null;
    if (x === null || typeof x !== "object") return x;
    if (seen.has(x) || depth >= 8) return null;
    seen.add(x);
    try {
      if (Array.isArray(x)) return x.map((y) => walk(y, depth + 1));
      const out: Record<string, unknown> = {};
      for (const k of Object.keys(x)) {
        if (keyNever(k)) continue;
        out[k] = walk((x as Record<string, unknown>)[k], depth + 1);
      }
      return out;
    } finally {
      seen.delete(x);
    }
  };
  try {
    const value = walk(v, 0);
    const size = Buffer.byteLength(JSON.stringify(value) ?? "null");
    if (size > 256 * 1024) return { ok: false, message: "the result is over 256 KiB" };
    return { ok: true, value };
  } catch (e) {
    return { ok: false, message: (e as Error).message };
  }
}
