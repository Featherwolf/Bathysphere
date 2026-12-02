// SPDX-License-Identifier: MIT
/**
 * String and path rules shared by the broker checks, ported from bathys-proto (`rules.rs`,
 * `rpc/broker.rs`) so the fake host refuses what hostd refuses. Lengths written in chars count
 * Unicode scalar values; lengths in bytes count UTF-8 bytes (SPEC Conventions).
 */
import { hostnameProblem, webUrlProblem } from "@bathysphere/sdk";
import { protoHasControl } from "./proto-wasm.js";

const encoder = new TextEncoder();

/** UTF-8 length of `s` (lone surrogates count as the 3 bytes of U+FFFD, as on the wire). */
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

/** UTF-8 bytes of `s`. */
export function utf8(s: string): Uint8Array {
  return encoder.encode(s);
}

/** Number of Unicode scalar values (`[...s].length`). */
export function charLength(s: string): number {
  let n = 0;
  for (const _ of s) n++;
  return n;
}

// General_Category Cc, Cf, Zl, Zp, Co, Cs or Cn (SPEC Conventions). bathys-proto's own Unicode
// tables decide (through its wasm, ./proto-wasm.ts); Node's ICU tables are the fallback, and can
// differ for code points assigned in a newer Unicode version than one of the two knows (Cn).
const CONTROL = /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Co}\p{Cs}\p{Cn}]/u;

/** Does `s` hold a "control character" in the SPEC's sense? */
export function hasControl(s: string): boolean {
  // Printable ASCII never does: skip the module for the common case.
  if (/^[\x20-\x7e]*$/.test(s)) return false;
  return protoHasControl(s) ?? CONTROL.test(s);
}

/** Every byte printable ASCII (0x20–0x7E)? */
export function isPrintableAscii(s: string): boolean {
  return /^[\x20-\x7e]*$/.test(s);
}

/** One package path segment: `[A-Za-z0-9_-][A-Za-z0-9._-]*`. */
export function isPathSegment(seg: string): boolean {
  return /^[A-Za-z0-9_-][A-Za-z0-9._-]*$/.test(seg);
}

/** Why `p` is not a package path (`^SEG(/SEG)*$`, ≤ 256 chars), or `undefined`. */
export function relPathProblem(p: string): string | undefined {
  if (p.length === 0 || utf8Length(p) > 256) return "must be 1 to 256 characters";
  if (p.startsWith("/")) return "must be relative, not absolute";
  const segs = p.split("/");
  if (segs.some((s) => s === "." || s === "..")) return "must not have `.` or `..` segments";
  if (!segs.every(isPathSegment)) return "segments must match [A-Za-z0-9_-][A-Za-z0-9._-]* (no empty or hidden segments)";
  return undefined;
}

export function isPackagePath(p: string): boolean {
  return relPathProblem(p) === undefined;
}

/** Padded standard base64 (non-empty). */
export function isBase64(s: string): boolean {
  if (s.length === 0 || s.length % 4 !== 0) return false;
  let pad = 0;
  while (pad < s.length && s[s.length - 1 - pad] === "=") pad++;
  return pad <= 2 && /^[A-Za-z0-9+/]*$/.test(s.slice(0, s.length - pad));
}

export interface WebUrl {
  /** ASCII-lowercased host. */
  host: string;
  port: number | undefined;
  /** Path, query and fragment as written. */
  tail: string;
}

/**
 * `bathys_proto::rules::parse_web_url`: `https://` only, ≤ `maxBytes`, no userinfo, a public
 * hostname after ASCII lowercasing, an optional decimal port, a tail of visible ASCII without `\`.
 */
