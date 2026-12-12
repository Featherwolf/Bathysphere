// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// L3 anchor packs (`bathysphere.l3-anchors/1`, packages/shim-l3/anchors/README.md): strict
// validation, the same rules compat-ci enforces (tools/compat-ci/bathys_compat/anchors.py), and
// the choice of the pack that applies to the running client. A pack is data: nothing in it is
// ever evaluated or compiled into a regular expression.
import { cssModuleClass } from "./xxh64";
import { isObject } from "./util";

export const PACK_SCHEMA = "bathysphere.l3-anchors/1";
export const ERAS = ["webpack", "vite"] as const;
export type Era = (typeof ERAS)[number];
export const KINDS = ["module", "component", "export", "cssClass", "route", "domAnchor"] as const;
export type Kind = (typeof KINDS)[number];
export const STANDARD_POINTS = ["quickAccessTab", "gamePageSection", "libraryContextMenu", "themes"] as const;
export const COMPONENT_TYPES = ["function", "class", "expr"] as const;

export interface MarkerFind {
  strings?: string[];
  contains?: string[];
  props?: string[];
  notStrings?: string[];
  notProps?: string[];
}
export interface ComponentFind extends MarkerFind {
  in?: string;
  types?: ("function" | "class" | "expr")[];
}
export interface ExportFind {
  in?: string;
  type: "class" | "object";
  members: string[];
  notMembers?: string[];
  strings?: string[];
  props?: string[];
}
export type CssFind =
  | { via: "classMap"; keys: string[]; notKeys?: string[]; key?: string }
  | { via: "cssModule"; file: string; name: string; value: string }
  | { via: "global"; name: string };
export interface RouteFind {
  path: string;
}
export interface DomAnchorFind {
  component: string;
  prop: string;
  place: "before" | "after" | "prepend" | "append";
}

interface LookupBase {
  id: string;
  description: string;
  eras: Era[];
  cardinality: "one";
}
export type Lookup =
  | (LookupBase & { kind: "module"; find: MarkerFind })
  | (LookupBase & { kind: "component"; reach: "module" | "live"; find: ComponentFind })
  | (LookupBase & { kind: "export"; reach: "module" | "live"; find: ExportFind })
  | (LookupBase & { kind: "cssClass"; find: CssFind })
  | (LookupBase & { kind: "route"; find: RouteFind })
  | (LookupBase & { kind: "domAnchor"; find: DomAnchorFind });

export interface Pack {
  $schema?: string;
  schema: typeof PACK_SCHEMA;
  id: string;
  version: number;
  appliesTo: { bundler: Era; minClstamp?: string; maxClstamp?: string };
  description: string;
  verified?: { clstamp: string; commit: string; date: string }[];
  points: Record<string, { description: string; lookups: string[] }>;
  lookups: Lookup[];
}

export class PackError extends Error {}

const RE_ID = /^[a-z][A-Za-z0-9]*(?:\.[a-z][A-Za-z0-9]*)*$/;
const RE_PACK_ID = /^[a-z0-9][a-z0-9.-]{0,63}$/;
const RE_POINT = /^[a-z][A-Za-z0-9]{0,63}$/;
const RE_IDENT = /^[A-Za-z_$][\w$]{0,199}$/;
const RE_CLSTAMP = /^[0-9]{1,12}$/;
const RE_STYLE = /^(?:\.\.\/)?[A-Za-z0-9_.~-]+(?:\/[A-Za-z0-9_.~-]+)*\.module\.scss$/;
const RE_CLASS = /^-?[_A-Za-z][_A-Za-z0-9-]{0,199}$/;
const RE_ROUTE = /^\/[\x21-\x7e]{0,199}$/;
const RE_COMMIT = /^[0-9a-f]{40}$/;
const LONE = /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/;

const TOP_KEYS = ["$schema", "schema", "id", "version", "appliesTo", "description", "verified", "points", "lookups"];
const TOP_REQUIRED = ["schema", "id", "version", "appliesTo", "description", "points", "lookups"];
const LOOKUP_KEYS = ["id", "description", "kind", "eras", "cardinality", "reach", "find"];
const LOOKUP_REQUIRED = ["id", "description", "kind", "eras", "cardinality", "find"];
const MARKER_KEYS = ["strings", "contains", "props", "notStrings", "notProps"];
const FIND_KEYS: Record<string, string[]> = {
  module: MARKER_KEYS,
  component: [...MARKER_KEYS, "in", "types"],
  export: ["in", "type", "members", "notMembers", "strings", "props"],
  "cssClass:classMap": ["via", "keys", "notKeys", "key"],
  "cssClass:cssModule": ["via", "file", "name", "value"],
  "cssClass:global": ["via", "name"],
  route: ["path"],
  domAnchor: ["component", "prop", "place"],
};
const REACH: Record<Kind, readonly string[] | null> = {
  module: null,
  component: ["module", "live"],
  export: ["module", "live"],
  cssClass: null,
  route: null,
  domAnchor: null,
};

