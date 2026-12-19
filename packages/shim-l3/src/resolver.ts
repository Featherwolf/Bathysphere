// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The runtime resolver (anchors/README.md "Lookup kinds, and how each resolves in both places").
//
// Resolution is the same rule set compat-ci applies statically, applied to live values:
//
// | kind | runtime |
// |---|---|
// | module | the unit whose code (webpack `String(factory)`, Vite chunk text) holds every marker |
// | component | `reach: module`: a value the module system exports whose `toString()` (or that of its `.type`, `.render`, `.prototype.render`) holds every marker; `reach: live`: a matcher applied to fiber types in the page |
// | export | `type: object`: an exported object with every member and no `notMembers`; `type: class`: an exported function that holds every member itself (own statics, own prototype members; inherited ones do not count); `reach: live`: a matcher applied to values met in the page |
// | cssClass | `classMap`: an exported object with every key (string values) and no `notKeys`, giving `key`'s value; `cssModule`/`global`: the class occurs in a selector of the page's stylesheets |
// | route | the path pattern, matched against the main window's location by the game-page point |
// | domAnchor | a finder run on the live page by the game-page point |
//
// Every lookup has cardinality one: exactly one distinct value, else `missing` or `ambiguous`,
// never "take the first". A whole class map (a `classMap` without `key`) is the exception: several
// merge into one (`mergeMaps`). A lookup whose dependency failed is `blocked`. Live lookups are
// `live` here and are checked by the point that uses them, on the page, when it needs them.
import { componentFunctions, walk, type Fiber } from "./fiber";
import { dependencies, HEALTH_POINT, order, type Era, type Lookup, type Pack } from "./pack";
import type { ModuleSystem, Slicer, Unit } from "./registry/types";
import { holds, markerSet, scan, wantOf, type Hits, type MarkerSet, type Want } from "./tokens";
import { get, has, hasOwn, isBag, keys, sourceOf } from "./util";

export type Status = "resolved" | "live" | "missing" | "ambiguous" | "blocked";

export interface LookupResult {
  id: string;
  kind: Lookup["kind"];
  status: Status;
  /** The resolved value (component, export, class name, route segments). */
  value?: unknown;
  /** How it was found (`module`, `live`, `stylesheet`, `pack`). */
  via?: string;
  /** Why it failed, or a note. */
  reason?: string;
}

export interface ResolveEnv {
  era: Era;
  modules: ModuleSystem | null;
  /** Classes used in selectors of the page's stylesheets. */
  styleClasses(): Promise<Set<string>>;
  slicer: Slicer;
}

const FAILED: ReadonlySet<Status> = new Set(["missing", "ambiguous", "blocked"]);

/** The markers a lookup's `find` is matched with (its own, not its dependencies'). */
export function lookupMarkers(lk: Lookup): MarkerSet {
  switch (lk.kind) {
    case "module":
    case "component":
      return markerSet(lk.find);
    case "export":
      return {
        pos: [...lk.find.members.map((m) => `p:${m}`), ...(lk.find.strings ?? []).map((s) => `s:${s}`), ...(lk.find.props ?? []).map((p) => `p:${p}`)],
        neg: [],
      };
    case "cssClass":
      if (lk.find.via === "classMap") return { pos: [], neg: [] };
      return { pos: [], neg: [] };
    case "domAnchor":
      return { pos: [`p:${lk.find.prop}`], neg: [] };
    default:
      return { pos: [], neg: [] };
  }
}

/** Every marker of a pack, for one scan per source. classMap keys count as idents and strings. */
export function packWant(pack: Pack): Want {
  const sets: MarkerSet[] = pack.lookups.map(lookupMarkers);
  for (const lk of pack.lookups) {
    if (lk.kind === "export" && lk.find.notMembers) sets.push({ pos: lk.find.notMembers.map((m) => `p:${m}`), neg: [] });
    if (lk.kind === "cssClass" && lk.find.via === "classMap") {
      const ks = [...lk.find.keys, ...(lk.find.notKeys ?? [])];
      sets.push({ pos: [...ks.map((k) => `p:${k}`), ...ks.map((k) => `s:${k}`)], neg: [] });
    }
  }
  return wantOf(sets);
}

/** A route pattern as segments (`:name` matches one non-empty segment). */
export function routeSegments(path: string): string[] {
  return path.split("/").filter((s) => s.length > 0);
}

/**
 * Match a pathname against a route pattern anywhere after a basename (`/routes/library/app/7`
 * matches `/library/app/:appid`); trailing segments are allowed (`.../app/7/achievements`).
 * Returns the parameters, or null.
 */
