// SPDX-License-Identifier: GPL-2.0-or-later
// The anchor packs the tests hand to shim-l3: the shipped packs (anchors/*.json, owned by
// compat-ci) with the `elements` point of test/elements-point.json (step 4a keeps it out of the
// shipped packs until its paint budget and frame backstop exist; steamui.test.ts verifies its
// lookups on Steam's real UI code), and a pack with one lookup taken out (to see the points that
// list it pause).
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");

export function shippedPack(era: "webpack" | "vite"): Record<string, unknown> {
  return JSON.parse(readFileSync(join(PKG, `anchors/${era}.json`), "utf8")) as Record<string, unknown>;
}

/** The `elements` point and its lookups, per era. */
export function elementsPoint(era: "webpack" | "vite"): { point: { description: string; lookups: string[] }; lookups: { id: string }[] } {
  return (JSON.parse(readFileSync(join(PKG, "test/elements-point.json"), "utf8")) as Record<string, ReturnType<typeof elementsPoint>>)[era]!;
}

/** The pack the tests run with: the shipped one with the `elements` point. */
export function testPack(era: "webpack" | "vite"): Record<string, unknown> {
  const p = shippedPack(era) as { lookups: unknown[]; points: Record<string, unknown> };
  const e = elementsPoint(era);
  p.lookups.push(...e.lookups);
  p.points["elements"] = e.point;
  return p as unknown as Record<string, unknown>;
}

/** The test pack without the lookup `id` (and without it in every point's lookups). */
export function packWithout(era: "webpack" | "vite", id: string): Record<string, unknown> {
  const p = testPack(era) as { lookups: { id: string }[]; points: Record<string, { lookups: string[] }> };
  if (!p.lookups.some((l) => l.id === id)) throw new Error(`the ${era} test pack has no ${id}`);
  p.lookups = p.lookups.filter((l) => l.id !== id);
  for (const pt of Object.values(p.points)) pt.lookups = pt.lookups.filter((l) => l !== id);
  return p as unknown as Record<string, unknown>;
}