/** Characters, counted the way compat-ci counts them (Python `len`: code points). */
const cps = (s: string): number => [...s].length;

function str(v: unknown, where: string, maxLen = 200, minLen = 1): string {
  if (typeof v !== "string" || cps(v) < minLen || cps(v) > maxLen) {
    throw new PackError(`${where}: must be a string of ${minLen}..${maxLen} characters`);
  }
  if (LONE.test(v)) throw new PackError(`${where}: lone surrogate`);
  return v;
}

function strList(v: unknown, where: string, rx?: RegExp, minItems = 0, maxLen = 200): string[] {
  if (!Array.isArray(v) || v.length < minItems || v.length > 64) {
    throw new PackError(`${where}: must be a list of ${minItems}..64 strings`);
  }
  v.forEach((x, i) => {
    str(x, `${where}[${i}]`, maxLen);
    if (rx && !rx.test(x as string)) throw new PackError(`${where}[${i}]: ${JSON.stringify(x)} is not allowed here`);
  });
  if (new Set(v).size !== v.length) throw new PackError(`${where}: duplicate entries`);
  return v as string[];
}

function keysOf(obj: unknown, allowed: string[], required: string[], where: string): Record<string, unknown> {
  if (!isObject(obj)) throw new PackError(`${where}: must be an object`);
  const extra = Object.keys(obj).filter((k) => !allowed.includes(k)).sort();
  if (extra.length) throw new PackError(`${where}: unknown field(s) ${extra.join(", ")}`);
  const missing = required.filter((k) => !Object.prototype.hasOwnProperty.call(obj, k)).sort();
  if (missing.length) throw new PackError(`${where}: missing field(s) ${missing.join(", ")}`);
  return obj;
}

function findShape(lk: Record<string, unknown>): string {
  const k = lk["kind"];
  if (k === "cssClass") {
    const f = lk["find"];
    return `cssClass:${isObject(f) ? String(f["via"]) : "undefined"}`;
  }
  return String(k);
}