export function matchRoute(segments: string[], pathname: string): Record<string, string> | null {
  const parts = pathname.split("/").filter((s) => s.length > 0);
  for (let start = 0; start + segments.length <= parts.length; start++) {
    const params: Record<string, string> = {};
    let ok = true;
    for (let i = 0; i < segments.length; i++) {
      const want = segments[i]!;
      const got = parts[start + i]!;
      if (want.startsWith(":")) params[want.slice(1)] = got;
      else if (want !== got) {
        ok = false;
        break;
      }
    }
    if (ok) return params;
  }
  return null;
}

type ValueKind = "function" | "class" | "expr";

/** The component type a runtime value is (class, plain function, or a wrapper object). */
export function valueKind(v: unknown): ValueKind | null {
  if (typeof v === "function") {
    const proto = get(v, "prototype");
    if (isBag(proto) && (get(proto, "isReactComponent") !== undefined || typeof get(proto, "render") === "function")) return "class";
    const src = sourceOf(v);
    return src !== null && /^class\b/.test(src) ? "class" : "function";
  }
  return isBag(v) ? "expr" : null;
}

/** The resolver's result for one pack. */
export class Resolution {
  readonly results = new Map<string, LookupResult>();
  private readonly fnHits = new WeakMap<object, Hits>();
  readonly want: Want;
  readonly lookups: Map<string, Lookup>;

  constructor(
    readonly pack: Pack,
    readonly era: Era,
  ) {
    this.want = packWant(pack);
    this.lookups = new Map(pack.lookups.map((l) => [l.id, l]));
  }

  /** The markers found in a function's source (cached per function). */
  hitsOf(fn: unknown): Hits {
    if (typeof fn !== "function") return new Set();
    const c = this.fnHits.get(fn);
    if (c) return c;
    const src = sourceOf(fn);
    const h = src === null ? new Set<string>() : scan(src, this.want);
    this.fnHits.set(fn, h);
    return h;
  }

  /** Does a component value (or fiber type) match a component lookup's markers and types? */
  componentMatches(lk: Lookup & { kind: "component" }, v: unknown): boolean {
    const k = valueKind(v);
    if (k === null) return false;
    const types = lk.find.types;
    if (types && !(types as string[]).includes(k) && !(types.includes("expr") && k !== "class")) return false;
    const m = markerSet(lk.find);
    for (const fn of componentFunctions(v)) if (holds(this.hitsOf(fn), m)) return true;
    return false;
  }

  /** Does a value have an export lookup's shape? */
  exportMatches(lk: Lookup & { kind: "export" }, v: unknown): boolean {
    const f = lk.find;
    if (f.type === "object") {
      if (typeof v !== "object" || v === null) return false;
      for (const m of f.members) if (!has(v, m)) return false;
      for (const m of f.notMembers ?? []) if (has(v, m)) return false;
      return true;
    }
    // class: as a constructor value, or (live) an instance of one. A constructor must hold each
    // member itself (an own static, or an own member of its prototype), the way compat-ci reads a
    // class body: a subclass reaches its parent's members through the prototype chain but is
    // another class, and Steam's modules export subclasses next to the class (TextField). An
    // instance counts inherited members: an instance of a subclass is an instance of the class.
    const fn = typeof v === "function" ? v : null;
    const proto = fn ? get(fn, "prototype") : null;
    const holdsMember = (m: string): boolean => (fn ? hasOwn(proto, m) || hasOwn(fn, m) : has(v, m));
    for (const m of f.members) if (!holdsMember(m)) return false;
    for (const m of f.notMembers ?? []) if (holdsMember(m)) return false;
    const extra: MarkerSet = { pos: [...(f.strings ?? []).map((s) => `s:${s}`), ...(f.props ?? []).map((p) => `p:${p}`)], neg: [] };
    if (extra.pos.length) {
      if (fn) return holds(this.hitsOf(fn), extra);
      // A live instance: the markers are in its class's methods, the own functions of its
      // prototype (the class itself is never reached, only methods are read as text).
      return holds(this.methodHits(v), extra);
    }
    return true;
  }

  /** The markers in the methods an instance's prototype defines (not the class, not inherited ones). */
  private methodHits(v: unknown): Hits {
    const out: Hits = new Set();
    let proto: unknown = null;
    try {
      proto = typeof v === "object" && v !== null ? Object.getPrototypeOf(v) : null;
    } catch {
      proto = null;
    }
    if (!isBag(proto)) return out;
    let names: string[] = [];
    try {
      names = Object.getOwnPropertyNames(proto).slice(0, 500);
    } catch {
      names = [];
    }
    for (const k of names) {
      let d: PropertyDescriptor | undefined;
      try {
        d = Object.getOwnPropertyDescriptor(proto, k);
      } catch {
        d = undefined;
      }
      const f = d?.value;
      if (typeof f !== "function" || valueKind(f) === "class") continue;
      for (const h of this.hitsOf(f)) out.add(h);
    }
    return out;
  }

