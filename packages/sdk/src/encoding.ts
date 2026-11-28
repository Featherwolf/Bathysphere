// SPDX-License-Identifier: MIT
/**
 * Base64 and UTF-8 helpers that need nothing from the environment. Inside the runtime
 * `TextEncoder`/`TextDecoder` exist (SPEC §5.2) and are used when present; the fallbacks keep the
 * SDK usable anywhere.
 */

const ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const CHUNK = 0x2000;

let encodeTable: Uint8Array | undefined;
let decodeTable: Int16Array | undefined;

function encTable(): Uint8Array {
  if (!encodeTable) {
    encodeTable = new Uint8Array(64);
    for (let i = 0; i < 64; i++) encodeTable[i] = ALPHABET.charCodeAt(i);
  }
  return encodeTable;
}

function decTable(): Int16Array {
  if (!decodeTable) {
    decodeTable = new Int16Array(128).fill(-1);
    for (let i = 0; i < 64; i++) decodeTable[ALPHABET.charCodeAt(i)] = i;
    // URL-safe alphabet is accepted on input.
    decodeTable[0x2d] = 62; // -
    decodeTable[0x5f] = 63; // _
  }
  return decodeTable;
}

/** Converts code units (each < 0x10000) to a string without quadratic concatenation. */
function codesToString(codes: ArrayLike<number>, length: number): string {
  const parts: string[] = [];
  for (let i = 0; i < length; i += CHUNK) {
    const end = Math.min(length, i + CHUNK);
    const slice: number[] = new Array<number>(end - i);
    for (let j = i; j < end; j++) slice[j - i] = codes[j]!;
    parts.push(String.fromCharCode(...slice));
  }
  return parts.join("");
}

/** Standard base64 (with `=` padding) of `bytes`. */
export function encodeBase64(bytes: Uint8Array): string {
  const t = encTable();
  const len = bytes.length;
  const out = new Uint8Array(Math.ceil(len / 3) * 4);
  let o = 0;
  let i = 0;
  for (; i + 2 < len; i += 3) {
    const n = (bytes[i]! << 16) | (bytes[i + 1]! << 8) | bytes[i + 2]!;
    out[o++] = t[(n >>> 18) & 63]!;
    out[o++] = t[(n >>> 12) & 63]!;
    out[o++] = t[(n >>> 6) & 63]!;
    out[o++] = t[n & 63]!;
  }
  const rest = len - i;
  if (rest === 1) {
    const n = bytes[i]! << 16;
    out[o++] = t[(n >>> 18) & 63]!;
    out[o++] = t[(n >>> 12) & 63]!;
    out[o++] = 0x3d;
    out[o++] = 0x3d;
  } else if (rest === 2) {
    const n = (bytes[i]! << 16) | (bytes[i + 1]! << 8);
    out[o++] = t[(n >>> 18) & 63]!;
    out[o++] = t[(n >>> 12) & 63]!;
    out[o++] = t[(n >>> 6) & 63]!;
    out[o++] = 0x3d;
  }
  return codesToString(out, o);
}

/**
 * Decodes base64 (standard or URL-safe alphabet, padding optional, ASCII whitespace ignored).
 * Throws `TypeError` on any other character or an impossible length.
 */
export function decodeBase64(text: string): Uint8Array {
  if (typeof text !== "string") throw new TypeError("decodeBase64: expected a string");
  const t = decTable();
  const sextets = new Uint8Array(text.length);
  let n = 0;
  let padding = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c === 0x20 || c === 0x09 || c === 0x0a || c === 0x0d || c === 0x0c) continue;
    if (c === 0x3d) {
      padding++;
      continue;
    }
    const v = c < 128 ? t[c]! : -1;
    if (v < 0 || padding > 0) {
      throw new TypeError(`decodeBase64: invalid character at index ${i}`);
    }
    sextets[n++] = v;
  }
  if (n % 4 === 1 || padding > 2 || (padding > 0 && (n + padding) % 4 !== 0)) {
    throw new TypeError("decodeBase64: invalid length");
  }
  const outLen = Math.floor((n * 3) / 4);
  const out = new Uint8Array(outLen);
  let o = 0;
  let i = 0;
  for (; i + 3 < n; i += 4) {
    const v = (sextets[i]! << 18) | (sextets[i + 1]! << 12) | (sextets[i + 2]! << 6) | sextets[i + 3]!;
    out[o++] = (v >>> 16) & 0xff;
    out[o++] = (v >>> 8) & 0xff;
    out[o++] = v & 0xff;
  }
  const rest = n - i;
  if (rest === 2) {
    const v = (sextets[i]! << 18) | (sextets[i + 1]! << 12);
    out[o++] = (v >>> 16) & 0xff;
  } else if (rest === 3) {
    const v = (sextets[i]! << 18) | (sextets[i + 1]! << 12) | (sextets[i + 2]! << 6);
    out[o++] = (v >>> 16) & 0xff;
    out[o++] = (v >>> 8) & 0xff;
  }
  return out;
}