function validateFind(lk: Record<string, unknown>, where: string): void {
  const kind = lk["kind"] as Kind;
  const shape = findShape(lk);
  const allowed = FIND_KEYS[shape];
  if (!allowed) throw new PackError(`${where}.find.via: must be classMap, cssModule or global`);
  const f = keysOf(lk["find"], allowed, [], `${where}.find`);
  if (kind === "module" || kind === "component") {
    let pos = 0;
    for (const key of ["strings", "contains", "notStrings", "props", "notProps"]) {
      if (key in f) {
        const rx = key === "props" || key === "notProps" ? RE_IDENT : undefined;
        const n = strList(f[key], `${where}.find.${key}`, rx, 1).length;
        if (key === "strings" || key === "contains" || key === "props") pos += n;
      }
    }
    if ("in" in f) str(f["in"], `${where}.find.in`, 80);
    if (pos === 0) throw new PackError(`${where}.find: needs at least one of strings, contains, props`);
    if (kind === "component" && "types" in f) {
      for (const t of strList(f["types"], `${where}.find.types`, undefined, 1)) {
        if (!(COMPONENT_TYPES as readonly string[]).includes(t)) {
          throw new PackError(`${where}.find.types: ${JSON.stringify(t)} is not one of ${COMPONENT_TYPES.join(", ")}`);
        }
      }
    }
  } else if (kind === "export") {
    if (f["type"] !== "class" && f["type"] !== "object") throw new PackError(`${where}.find.type: must be class or object`);
    strList(f["members"], `${where}.find.members`, RE_IDENT, 1);
    for (const key of ["notMembers", "props"]) if (key in f) strList(f[key], `${where}.find.${key}`, RE_IDENT, 1);
    if ("strings" in f) strList(f["strings"], `${where}.find.strings`, undefined, 1);
    if ("in" in f) str(f["in"], `${where}.find.in`, 80);
  } else if (kind === "cssClass") {
    const via = f["via"];
    if (via === "classMap") {
      const ks = strList(f["keys"], `${where}.find.keys`, undefined, 1);
      if ("notKeys" in f) strList(f["notKeys"], `${where}.find.notKeys`, undefined, 1);
      if ("key" in f && !ks.includes(str(f["key"], `${where}.find.key`))) throw new PackError(`${where}.find.key: must be one of find.keys`);
      // only a `classes.<map>` lookup yields a whole map; any other gives one class
      if (!("key" in f) && !String(lk["id"]).startsWith("classes.")) throw new PackError(`${where}.find: missing field key`);
    } else if (via === "cssModule") {
      for (const key of ["file", "name", "value"]) if (!(key in f)) throw new PackError(`${where}.find: missing field ${key}`);
      const file = str(f["file"], `${where}.find.file`);
      if (!RE_STYLE.test(file) || file.includes("/../") || file.includes("/./")) {
        throw new PackError(`${where}.find.file: must be a .module.scss path relative to the client's project folder`);
      }
      const name = str(f["name"], `${where}.find.name`);
      if (!RE_IDENT.test(name) && !RE_CLASS.test(name)) throw new PackError(`${where}.find.name: not a class name`);
      const value = str(f["value"], `${where}.find.value`);
      if (!RE_CLASS.test(value)) throw new PackError(`${where}.find.value: not a class name`);
      const want = cssModuleClass(file, name);
      if (value !== want) {
        throw new PackError(`${where}.find.value: ${JSON.stringify(value)} is not the class name of ${JSON.stringify(name)} in ${file} (that is ${JSON.stringify(want)})`);
      }
    } else {
      if (!("name" in f)) throw new PackError(`${where}.find: missing field name`);
      if (!RE_CLASS.test(str(f["name"], `${where}.find.name`))) throw new PackError(`${where}.find.name: not a class name`);
    }
  } else if (kind === "route") {
    if (!("path" in f) || !RE_ROUTE.test(str(f["path"], `${where}.find.path`))) {
      throw new PackError(`${where}.find.path: must be a route path starting with /`);
    }
  } else if (kind === "domAnchor") {
    for (const key of ["component", "prop", "place"]) if (!(key in f)) throw new PackError(`${where}.find: missing field ${key}`);
    if (!RE_IDENT.test(str(f["prop"], `${where}.find.prop`))) throw new PackError(`${where}.find.prop: not a property name`);
    if (!["before", "after", "prepend", "append"].includes(f["place"] as string)) {
      throw new PackError(`${where}.find.place: must be before, after, prepend or append`);
    }
  }
}

/** The lookups a lookup depends on (`in`, `component`). */
export function dependencies(lk: Lookup): string[] {
  if ((lk.kind === "component" || lk.kind === "export") && lk.find.in !== undefined) return [lk.find.in];
  if (lk.kind === "domAnchor") return [lk.find.component];
  return [];
}

/** Lookups in dependency order (dependencies first). Throws on a cycle. */
export function order(lookups: Lookup[]): Lookup[] {
  const ids = new Map(lookups.map((l) => [l.id, l]));
  const state = new Map<string, number>();
  const done: Lookup[] = [];
  const visit = (id: string, path: string[]): void => {
    const st = state.get(id);
    if (st === 2) return;
    if (st === 1) throw new PackError(`dependency cycle: ${[...path, id].join(" -> ")}`);
    state.set(id, 1);
    const lk = ids.get(id)!;
    for (const d of dependencies(lk)) if (ids.has(d)) visit(d, [...path, id]);
    state.set(id, 2);
    done.push(lk);
  };
  for (const l of lookups) visit(l.id, []);
  return done;
}

function closure(id: string, ids: Map<string, Lookup>): string[] {
  const out: string[] = [];
  const todo = [...dependencies(ids.get(id)!)];
  while (todo.length) {
    const d = todo.pop()!;
    if (!out.includes(d)) {
      out.push(d);
      const lk = ids.get(d);
      if (lk) todo.push(...dependencies(lk));
    }
  }
  return out;
}

