// SPDX-License-Identifier: GPL-2.0-or-later
// Synthetic Steam module registries built from an anchor pack's own markers, for the resolver's
// unit tests: a webpack 5 registry (`webpackChunksteamui` with __webpack_require__.m/.c, module
// factories compiled from generated source, so `String(factory)` and the exported values'
// `toString()` carry the markers in varied quoting and escaping), and a Vite chunk set (chunk
// texts with static imports and `__vite__mapDeps`, namespaces with exported values and a
// rolldown-style CommonJS wrapper for React). Test code only: shim-l3 itself never compiles code.
import vm from "node:vm";
import type { Lookup, Pack } from "../src/pack";
import type { ViteEnv } from "../src/registry/vite";

let quoteTurn = 0;
/** A string literal for `v`, alternating "…", '…', `…` and a \x-escaped form. */
export function lit(v: string): string {
  const q = quoteTurn++ % 4;
  const esc = (s: string, c: string): string => s.replace(/\\/g, "\\\\").replace(new RegExp(c, "g"), `\\${c}`);
  if (q === 0) return `"${esc(v, '"')}"`;
  if (q === 1) return `'${esc(v, "'")}'`;
  if (q === 2) return `\`${esc(v, "`").replace(/\$\{/g, "\\${")}\``;
  // escape the first ASCII letter as \xHH
  const i = v.search(/[A-Za-z]/);
  if (i < 0) return JSON.stringify(v);
  return JSON.stringify(v.slice(0, i)).slice(0, -1) + `\\x${v.charCodeAt(i).toString(16)}` + JSON.stringify(v.slice(i + 1)).slice(1);
}

/** Source of a component carrying a component lookup's markers (`drop` leaves one out). */
export function componentSource(lk: Lookup & { kind: "component" }, name: string, drop?: string): string {
  const f = lk.find;
  const strings = (f.strings ?? []).filter((s) => s !== drop).map(lit);
  const contains = (f.contains ?? []).filter((s) => s !== drop).map((c) => `\`prefix ${c.replace(/`/g, "\\`")} \${props.x} suffix\``);
  const props = (f.props ?? []).filter((p) => p !== drop).map((p) => `props.${p}`);
  const body = `/* ${lk.id} */ const regex = /["'\`]{2}/g; return [${[...strings, ...contains, ...props].join(", ")}, regex];`;
  if (f.types?.length === 1 && f.types[0] === "class") return `class ${name} { constructor(props) { this.props = props; } render() { const props = this.props; ${body} } }`;
  return `function ${name}(props) { ${body} }`;
}

/** Source of a value with an export lookup's shape. */
export function exportSource(lk: Lookup & { kind: "export" }, name: string): string {
  const f = lk.find;
  const extra = [...(f.strings ?? []).map(lit), ...(f.props ?? []).map((p) => `this.${p}`)].join(", ");
  if (f.type === "object") return `({ ${f.members.map((m) => `${m}: function () { return ${JSON.stringify(m)}; }`).join(", ")} })`;
  const [first, ...rest] = f.members;
  return `(class ${name} { ${first}() { return [${extra}]; } ${rest.map((m, i) => (i % 2 ? `${m}() {}` : `static ${m}() {}`)).join(" ")} })`;
}

export interface WebpackRig {
  root: Record<string, unknown>;
  modules: Record<string, (m: { exports: unknown }, e: Record<string, unknown>, n: unknown) => void>;
  /** Module id (or class name) each module-reach lookup is expected to resolve to. */
  expected: Map<string, unknown>;
  value(lookupId: string): unknown;
  /** Live values (fiber types, nav nodes) per live lookup. */
  live: Map<string, unknown>;
}

/** Compile a factory from source so its toString() is that source. */
function factory(src: string): (m: { exports: unknown }, e: Record<string, unknown>, n: unknown) => void {
  return vm.runInThisContext(`(${src})`) as never;
}

