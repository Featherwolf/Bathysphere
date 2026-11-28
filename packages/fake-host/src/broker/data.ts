// SPDX-License-Identifier: MIT
/**
 * Plugin data and reads (§5.3): `plugin.*`, `settings.get`, `events.subscribe`, `storage.*`,
 * `secrets.*`, `fs.*` (a real temp directory with the 50 MiB quota), `fs.home.*`, `fs.system.*`
 * (in-memory trees with hostd's path rules) and `toasts.show`.
 */
import { lstatSync, mkdirSync, readdirSync, readFileSync, renameSync, rmdirSync, statSync, unlinkSync, writeFileSync, appendFileSync, existsSync } from "node:fs";
import type { Stats } from "node:fs";
import { dirname, join } from "node:path";
import type { Json } from "@bathysphere/sdk";
import { byCodePoint, encodeBytes, fromBase64, inlineSize, jsonBytes, MAX_INLINE_BYTES, utf8, utf8Length } from "../rules.js";
import { PROTO_TABLES } from "../tables.js";
import type { MethodContext, MethodImpl } from "./broker.js";
import type { MemTree } from "./state.js";

const STORAGE_QUOTA = 1024 * 1024;
const SECRETS_QUOTA = 1024 * 1024;
const FILES_QUOTA = 50 * 1024 * 1024;
const READ_MAX = 512 * 1024;
const EVENT_PERMISSION = new Map<string, string | null>(PROTO_TABLES.events.map(([n, p]) => [n, p]));

type Enc = "utf8" | "base64";

/** Encodes `bytes` and applies the §5.2 inline payload rule. */
export function inline(ctx: MethodContext, bytes: Uint8Array, enc: Enc): string {
  const s = encodeBytes(bytes, enc);
  if (inlineSize(s) > MAX_INLINE_BYTES) ctx.fail("EQUOTA", "the result would be over the 768 KiB inline limit; read it in ranges");
  return s;
}

function filesPath(ctx: MethodContext, p: string): string {
  return join(ctx.state.filesDir, p);
}

/** Total bytes under `files/`. */
export function filesUsage(dir: string): number {
  let n = 0;
  const walk = (d: string): void => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      const p = join(d, e.name);
      if (e.isDirectory()) walk(p);
      else if (e.isFile()) n += statSync(p).size;
    }
  };
  if (existsSync(dir)) walk(dir);
  return n;
}

function statOrUndefined(p: string): Stats | undefined {
  try {
    return lstatSync(p);
  } catch {
    return undefined;
  }
}

/** Is any parent of `rel` under `files/` a regular file? */
function parentIsFile(root: string, rel: string): boolean {
  const segs = rel.split("/");
  for (let i = 1; i < segs.length; i++) {
    const st = statOrUndefined(join(root, ...segs.slice(0, i)));
    if (st && !st.isDirectory()) return true;
  }
  return false;
}

function memRead(ctx: MethodContext, tree: MemTree, path: string, maxBytes: number | undefined, enc: Enc, systemMode: boolean): string {
  const n = tree.resolve(path);
  if (n === "missing") ctx.fail("ENOENT", `${path} does not exist`);
  if (n === "symlink") ctx.fail("EPERM", `${path}: a symlink on the path`);
  if (n.kind !== "file") ctx.fail("EINVAL", `${path} is not a regular file`);
  if (systemMode && (n.mode & 0o004) === 0) ctx.fail("EPERM", `${path} is not world-readable`);
  if (n.bytes.length > READ_MAX) ctx.fail("EQUOTA", `${path} is over 512 KiB`);
  const bytes = maxBytes !== undefined ? n.bytes.subarray(0, Math.min(maxBytes, n.bytes.length)) : n.bytes;
  return inline(ctx, bytes, enc);
}

function memStat(ctx: MethodContext, tree: MemTree, path: string, systemMode: boolean): { dir: boolean; size: number; modifiedMs: number } {
  const n = tree.resolve(path);
  if (n === "missing") ctx.fail("ENOENT", `${path} does not exist`);
  if (n === "symlink") ctx.fail("EPERM", `${path}: a symlink on the path`);
  if (n.kind === "dir") return { dir: true, size: 0, modifiedMs: n.modifiedMs };
  if (n.kind !== "file") ctx.fail("EINVAL", `${path} is not a regular file`);
  if (systemMode && (n.mode & 0o004) === 0) ctx.fail("EPERM", `${path} is not world-readable`);
  if (n.bytes.length > READ_MAX) ctx.fail("EQUOTA", `${path} is over 512 KiB`);
  return { dir: false, size: n.bytes.length, modifiedMs: n.modifiedMs };
}

