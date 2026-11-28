// SPDX-License-Identifier: GPL-2.0-or-later
// Member probing on Steam objects: every read is guarded, nothing is assumed to exist (SPEC §7:
// members of the core stores are probed at runtime, never assumed).
import type { Adapter } from "./adapter";

type Bag = Record<string, unknown>;

export function isBag(v: unknown): v is Bag {
  return (typeof v === "object" || typeof v === "function") && v !== null;
}

/** `o[k]`, or undefined when `o` is not an object or the read throws. */
export function member(o: unknown, k: string): unknown {
  if (!isBag(o)) return undefined;
  try {
    return o[k];
  } catch {
    return undefined;
  }
}

/** `o.a.b.c` with every step probed. */
export function path(o: unknown, ...keys: string[]): unknown {
  let cur = o;
  for (const k of keys) {
    cur = member(cur, k);
    if (cur === undefined || cur === null) return cur;
  }
  return cur;
}

/** Call method `k` of `o` when it is a function; undefined when it is missing or throws. */
export function invoke(o: unknown, k: string, ...args: unknown[]): unknown {
  const f = member(o, k);
  if (typeof f !== "function") return undefined;
  try {
    return Reflect.apply(f as (...a: unknown[]) => unknown, o, args);
  } catch {
    return undefined;
  }
}

export function str(v: unknown): string | undefined {
  return typeof v === "string" ? v : undefined;
}

export function num(v: unknown): number | undefined {
  if (typeof v === "number" && Number.isFinite(v)) return v;
  if (typeof v === "string" && /^-?[0-9]{1,16}$/.test(v)) return Number(v);
  return undefined;
}

/** A Steam registration's unregister handle (`{unregister}`; `Unregister` in some callback lists). */
export function unregisterer(handle: unknown): () => void {
  return () => {
    if (invoke(handle, "unregister") === undefined) invoke(handle, "Unregister");
  };
}

/** Register through the adapter; returns the disposer, or null when Steam refused or lacks it. */
export function register(adapter: Adapter, key: string, ...args: unknown[]): (() => void) | null {
  try {
    const h = adapter.call(key, ...args);
    return unregisterer(h);
  } catch {
    return null;
  }
}

/** Iterate a Steam iterable (array, Map values iterator, MobX array) with a cap. */
export function items(v: unknown, cap: number): unknown[] {
  const out: unknown[] = [];
  if (!isBag(v)) return out;
  try {
    if (Array.isArray(v)) {
      for (let i = 0; i < v.length && out.length < cap; i++) out.push(v[i]);
      return out;
    }
    if (typeof (v as { [Symbol.iterator]?: unknown })[Symbol.iterator] !== "function") return out;
    for (const x of v as unknown as Iterable<unknown>) {
      out.push(x);
      if (out.length >= cap) break;
    }
  } catch {
    // A broken iterator yields what it gave so far.
  }
  return out;
}