interface TextCodecs {
  TextEncoder?: new () => { encode(input: string): Uint8Array };
  TextDecoder?: new (label?: string) => { decode(input: Uint8Array): string };
}

function codecs(): TextCodecs {
  return globalThis as unknown as TextCodecs;
}

/** UTF-8 bytes of `text` (lone surrogates become U+FFFD, as with `TextEncoder`). */
export function utf8Encode(text: string): Uint8Array {
  const E = codecs().TextEncoder;
  if (typeof E === "function") return new E().encode(text);
  return utf8EncodeFallback(text);
}

/** Decodes UTF-8 like `TextDecoder("utf-8")`: invalid sequences become U+FFFD, a leading BOM is dropped. */
export function utf8Decode(bytes: Uint8Array): string {
  const D = codecs().TextDecoder;
  if (typeof D === "function") return new D("utf-8").decode(bytes);
  return utf8DecodeFallback(bytes);
}

/** @internal Pure-JS UTF-8 encoder (exported for tests). */
export function utf8EncodeFallback(text: string): Uint8Array {
  const out = new Uint8Array(text.length * 3);
  let o = 0;
  for (let i = 0; i < text.length; i++) {
    let c = text.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff) {
      const d = i + 1 < text.length ? text.charCodeAt(i + 1) : 0;
      if (d >= 0xdc00 && d <= 0xdfff) {
        c = 0x10000 + ((c - 0xd800) << 10) + (d - 0xdc00);
        i++;
      } else {
        c = 0xfffd;
      }
    } else if (c >= 0xdc00 && c <= 0xdfff) {
      c = 0xfffd;
    }
    if (c < 0x80) {
      out[o++] = c;
    } else if (c < 0x800) {
      out[o++] = 0xc0 | (c >> 6);
      out[o++] = 0x80 | (c & 0x3f);
    } else if (c < 0x10000) {
      out[o++] = 0xe0 | (c >> 12);
      out[o++] = 0x80 | ((c >> 6) & 0x3f);
      out[o++] = 0x80 | (c & 0x3f);
    } else {
      out[o++] = 0xf0 | (c >> 18);
      out[o++] = 0x80 | ((c >> 12) & 0x3f);
      out[o++] = 0x80 | ((c >> 6) & 0x3f);
      out[o++] = 0x80 | (c & 0x3f);
    }
  }
  return out.slice(0, o);
}

/** @internal Pure-JS UTF-8 decoder following the WHATWG Encoding algorithm (exported for tests). */
export function utf8DecodeFallback(bytes: Uint8Array): string {
  const units = new Uint16Array(bytes.length + 1);
  let u = 0;
  let needed = 0;
  let seen = 0;
  let cp = 0;
  let lower = 0x80;
  let upper = 0xbf;
  const push = (code: number): void => {
    if (code > 0xffff) {
      const v = code - 0x10000;
      units[u++] = 0xd800 + (v >> 10);
      units[u++] = 0xdc00 + (v & 0x3ff);
    } else {
      units[u++] = code;
    }
  };
  for (let i = 0; i < bytes.length; i++) {
    const b = bytes[i]!;
    if (needed === 0) {
      if (b <= 0x7f) {
        push(b);
      } else if (b >= 0xc2 && b <= 0xdf) {
        needed = 1;
        cp = b & 0x1f;
      } else if (b >= 0xe0 && b <= 0xef) {
        if (b === 0xe0) lower = 0xa0;
        if (b === 0xed) upper = 0x9f;
        needed = 2;
        cp = b & 0x0f;
      } else if (b >= 0xf0 && b <= 0xf4) {
        if (b === 0xf0) lower = 0x90;
        if (b === 0xf4) upper = 0x8f;
        needed = 3;
        cp = b & 0x07;
      } else {
        push(0xfffd);
      }
      continue;
    }
    if (b < lower || b > upper) {
      needed = 0;
      seen = 0;
      cp = 0;
      lower = 0x80;
      upper = 0xbf;
      push(0xfffd);
      i--; // reprocess this byte as a lead byte
      continue;
    }
    lower = 0x80;
    upper = 0xbf;
    cp = (cp << 6) | (b & 0x3f);
    seen++;
    if (seen === needed) {
      push(cp);
      needed = 0;
      seen = 0;
      cp = 0;
    }
  }
  if (needed !== 0) push(0xfffd);
  const start = u > 0 && units[0] === 0xfeff ? 1 : 0;
  return codesToString(units.subarray(start), u - start);
}

/** Bytes of a `Uint8Array`, `ArrayBuffer` or any typed-array/`DataView` view, without copying. */
export function toBytes(data: Uint8Array | ArrayBuffer | ArrayBufferView): Uint8Array {
  if (data instanceof Uint8Array) return data;
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  throw new TypeError("expected a Uint8Array, ArrayBuffer or ArrayBufferView");
}

/** True for values {@link toBytes} accepts. */
export function isBinary(data: unknown): data is Uint8Array | ArrayBuffer | ArrayBufferView {
  return data instanceof ArrayBuffer || ArrayBuffer.isView(data);
}
