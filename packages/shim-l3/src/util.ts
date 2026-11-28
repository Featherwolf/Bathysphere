// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Small helpers shared by every part of shim-l3. Steam's objects are untrusted and may throw
// from getters or proxies, so every read of them goes through `get`/`own`, which never throw.

export type Bag = Record<string | symbol, unknown>;

/** An object or function (something with properties). */
export function isBag(v: unknown): v is Bag {
  return (typeof v === "object" && v !== null) || typeof v === "function";
}

/** A plain JSON object (not an array, not null). */
export function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** `o[k]`, or undefined when that throws. */
export function get(o: unknown, k: string | symbol): unknown {
  if (!isBag(o)) return undefined;
  try {
    return (o as Bag)[k];
  } catch {
    return undefined;
  }
}

/** An own data property's value without running a getter, or undefined. */
export function own(o: unknown, k: string | symbol): unknown {
  if (!isBag(o)) return undefined;
  try {
    const d = Object.getOwnPropertyDescriptor(o, k);
    return d && "value" in d ? d.value : undefined;
  } catch {
    return undefined;
  }
}

/** Does `o` have an own property `k`? Never throws. */
export function hasOwn(o: unknown, k: string): boolean {
  if (!isBag(o)) return false;
  try {
    return Object.prototype.hasOwnProperty.call(o, k);
  } catch {
    return false;
  }
}

/** `k in o`, never throwing. */
export function has(o: unknown, k: string): boolean {
  if (!isBag(o)) return false;
  try {
    return k in (o as object);
  } catch {
    return false;
  }
}

/** Own enumerable string keys, or [] when that throws. */
export function keys(o: unknown): string[] {
  if (!isBag(o)) return [];
  try {
    return Object.keys(o);
  } catch {
    return [];
  }
}

/** The source text of a function, through the intrinsic (never the value's own toString). */
const fnToString = Function.prototype.toString;
export function sourceOf(fn: unknown): string | null {
  if (typeof fn !== "function") return null;
  try {
    return fnToString.call(fn);
  } catch {
    return null;
  }
}

/** Calls `fn` and swallows anything it throws (shim-l3 must never break Steam). */
export function safely(fn: () => void): void {
  try {
    fn();
  } catch {
    // Steam's state changed under us; the next tick tries again.
  }
}

/** Timers and the clock, injectable for tests. */
export interface Clock {
  now(): number;
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(h: unknown): void;
  setInterval(fn: () => void, ms: number): unknown;
  clearInterval(h: unknown): void;
  /** Runs `fn` before the next paint (or after `ms` 16 when there is no rAF). */
  frame(fn: () => void): unknown;
}

export function realClock(win: (Window & typeof globalThis) | null): Clock {
  const w = win ?? (typeof window !== "undefined" ? window : null);
  const st = (fn: () => void, ms: number): unknown => (w ? w.setTimeout(fn, ms) : setTimeout(fn, ms));
  return {
    now: () => Date.now(),
    setTimeout: st,
    clearTimeout: (h) => (w ? w.clearTimeout(h as number) : clearTimeout(h as ReturnType<typeof setTimeout>)),
    setInterval: (fn, ms) => (w ? w.setInterval(fn, ms) : setInterval(fn, ms)),
    clearInterval: (h) => (w ? w.clearInterval(h as number) : clearInterval(h as ReturnType<typeof setInterval>)),
    frame: (fn) => (w && typeof w.requestAnimationFrame === "function" ? w.requestAnimationFrame(() => fn()) : st(fn, 16)),
  };
}

/** Counts string length in Unicode scalar values (SPEC Conventions). */
export function chars(s: string): number {
  return [...s].length;
}

/** `s` cut to at most `n` scalar values (for health reasons and logs). */
export function clip(s: string, n = 200): string {
  const a = [...s];
  return a.length <= n ? s : `${a.slice(0, n - 1).join("")}…`;
}

/** A tiny bounded debug log (never sent anywhere; tests and developers read it). */
export class Log {
  readonly lines: string[] = [];
  constructor(private readonly max = 200) {}
  add(msg: string): void {
    this.lines.push(msg);
    if (this.lines.length > this.max) this.lines.shift();
  }
}