/** Validate a parsed pack; returns it typed. Throws PackError with the first problem. */
export function validatePack(pack: unknown, where = "pack"): Pack {
  const p = keysOf(pack, TOP_KEYS, TOP_REQUIRED, where);
  if (p["schema"] !== PACK_SCHEMA) throw new PackError(`${where}.schema: must be ${JSON.stringify(PACK_SCHEMA)}`);
  if (typeof p["id"] !== "string" || !RE_PACK_ID.test(p["id"])) throw new PackError(`${where}.id: must match ${RE_PACK_ID.source}`);
  const ver = p["version"];
  if (typeof ver !== "number" || !Number.isInteger(ver) || ver < 1 || ver > 2 ** 31) throw new PackError(`${where}.version: must be a positive integer`);
  str(p["description"], `${where}.description`, 2000);
  const at = keysOf(p["appliesTo"], ["bundler", "minClstamp", "maxClstamp"], ["bundler"], `${where}.appliesTo`);
  if (!(ERAS as readonly unknown[]).includes(at["bundler"])) throw new PackError(`${where}.appliesTo.bundler: must be one of ${ERAS.join(", ")}`);
  for (const k of ["minClstamp", "maxClstamp"]) {
    if (k in at && (typeof at[k] !== "string" || !RE_CLSTAMP.test(at[k] as string))) {
      throw new PackError(`${where}.appliesTo.${k}: must be a CLSTAMP (digits)`);
    }
  }
  if ("minClstamp" in at && "maxClstamp" in at && BigInt(at["minClstamp"] as string) > BigInt(at["maxClstamp"] as string)) {
    throw new PackError(`${where}.appliesTo: minClstamp is above maxClstamp`);
  }
  if ("verified" in p) {
    const v = p["verified"];
    if (!Array.isArray(v) || v.length > 64) throw new PackError(`${where}.verified: must be a list (at most 64)`);
    v.forEach((e, i) => {
      const o = keysOf(e, ["clstamp", "commit", "date"], ["clstamp", "commit", "date"], `${where}.verified[${i}]`);
      if (typeof o["clstamp"] !== "string" || !RE_CLSTAMP.test(o["clstamp"])) throw new PackError(`${where}.verified[${i}].clstamp: must be digits`);
      if (typeof o["commit"] !== "string" || !RE_COMMIT.test(o["commit"])) throw new PackError(`${where}.verified[${i}].commit: must be a full commit id`);
      str(o["date"], `${where}.verified[${i}].date`, 40);
    });
  }
  const lookups = p["lookups"];
  if (!Array.isArray(lookups) || lookups.length < 1 || lookups.length > 512) throw new PackError(`${where}.lookups: must be a list of 1..512 lookups`);
  const ids = new Map<string, Lookup>();
  lookups.forEach((raw, i) => {
    let w = `${where}.lookups[${i}]`;
    const lk = keysOf(raw, LOOKUP_KEYS, LOOKUP_REQUIRED, w);
    const id = lk["id"];
    if (typeof id !== "string" || !RE_ID.test(id) || id.length > 80) throw new PackError(`${w}.id: must match ${RE_ID.source}`);
    w = `${where}.lookups[${id}]`;
    if (ids.has(id)) throw new PackError(`${w}: duplicate id`);
    str(lk["description"], `${w}.description`, 2000, 10);
    if (!(KINDS as readonly unknown[]).includes(lk["kind"])) throw new PackError(`${w}.kind: must be one of ${KINDS.join(", ")}`);
    for (const e of strList(lk["eras"], `${w}.eras`, undefined, 1)) {
      if (!(ERAS as readonly string[]).includes(e)) throw new PackError(`${w}.eras: ${JSON.stringify(e)} is not one of ${ERAS.join(", ")}`);
    }
    if (lk["cardinality"] !== "one") throw new PackError(`${w}.cardinality: must be "one"`);
    const allowed = REACH[lk["kind"] as Kind];
    if ("reach" in lk) {
      if (allowed === null || !allowed.includes(lk["reach"] as string)) {
        throw new PackError(`${w}.reach: not allowed for kind ${String(lk["kind"])}` + (allowed ? ` (one of ${allowed.join(", ")})` : ""));
      }
    } else if (allowed !== null) {
      throw new PackError(`${w}.reach: required for kind ${String(lk["kind"])} (${allowed.join(", ")})`);
    }
    validateFind(lk, w);
    ids.set(id, lk as unknown as Lookup);
  });
  const WANT: Partial<Record<Kind, Kind[]>> = { component: ["module"], export: ["module"], domAnchor: ["component"] };
  for (const lk of ids.values()) {
    for (const d of dependencies(lk)) {
      const dep = ids.get(d);
      if (!dep) throw new PackError(`${where}.lookups[${lk.id}]: depends on unknown lookup ${JSON.stringify(d)}`);
      const want = WANT[lk.kind]!;
      if (!want.includes(dep.kind)) throw new PackError(`${where}.lookups[${lk.id}]: ${JSON.stringify(d)} must be a ${want.join(" or ")} lookup`);
    }
  }
  order([...ids.values()]);
  const points = p["points"];
  if (!isObject(points) || Object.keys(points).length === 0) throw new PackError(`${where}.points: must be a non-empty object`);
  for (const sp of STANDARD_POINTS) if (!(sp in points)) throw new PackError(`${where}.points: missing standard point ${sp}`);
  const used = new Set<string>();
  for (const [name, pt] of Object.entries(points)) {
    if (!RE_POINT.test(name)) throw new PackError(`${where}.points: bad point name ${JSON.stringify(name)}`);
    const o = keysOf(pt, ["description", "lookups"], ["description", "lookups"], `${where}.points.${name}`);
    str(o["description"], `${where}.points.${name}.description`, 2000);
    const list = strList(o["lookups"], `${where}.points.${name}.lookups`, undefined, 1, 80);
    for (const x of list) {
      if (!ids.has(x)) throw new PackError(`${where}.points.${name}: unknown lookup ${JSON.stringify(x)}`);
      used.add(x);
      for (const d of closure(x, ids)) {
        if (!list.includes(d)) throw new PackError(`${where}.points.${name}: needs ${JSON.stringify(d)} (a dependency of ${JSON.stringify(x)}) in its lookups`);
      }
    }
  }
  const unused = [...ids.keys()].filter((k) => !used.has(k)).sort();
  if (unused.length) throw new PackError(`${where}: lookups not used by any point: ${unused.join(", ")}`);
  return p as unknown as Pack;
}

