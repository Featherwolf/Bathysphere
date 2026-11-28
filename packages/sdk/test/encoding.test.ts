// SPDX-License-Identifier: MIT
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { decodeBase64, encodeBase64, utf8Decode, utf8Encode } from "@bathysphere/sdk";
import { utf8DecodeFallback, utf8EncodeFallback } from "../dist/encoding.js";

function randomBytes(n: number, seed: number): Uint8Array {
  const out = new Uint8Array(n);
  let x = seed >>> 0 || 1;
  for (let i = 0; i < n; i++) {
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    out[i] = x & 0xff;
  }
  return out;
}

describe("base64", () => {
  test("matches Buffer for all lengths 0..300 and a large buffer", () => {
    for (let n = 0; n <= 300; n++) {
      const bytes = randomBytes(n, n + 1);
      const expected = Buffer.from(bytes).toString("base64");
      assert.equal(encodeBase64(bytes), expected, `encode ${n}`);
      assert.deepEqual(decodeBase64(expected), bytes, `decode ${n}`);
    }
    const big = randomBytes(1_000_003, 99);
    const enc = encodeBase64(big);
    assert.equal(enc, Buffer.from(big).toString("base64"));
    assert.deepEqual(decodeBase64(enc), big);
  });

  test("decode accepts URL-safe alphabet, missing padding and whitespace", () => {
    const bytes = new Uint8Array([0xfb, 0xff, 0xfe, 0x01]);
    assert.deepEqual(decodeBase64("+//+AQ=="), bytes);
    assert.deepEqual(decodeBase64("-__-AQ"), bytes);
    assert.deepEqual(decodeBase64(" +//+\nAQ==\r\n"), bytes);
    assert.deepEqual(decodeBase64(""), new Uint8Array(0));
  });

  test("decode rejects invalid input", () => {
    for (const bad of ["a", "ab=c", "abc*", "ab===", "a===", "é", "Zm9v=Zm9v"]) {
      assert.throws(() => decodeBase64(bad), TypeError, bad);
    }
    assert.throws(() => decodeBase64(5 as any), TypeError);
  });
});

describe("utf8", () => {
  const samples = ["", "ascii", "café", "日本語テキスト", "emoji 🎮🕹️", "\u0000\u007f\u0080߿ࠀ￿", "𐍈𝄞"];

  test("utf8Encode/utf8Decode round-trip and agree with Buffer", () => {
    for (const s of samples) {
      assert.deepEqual(Buffer.from(utf8Encode(s)), Buffer.from(s, "utf8"), s);
      assert.equal(utf8Decode(utf8Encode(s)), s, s);
    }
  });

  test("pure-JS fallbacks agree with TextEncoder/TextDecoder", () => {
    const enc = new TextEncoder();
    const dec = new TextDecoder();
    for (const s of [...samples, "lone \ud800 high", "lone \udc00 low", "end \ud83c"]) {
      assert.deepEqual(utf8EncodeFallback(s), enc.encode(s), JSON.stringify(s));
    }
    const invalid: number[][] = [
      [0xff],
      [0xc0, 0x80],
      [0xe0, 0x80, 0x80],
      [0xed, 0xa0, 0x80],
      [0xf4, 0x90, 0x80, 0x80],
      [0xf0, 0x9f, 0x8e],
      [0x61, 0xe2, 0x82],
      [0xe2, 0x28, 0xa1],
      [0xef, 0xbb, 0xbf, 0x68, 0x69],
      [0x80, 0x80, 0x41],
    ];
    for (const bytes of invalid) {
      const u = new Uint8Array(bytes);
      assert.equal(utf8DecodeFallback(u), dec.decode(u), bytes.join(","));
    }
    for (let seed = 1; seed < 200; seed++) {
      const u = randomBytes(64, seed);
      assert.equal(utf8DecodeFallback(u), dec.decode(u), `random seed ${seed}`);
    }
    for (const s of samples) assert.equal(utf8DecodeFallback(enc.encode(s)), s);
  });
});
