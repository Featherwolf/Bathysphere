// SPDX-License-Identifier: MIT
/**
 * Steam methods (§5.3, §7.2): the library (`steam.apps.*`), launch options (hostd's parser and
 * rewriter, `../launch-options.ts`), game files (in-memory trees with hostd's path rules), the
 * user, artwork, and the L2 allowlisted `steam.call` / `steam.store.get`.
 */
import { readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { argAllowed, kindOf, memberNever, methodNever, serialiseSteamValue } from "../callable.js";
import { applyLaunchOptions, getLaunchOptions } from "../launch-options.js";
import { encodeBytes, inlineSize, MAX_INLINE_BYTES } from "../rules.js";
import type { MethodContext, MethodImpl } from "./broker.js";
import type { AppState, MemNode, MemTree } from "./state.js";

function app(ctx: MethodContext, appid: number): AppState {
  const a = ctx.state.apps.get(appid);
  if (!a || (a.isShortcut && !ctx.host.granted.has("steam.shortcuts.read") && ctx.method === "steam.apps.list")) {
    return ctx.fail("ENOENT", `Steam does not know app ${appid} on this device`);
  }
  return a;
}

function notShortcut(ctx: MethodContext, a: AppState): void {
  if (a.isShortcut) ctx.fail("EPERM", `app ${a.appid} is a non-Steam shortcut`);
}

/** `bathys_proto::rpc::broker::glob_matches`: `*` and `?`, ASCII case-insensitive. */
export function globMatches(glob: string, name: string): boolean {
  const g = [...glob].map((c) => c.toLowerCase());
  const n = [...name].map((c) => c.toLowerCase());
  let gi = 0;
  let ni = 0;
  let star = -1;
  let mark = 0;
  while (ni < n.length) {
    if (gi < g.length && (g[gi] === "?" || g[gi] === n[ni])) {
      gi++;
      ni++;
    } else if (gi < g.length && g[gi] === "*") {
      star = gi;
      mark = ni;
      gi++;
    } else if (star >= 0) {
      gi = star + 1;
      mark++;
      ni = mark;
    } else return false;
  }
  while (gi < g.length && g[gi] === "*") gi++;
  return gi === g.length;
}

/** Under `root: "prefix"`: at or below `drive_c/users/`, or a registry file at the prefix root. */
export function prefixDenied(p: string): boolean {
  const l = p.toLowerCase();
  return l === "drive_c/users" || l.startsWith("drive_c/users/") || ["user.reg", "userdef.reg", "system.reg"].includes(l);
}

function root(ctx: MethodContext, p: Record<string, unknown>): { tree: MemTree; prefix: boolean; a: AppState } {
  const a = ctx.state.apps.get(p.appid as number);
  if (!a) return ctx.fail("ENOENT", `Steam does not know app ${String(p.appid)} on this device`);
  const prefix = p.root === "prefix";
  if (!prefix && a.isShortcut) ctx.fail("ENOTSUP", "a non-Steam shortcut has no install root");
  const exists = prefix ? a.files?.prefix !== undefined : a.installed;
  if (!exists) ctx.fail("ENOENT", `app ${a.appid} has no ${prefix ? "compatdata prefix" : "install directory"} on this device`);
  return { tree: prefix ? a.tree.prefix : a.tree.install, prefix, a };
}

function gameNode(ctx: MethodContext, p: Record<string, unknown>): { node: MemNode; a: AppState } {
  const { tree, prefix, a } = root(ctx, p);
  const path = p.path as string;
  if (prefix && prefixDenied(path)) ctx.fail("EPERM", `${path}: the prefix's users folder and registry files are never readable`);
  const n = tree.resolve(path);
  if (n === "missing") return ctx.fail("ENOENT", `${path} does not exist`);
  if (n === "symlink") return ctx.fail("EPERM", `${path}: a symlink on the path`);
  return { node: n, a };
}

/** The PE `VS_FIXEDFILEINFO` versions of `bytes` (first 16 MiB), or `null`. */
export function peFileVersion(bytes: Uint8Array): { fileVersion: string; productVersion: string } | null {
  if (bytes.length < 64 || bytes[0] !== 0x4d || bytes[1] !== 0x5a) return null;
  const b = bytes.subarray(0, Math.min(bytes.length, 16 * 1024 * 1024));
  const dv = new DataView(b.buffer, b.byteOffset, b.byteLength);
  const peOff = dv.getUint32(0x3c, true);
  if (peOff + 4 > b.length || dv.getUint32(peOff, true) !== 0x00004550) return null;
  for (let i = 0; i + 52 <= b.length; i += 4) {
    if (dv.getUint32(i, true) !== 0xfeef04bd) continue;
    const ver = (ms: number, ls: number) => `${ms >>> 16}.${ms & 0xffff}.${ls >>> 16}.${ls & 0xffff}`;
    return {
      fileVersion: ver(dv.getUint32(i + 8, true), dv.getUint32(i + 12, true)),
      productVersion: ver(dv.getUint32(i + 16, true), dv.getUint32(i + 20, true)),
    };
  }
  return null;
}

function requireL2(ctx: MethodContext, what: string): void {
  if (!ctx.host.layersOn.l2) ctx.fail("ENOTSUP", `${what} needs L2 (the shim), which is off or unhealthy on this device`);
}

function isImage(bytes: Uint8Array): boolean {
  const png = bytes.length >= 8 && bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47;
  const jpg = bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff;
  return png || jpg;
}

export const steamMethods: Record<string, MethodImpl> = {
  "steam.apps.list": (p, ctx) => {
    const shortcuts = ctx.host.granted.has("steam.shortcuts.read");
    return [...ctx.state.apps.values()]
      .filter((a) => (shortcuts || !a.isShortcut) && (!p.installedOnly || a.installed))
      .sort((a, b) => a.appid - b.appid)
      .map((a) => {
        const e: Record<string, unknown> = { appid: a.appid, name: a.name, installed: a.isShortcut ? true : a.installed };
        if (a.sizeOnDisk !== undefined) e.sizeOnDisk = a.sizeOnDisk;
        if (a.lastPlayed !== undefined) e.lastPlayed = a.lastPlayed;
        if (a.playtimeMinutes !== undefined) e.playtimeMinutes = a.playtimeMinutes;
        return e;
      });
  },
  "steam.apps.library": (p, ctx) => {
    requireL2(ctx, "the library");
    const games = [...ctx.state.apps.values()].filter((a) => !a.isShortcut && a.appid > ((p.after as number | undefined) ?? 0)).sort((a, b) => a.appid - b.appid);
    const page = games.slice(0, 500).map((a) => {
      const l = a.library ?? {};
      const e: Record<string, unknown> = { appid: a.appid, name: a.name, installed: a.installed, tags: l.tags ?? [], deck: l.deck ?? 0, vrOnly: !!l.vrOnly, shared: !!l.shared, hidden: !!l.hidden };
      for (const [k, v] of Object.entries({ reviewPct: l.reviewPct, added: l.added, lastPlayed: a.lastPlayed, playtimeMinutes: a.playtimeMinutes, cover: l.cover })) if (v !== undefined) e[k] = v;
      return e;
    });
    const tagNames = Object.fromEntries(page.flatMap((g) => g.tags as number[]).filter((t) => ctx.state.tagNames[t] !== undefined).map((t) => [String(t), ctx.state.tagNames[t]!]));
    return { games: page, tagNames, ...(games.length > 500 && { next: page[499]!.appid }) };
  },
  "steam.home.suggest": (p, ctx) => {
    const a = app(ctx, p.appid as number);
    if (a.isShortcut) return ctx.fail("ENOENT", `app ${a.appid} is not a game of this library`);
    ctx.state.homeSuggestion = { appid: a.appid, text: p.text as string };
    return {};
  },
  "steam.home.clear": (_p, ctx) => {
    ctx.state.homeSuggestion = null;
    return {};
  },
  "steam.apps.details": (p, ctx) => {
    const a = app(ctx, p.appid as number);
    const d: Record<string, unknown> = { appid: a.appid, name: a.name, installed: a.installed, isShortcut: a.isShortcut };
    if (a.installDir !== undefined) d.installDir = a.installDir;
    if (a.sizeOnDisk !== undefined) d.sizeOnDisk = a.sizeOnDisk;
    if (a.buildId !== undefined) d.buildId = a.buildId;
    if (a.lastUpdated !== undefined) d.lastUpdated = a.lastUpdated;
    if (a.compatTool !== undefined) d.compatTool = a.compatTool;
    if (a.isShortcut && a.shortcut && ctx.host.granted.has("steam.shortcuts.read")) d.shortcut = a.shortcut;
    return d;
  },
  "steam.apps.current": (_p, ctx) => {
    const cur = ctx.state.current;
    const a = cur === null ? undefined : ctx.state.apps.get(cur);
    return a ? { appid: a.appid, name: a.name } : null;
  },
  "steam.apps.launch": (p, ctx) => {
    const a = app(ctx, p.appid as number);
    notShortcut(ctx, a);
    // The broker checked and consumed the user activation before the rate limits ran (§5.3).
    ctx.state.launched.push(a.appid);
    return {};
  },
  "steam.apps.launchOptions.get": (p, ctx) => {
    const a = app(ctx, p.appid as number);
    notShortcut(ctx, a);
    return getLaunchOptions(a.launchOptions, ctx.host.manifest.launchOptions ?? {}, !ctx.host.layersOn.l2 && ctx.state.clientRunning);
  },
  "steam.apps.launchOptions.set": (p, ctx) => {
    const a = app(ctx, p.appid as number);
    notShortcut(ctx, a);
    requireL2(ctx, "steam.apps.launchOptions.set");
    if (ctx.state.running.includes(a.appid)) ctx.fail("EBUSY", `app ${a.appid} is running; its launch options cannot change now`);
    const text = applyLaunchOptions(
      a.launchOptions,
      ctx.host.manifest.launchOptions ?? {},
      (p.vars as Record<string, string | null> | undefined) ?? {},
      (p.args as { add?: string[]; remove?: string[] } | undefined) ?? {},
    );
    a.launchOptions = text;
    return { text };
  },

  "steam.gamefiles.find": (p, ctx) => {
    const { tree, prefix } = root(ctx, p);
    const names = p.names as string[];
    const depth = (p.depth as number | undefined) ?? 10;
    const max = (p.max as number | undefined) ?? 20_000;
    let visited = 0;
    let truncated = false;
    const files: Array<{ path: string; size: number }> = [];
    const walk = (dir: string, level: number): void => {
      for (const [name, node] of tree.children(dir)) {
        if (visited >= max) {
          truncated = true;
          return;
        }
        visited++;
        const path = dir === "" ? name : `${dir}/${name}`;
        if (prefix && prefixDenied(path)) continue;
        if (node.kind === "symlink") continue;
        if (node.kind === "dir") {
          if (level < depth) walk(path, level + 1);
          if (truncated) return;
        } else if (names.some((g) => globMatches(g, name))) files.push({ path, size: node.bytes.length });
      }
    };
    walk("", 1);
    files.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
    return { files, truncated };
  },
  "steam.gamefiles.stat": (p, ctx) => {
    const { node } = gameNode(ctx, p);
    if (node.kind === "dir") return { dir: true, size: 0, modifiedMs: node.modifiedMs };
    if (node.kind !== "file") return ctx.fail("EINVAL", "not a regular file");
    return { dir: false, size: node.bytes.length, modifiedMs: node.modifiedMs };
  },
  "steam.gamefiles.read": (p, ctx) => {
    const { node } = gameNode(ctx, p);
    if (node.kind !== "file") return ctx.fail("EINVAL", `${String(p.path)} is not a regular file`);
    const size = node.bytes.length;
    const maxBytes = (p.maxBytes as number | undefined) ?? 256 * 1024;
    const offset = p.fromEnd ? Math.max(0, size - maxBytes) : Math.min((p.offset as number | undefined) ?? 0, size);
    const encoding = (p.encoding as "utf8" | "base64" | undefined) ?? "utf8";
    const data = encodeBytes(node.bytes.subarray(offset, Math.min(size, offset + maxBytes)), encoding);
    if (inlineSize(data) > MAX_INLINE_BYTES) ctx.fail("EQUOTA", "the result would be over the 768 KiB inline limit");
    return { data, encoding, offset, size };
  },
  "steam.gamefiles.fileVersion": (p, ctx) => {
    const { node, a } = gameNode(ctx, p);
    if (node.kind !== "file") return ctx.fail("EINVAL", `${String(p.path)} is not a regular file`);
    const given = a.fileVersions?.[p.path as string];
    if (given !== undefined) return given;
    return peFileVersion(node.bytes);
  },
  "steam.user.current": (_p, ctx) => ctx.state.user,
  /** Steam's texts: a few of its English ones. */
  "steam.texts.get": (p) => ({
    texts: Object.fromEntries(Object.entries({ Generic_Close: "Close", Settings_Bluetooth_Devices: "Devices" }).filter(([k]) => (p.keys as string[]).includes(k))),
  }),
  "steam.artwork.set": (p, ctx) => {
    const a = app(ctx, p.appid as number);
    const path = p.path as string;
    let full: string;
    if (path.startsWith("asset:")) full = join(ctx.state.pluginDir, path.slice("asset:".length));
    else {
      if (!ctx.host.granted.has("files.plugin")) ctx.fail("EPERM", "artwork from files/ needs permission `files.plugin`");
      full = join(ctx.state.filesDir, path);
    }
    let size: number;
    try {
      const st = statSync(full);
      if (!st.isFile()) return ctx.fail("EINVAL", `${path} is not a file`);
      size = st.size;
    } catch (e) {
      if ((e as { code?: string }).code === "ENOENT") return ctx.fail("ENOENT", `${path} does not exist`);
      throw e;
    }
    if (size > 10 * 1024 * 1024) ctx.fail("EQUOTA", `${path} is over 10 MiB`);
    const bytes = new Uint8Array(readFileSync(full));
    if (!isImage(bytes)) ctx.fail("EINVAL", `${path} is not a PNG or JPEG image (the media worker refuses it)`);
    ctx.state.artwork.set(`${a.appid}:${String(p.kind)}`, { source: path, bytes });
    return {};
  },
  "steam.artwork.reset": (p, ctx) => {
    const a = app(ctx, p.appid as number);
    ctx.state.artwork.delete(`${a.appid}:${String(p.kind)}`);
    return {};
  },

  "steam.storage.usage": (p, ctx) => ({ apps: [...(ctx.state.steamStorage[p.kind as "shaderCache" | "compatData"] ?? [])].sort((a, b) => b.bytes - a.bytes) }),
  "steam.storage.clear": async (p, ctx) => {
    const list = ctx.state.steamStorage[p.kind as "shaderCache" | "compatData"];
    const ids = p.appids as number[];
    const found = ids.map((a) => list.find((s: { appid: number }) => s.appid === a) ?? ctx.fail("ENOENT", `app ${a} has no folder there`));
    const bytes = found.reduce((n, s) => n + s.bytes, 0);
    const yes = await ctx.host.openDialog({ kind: "confirm", title: p.kind === "shaderCache" ? "Delete shader cache?" : "Delete game data?", body: `${bytes} bytes`, ok: "Delete", destructive: true });
    if (yes !== true) return { appids: [], bytes: 0 };
    ctx.state.steamStorage[p.kind as "shaderCache" | "compatData"] = list.filter((s) => !ids.includes(s.appid));
    return { appids: ids, bytes };
  },
  "steam.movies.set": (p, ctx) => {
    const path = p.path as string;
    if (path.startsWith("decky/runtime/")) return ctx.fail("ENOTSUP", "the fake host has no Decky backend dir");
    let full: string;
    if (path.startsWith("asset:")) full = join(ctx.state.pluginDir, path.slice("asset:".length));
    else {
      if (!ctx.host.granted.has("files.plugin")) ctx.fail("EPERM", "a movie from files/ needs permission `files.plugin`");
      full = join(ctx.state.filesDir, path);
    }
    let bytes: Uint8Array;
    try {
      bytes = new Uint8Array(readFileSync(full));
    } catch {
      return ctx.fail("ENOENT", `${path} does not exist`);
    }
    if (bytes.length > 50 * 1024 * 1024) ctx.fail("EQUOTA", `${path} is over 50 MiB`);
    if (!(bytes[0] === 0x1a && bytes[1] === 0x45 && bytes[2] === 0xdf && bytes[3] === 0xa3)) ctx.fail("EINVAL", `${path} is not a webm video`);
    ctx.state.movies.set(p.movie as string, path);
    return {};
  },
  "steam.movies.reset": (p, ctx) => {
    ctx.state.movies.delete(p.movie as string);
    return {};
  },

  "steam.call": async (p, ctx) => {
    requireL2(ctx, "steam.call");
    const method = p.method as string;
    const never = methodNever(method);
    if (never) ctx.fail("EPERM", never);
    const entry = ctx.state.callable.methods[method];
    if (!entry) return ctx.fail("EPERM", `\`${method}\` is not on the plugin-callable allowlist`);
    const kind = entry.kind ?? kindOf(method);
    const declared = (ctx.host.manifest.steamWrites ?? []).find((w) => w.method === method);
    if (kind === "write" && !declared) ctx.fail("EPERM", `\`${method}\` is not in the manifest's steamWrites`);
    if (!ctx.host.granted.has(entry.permission)) ctx.fail("EPERM", `\`${method}\` needs permission \`${entry.permission}\`, which is not granted`);
    const arity = ctx.state.contract[method];
    if (arity === undefined) return ctx.fail("ENOTSUP", `\`${method}\` is not in the contract of this Steam build`);
    const args = (p.args as unknown[] | undefined) ?? [];
    // A registration's callback is its last argument, which the shim adds.
    const want = arity - Number(kind === "register");
    if (args.length !== want) ctx.fail("EINVAL", `\`${method}\` takes ${want} argument${want === 1 ? "" : "s"}, not ${args.length}`);
    if (kind !== "read" && !args.every((v, i) => entry.args?.[i] !== undefined && argAllowed(entry.args[i]!, v))) {
      ctx.fail("EINVAL", `an argument of \`${method}\` is not a value it allows`);
    }
    if (kind === "write" && !declared?.background && !ctx.host.anySurfaceOpen() && !ctx.host.hasActivation("steam.call", 2000)) {
      ctx.fail("EPERM", "a Steam write runs while the plugin is open or right after a press of it (or with steamWrites `background`)");
    }
    if (kind === "register") {
      const handle = ++ctx.state.lastRegistration;
      ctx.state.registrations.set(handle, { method, args });
      return { handle };
    }
    const answer = ctx.state.steamCalls[method];
    let v: unknown;
    try {
      v = typeof answer === "function" ? await (answer as (...a: unknown[]) => unknown)(...args) : answer;
    } catch (e) {
      return ctx.fail("EINTERNAL", `Steam threw: ${e instanceof Error ? e.message : String(e)}`);
    }
    const s = serialiseSteamValue(v);
    if (!s.ok) return ctx.fail("EQUOTA", s.message);
    return s.value;
  },
  "steam.unregister": (p, ctx) => {
    requireL2(ctx, "steam.unregister");
    ctx.state.registrations.delete(p.handle as number);
    return {};
  },
  "steam.store.get": (p, ctx) => {
    requireL2(ctx, "steam.store.get");
    const store = p.store as string;
    const path = p.path as string;
    const never = memberNever(store, path);
    if (never) ctx.fail("EPERM", never);
    const members = ctx.state.callable.stores[store];
    if (!members) return ctx.fail("EPERM", `store \`${store}\` is not on the plugin-callable allowlist`);
    const entry = Object.entries(members).find(([m]) => path === m || path.startsWith(`${m}.`));
    if (!entry) return ctx.fail("EPERM", `\`${store}.${path}\` is not an allowlisted member`);
    if (!ctx.host.granted.has(entry[1].permission)) ctx.fail("EPERM", `\`${store}.${entry[0]}\` needs permission \`${entry[1].permission}\`, which is not granted`);
    let v: unknown = ctx.state.stores[store];
    for (const seg of path.split(".")) {
      if (v === null || typeof v !== "object" || !Object.prototype.hasOwnProperty.call(v, seg)) {
        v = typeof v === "string" && seg === "length" ? v.length : null;
        if (v === null) break;
        continue;
      }
      v = (v as Record<string, unknown>)[seg];
    }
    const s = serialiseSteamValue(v);
    if (!s.ok) return ctx.fail("EQUOTA", s.message);
    return s.value;
  },
};
