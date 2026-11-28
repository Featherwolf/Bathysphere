// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The Vite-era module registry (anchors/README.md "Units"): one unit per ES module chunk the page
// loads (`script[type=module]`, `link[rel=modulepreload]`, the chunks a loaded chunk imports, and
// each chunk's `__vite__mapDeps` list), its text fetched from its own URL, its exports through
// `import(<the same URL>)` (already evaluated, so nothing runs again).
//
// Only chunks of the page's module graph that the page has loaded are imported: a chunk named by
// a module script or a modulepreload element, one a loaded chunk imports statically, or a chunk
// of the graph (named by a loaded chunk's mapDeps list or import()) that the browser fetched as
// a script or preload (Resource Timing `initiatorType` script or link, never our own fetches). A
// lazily loaded chunk that has not been fetched yet is scanned as text but never imported, and
// a script the graph does not name (a classic script, a worker, a worklet) is never imported:
// importing it would run it a second time, as a module, in this window.
//
// Module-scope variables (the README's `[[Scopes]]` reach, read by hostd over CDP) are not
// visible to page code; SPEC v1.1 gives shim-l3 no op to ask hostd for them, so a value reachable
// only that way is not found here (see README "Deviations").
import { decodeString, lex } from "../tokens";
import { get, isBag, sourceOf } from "../util";
import type { ModuleSystem, Unit } from "./types";

export interface ViteEnv {
  /** SharedJSContext's document (where Steam's chunks load). */
  doc: Document;
  /**
   * Absolute URLs the browser fetched to load a script or a preload (Resource Timing entries with
   * `initiatorType` "script" or "link"). They only mark chunks of the module graph as loaded.
   */
  resources(): string[];
  fetchText(url: string): Promise<string | null>;
  importModule(url: string): Promise<unknown>;
}

const MAX_CHUNKS = 2000;

/** Chunk references in a chunk's text: static imports (loaded) and every other chunk path (mapDeps, dynamic imports). */
export function chunkRefs(src: string): { imports: string[]; others: string[] } {
  const imports: string[] = [];
  const others: string[] = [];
  lex(src, {
    str(raw, prevChar, prevWord) {
      if (raw.length > 512) return;
      const v = decodeString(raw);
      if (!/^\.{1,2}\/[^\s"'`]*\.js(?:\?[^\s"'`]*)?$/.test(v)) return;
      if (prevWord === "from" || (prevWord === "import" && prevChar === "a")) imports.push(v);
      else others.push(v);
    },
    ident() {},
  });
  return { imports, others };
}

/**
 * A rolldown or esbuild CommonJS wrapper (`() => (t || (e((t = {exports: {}}).exports, t), …), t.exports)`):
 * calling it returns the module's `module.exports`, which is cached once the module has run.
 */
export function isCommonJsWrapper(fn: unknown): boolean {
  if (typeof fn !== "function" || get(fn, "length") !== 0) return false;
  const src = sourceOf(fn);
  return src !== null && isCommonJsWrapperSource(src);
}

/** The source test of {@link isCommonJsWrapper} (separate so tests can apply it to Steam's files as text). */
export function isCommonJsWrapperSource(src: string): boolean {
  if (src.length > 400) return false;
  const s = src.replace(/\s+/g, "");
  return /^(?:\(\)=>|function[\w$]*\(\)\{return)/.test(s) && s.includes("exports:{}") && /\.exports\)?;?\}?$/.test(s);
}

export class ViteRegistry implements ModuleSystem {
  readonly era = "vite" as const;
  private cached: Unit[] | null = null;
  private texts = new Map<string, Promise<string | null>>();

  constructor(private readonly env: ViteEnv) {}

  describe(): string {
    return `vite chunks (${this.cached?.length ?? 0})`;
  }

  private abs(ref: string, base: string): string | null {
    try {
      const u = new URL(ref, base);
      const origin = new URL(this.env.doc.baseURI).origin;
      return u.origin === origin && /\.js$/.test(u.pathname) ? u.href : null;
    } catch {
      return null;
    }
  }

  private text(url: string): Promise<string | null> {
    let t = this.texts.get(url);
    if (!t) {
      t = this.env.fetchText(url).catch(() => null);
      this.texts.set(url, t);
    }
    return t;
  }

  /** Every chunk URL the page loads or names, and which of them are loaded. */
  async discover(): Promise<{ all: string[]; loaded: Set<string> }> {
    const doc = this.env.doc;
    const base = doc.baseURI;
    const loaded = new Set<string>();
    const all = new Set<string>();
    const queue: string[] = [];
    const add = (u: string | null, isLoaded: boolean): void => {
      if (!u || all.size >= MAX_CHUNKS) return;
      if (isLoaded) loaded.add(u);
      if (!all.has(u)) {
        all.add(u);
        queue.push(u);
      }
    };
    for (const el of Array.from(doc.querySelectorAll('script[type="module"][src]'))) add(this.abs(el.getAttribute("src") ?? "", base), true);
    for (const el of Array.from(doc.querySelectorAll('link[rel="modulepreload"][href]'))) add(this.abs(el.getAttribute("href") ?? "", base), true);
    while (queue.length) {
      const u = queue.shift()!;
      const src = await this.text(u);
      if (src === null) continue;
      const refs = chunkRefs(src);
      for (const r of refs.imports) add(this.abs(r, u), loaded.has(u));
      for (const r of refs.others) add(this.abs(r, u), false);
    }
    // A chunk of the graph the browser fetched as a script or preload is loaded (lazy chunks the
    // app has imported). URLs the graph does not name are not chunks of it and stay out.
    for (const r of this.env.resources()) {
      const u = this.abs(r, base);
      if (u && all.has(u)) loaded.add(u);
    }
    // A chunk is loaded if a loaded chunk imports it statically (fixed point over the import graph).
    let grew = true;
    while (grew) {
      grew = false;
      for (const u of all) {
        if (!loaded.has(u)) continue;
        const src = await this.text(u);
        if (src === null) continue;
        for (const r of chunkRefs(src).imports) {
          const a = this.abs(r, u);
          if (a && all.has(a) && !loaded.has(a)) {
            loaded.add(a);
            grew = true;
          }
        }
      }
    }
    return { all: [...all], loaded };
  }

  async units(): Promise<Unit[]> {
    if (this.cached) return this.cached;
    const { all, loaded } = await this.discover();
    this.cached = all.map((url) => ({
      id: url,
      source: () => this.text(url),
      values: async () => {
        if (!loaded.has(url)) return [];
        let ns: unknown;
        try {
          ns = await this.env.importModule(url);
        } catch {
          return [];
        }
        const vals: unknown[] = [ns];
        if (!isBag(ns)) return vals;
        let names: string[] = [];
        try {
          names = Object.keys(ns);
        } catch {
          names = [];
        }
        for (const k of names) {
          const v = get(ns, k);
          vals.push(v);
          if (isCommonJsWrapper(v)) {
            try {
              vals.push((v as () => unknown)());
            } catch {
              // a module that throws on load is not ours to fix
            }
          }
        }
        return vals;
      },
    }));
    return this.cached;
  }
}