  get(id: string): LookupResult | undefined {
    return this.results.get(id);
  }

  /** The resolved value of a lookup, when it resolved through the module system or the pack. */
  value<T = unknown>(id: string): T | undefined {
    const r = this.results.get(id);
    return r && r.status === "resolved" ? (r.value as T) : undefined;
  }

  /** A pack point's state: every lookup it lists, but those `optional`, resolved (or deferred to the live page). */
  point(name: string, optional: readonly string[] = []): { ok: boolean; reason?: string } {
    const pt = this.pack.points[name];
    if (!pt) return { ok: false, reason: `the pack has no point ${name}` };
    const bad = pt.lookups.map((id) => this.results.get(id)).filter((r): r is LookupResult => !!r && FAILED.has(r.status) && !optional.includes(r.id));
    if (!bad.length) return { ok: true };
    return { ok: false, reason: bad.map((r) => `${r.id} ${r.status}${r.reason ? ` (${r.reason})` : ""}`).join("; ") };
  }

  /** Lookups found another way than the README's first choice (degraded notes). */
  notes(): string[] {
    return [...this.results.values()].filter((r) => r.via === "live-fallback").map((r) => `${r.id} is matched in the live page`);
  }

  /** The `l3.health` points (§7.1) and the pack points that feed them. */
  healthPoints(): { point: "gamePage" | "quickAccessTab" | "contextMenu" | "route"; packPoint: string }[] {
    const out: { point: "gamePage" | "quickAccessTab" | "contextMenu" | "route"; packPoint: string }[] = [];
    for (const name of Object.keys(this.pack.points)) {
      const hp = HEALTH_POINT[name];
      if (hp) out.push({ point: hp, packPoint: name });
    }
    return out;
  }
}

/**
 * Distinct values; an ES-interop namespace whose `default` is another match is the same module
 * (esbuild's and rolldown's `__toESM` wrap a CommonJS module that way), so only the inner one is kept.
 */
function distinct(values: unknown[]): unknown[] {
  const set = [...new Set(values)];
  return set.filter((v) => !set.some((w) => w !== v && isBag(v) && get(v, "default") === w));
}

