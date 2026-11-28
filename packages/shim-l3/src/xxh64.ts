// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// xxHash64 (seed 0) and Steam's Vite CSS-module class names, the same derivation compat-ci uses
// (tools/compat-ci/bathys_compat/xxh.py): base64url(xxh64("<style path>\0<class name>")) with
// the digest big-endian, cut to 11 characters, `_` replaced by `-`, `_` in front when it starts
// with a digit, `-` appended. shim-l3 uses it only to check a pack's `cssModule` values; at
// runtime the pack's `value` is used as is.

const M = (1n << 64n) - 1n;
const P1 = 11400714785074694791n;
const P2 = 14029467366897019727n;
const P3 = 1609587929392839161n;
const P4 = 9650029242287828579n;
const P5 = 2870177450012600261n;

const rotl = (x: bigint, r: bigint): bigint => ((x << r) | (x >> (64n - r))) & M;
const round = (acc: bigint, lane: bigint): bigint => (rotl((acc + lane * P2) & M, 31n) * P1) & M;
const merge = (acc: bigint, val: bigint): bigint => ((acc ^ round(0n, val)) * P1 + P4) & M;

function u64(b: Uint8Array, p: number): bigint {
  let v = 0n;
  for (let i = 7; i >= 0; i--) v = (v << 8n) | BigInt(b[p + i]!);
  return v;
}

function u32(b: Uint8Array, p: number): bigint {
  return BigInt((b[p]! | (b[p + 1]! << 8) | (b[p + 2]! << 16)) >>> 0) + BigInt(b[p + 3]!) * 16777216n;
}

export function xxh64(data: Uint8Array): bigint {
  const n = data.length;
  let p = 0;
  let h: bigint;
  if (n >= 32) {
    let v1 = (P1 + P2) & M;
    let v2 = P2;
    let v3 = 0n;
    let v4 = (M + 1n - P1) & M;
    while (p + 32 <= n) {
      v1 = round(v1, u64(data, p));
      v2 = round(v2, u64(data, p + 8));
      v3 = round(v3, u64(data, p + 16));
      v4 = round(v4, u64(data, p + 24));
      p += 32;
    }
    h = (rotl(v1, 1n) + rotl(v2, 7n) + rotl(v3, 12n) + rotl(v4, 18n)) & M;
    for (const v of [v1, v2, v3, v4]) h = merge(h, v);
  } else {
    h = P5;
  }
  h = (h + BigInt(n)) & M;
  while (p + 8 <= n) {
    h ^= round(0n, u64(data, p));
    h = (rotl(h, 27n) * P1 + P4) & M;
    p += 8;
  }
  if (p + 4 <= n) {
    h ^= (u32(data, p) * P1) & M;
    h = (rotl(h, 23n) * P2 + P3) & M;
    p += 4;
  }
  while (p < n) {
    h ^= (BigInt(data[p]!) * P5) & M;
    h = (rotl(h, 11n) * P1) & M;
    p += 1;
  }
  h ^= h >> 33n;
  h = (h * P2) & M;
  h ^= h >> 29n;
  h = (h * P3) & M;
  h ^= h >> 32n;
  return h;
}

const B64URL = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

function base64url(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i]!;
    const b = bytes[i + 1];
    const c = bytes[i + 2];
    out += B64URL[a >> 2]!;
    out += B64URL[((a & 3) << 4) | ((b ?? 0) >> 4)]!;
    if (b !== undefined) out += B64URL[((b & 15) << 2) | ((c ?? 0) >> 6)]!;
    if (c !== undefined) out += B64URL[c & 63]!;
  }
  return out;
}

/** The class name Steam's Vite build gives `name` from the CSS module at `stylePath`. */
export function cssModuleClass(stylePath: string, name: string): string {
  const h = xxh64(new TextEncoder().encode(`${stylePath}\0${name}`));
  const digest = new Uint8Array(8);
  for (let i = 0; i < 8; i++) digest[i] = Number((h >> BigInt(56 - 8 * i)) & 0xffn);
  const s = base64url(digest).slice(0, 11).replace(/_/g, "-");
  return (/^[0-9]/.test(s) ? `_${s}` : s) + "-";
}
