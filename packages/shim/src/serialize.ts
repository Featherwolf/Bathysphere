// SPDX-License-Identifier: GPL-2.0-or-later
// Serialising Steam values for `steam.call` and `steam.store.get` (SPEC §5.3):
//
// - never JSON.stringify on a Steam object (only on primitives); no toJSON, no prototype chain;
// - own string-keyed properties only; data properties are read, accessor properties run only on
//   objects MobX reports as observable (they carry MobX's administration symbol), other accessors
//   read as null; function values read as null; keys the never-list refuses are left out;
// - JSON depth ≤ 8 (a deeper container becomes null), cycles become null, `undefined` at the top
//   becomes null (inside objects the key is left out, inside arrays it is null);
// - incremental: slices of at most `sliceMs` (< 20 ms), yielding to Steam's event loop between
//   them; EQUOTA once 256 KiB are written or 20,000 values visited.
// Native Maps and Sets (brand-checked with the realm's own intrinsics, so another window's Map
// works too) become arrays of [key, value] pairs and of values; Dates become Unix ms.
import { ShimError } from "./errors";
import { jsonString, utf8Length } from "./wire";

export const MAX_RESULT_BYTES = 256 * 1024;
export const MAX_RESULT_DEPTH = 8;
export const MAX_VISITED_VALUES = 20_000;
/** Slices stay below §5.3's 20 ms with room for one long getter. */
export const SLICE_MS = 12;

export interface SerializeOptions {
  now(): number;
  /** Resolves on a later turn of the event loop. */
  yieldNow(): Promise<void>;
  /** False once the shim was replaced or stopped: serialising stops with EINTERNAL. */
  alive(): boolean;
  /** Keys to leave out (the never-list). */
  dropKey(key: string): boolean;
  maxBytes?: number;
  maxValues?: number;
  maxDepth?: number;
  sliceMs?: number;
}

// Intrinsics captured when the bundle loads, so later changes to the prototypes cannot steer us.
const mapSize = Object.getOwnPropertyDescriptor(Map.prototype, "size")?.get;
const mapEntries = Map.prototype.entries;
const setSize = Object.getOwnPropertyDescriptor(Set.prototype, "size")?.get;
const setValues = Set.prototype.values;
const dateTime = Date.prototype.getTime;
const isArray = Array.isArray;
const ownKeys = Reflect.ownKeys;
const getDesc = Object.getOwnPropertyDescriptor;
const ownSymbols = Object.getOwnPropertySymbols;

function brand(fn: ((this: unknown) => unknown) | undefined, v: object): boolean {
  if (fn === undefined) return false;
  try {
    Reflect.apply(fn, v, []);
    return true;
  } catch {
    return false;
  }
}

/** Does MobX report `o` as observable? MobX 5/6 put a `Symbol("mobx administration")` on it. */
export function isMobxObservable(o: object): boolean {
  try {
    return ownSymbols(o).some((s) => s.description === "mobx administration");
  } catch {
    return false;
  }
}

/** Own property `key` of `o` under the §5.3 rules: `{ok:false}` when there is no own property. */
export function readOwn(o: object, key: string, observable: boolean): { ok: boolean; value: unknown } {
  let d: PropertyDescriptor | undefined;
  try {
    d = getDesc(o, key);
  } catch {
    return { ok: true, value: null };
  }
  if (d === undefined) return { ok: false, value: undefined };
  if ("value" in d) return { ok: true, value: d.value };
  if (!observable || typeof d.get !== "function") return { ok: true, value: null };
  try {
    return { ok: true, value: Reflect.apply(d.get, o, []) };
  } catch {
    return { ok: true, value: null };
  }
}

interface ObjFrame {
  k: 0;
  o: object;
  keys: string[];
  i: number;
  n: number;
  depth: number;
  observable: boolean;
}
interface ArrFrame {
  k: 1;
  o: object;
  len: number;
  i: number;
  depth: number;
  observable: boolean;
  /** A list we built ourselves (Map/Set contents): read by index directly. */
  own: unknown[] | null;
}
type Frame = ObjFrame | ArrFrame;

