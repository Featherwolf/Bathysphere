// SPDX-License-Identifier: GPL-2.0-or-later
// The shim's copies of the §7.2 lists. hostd enforces the plugin-callable allowlist (the file
// compiled into hostd is crates/bathys-steam/plugin-callable.json); the shim checks again with the
// copy embedded in this bundle (a method's kind and a write's or registration's argument rules
// included), refuses the host-internal list to plugins unless an entry lists it, and applies the
// never-list words to every store path segment and every key it serialises.
import callable from "./plugin-callable.json";
import hostInternal from "./host-internal.json";
import never from "./never-list.json";

/** What a method does (§7.2): `^(Get|Is|Has|BIs|BHas|BCan)[A-Z]` reads, `Register*` registers, the rest write. */
export type Kind = "read" | "write" | "register";

/** One argument's rule: its type and an `enum`, a range or an anchored `pattern` (a boolean has none). */
export interface ArgRule {
  type: "integer" | "number" | "string" | "boolean" | "appid";
  enum?: unknown[];
  min?: number;
  max?: number;
  pattern?: string;
}

export interface CallableEntry {
  reason: string;
  since: string;
  permission: string;
  kind: Kind;
  plugins: string[];
  args?: ArgRule[];
}

export interface PluginCallable {
  schema: string;
  methods: Record<string, CallableEntry>;
  stores: Record<string, Record<string, CallableEntry>>;
}

export interface HostInternal {
  schema: string;
  methods: Record<string, { use: string }>;
  stores: Record<string, Record<string, { use: string }>>;
  globals: Record<string, { use: string }>;
}

export interface NeverList {
  words: string[];
  keyWords: string[];
  namespaces: string[];
  writesIn: string[];
  registerWords: string[];
  methods: string[];
  methodPrefixes: string[];
  systemPowerWords: string[];
  osBranchWord: string;
  readPrefixes: string[];
  forbiddenSegments: string[];
  neverStore: string;
}

export const PLUGIN_CALLABLE = callable as PluginCallable;
export const HOST_INTERNAL: HostInternal = hostInternal;
export const NEVER: NeverList = never;

const own = (o: object, k: string): boolean => Object.prototype.hasOwnProperty.call(o, k);

const WORDS = NEVER.words.map((w) => w.toLowerCase());
const KEY_WORDS = [...WORDS, ...NEVER.keyWords.map((w) => w.toLowerCase())];

/** The never-list word `name` contains (ASCII case-insensitively), if any. */
export function neverWord(name: string): string | undefined {
  const l = name.toLowerCase();
  return WORDS.find((w) => l.includes(w));
}

/** A store path segment or a key met while serialising that the never-list refuses (§7.2). */
export function neverKey(name: string): boolean {
  const l = name.toLowerCase();
  return KEY_WORDS.some((w) => l.includes(w));
}

/** `^(Get|Is|Has|BIs|BHas|BCan)[A-Z]` after the namespace (§7.2). */
export function isReadOnlyName(method: string): boolean {
  const dot = method.indexOf(".");
  if (dot < 1) return false;
  const m = method.slice(dot + 1);
  return NEVER.readPrefixes.some((p) => m.startsWith(p) && /^[A-Z]/.test(m.slice(p.length)));
}

/** The kind `method`'s name says it is. */
export function kindOf(method: string): Kind {
  return isReadOnlyName(method) ? "read" : /^[^.]+\.Register/.test(method) ? "register" : "write";
}

/** Why `method` can never be plugin-callable (the §7.2 rules a name can show), or undefined. */
export function methodNever(method: string): string | undefined {
  const dot = method.indexOf(".");
  if (dot < 1) return "not a Namespace.Method name";
  const ns = method.slice(0, dot);
  const m = method.slice(dot + 1);
  if (NEVER.namespaces.includes(ns)) return `${ns} namespace`;
  if (NEVER.methods.includes(method)) return "never-listed method";
  if (NEVER.methodPrefixes.some((p) => method.startsWith(p))) return "never-listed method prefix";
  if (NEVER.writesIn.includes(ns) && kindOf(method) === "write") return `write in ${ns}`;
  const ml = m.toLowerCase();
  if (kindOf(method) === "register" && (ns === "Input" || NEVER.registerWords.some((w) => ml.includes(w.toLowerCase())))) {
    return "registration that reports input";
  }
  if (ns === "System" && NEVER.systemPowerWords.some((w) => ml.includes(w.toLowerCase()))) return "System power method";
  if (method.toLowerCase().includes(NEVER.osBranchWord.toLowerCase())) return "OS-branch method";
  if (method.toLowerCase().includes("launchoption")) return "launch options";
  const w = neverWord(method);
  return w === undefined ? undefined : `name contains ${w}`;
}

/** Is `method` on the embedded plugin-callable allowlist as `kind` (and on no never rule)? */
export function isPluginCallable(method: string, kind?: Kind): boolean {
  const e = own(PLUGIN_CALLABLE.methods, method) ? PLUGIN_CALLABLE.methods[method] : undefined;
  return e !== undefined && (kind === undefined || e.kind === kind) && methodNever(method) === undefined;
}

/** Do `args` keep to the entry's argument rules (a read has none to keep)? */
export function argsAllowed(method: string, args: unknown[]): boolean {
  const e = PLUGIN_CALLABLE.methods[method];
  if (e === undefined || e.kind === "read") return e !== undefined;
  const rules = e.args ?? [];
  return args.every((v, i) => {
    const r = rules[i];
    if (r === undefined) return false;
    const typed =
      r.type === "appid"
        ? Number.isInteger(v) && (v as number) >= 1 && (v as number) <= 4294967295
        : r.type === "integer"
          ? Number.isInteger(v)
          : r.type === "number"
            ? typeof v === "number" && Number.isFinite(v)
            : typeof v === r.type;
    return (
      typed &&
      (r.enum === undefined || r.enum.includes(v)) &&
      (r.min === undefined || (v as number) >= r.min) &&
      (r.max === undefined || (v as number) <= r.max) &&
      (r.pattern === undefined || new RegExp(`^(?:${r.pattern})$`).test(v as string))
    );
  });
}

/** The allowlisted member paths of `store` that `path` equals or extends (segment-wise). */
export function storeEntriesFor(store: string, path: string): string[] {
  if (!own(PLUGIN_CALLABLE.stores, store)) return [];
  const members = PLUGIN_CALLABLE.stores[store] ?? {};
  return Object.keys(members).filter((m) => path === m || (path.startsWith(m) && path.charAt(m.length) === "."));
}

export function hasStoreEntries(store: string): boolean {
  return own(PLUGIN_CALLABLE.stores, store) && Object.keys(PLUGIN_CALLABLE.stores[store] ?? {}).length > 0;
}

/** `steam.store.get` path grammar (§5.3). */
export const STORE_PATH = /^[A-Za-z_$][A-Za-z0-9_$]*(\.[A-Za-z_$][A-Za-z0-9_$]*){0,7}$/;

export function isForbiddenSegment(seg: string): boolean {
  return NEVER.forbiddenSegments.includes(seg);
}
