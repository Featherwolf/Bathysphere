// SPDX-License-Identifier: MIT
import type { Json } from "../types.js";

/** Plain object (`{}` literal, `Object.create(null)`), not an array, class instance or null. */
export function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const proto = Object.getPrototypeOf(value) as unknown;
  return proto === Object.prototype || proto === null;
}

/** Object-ish record (plain object or class instance), not array/null. */
export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Byte length of `text` in UTF-8, without allocating. */
export function utf8Length(text: string): number {
  let n = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (c >= 0xd800 && c <= 0xdbff && i + 1 < text.length) {
      const d = text.charCodeAt(i + 1);
      if (d >= 0xdc00 && d <= 0xdfff) {
        n += 4;
        i++;
      } else n += 3;
    } else n += 3;
  }
  return n;
}

/**
 * Returns the reason `value` is not JSON-compatible (functions, `undefined` in arrays, NaN,
 * Infinity, bigint, symbols, cycles, class instances), or `undefined` if it is.
 * Object properties whose value is `undefined` are allowed (JSON drops them).
 */
export function jsonProblem(value: unknown, path = "value", seen: Set<object> = new Set()): string | undefined {
  switch (typeof value) {
    case "string":
    case "boolean":
      return undefined;
    case "number":
      return Number.isFinite(value) ? undefined : `${path} is ${String(value)} (not representable in JSON)`;
    case "undefined":
      return `${path} is undefined`;
    case "object": {
      if (value === null) return undefined;
      if (seen.has(value)) return `${path} contains a cycle`;
      if (Array.isArray(value)) {
        seen.add(value);
        for (let i = 0; i < value.length; i++) {
          const p = jsonProblem(value[i], `${path}[${i}]`, seen);
          if (p) return p;
        }
        seen.delete(value);
        return undefined;
      }
      if (!isPlainObject(value)) return `${path} is not a plain object`;
      seen.add(value);
      for (const k of Object.keys(value)) {
        const v = value[k];
        if (v === undefined) continue;
        const p = jsonProblem(v, `${path}.${k}`, seen);
        if (p) return p;
      }
      seen.delete(value);
      return undefined;
    }
    default:
      return `${path} is a ${typeof value}`;
  }
}

export function isJson(value: unknown): value is Json {
  return jsonProblem(value) === undefined;
}

/** The §5.2 inline payload rule: bytes carried inline in a param or result, encoded, ≤ 768 KiB. */
export const MAX_INLINE_BYTES = 768 * 1024;

/**
 * Size of `s` as it travels inside a JSON line: UTF-8 bytes after JSON escaping, without the
 * quotes (base64 is ASCII, so for base64 this is its length).
 */
export function inlineBytes(s: string): number {
  // Fast path: ASCII without characters JSON escapes.
  if (/^[\x20-\x21\x23-\x5b\x5d-\x7e]*$/.test(s)) return s.length;
  return utf8Length(JSON.stringify(s)) - 2;
}

/** Number of Unicode scalar values (what SPEC limits written in "chars" count). */
export function charLength(s: string): number {
  let n = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
      const d = s.charCodeAt(i + 1);
      if (d >= 0xdc00 && d <= 0xdfff) i++;
    }
    n++;
  }
  return n;
}
