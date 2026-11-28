// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The webpack-era module registry (anchors/README.md "Units"): the module factories in
// `__webpack_require__.m`, reached by pushing a probe chunk onto `webpackChunksteamui` (as
// @decky/ui 4 did), and their exports through the module cache `__webpack_require__.c`, or
// `__webpack_require__(id)` for a module that has not run yet.
import { get, isBag, keys, sourceOf } from "../util";
import type { ModuleSystem, Unit } from "./types";

type Require = ((id: string) => unknown) & { m?: Record<string, unknown>; c?: Record<string, unknown> };

/** Steam's webpack chunk array, if this is a webpack-era client. */
export function webpackChunks(root: unknown): unknown[] | null {
  const a = get(root, "webpackChunksteamui");
  return Array.isArray(a) ? a : null;
}

/**
 * `__webpack_require__`, captured by pushing a chunk whose runtime callback receives it. The
 * probe entry is taken out of the array again; nothing else in it is touched.
 */
export function captureRequire(root: unknown): Require | null {
  const chunks = webpackChunks(root);
  if (!chunks) return null;
  let req: Require | null = null;
  const probe: unknown[] = [[Symbol("bathysphere-l3-probe")], {}, (r: unknown) => {
    if (typeof r === "function") req = r as Require;
  }];
  try {
    const push = get(chunks, "push");
    if (typeof push !== "function") return null;
    Reflect.apply(push, chunks, [probe]);
  } catch {
    return null;
  }
  try {
    const i = chunks.lastIndexOf(probe);
    if (i >= 0) chunks.splice(i, 1);
  } catch {
    // The array is Steam's; leaving our entry in it is harmless.
  }
  return req;
}

export class WebpackRegistry implements ModuleSystem {
  readonly era = "webpack" as const;
  private cached: Unit[] | null = null;

  constructor(private readonly req: Require) {}

  static from(root: unknown): WebpackRegistry | null {
    const r = captureRequire(root);
    return r ? new WebpackRegistry(r) : null;
  }

  describe(): string {
    return `webpack registry (${keys(get(this.req, "m")).length} modules)`;
  }

  async units(): Promise<Unit[]> {
    if (this.cached) return this.cached;
    const m = get(this.req, "m");
    const req = this.req;
    const out: Unit[] = [];
    for (const id of keys(m)) {
      out.push({
        id,
        source: async () => sourceOf(get(m, id)),
        values: async () => {
          const cache = get(req, "c");
          let exp: unknown = get(get(cache, id), "exports");
          if (exp === undefined) {
            try {
              exp = req(id);
            } catch {
              return [];
            }
          }
          const vals: unknown[] = [exp];
          if (isBag(exp)) for (const k of keys(exp)) vals.push(get(exp, k));
          return vals;
        },
      });
    }
    this.cached = out;
    return out;
  }
}
