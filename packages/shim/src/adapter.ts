// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L2-adapter
//
// The shim's only view of Steam (SPEC §7). Every touch of `SteamClient`, every read of a core
// store from the global object, the CDP binding and Steam's build stamp go through this file:
//
// - `call(key, ...args)`: `SteamClient.<Ns>.<Method>` for keys in CONTRACT.METHODS only, with a
//   runtime `typeof` probe and the contract's arity checked against `args.length`;
// - `probe()`: the `hello.contract` health report (missing methods, arity mismatches);
// - `store(name)`: one of the 13 core stores (CONTRACT.STORES); members are probed by callers;
// - `takeBinding(name)`: the per-injection CDP binding, copied into a closure and deleted from
//   the global object (§7.1: nothing of the shim stays on window);
// - `build()`: the page's CLSTAMP and which bundler era it comes from.
//
// `root` is the global object; tests pass a fake one.
import { CONTRACT } from "./contract.generated";
import { ShimError } from "./errors";

type AnyFn = (...args: unknown[]) => unknown;
type Bag = Record<string, unknown>;

export interface ArityMismatch {
  method: string;
  expected: number;
  actual: number;
}

export interface ContractHealth {
  ok: boolean;
  missing: string[];
  arity: ArityMismatch[];
}

/** `hello.contract.arity` holds at most this many entries (§7.1). */
export const MAX_ARITY_ENTRIES = 1000;

export type Bundler = "webpack" | "vite";

/** The global object as the shim uses it. */
export interface ShimRoot {
  addEventListener(type: string, fn: (ev: Event) => void): void;
  removeEventListener(type: string, fn: (ev: Event) => void): void;
  dispatchEvent(ev: Event): boolean;
}

export interface Adapter {
  readonly root: ShimRoot;
  probe(): ContractHealth;
  has(key: string): boolean;
  /** The contract arity of `key`: `{min, max}`, `null` (unknown), or `undefined` (not in the contract). */
  arity(key: string): { min: number; max: number } | null | undefined;
  call(key: string, ...args: unknown[]): unknown;
  store(name: string): unknown;
  takeBinding(name: string): ((payload: string) => void) | null;
  build(): { steamBuild: string; bundler: Bundler };
}

const METHODS = CONTRACT.METHODS as Record<string, { min: number; max: number } | null>;
const STORES: readonly string[] = CONTRACT.STORES;

function bag(v: unknown): Bag | undefined {
  return (typeof v === "object" || typeof v === "function") && v !== null ? (v as Bag) : undefined;
}

function split(key: string): [string, string] | null {
  const dot = key.indexOf(".");
  if (dot < 1 || dot !== key.lastIndexOf(".") || dot === key.length - 1) return null;
  return [key.slice(0, dot), key.slice(dot + 1)];
}

export function createAdapter(root: object = globalThis): Adapter {
  const g = root as Bag;
  const target = root as unknown as ShimRoot;

  const client = (): Bag | undefined => {
    try {
      return bag(g.SteamClient);
    } catch {
      return undefined;
    }
  };

  /** The namespace object and the function for a contract key, if both exist on this Steam. */
  const lookup = (key: string): { ns: Bag; fn: AnyFn } | null => {
    if (!Object.prototype.hasOwnProperty.call(METHODS, key)) return null;
    const parts = split(key);
    if (parts === null) return null;
    try {
      const ns = bag(client()?.[parts[0]]);
      const fn = ns?.[parts[1]];
      return ns !== undefined && typeof fn === "function" ? { ns, fn: fn as AnyFn } : null;
    } catch {
      return null;
    }
  };

  return {
    root: target,

    probe(): ContractHealth {
      const missing: string[] = [];
      const arity: ArityMismatch[] = [];
      for (const key of Object.keys(METHODS)) {
        const found = lookup(key);
        if (found === null) {
          missing.push(key);
          continue;
        }
        const want = METHODS[key];
        if (want === null || want === undefined) continue;
        let len = 0;
        try {
          len = typeof found.fn.length === "number" ? found.fn.length : 0;
        } catch {
          len = 0;
        }
        // CEF's native bindings (and rest-parameter functions) report length 0: no evidence.
        if (len !== 0 && (len < want.min || len > want.max) && arity.length < MAX_ARITY_ENTRIES) {
          arity.push({ method: key, expected: want.min, actual: len });
        }
      }
      return { ok: missing.length === 0 && arity.length === 0, missing, arity };
    },

    has(key: string): boolean {
      return lookup(key) !== null;
    },

    arity(key: string) {
      return Object.prototype.hasOwnProperty.call(METHODS, key) ? METHODS[key] : undefined;
    },

    call(key: string, ...args: unknown[]): unknown {
      if (!Object.prototype.hasOwnProperty.call(METHODS, key)) {
        throw new ShimError("ENOTSUP", "not in the L2 contract of this shim");
      }
      const want = METHODS[key];
      if (want === null || want === undefined) throw new ShimError("ENOTSUP", "no known arity on this Steam build");
      if (args.length < want.min || args.length > want.max) {
        throw new ShimError("EINVAL", want.min === want.max ? `takes ${want.min} args` : `takes ${want.min} to ${want.max} args`);
      }
      const found = lookup(key);
      if (found === null) throw new ShimError("ENOTSUP", "missing on this Steam build");
      try {
        return Reflect.apply(found.fn, found.ns, args);
      } catch (e) {
        let msg = "";
        try {
          msg = e instanceof Error ? String(e.message).slice(0, 200) : "";
        } catch {
          msg = "";
        }
        throw new ShimError("EINTERNAL", msg === "" ? "Steam threw" : `Steam threw: ${msg}`);
      }
    },

    store(name: string): unknown {
      if (!STORES.includes(name)) throw new ShimError("EINVAL", "not one of the core stores");
      try {
        return g[name];
      } catch {
        return undefined;
      }
    },

    takeBinding(name: string): ((payload: string) => void) | null {
      if (!/^b[0-9a-f]{32}$/.test(name)) return null;
      let fn: unknown;
      try {
        fn = g[name];
      } catch {
        return null;
      }
      if (typeof fn !== "function") return null;
      try {
        delete g[name];
      } catch {
        // A non-configurable property stays; the shim still works through its own copy.
      }
      const send = fn as AnyFn;
      return (payload: string) => {
        Reflect.apply(send, undefined, [payload]);
      };
    },

    build(): { steamBuild: string; bundler: Bundler } {
      // Steam's index.html sets CLSTAMP before its bundles load: `var CLSTAMP="…"` in the
      // webpack era (a declared global: non-configurable) and `globalThis.CLSTAMP="…"` since the
      // Vite switch (an assignment: configurable).
      let d: PropertyDescriptor | undefined;
      try {
        d = Object.getOwnPropertyDescriptor(root, "CLSTAMP");
      } catch {
        d = undefined;
      }
      const v: unknown = d !== undefined && "value" in d ? d.value : undefined;
      const steamBuild = typeof v === "string" && /^[0-9]{1,12}$/.test(v) ? v : typeof v === "number" && Number.isInteger(v) && v >= 0 ? String(v) : "";
      const bundler: Bundler = steamBuild === "" || d === undefined ? CONTRACT.steamBuild.bundler : d.configurable ? "vite" : "webpack";
      return { steamBuild, bundler };
    },
  };
}
