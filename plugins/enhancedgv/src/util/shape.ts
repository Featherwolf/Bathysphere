// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** Type tests for JSON of unknown shape: replies, and cache entries read back from disk. */

export type Obj = Record<string, unknown>;

export const isObj = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);
export const isString = (v: unknown): v is string => typeof v === "string";
export const isNumber = (v: unknown): v is number => typeof v === "number";
export const isBoolean = (v: unknown): v is boolean => typeof v === "boolean";

/** An array whose every entry passes `entry`. */
export function isArrayOf(v: unknown, entry: (x: unknown) => boolean): boolean {
  return Array.isArray(v) && v.every(entry);
}

/** An object whose `keys` all pass `test`. */
export function hasAll(o: Obj, keys: readonly string[], test: (x: unknown) => boolean): boolean {
  return keys.every((k) => test(o[k]));
}
