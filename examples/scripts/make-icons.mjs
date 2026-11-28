// SPDX-License-Identifier: BSD-3-Clause
// Draws the 64x64 RGBA icons of the plugin template and the examples (assets/icon.png). The PNGs
// are committed, so builds do not need this script; run it after changing a glyph:
//
//   node examples/scripts/make-icons.mjs
//
// Each icon is a rounded tile with one glyph, drawn with 4x4 supersampling and written as a plain
// PNG (one IDAT chunk, filter 0) with node:zlib. The output is deterministic.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32, deflateSync } from "node:zlib";

const SIZE = 64;
const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..");

/** Fraction of the 4x4 sub-samples of pixel (x, y) for which `inside(fx, fy)` holds. */
function coverage(x, y, inside) {
  let hit = 0;
  for (let sy = 0; sy < 4; sy++) for (let sx = 0; sx < 4; sx++) if (inside(x + (sx + 0.5) / 4, y + (sy + 0.5) / 4)) hit++;
  return hit / 16;
}

const shapes = {
  roundRect: (x0, y0, x1, y1, r) => (fx, fy) => {
    if (fx < x0 || fx > x1 || fy < y0 || fy > y1) return false;
    const cx = Math.min(Math.max(fx, x0 + r), x1 - r);
    const cy = Math.min(Math.max(fy, y0 + r), y1 - r);
    return (fx - cx) ** 2 + (fy - cy) ** 2 <= r * r;
  },
  circle: (cx, cy, r) => (fx, fy) => (fx - cx) ** 2 + (fy - cy) ** 2 <= r * r,
  ring: (cx, cy, r0, r1) => (fx, fy) => {
    const d = (fx - cx) ** 2 + (fy - cy) ** 2;
    return d >= r0 * r0 && d <= r1 * r1;
  },
  /** Even-odd point-in-polygon. */
  polygon: (pts) => (fx, fy) => {
    let inside = false;
    for (let i = 0, j = pts.length - 1; i < pts.length; j = i++) {
      const [xi, yi] = pts[i];
      const [xj, yj] = pts[j];
      if (yi > fy !== yj > fy && fx < ((xj - xi) * (fy - yi)) / (yj - yi) + xi) inside = !inside;
    }
    return inside;
  },
};

function draw(layers) {
  const px = new Uint8Array(SIZE * SIZE * 4);
  for (let y = 0; y < SIZE; y++) {
    for (let x = 0; x < SIZE; x++) {
      const i = (y * SIZE + x) * 4;
      for (const [color, inside] of layers) {
        const alpha = coverage(x, y, inside);
        if (alpha === 0) continue;
        const a0 = px[i + 3] / 255;
        const a = alpha + a0 * (1 - alpha);
        for (let c = 0; c < 3; c++) px[i + c] = Math.round((color[c] * alpha + px[i + c] * a0 * (1 - alpha)) / a);
        px[i + 3] = Math.round(a * 255);
      }
    }
  }
  return px;
}

function chunk(type, data) {
  const head = Buffer.alloc(8);
  head.writeUInt32BE(data.length, 0);
  head.write(type, 4, "ascii");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])) >>> 0, 0);
  return Buffer.concat([head, data, crc]);
}

function png(px) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(SIZE, 0);
  ihdr.writeUInt32BE(SIZE, 4);
  ihdr.set([8, 6, 0, 0, 0], 8); // 8-bit RGBA, no interlace
  const raw = Buffer.alloc(SIZE * (SIZE * 4 + 1));
  for (let y = 0; y < SIZE; y++) raw.set(px.subarray(y * SIZE * 4, (y + 1) * SIZE * 4), y * (SIZE * 4 + 1) + 1);
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", deflateSync(raw, { level: 9 })), chunk("IEND", Buffer.alloc(0))]);
}

const { roundRect, circle, ring, polygon } = shapes;
const TILE = [20, 33, 48];
const WHITE = [236, 242, 248];
const tile = [TILE, roundRect(2, 2, 62, 62, 12)];

const ICONS = {
  // A porthole: the template's generic plugin.
  "template/common/assets/icon.png": [tile, [[86, 170, 230], ring(32, 32, 14, 20)], [[180, 222, 250], circle(32, 32, 11)], [WHITE, circle(27, 27, 3)]],
  // A speech bubble.
  "examples/hello-panel/assets/icon.png": [tile, [[110, 200, 140], roundRect(12, 14, 52, 42, 8)], [[110, 200, 140], polygon([[20, 40], [32, 40], [18, 52]])], [WHITE, circle(24, 28, 3)], [WHITE, circle(32, 28, 3)], [WHITE, circle(40, 28, 3)]],
  // A note with a folded corner.
  "examples/game-notes/assets/icon.png": [
    tile,
    [[245, 205, 95], polygon([[16, 10], [40, 10], [48, 18], [48, 54], [16, 54]])],
    [[200, 160, 60], polygon([[40, 10], [48, 18], [40, 18]])],
    ...[24, 32, 40].map((y) => [TILE, roundRect(21, y, 43, y + 3, 1.5)]),
  ],
  // A lightning bolt.
  "examples/tdp-presets/assets/icon.png": [tile, [[250, 180, 60], polygon([[36, 8], [16, 36], [30, 36], [26, 56], [48, 26], [34, 26], [40, 8]])]],
  // A film frame with a play mark.
  "examples/store-media/assets/icon.png": [
    tile,
    [[102, 192, 244], roundRect(10, 16, 54, 48, 5)],
    ...[13, 25, 37, 49].map((x) => [TILE, roundRect(x - 2, 18, x + 2, 21, 1)]),
    ...[13, 25, 37, 49].map((x) => [TILE, roundRect(x - 2, 43, x + 2, 46, 1)]),
    [WHITE, polygon([[27, 24], [27, 40], [40, 32]])],
  ],
  // A terminal prompt.
  "examples/launch-env/assets/icon.png": [
    tile,
    [[60, 72, 90], roundRect(8, 12, 56, 52, 6)],
    [[120, 230, 160], polygon([[16, 22], [28, 31], [16, 40], [16, 35], [22, 31], [16, 27]])],
    [[120, 230, 160], roundRect(31, 37, 47, 41, 1.5)],
  ],
};

for (const [rel, layers] of Object.entries(ICONS)) {
  const out = join(repo, rel);
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, png(draw(layers)));
  console.log(`wrote ${rel}`);
}