/** Resolve every lookup of `pack` in dependency order. Never throws. */
export async function resolve(pack: Pack, env: ResolveEnv): Promise<Resolution> {
  const res = new Resolution(pack, env.era);
  const units: Unit[] = env.modules ? await env.modules.units().catch(() => []) : [];
  const unitHits = new Map<Unit, Hits>();
  for (const u of units) {
    await env.slicer.tick();
    const src = await u.source().catch(() => null);
    if (src === null) continue;
    const h = scan(src, res.want);
    if (h.size) unitHits.set(u, h);
  }
  const valueCache = new Map<Unit, Promise<unknown[]>>();
  const valuesOf = (u: Unit): Promise<unknown[]> => {
    let v = valueCache.get(u);
    if (!v) {
      v = u.values().catch(() => []);
      valueCache.set(u, v);
    }
    return v;
  };
  const holding = (m: MarkerSet, only?: Unit): Unit[] => {
    const out: Unit[] = [];
    for (const [u, h] of unitHits) if ((!only || u === only) && holds(h, m)) out.push(u);
    return out;
  };
  // Vite chunks re-export values defined elsewhere (React through a CommonJS wrapper), so a
  // value's exporting chunk need not hold its markers: every loaded chunk's exports are checked.
  const candidateUnits = (m: MarkerSet, only?: Unit): Unit[] => (env.era === "vite" && !only ? units : holding(m, only));
  let styles: Set<string> | null = null;

  for (const lk of order(pack.lookups)) {
    const put = (r: Omit<LookupResult, "id" | "kind">): void => void res.results.set(lk.id, { id: lk.id, kind: lk.kind, ...r });
    try {
      if (!lk.eras.includes(env.era)) {
        put({ status: "missing", reason: `written for ${lk.eras.join("/")}, not ${env.era}` });
        continue;
      }
      const deps = dependencies(lk).map((d) => res.results.get(d));
      const failed = deps.find((d) => !d || FAILED.has(d.status));
      if (failed !== undefined) {
        put({ status: "blocked", reason: `needs ${failed?.id ?? "a lookup"}` });
        continue;
      }
      const inUnit = (lk.kind === "component" || lk.kind === "export") && lk.find.in ? (res.value<Unit>(lk.find.in) ?? undefined) : undefined;
      switch (lk.kind) {
        case "module": {
          const found = holding(markerSet(lk.find));
          if (found.length === 1) put({ status: "resolved", value: found[0], via: "module" });
          else if (found.length === 0) put({ status: "missing", reason: "no unit holds every marker" });
          else put({ status: "ambiguous", reason: `${found.length} units hold every marker` });
          break;
        }
        case "component": {
          if (lk.reach === "live") {
            put({ status: "live", via: "live", value: (v: unknown) => res.componentMatches(lk, v) });
            break;
          }
          const m = markerSet(lk.find);
          if (holding(m, inUnit).length === 0) {
            put({ status: "missing", reason: "no unit holds every marker" });
            break;
          }
          const found: unknown[] = [];
          for (const u of candidateUnits(m, inUnit)) {
            await env.slicer.tick();
            for (const v of await valuesOf(u)) if (res.componentMatches(lk, v)) found.push(v);
          }
          // a MobX observer hides the code it wraps: with `types: ["expr"]` only, the one memo its `in` module exports
          if (!found.length && inUnit && lk.find.types?.join() === "expr") for (const v of await valuesOf(inUnit)) if (isBag(v) && hasOwn(v, "type") && hasOwn(v, "compare")) found.push(v);
          const d = distinct(found);
          if (d.length === 1) put({ status: "resolved", value: d[0], via: "module" });
          else if (d.length > 1) put({ status: "ambiguous", reason: `${d.length} exported values match` });
          else if (env.era === "vite") {
            // Not exported by any loaded chunk: only module scope reaches it (README), which page
            // code cannot read. The point matches it on the live page instead (README Deviations).
            put({ status: "live", via: "live-fallback", value: (v: unknown) => res.componentMatches(lk, v), reason: "not exported by a loaded chunk" });
          } else put({ status: "missing", reason: "no exported value holds every marker" });
          break;
        }
        case "export": {
          if (lk.reach === "live") {
            put({ status: "live", via: "live", value: (v: unknown) => res.exportMatches(lk, v) });
            break;
          }
          const m = lookupMarkers(lk);
          if (holding(m, inUnit).length === 0) {
            put({ status: "missing", reason: "no unit names every member" });
            break;
          }
          const found: unknown[] = [];
          for (const u of candidateUnits(m, inUnit)) {
            await env.slicer.tick();
            for (const v of await valuesOf(u)) if (res.exportMatches(lk, v)) found.push(v);
          }
          const d = distinct(found);
          if (d.length === 1) put({ status: "resolved", value: d[0], via: "module" });
          else if (d.length > 1) put({ status: "ambiguous", reason: `${d.length} exported values have the shape` });
          else put({ status: "missing", reason: "no exported value has the shape" });
          break;
        }
        case "cssClass": {
          const f = lk.find;
          if (f.via === "classMap") {
            const ks = [...f.keys];
            const unitsWith: Unit[] = [];
            for (const [u, h] of unitHits) if (ks.every((k) => h.has(`p:${k}`) || h.has(`s:${k}`))) unitsWith.push(u);
            const maps: Record<string, unknown>[] = [];
            for (const u of unitsWith) {
              await env.slicer.tick();
              for (const v of await valuesOf(u)) {
                if (typeof v !== "object" || v === null) continue;
                if (!ks.every((k) => hasOwn(v, k) && typeof get(v, k) === "string")) continue;
                if ((f.notKeys ?? []).some((k) => hasOwn(v, k))) continue;
                maps.push(v as Record<string, unknown>);
              }
            }
            const d = distinct(maps) as Record<string, unknown>[];
            // without `key`, the whole map (the elements point's `classes.<map>`): maps with the same entries are one,
            // and several (a CSS module's rules bundled into several modules, VR ones too) merge into one whose
            // keys hold each map's value (an array where they differ), in the maps' sorted order, as compat-ci merges them
            const vals = f.key === undefined ? (d.length ? [mergeMaps(d)] : []) : distinct(d.map((x) => get(x, f.key!)));
            if (vals.length === 1) put({ status: "resolved", value: vals[0], via: "module" });
            else if (vals.length === 0) put({ status: "missing", reason: "no exported class map has every key" });
            else put({ status: "ambiguous", reason: `${d.length} class maps have every key` });
          } else {
            styles ??= await env.styleClasses().catch(() => new Set<string>());
            const cls = f.via === "cssModule" ? f.value : f.name;
            if (styles.has(cls)) put({ status: "resolved", value: cls, via: "stylesheet" });
            else put({ status: "missing", reason: "not in any stylesheet selector" });
          }
          break;
        }
        case "route":
          put({ status: "resolved", value: routeSegments(lk.find.path), via: "pack" });
          break;
        case "domAnchor":
          put({ status: "live", via: "live", value: lk.find });
          break;
      }
    } catch {
      put({ status: "missing", reason: "resolution failed" });
    }
  }
  return res;
}

