// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
//
// Draws assets/icon.png: a 64x64 RGBA glyph of a store card with a play mark (a game page with
// media on it). Run with `npm run icon`; the PNG is committed, so builds do not need this.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";

const SIZE = 64;
const px = new Uint8Array(SIZE * SIZE * 4);

/** Coverage of a rounded rectangle at pixel (x, y), sampled 4x4 for smooth edges. */
function roundRect(x, y, x0, y0, x1, y1, r) {
  let hit = 0;
  for (let sy = 0; sy < 4; sy++) {
    for (let sx = 0; sx < 4; sx++) {
      const fx = x + (sx + 0.5) / 4;
      const fy = y + (sy + 0.5) / 4;
      if (fx < x0 || fx > x1 || fy < y0 || fy > y1) continue;
      const cx = Math.min(Math.max(fx, x0 + r), x1 - r);
      const cy = Math.min(Math.max(fy, y0 + r), y1 - r);
      if ((fx - cx) ** 2 + (fy - cy) ** 2 <= r * r) hit++;
    }
  }
  return hit / 16;
}

/** Coverage of the triangle (ax,ay)-(bx,by)-(cx,cy). */
function triangle(x, y, a, b, c) {
  const side = (p, q, r) => (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
  let hit = 0;
  for (let sy = 0; sy < 4; sy++) {
    for (let sx = 0; sx < 4; sx++) {
      const p = [x + (sx + 0.5) / 4, y + (sy + 0.5) / 4];
      const d1 = side(a, b, p);
      const d2 = side(b, c, p);
      const d3 = side(c, a, p);
      if ((d1 >= 0 && d2 >= 0 && d3 >= 0) || (d1 <= 0 && d2 <= 0 && d3 <= 0)) hit++;
    }
  }
  return hit / 16;
}

function blend(i, [r, g, b], alpha) {
  const a0 = px[i + 3] / 255;
  const a = alpha + a0 * (1 - alpha);
  if (a === 0) return;
  px[i] = Math.round((r * alpha + px[i] * a0 * (1 - alpha)) / a);
  px[i + 1] = Math.round((g * alpha + px[i + 1] * a0 * (1 - alpha)) / a);
  px[i + 2] = Math.round((b * alpha + px[i + 2] * a0 * (1 - alpha)) / a);
  px[i + 3] = Math.round(a * 255);
}

for (let y = 0; y < SIZE; y++) {
  for (let x = 0; x < SIZE; x++) {
    const i = (y * SIZE + x) * 4;
    blend(i, [27, 40, 56], roundRect(x, y, 2, 2, 62, 62, 12)); // tile
    blend(i, [102, 192, 244], roundRect(x, y, 11, 14, 53, 40, 4)); // media hero
    blend(i, [255, 255, 255], triangle(x, y, [27, 20], [27, 34], [39, 27])); // play mark
    blend(i, [199, 213, 224], roundRect(x, y, 11, 45, 53, 49, 2)); // text line
    blend(i, [199, 213, 224], roundRect(x, y, 11, 53, 39, 57, 2)); // shorter text line
  }
}

const crcTable = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});
function crc32(buf) {
  let c = 0xffffffff;
  for (const b of buf) c = crcTable[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
function chunk(type, data) {
  const out = Buffer.alloc(12 + data.length);
  out.writeUInt32BE(data.length, 0);
  out.write(type, 4, "ascii");
  data.copy(out, 8);
  out.writeUInt32BE(crc32(out.subarray(4, 8 + data.length)), 8 + data.length);
  return out;
}

const ihdr = Buffer.alloc(13);
ihdr.writeUInt32BE(SIZE, 0);
ihdr.writeUInt32BE(SIZE, 4);
ihdr[8] = 8; // bit depth
ihdr[9] = 6; // RGBA
const raw = Buffer.alloc(SIZE * (SIZE * 4 + 1));
for (let y = 0; y < SIZE; y++) {
  raw[y * (SIZE * 4 + 1)] = 0; // no filter
  Buffer.from(px.subarray(y * SIZE * 4, (y + 1) * SIZE * 4)).copy(raw, y * (SIZE * 4 + 1) + 1);
}
const png = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  chunk("IHDR", ihdr),
  chunk("IDAT", deflateSync(raw, { level: 9 })),
  chunk("IEND", Buffer.alloc(0)),
]);
const out = join(dirname(fileURLToPath(import.meta.url)), "..", "assets", "icon.png");
writeFileSync(out, png);
console.log(`wrote ${out} (${png.length} bytes)`);
