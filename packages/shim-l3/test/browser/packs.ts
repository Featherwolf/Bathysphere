// SPDX-License-Identifier: GPL-2.0-or-later
// The anchor packs the tests hand to shim-l3: the shipped packs (anchors/*.json, owned by
// compat-ci), and a shipped pack with one lookup taken out (to see the points that list it pause).
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");

export function shippedPack(era: "webpack" | "vite"): Record<string, unknown> {
  return JSON.parse(readFileSync(join(PKG, `anchors/${era}.json`), "utf8")) as Record<string, unknown>;
}

/** The pack the tests run with: the shipped one, unchanged. */
export function testPack(era: "webpack" | "vite"): Record<string, unknown> {
  return shippedPack(era);
}

/** A shipped pack without the lookup `id` (and without it in every point's lookups). */
export function packWithout(era: "webpack" | "vite", id: string): Record<string, unknown> {
  const p = shippedPack(era) as { lookups: { id: string }[]; points: Record<string, { lookups: string[] }> };
  if (!p.lookups.some((l) => l.id === id)) throw new Error(`the shipped ${era} pack has no ${id}`);
  p.lookups = p.lookups.filter((l) => l.id !== id);
  for (const pt of Object.values(p.points)) pt.lookups = pt.lookups.filter((l) => l !== id);
  return p as unknown as Record<string, unknown>;
}
