// SPDX-License-Identifier: GPL-2.0-or-later
// JSON on the CDP wire (SPEC §7.1, Conventions): UTF-8 byte counts, well-formed strings, and
// strict checks of what hostd sends.

/** Largest shim → host payload, and largest host → shim message except the two below (§7.1). */
export const MAX_MESSAGE_BYTES = 1024 * 1024;
/** `surface.tree` and `modal.open` pushes (they go to shim-l3). */
export const MAX_TREE_PUSH_BYTES = 4 * 1024 * 1024;
/** `media.get` responses (they go to shim-l3). */
export const MAX_MEDIA_RESPONSE_BYTES = 8 * 1024 * 1024;
/** Message ids are integers 0..2^53−1 (§8.2). */
export const MAX_ID = Number.MAX_SAFE_INTEGER;

/** UTF-8 length of a JavaScript string (a lone surrogate counts as U+FFFD, 3 bytes). */
export function utf8Length(s: string): number {
  let n = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
      const d = s.charCodeAt(i + 1);
      if (d >= 0xdc00 && d <= 0xdfff) {
        n += 4;
        i++;
      } else n += 3;
    } else n += 3;
  }
  return n;
}

const LONE_SURROGATE = /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g;

/** `s` with every lone surrogate replaced by U+FFFD (Conventions: writers never emit one). */
export function wellFormed(s: string): string {
  return s.replace(LONE_SURROGATE, "\uFFFD");
}

/** JSON text of a string, well-formed. */
export function jsonString(s: string): string {
  return JSON.stringify(wellFormed(s));
}

/** JSON text of the shim's own plain data (never Steam objects: those go through serialize.ts). */
export function encodeOwn(v: unknown): string {
  return JSON.stringify(v, (_k, x: unknown) => (typeof x === "string" ? wellFormed(x) : x));
}

export type Json = null | boolean | number | string | Json[] | { [k: string]: Json };
export type JsonObject = { [k: string]: Json };

/** A JSON object (not an array, not null). */
export function isObject(v: unknown): v is JsonObject {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** Does `o` have exactly keys within `allowed`, including every one of `required`? */
export function hasOnly(o: JsonObject, allowed: readonly string[], required: readonly string[] = []): boolean {
  for (const k of Object.keys(o)) if (!allowed.includes(k)) return false;
  for (const k of required) if (!Object.prototype.hasOwnProperty.call(o, k)) return false;
  return true;
}

export function isId(v: unknown): v is number {
  return typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= MAX_ID;
}

/** `appid`: integer 1..4294967295 (§5.3). */
export function isAppId(v: unknown): v is number {
  return typeof v === "number" && Number.isInteger(v) && v >= 1 && v <= 4294967295;
}

/** An appid from Steam data (numbers, or decimal strings in some overviews). */
export function toAppId(v: unknown): number | null {
  const n = typeof v === "string" && /^[0-9]{1,10}$/.test(v) ? Number(v) : v;
  return isAppId(n) ? n : null;
}