function declared(ctx: MethodContext, list: readonly string[] | undefined, path: string, what: string): void {
  if (!(list ?? []).includes(path)) ctx.fail("EPERM", `${path} is not one of the manifest's ${what} paths`);
}

export const dataMethods: Record<string, MethodImpl> = {
  "plugin.info": (_p, ctx) => ({
    id: ctx.host.manifest.id,
    version: ctx.host.manifest.version,
    dataDir: "(virtual)",
    layers: { ...ctx.host.layersOn },
  }),

  "plugin.asset.read": (p, ctx) => {
    const path = p.path as string;
    const readable = path.startsWith("assets/") || path.startsWith("i18n/") || ["README.md", "CHANGELOG.md", "LICENSE"].includes(path);
    if (!readable) ctx.fail("EPERM", `${path}: only assets/, i18n/, README.md, CHANGELOG.md and LICENSE are readable`);
    const full = join(ctx.state.pluginDir, path);
    const st = statOrUndefined(full) ?? ctx.fail("ENOENT", `${path} is not in the package`);
    if (!st.isFile()) ctx.fail("EINVAL", `${path} is not a file`);
    if (st.size > READ_MAX) ctx.fail("EQUOTA", `${path} is over 512 KiB`);
    return inline(ctx, new Uint8Array(readFileSync(full)), (p.encoding as Enc | undefined) ?? "utf8");
  },

  "settings.get": (_p, ctx) => ({ ...ctx.host.settings() }),

  "events.subscribe": (p, ctx) => {
    const names = p.names as string[];
    for (const n of names) {
      const perm = EVENT_PERMISSION.get(n);
      if (perm && !ctx.host.granted.has(perm)) ctx.fail("EPERM", `\`${n}\` needs permission \`${perm}\`, which is not granted`);
      if (n === "gamePage.opened" && !ctx.host.declared.l2) ctx.fail("EPERM", "`gamePage.opened` needs layer L2, which the plugin does not declare");
    }
    ctx.host.setSubscription([...new Set(names)]);
    return {};
  },

  "storage.get": (p, ctx) => {
    const v = ctx.state.storage.get(p.key as string);
    return v === undefined ? null : v;
  },
  "storage.set": (p, ctx) => {
    const key = p.key as string;
    const size = (k: string, v: Json) => utf8Length(k) + jsonBytes(v);
    let total = 0;
    for (const [k, v] of ctx.state.storage) if (k !== key) total += size(k, v);
    if (total + size(key, p.value as Json) > STORAGE_QUOTA) ctx.fail("EQUOTA", "storage is at most 1 MiB per plugin (keys and values as compact JSON)");
    ctx.state.storage.set(key, p.value as Json);
    return {};
  },
  "storage.delete": (p, ctx) => {
    ctx.state.storage.delete(p.key as string);
    return {};
  },
  "storage.keys": (_p, ctx) => [...ctx.state.storage.keys()].sort(byCodePoint),

  "secrets.get": (p, ctx) => ctx.state.secrets.get(p.key as string) ?? null,
  "secrets.set": (p, ctx) => {
    const key = p.key as string;
    let total = 0;
    for (const [k, v] of ctx.state.secrets) if (k !== key) total += utf8Length(v);
    if (total + utf8Length(p.value as string) > SECRETS_QUOTA) ctx.fail("EQUOTA", "secrets are at most 1 MiB per plugin");
    ctx.state.secrets.set(key, p.value as string);
    return {};
  },
  "secrets.delete": (p, ctx) => {
    ctx.state.secrets.delete(p.key as string);
    return {};
  },

  "fs.read": (p, ctx) => {
    const full = filesPath(ctx, p.path as string);
    const st = statOrUndefined(full) ?? ctx.fail("ENOENT", `${String(p.path)} does not exist`);
    if (st.isDirectory()) ctx.fail("EINVAL", `${String(p.path)} is a directory`);
    const all = new Uint8Array(readFileSync(full));
    const offset = (p.offset as number | undefined) ?? 0;
    if (offset >= all.length) return "";
    const end = p.length === undefined ? all.length : Math.min(all.length, offset + (p.length as number));
    return inline(ctx, all.subarray(offset, end), (p.encoding as Enc | undefined) ?? "utf8");
  },
  "fs.write": (p, ctx) => {
    const rel = p.path as string;
    const full = filesPath(ctx, rel);
    const bytes = (p.encoding as Enc | undefined) === "base64" ? (p.data === "" ? new Uint8Array(0) : fromBase64(p.data as string)) : utf8(p.data as string);
    const st = statOrUndefined(full);
    if (st?.isDirectory()) ctx.fail("EINVAL", `${rel} is a directory`);
    if (parentIsFile(ctx.state.filesDir, rel)) ctx.fail("EINVAL", `a parent of ${rel} is a file`);
    const used = filesUsage(ctx.state.filesDir);
    const after = p.append ? used + bytes.length : used - (st?.size ?? 0) + bytes.length;
    if (after > FILES_QUOTA) ctx.fail("EQUOTA", "files/ is at most 50 MiB per plugin");
    mkdirSync(dirname(full), { recursive: true });
    if (p.append) appendFileSync(full, bytes);
    else {
      const tmp = `${full}.bathys-tmp-${process.pid}`;
      writeFileSync(tmp, bytes, { flush: true });
      renameSync(tmp, full);
    }
    return {};
  },
  "fs.list": (p, ctx) => {
    const rel = (p.path as string | undefined) ?? "";
    const full = rel === "" ? ctx.state.filesDir : filesPath(ctx, rel);
    const st = statOrUndefined(full) ?? ctx.fail("ENOENT", `${rel || "files/"} does not exist`);
    if (!st.isDirectory()) ctx.fail("EINVAL", `${rel} is not a directory`);
    return readdirSync(full, { withFileTypes: true })
      .filter((e) => !e.name.includes(".bathys-tmp-"))
      .map((e) => ({ name: e.name, dir: e.isDirectory(), size: e.isDirectory() ? 0 : statSync(join(full, e.name)).size }))
      .sort((a, b) => byCodePoint(a.name, b.name));
  },
  "fs.delete": (p, ctx) => {
    const full = filesPath(ctx, p.path as string);
    const st = statOrUndefined(full) ?? ctx.fail("ENOENT", `${String(p.path)} does not exist`);
    if (st.isDirectory()) {
      if (readdirSync(full).length > 0) ctx.fail("EINVAL", `${String(p.path)} is a directory that is not empty`);
      rmdirSync(full);
    } else unlinkSync(full);
    return {};
  },
  "fs.stat": (p, ctx) => {
    const full = filesPath(ctx, p.path as string);
    const st = statOrUndefined(full) ?? ctx.fail("ENOENT", `${String(p.path)} does not exist`);
    return { dir: st.isDirectory(), size: st.isDirectory() ? 0 : st.size, modifiedMs: Math.floor(st.mtimeMs) };
  },

  "fs.home.read": (p, ctx) => {
    declared(ctx, ctx.host.manifest.homeRead, p.path as string, "homeRead");
    return memRead(ctx, ctx.state.home, p.path as string, p.maxBytes as number | undefined, (p.encoding as Enc | undefined) ?? "utf8", false);
  },
  "fs.home.stat": (p, ctx) => {
    declared(ctx, ctx.host.manifest.homeRead, p.path as string, "homeRead");
    return memStat(ctx, ctx.state.home, p.path as string, false);
  },
  "fs.system.read": (p, ctx) => {
    declared(ctx, ctx.host.manifest.systemRead, p.path as string, "systemRead");
    return memRead(ctx, ctx.state.systemFiles, p.path as string, p.maxBytes as number | undefined, (p.encoding as Enc | undefined) ?? "utf8", true);
  },
  "fs.system.stat": (p, ctx) => {
    declared(ctx, ctx.host.manifest.systemRead, p.path as string, "systemRead");
    return memStat(ctx, ctx.state.systemFiles, p.path as string, true);
  },

  "toasts.show": (p, ctx) => {
    const t: { title: string; body?: string; durationMs: number; at: number } = {
      title: p.title as string,
      durationMs: (p.durationMs as number | undefined) ?? 4000,
      at: ctx.host.clock.now(),
    };
    if (p.body !== undefined) t.body = p.body as string;
    ctx.state.toasts.push(t);
    return {};
  },
};