export interface Tweak {
  /** Leave this marker out of the lookup's source. */
  drop?: Record<string, string>;
  /** Build no module for these module lookups (missing), nor for the components found in them. */
  absent?: string[];
  /** Emit a second, distinct value for these lookups (ambiguous). */
  twice?: string[];
  /** Also re-export the same value from a second module (still exactly one value). */
  reexport?: string[];
  /** For class maps: the CSS module's rules bundled into another module too, with other classes and a key more (Steam 10397658's Quick Access maps). */
  variant?: string[];
  /**
   * For `type: class` exports: the same module also exports a subclass of the class, which
   * reaches every member through its prototype chain (Steam's TextField module does).
   */
  subclass?: string[];
}

/**
 * A webpack registry for every lookup of `pack`: one module per lookup holding its value; class
 * maps as plain objects; React-like objects for `object` exports (with an ES-interop default
 * copy for core.react to exercise the namespace rule).
 */
export function webpackRig(pack: Pack, tweak: Tweak = {}): WebpackRig {
  const modules: WebpackRig["modules"] = {};
  const expected = new Map<string, unknown>();
  const live = new Map<string, unknown>();
  const classMaps = new Map<string, string>();
  let id = 1000;
  // a component found `in` a module lookup lives in that module (a module of several exports, as Steam bundles them)
  const within = (mod: string): Lookup[] => pack.lookups.filter((l) => l.kind === "component" && l.reach !== "live" && l.find.in === mod);
  for (const lk of pack.lookups) {
    const mid = String(id++);
    if (lk.kind === "module" && tweak.absent?.includes(lk.id)) continue;
    if (lk.kind === "module") {
      const f = lk.find as { props?: string[]; strings?: string[] };
      const marks = [...(f.strings ?? []).map(lit), ...(f.props ?? []).map((p) => `props.${p}`)].join(", ");
      const parts = within(lk.id).map((c, i) => {
        expected.set(c.id, `${mid}#E${i}`);
        // an `expr` is a MobX observer's memo: its own function shows none of the code it wraps
        if ((c.find as { types?: string[] }).types?.join() === "expr")
          return `${componentSource(c as Lookup & { kind: "component" }, `H${mid}_${i}`)}\n const W${mid}_${i} = { type: (p, r) => run(p, r), compare: null };\n Object.defineProperty(e, "E${i}", { enumerable: true, get: () => W${mid}_${i} });${tweak.twice?.includes(c.id) ? " e.Memo = { ...W" + mid + "_" + i + " };" : ""} e.Ctx = { Provider: {} }; e.Other = function () {};`;
        return `${componentSource(c as Lookup & { kind: "component" }, `C${mid}_${i}`)}\n Object.defineProperty(e, "E${i}", { enumerable: true, get: () => C${mid}_${i} });`;
      });
      modules[mid] = factory(`function (m, e, n) { const marks = (props) => [${marks}];\n ${parts.join("\n ")} }`);
      expected.set(lk.id, `${mid}#module`);
    } else if (lk.kind === "component" && lk.reach !== "live" && lk.find.in) {
      continue;
    } else if (lk.kind === "component") {
      const src = componentSource(lk, `C${mid}`, tweak.drop?.[lk.id]);
      if (lk.reach === "live") {
        live.set(lk.id, vm.runInThisContext(`(${src})`));
        continue;
      }
      modules[mid] = factory(`function (m, e, n) { ${src}\n Object.defineProperty(e, "Z", { enumerable: true, get: () => C${mid} }); }`);
      if (tweak.twice?.includes(lk.id)) modules[String(id++)] = factory(`function (m, e, n) { ${componentSource(lk, `D${mid}`)}\n e.Y = D${mid}; }`);
      if (tweak.reexport?.includes(lk.id)) modules[String(id++)] = factory(`function (m, e, n) { Object.defineProperty(e, "R", { enumerable: true, get: () => n(${JSON.stringify(mid)}).Z }); }`);
      expected.set(lk.id, mid);
    } else if (lk.kind === "export") {
      const src = exportSource(lk, `X${mid}`);
      if (lk.reach === "live") {
        const cls = vm.runInThisContext(src) as new () => Record<string, unknown>;
        const inst = new cls();
        for (const m of lk.find.members) if (!(m in inst)) inst[m] = m.startsWith("m_") ? [] : () => undefined;
        live.set(lk.id, inst);
        continue;
      }
      if (lk.find.type === "object") {
        // the module itself is the object (CommonJS), like React's
        modules[mid] = factory(`function (m, e, n) { m.exports = ${src}; }`);
      } else {
        const sub = tweak.subclass?.includes(lk.id) ? `\n class S${mid} extends X {}\n Object.defineProperty(e, "S", { enumerable: true, get: () => S${mid} });` : "";
        modules[mid] = factory(`function (m, e, n) { const X = ${src};${sub}\n Object.defineProperty(e, "Q", { enumerable: true, get: () => X }); }`);
      }
      expected.set(lk.id, mid);
    } else if (lk.kind === "cssClass" && lk.find.via === "classMap") {
      // lookups naming the same key set share one class map (one .module.scss), as in Steam
      const set = [...lk.find.keys].sort().join(",");
      let map = classMaps.get(set);
      if (!map) {
        map = mid;
        classMaps.set(set, mid);
        const keys = lk.find.keys.map((k, i) => `${/^[A-Za-z_$][\w$]*$/.test(k) ? k : JSON.stringify(k)}: "_hash${mid}_${i}"`);
        modules[mid] = factory(`function (m, e, n) { m.exports = { ${keys.join(", ")} }; }`);
        // the same CSS module bundled twice: another object with the same entries
        if (tweak.twice?.includes(lk.id)) modules[String(id++)] = factory(`function (m, e, n) { m.exports = { ${keys.join(", ")} }; }`);
        if (tweak.variant?.includes(lk.id)) modules[String(id++)] = factory(`function (m, e, n) { m.exports = { ${keys.map((k) => k.replace("_hash", "_var")).join(", ")}, Extra: "_var${mid}_x" }; }`);
      }
      // without `key`, the whole map (the elements point's `classes.<map>`)
      const keyIndex = (modules[map]!.toString().match(new RegExp(`\\b${lk.find.key}: "_hash${map}_(\\d+)"`)) ?? [])[1];
      expected.set(lk.id, lk.find.key === undefined ? map : `_hash${map}_${keyIndex}`);
    }
  }
  const cache: Record<string, { exports: unknown }> = {};
  const req = ((mid: string) => {
    const c = cache[mid];
    if (c) return c.exports;
    const m = { exports: {} as Record<string, unknown> };
    cache[mid] = m;
    modules[mid]!(m, m.exports, req);
    return m.exports;
  }) as ((mid: string) => unknown) & { m: unknown; c: unknown };
  req.m = modules;
  req.c = cache;
  const chunks: unknown[] = [];
  Object.defineProperty(chunks, "push", {
    value(data: [unknown[], Record<string, unknown>, ((r: unknown) => void)?]) {
      Object.assign(modules, data[1]);
      if (data[2]) data[2](req);
      return Array.prototype.push.call(chunks, data);
    },
  });
  // Half the modules have run already (in the cache); the others run when the resolver asks.
  for (const k of Object.keys(modules)) if (Number(k) % 2 === 0) req(k);
  /** The value a lookup must resolve to (read after resolving: modules then sit in the cache). */
  const value = (lookupId: string): unknown => {
    const v = expected.get(lookupId);
    if (typeof v === "string" && v.includes("#")) {
      const [m, name] = v.split("#") as [string, string];
      return name === "module" ? m : (req(m) as Record<string, unknown>)[name];
    }
    if (typeof v !== "string" || !modules[v]) return v;
    const exp = req(v) as Record<string, unknown>;
    return "Z" in exp ? exp["Z"] : "Q" in exp ? exp["Q"] : exp;
  };
  return { root: { webpackChunksteamui: chunks }, modules, expected, live, value };
}