export function parseWebUrl(url: string, maxBytes = 2048): WebUrl | string {
  const res = webUrlProblem(url, maxBytes);
  if (typeof res === "string") return res;
  const rest = url.slice("https://".length);
  const m = /[/?#]/.exec(rest);
  const end = m ? m.index : rest.length;
  const authority = rest.slice(0, end);
  const colon = authority.lastIndexOf(":");
  const host = (colon >= 0 ? authority.slice(0, colon) : authority).replace(/[A-Z]+/g, (x) => x.toLowerCase());
  return { host, port: res.port, tail: rest.slice(end) };
}

export function isHostname(s: string): boolean {
  return hostnameProblem(s) === undefined;
}

/** Environment and launch-variable names: `^[A-Za-z_][A-Za-z0-9_]*$`, ≤ 128 bytes. */
export function isEnvName(s: string): boolean {
  return s.length > 0 && s.length <= 128 && /^[A-Za-z_][A-Za-z0-9_]*$/.test(s);
}

/** Characters a launch-option value may contain: `^[A-Za-z0-9_.,:=+@^-]{1,128}$` (§3.2). */
export function isLaunchValue(s: string): boolean {
  return /^[A-Za-z0-9_.,:=+@^-]{1,128}$/.test(s);
}

/** Compact JSON byte size, the measure of every "as compact JSON" limit. */
export function jsonBytes(v: unknown): number {
  const text = JSON.stringify(v);
  return text === undefined ? 0 : utf8Length(text);
}

/** Code point order (= UTF-8 byte order): `storage.keys` and the host's JSON map order. */
export function byCodePoint(a: string, b: string): number {
  const n = Math.min(a.length, b.length);
  for (let i = 0; i < n; i++) {
    const x = a.codePointAt(i)!;
    const y = b.codePointAt(i)!;
    if (x !== y) return x - y;
    if (x > 0xffff) i++;
  }
  return a.length - b.length;
}

/** Does any string (or key) inside the JSON value hold a lone UTF-16 surrogate? */
export function hasLoneSurrogate(v: unknown): boolean {
  if (typeof v === "string") return !v.isWellFormed();
  if (Array.isArray(v)) return v.some(hasLoneSurrogate);
  if (v !== null && typeof v === "object") {
    for (const [k, x] of Object.entries(v)) if (!k.isWellFormed() || hasLoneSurrogate(x)) return true;
  }
  return false;
}

/** A plain JSON object (not an array, not null). */
export function isObject(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === "object" && !Array.isArray(v);
}

/** Deep copy through JSON, as everything that crosses the wire. */
export function wire<T>(v: T): T {
  return v === undefined ? v : (JSON.parse(JSON.stringify(v)) as T);
}

/** Base64 of bytes. */
export function toBase64(b: Uint8Array): string {
  return Buffer.from(b.buffer, b.byteOffset, b.byteLength).toString("base64");
}

/** Bytes of padded standard base64 (the caller checked it with {@link isBase64}). */
export function fromBase64(s: string): Uint8Array {
  return new Uint8Array(Buffer.from(s, "base64"));
}

/** Decode file bytes as UTF-8, invalid sequences replaced with U+FFFD (§5.3 `encoding`). */
export function decodeUtf8Lossy(b: Uint8Array): string {
  return new TextDecoder("utf-8", { fatal: false }).decode(b);
}

/** Is `b` valid UTF-8? */
export function isValidUtf8(b: Uint8Array): boolean {
  try {
    new TextDecoder("utf-8", { fatal: true }).decode(b);
    return true;
  } catch {
    return false;
  }
}

/** Encode bytes in a §5.3 `encoding`. */
export function encodeBytes(b: Uint8Array, encoding: "utf8" | "base64"): string {
  return encoding === "base64" ? toBase64(b) : decodeUtf8Lossy(b);
}

/** Inline payload rule (§5.2): an encoded payload is at most 768 KiB. */
export const MAX_INLINE_BYTES = 768 * 1024;

/** Encoded size of a payload as it travels (UTF-8 of the JSON string body). */
export function inlineSize(encoded: string): number {
  return utf8Length(JSON.stringify(encoded)) - 2;
}