/** Serialise `value` to JSON text under the rules above. Throws ShimError EQUOTA / EINTERNAL. */
export async function serialize(value: unknown, opt: SerializeOptions): Promise<string> {
  const maxBytes = opt.maxBytes ?? MAX_RESULT_BYTES;
  const maxValues = opt.maxValues ?? MAX_VISITED_VALUES;
  const maxDepth = opt.maxDepth ?? MAX_RESULT_DEPTH;
  const sliceMs = opt.sliceMs ?? SLICE_MS;
  const out: string[] = [];
  let bytes = 0;
  let visited = 0;
  const stack: Frame[] = [];
  const onPath = new Set<object>();
  let sliceStart = opt.now();
  let steps = 0;

  const emit = (s: string): void => {
    bytes += utf8Length(s);
    if (bytes > maxBytes) throw new ShimError("EQUOTA", `result larger than ${maxBytes} bytes`);
    out.push(s);
  };

  const list = (o: object, depth: number, items: unknown[]): void => {
    onPath.add(o);
    emit("[");
    stack.push({ k: 1, o, len: items.length, i: 0, depth, observable: false, own: items });
  };

  /** Write a primitive, or open a container frame. `depth` is the container depth it would have. */
  const visit = (v: unknown, depth: number): void => {
    visited++;
    if (visited > maxValues) throw new ShimError("EQUOTA", `more than ${maxValues} values`);
    switch (typeof v) {
      case "string":
        if (v.length > maxBytes) throw new ShimError("EQUOTA", `result larger than ${maxBytes} bytes`);
        emit(jsonString(v));
        return;
      case "number":
        emit(Number.isFinite(v) ? String(v) : "null");
        return;
      case "boolean":
        emit(v ? "true" : "false");
        return;
      case "bigint":
        emit(`"${v.toString(10)}"`);
        return;
      case "object":
        break;
      default:
        // undefined, function, symbol
        emit("null");
        return;
    }
    if (v === null) {
      emit("null");
      return;
    }
    const o = v as object;
    if (depth > maxDepth || onPath.has(o)) {
      emit("null");
      return;
    }
    let arr: boolean;
    try {
      arr = isArray(o);
    } catch {
      // A revoked proxy.
      emit("null");
      return;
    }
    if (arr) {
      let len = 0;
      try {
        const l = (o as unknown[]).length;
        len = typeof l === "number" && l >= 0 ? Math.floor(l) : 0;
      } catch {
        len = 0;
      }
      onPath.add(o);
      emit("[");
      stack.push({ k: 1, o, len, i: 0, depth, observable: isMobxObservable(o), own: null });
      return;
    }
    if (brand(mapSize as (this: unknown) => unknown, o)) {
      const pairs: unknown[] = [];
      try {
        const it = Reflect.apply(mapEntries, o, []) as IterableIterator<[unknown, unknown]>;
        for (const [key, val] of it) {
          pairs.push([key, val]);
          if (pairs.length > maxValues) throw new ShimError("EQUOTA", `more than ${maxValues} values`);
        }
      } catch (e) {
        if (e instanceof ShimError) throw e;
      }
      list(o, depth, pairs);
      return;
    }
    if (brand(setSize as (this: unknown) => unknown, o)) {
      const vals: unknown[] = [];
      try {
        const it = Reflect.apply(setValues, o, []) as IterableIterator<unknown>;
        for (const x of it) {
          vals.push(x);
          if (vals.length > maxValues) throw new ShimError("EQUOTA", `more than ${maxValues} values`);
        }
      } catch (e) {
        if (e instanceof ShimError) throw e;
      }
      list(o, depth, vals);
      return;
    }
    if (brand(dateTime as (this: unknown) => unknown, o)) {
      const t = Reflect.apply(dateTime, o, []) as number;
      emit(Number.isFinite(t) ? String(t) : "null");
      return;
    }
    let keys: string[] = [];
    try {
      keys = ownKeys(o).filter((k): k is string => typeof k === "string" && !opt.dropKey(k));
    } catch {
      keys = [];
    }
    if (keys.length > maxValues) throw new ShimError("EQUOTA", `more than ${maxValues} values`);
    onPath.add(o);
    emit("{");
    stack.push({ k: 0, o, keys, i: 0, n: 0, depth, observable: isMobxObservable(o) });
  };

  visit(value, 1);
  while (stack.length > 0) {
    if (++steps % 64 === 0 && opt.now() - sliceStart >= sliceMs) {
      await opt.yieldNow();
      if (!opt.alive()) throw new ShimError("EINTERNAL", "the shim was replaced while serialising");
      sliceStart = opt.now();
    }
    const f = stack[stack.length - 1]!;
    if (f.k === 1) {
      if (f.i >= f.len) {
        stack.pop();
        onPath.delete(f.o);
        emit("]");
        continue;
      }
      const i = f.i++;
      if (i > 0) emit(",");
      let v: unknown;
      if (f.own !== null) v = f.own[i];
      else {
        const r = readOwn(f.o, String(i), f.observable);
        v = r.ok ? r.value : null;
      }
      visit(v === undefined ? null : v, f.depth + 1);
      continue;
    }
    if (f.i >= f.keys.length) {
      stack.pop();
      onPath.delete(f.o);
      emit("}");
      continue;
    }
    const key = f.keys[f.i++]!;
    const r = readOwn(f.o, key, f.observable);
    if (!r.ok || r.value === undefined) continue;
    emit(f.n++ > 0 ? `,${jsonString(key)}:` : `${jsonString(key)}:`);
    visit(r.value, f.depth + 1);
  }
  return out.join("");
}