/** A fake document with module scripts and preloads, for the Vite registry. */
export function fakeDoc(scripts: string[], preloads: string[], base = "https://steamloopback.host/"): Document {
  const el = (attr: string, v: string) => ({ getAttribute: (a: string) => (a === attr ? v : null) });
  return {
    baseURI: base,
    querySelectorAll(sel: string) {
      if (sel.startsWith("script")) return scripts.map((s) => el("src", s));
      if (sel.startsWith("link")) return preloads.map((s) => el("href", s));
      return [];
    },
    querySelector(sel: string) {
      return sel.startsWith("script") && scripts.length ? el("src", scripts[0]!) : null;
    },
  } as unknown as Document;
}

export interface ViteRig {
  env: ViteEnv;
  imported: string[];
  react: Record<string, unknown>;
  ui: Record<string, unknown>;
}

/**
 * A Vite chunk set: library.js (the entry, static imports of react and ui chunks, a mapDeps list
 * naming a lazy chunk), a React chunk exporting a rolldown CommonJS wrapper, and a UI chunk
 * exporting `values`; `unexported` values live in the UI chunk's text but not in its exports.
 */
export function viteRig(values: Record<string, unknown>, sources: Record<string, string>, opts: { lazyLoaded?: boolean; unexported?: string[]; resources?: string[] } = {}): ViteRig {
  const base = "https://steamloopback.host/";
  const react = { createElement() {}, useState() {}, useEffect() {}, useRef() {}, forwardRef() {}, memo() {}, __CLIENT_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE: {} };
  const reactDom = { createPortal() {}, flushSync() {}, __DOM_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE: {} };
  const client = { createRoot() {}, hydrateRoot() {} };
  const wrapper = (v: unknown): unknown =>
    (vm.runInThisContext(`(function (V) { let t, e = (x, m) => { m.exports = V; }; return () => (t || (e((t = { exports: {} }).exports, t, t.exports), (e = null)), t.exports); })`) as (v: unknown) => unknown)(v);
  const texts: Record<string, string> = {
    [`${base}library.js?contenthash=L`]: `const __vite__mapDeps = (i, m = __vite__mapDeps, d = m.f || (m.f = ["./chunk~lazy.js?contenthash=Z"])) => i.map((i) => d[i]);
import { a as r, b as d, c as c } from "./chunk~react.js?contenthash=R";
import "./chunk~ui.js?contenthash=U";
const lazy = () => import("./chunk~lazy.js?contenthash=Z");`,
    [`${base}chunk~react.js?contenthash=R`]: `var require_react = __commonJSMin((t, n) => { n.exports.createElement = 1; n.exports.useState = 1; n.exports.useEffect = 1; n.exports.forwardRef = 1; n.exports.memo = 1; n.exports.__CLIENT_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE = 1; n.exports.createPortal = 1; n.exports.flushSync = 1; n.exports.__DOM_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE = 1; n.exports.createRoot = 1; n.exports.hydrateRoot = 1; });
export { require_react as a, require_react_dom as b, require_client as c };`,
    [`${base}chunk~ui.js?contenthash=U`]: Object.values(sources).join("\n") + `\nexport { ${Object.keys(values).filter((k) => !opts.unexported?.includes(k)).map((k, i) => `${k} as e${i}`).join(", ")} };`,
    [`${base}chunk~lazy.js?contenthash=Z`]: `export const lazyThing = 1;`,
  };
  const nsUi: Record<string, unknown> = {};
  Object.keys(values)
    .filter((k) => !opts.unexported?.includes(k))
    .forEach((k, i) => (nsUi[`e${i}`] = values[k]));
  const namespaces: Record<string, Record<string, unknown>> = {
    [`${base}library.js?contenthash=L`]: {},
    [`${base}chunk~react.js?contenthash=R`]: { a: wrapper(react), b: wrapper(reactDom), c: wrapper(client) },
    [`${base}chunk~ui.js?contenthash=U`]: nsUi,
    [`${base}chunk~lazy.js?contenthash=Z`]: { lazyThing: 1 },
  };
  const imported: string[] = [];
  const env: ViteEnv = {
    doc: fakeDoc(["/library.js?contenthash=L"], []),
    resources: () => [...(opts.lazyLoaded ? [`${base}chunk~lazy.js?contenthash=Z`] : []), ...(opts.resources ?? [])],
    fetchText: async (u) => texts[u] ?? null,
    importModule: async (u) => {
      imported.push(u);
      const ns = namespaces[u];
      if (!ns) throw new Error(`no chunk ${u}`);
      return ns;
    },
  };
  return { env, imported, react, ui: nsUi };
}