/**
 * Class maps with every key merged into one: a key's value as one map has it, or the distinct
 * values of several (each a class, or composed classes `a b`), the maps taken in the order of their
 * sorted entries; maps with the same entries are one, and one map stays as it is.
 */
export function mergeMaps(maps: Record<string, unknown>[]): Record<string, unknown> {
  const sorted = [...new Map(maps.map((m) => [JSON.stringify(Object.entries(m).sort()), m])).entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  if (sorted.length === 1) return sorted[0]![1];
  const out: Record<string, string[]> = {};
  for (const [, m] of sorted) for (const [k, v] of Object.entries(m)) if (typeof v === "string" && v && !(out[k] ??= []).includes(v)) out[k]!.push(v);
  return Object.fromEntries(Object.entries(out).map(([k, v]) => [k, v.length === 1 ? v[0] : v]));
}

/** Classes in the selectors of a document's stylesheets (constructed sheets included). */
export function selectorClasses(docs: Document[], budget = 400_000): Set<string> {
  const out = new Set<string>();
  let n = 0;
  const re = /\.(-?[_a-zA-Z][_a-zA-Z0-9-]*)/g;
  const visit = (rules: CSSRuleList | null | undefined): void => {
    if (!rules) return;
    for (let i = 0; i < rules.length && n < budget; i++) {
      n++;
      const r = rules[i] as CSSRule & { selectorText?: string; cssRules?: CSSRuleList };
      const sel = r.selectorText;
      if (typeof sel === "string") for (const m of sel.matchAll(re)) out.add(m[1]!);
      try {
        if (r.cssRules) visit(r.cssRules);
      } catch {
        // not readable
      }
    }
  };
  for (const doc of docs) {
    const sheets: CSSStyleSheet[] = [];
    try {
      for (const s of Array.from(doc.styleSheets)) sheets.push(s);
    } catch {
      // ignore
    }
    try {
      const adopted = (doc as Document & { adoptedStyleSheets?: CSSStyleSheet[] }).adoptedStyleSheets;
      if (adopted) sheets.push(...adopted);
    } catch {
      // ignore
    }
    for (const s of sheets) {
      try {
        visit(s.cssRules);
      } catch {
        // cross-origin sheet
      }
    }
  }
  return out;
}

/**
 * The one distinct fiber type in the subtree under `root` that `matches` (a live lookup's
 * matcher), or why there is none (README: cardinality one at runtime too).
 */
export function liveType(root: Fiber | null, matches: (t: unknown) => boolean, budget = 60_000): { value: unknown } | { error: "missing" | "ambiguous"; count: number } {
  const found = new Set<unknown>();
  const seen = new WeakSet<object>();
  walk(
    root,
    (f) => {
      // One candidate per fiber: its elementType (a memo/observer wrapper keeps the real
      // component there), else its type.
      const et = get(f, "elementType");
      const t = get(f, "type");
      for (const c of et !== t && isBag(et) ? [et, t] : [t]) {
        if (!isBag(c)) continue;
        if (seen.has(c as object)) {
          if (found.has(c)) break;
          continue;
        }
        seen.add(c as object);
        if (matches(c)) {
          found.add(c);
          break;
        }
      }
    },
    budget,
  );
  // A wrapper and the component it wraps are the same match: keep the outermost.
  const inner = new Set<unknown>();
  for (const v of found) for (const k of ["type", "render"]) {
    const x = get(v, k);
    if (found.has(x)) inner.add(x);
    if (isBag(x) && found.has(get(x, "type"))) inner.add(get(x, "type"));
  }
  const outer = [...found].filter((v) => !inner.has(v));
  if (outer.length === 1) return { value: outer[0] };
  return { error: outer.length === 0 ? "missing" : "ambiguous", count: outer.length };
}

/** Keys of a value, for diagnostics. */
export function shapeOf(v: unknown): string {
  return isBag(v) ? keys(v).slice(0, 12).join(",") : typeof v;
}