/** Whether `pack` applies to a client of `bundler` with CLSTAMP `clstamp` (README: appliesTo). */
export function applies(pack: Pack, bundler: Era, clstamp: string | null): { ok: boolean; why: string } {
  const at = pack.appliesTo;
  if (bundler !== at.bundler) return { ok: false, why: `pack is for ${at.bundler} builds, this build is ${bundler}` };
  if (clstamp !== null && RE_CLSTAMP.test(clstamp)) {
    const c = BigInt(clstamp);
    if (at.minClstamp !== undefined && c < BigInt(at.minClstamp)) return { ok: false, why: `CLSTAMP ${clstamp} is below the pack's minClstamp ${at.minClstamp}` };
    if (at.maxClstamp !== undefined && c > BigInt(at.maxClstamp)) return { ok: false, why: `CLSTAMP ${clstamp} is above the pack's maxClstamp ${at.maxClstamp}` };
  } else if (at.minClstamp !== undefined || at.maxClstamp !== undefined) {
    return { ok: false, why: "the build's CLSTAMP is unknown, so the pack's CLSTAMP range cannot be checked" };
  }
  return { ok: true, why: "bundler and CLSTAMP range match" };
}

/**
 * The pack to use among those hostd sent: valid, applying to this client, the highest `version`
 * of its `id`, the first one on a tie. Exactly one id must remain (two eras' packs never both
 * apply: their bundlers differ). Returns the pack and its index in `candidates` (hostd's health
 * names that pack), or why there is none.
 */
export function choosePack(candidates: unknown[], bundler: Era, clstamp: string | null): { pack: Pack; index: number } | { error: string } {
  const valid: { pack: Pack; index: number }[] = [];
  const problems: string[] = [];
  candidates.slice(0, 16).forEach((c, i) => {
    try {
      const p = validatePack(c, `pack[${i}]`);
      const a = applies(p, bundler, clstamp);
      if (a.ok) valid.push({ pack: p, index: i });
      else problems.push(`${p.id}: ${a.why}`);
    } catch (e) {
      problems.push(e instanceof PackError ? e.message : `pack[${i}]: invalid`);
    }
  });
  const best = new Map<string, { pack: Pack; index: number }>();
  for (const v of valid) {
    const b = best.get(v.pack.id);
    if (!b || v.pack.version > b.pack.version) best.set(v.pack.id, v);
  }
  if (best.size === 1) return [...best.values()][0]!;
  if (best.size > 1) return { error: `more than one pack applies (${[...best.keys()].sort().join(", ")})` };
  return { error: problems.length ? `no pack applies (${problems.join("; ")})` : "no data pack" };
}

/** The §7.1 `l3.health` point of a pack point (themes are no L3 point in v1.1). */
export const HEALTH_POINT: Record<string, "gamePage" | "quickAccessTab" | "contextMenu" | "route" | null> = {
  gamePageSection: "gamePage",
  route: "route",
  quickAccessTab: "quickAccessTab",
  libraryContextMenu: "contextMenu",
  themes: null,
};
