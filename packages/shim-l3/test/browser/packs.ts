// SPDX-License-Identifier: GPL-2.0-or-later
// The anchor packs the tests hand to shim-l3: the shipped packs (anchors/*.json, owned by
// compat-ci) plus the one lookup shim-l3 needs for the game-page slot's own React root,
// `core.reactDomClient` (react-dom/client with createRoot), which the shipped packs do not have
// yet (README "Needed pack changes").
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");

export function shippedPack(era: "webpack" | "vite"): Record<string, unknown> {
  return JSON.parse(readFileSync(join(PKG, `anchors/${era}.json`), "utf8")) as Record<string, unknown>;
}

export const REACT_DOM_CLIENT = {
  id: "core.reactDomClient",
  description: "react-dom/client's exports object (createRoot): the game-page slot renders in its own React root on a host-owned element, with Steam's React.",
  kind: "export",
  eras: ["webpack", "vite"],
  cardinality: "one",
  reach: "module",
  find: { type: "object", members: ["createRoot", "hydrateRoot"] },
};

/** A shipped pack with `core.reactDomClient` added to the game-page point. */
export function testPack(era: "webpack" | "vite"): Record<string, unknown> {
  const p = shippedPack(era) as { lookups: unknown[]; points: Record<string, { lookups: string[] }> };
  p.lookups.push(REACT_DOM_CLIENT);
  p.points["gamePageSection"]!.lookups.push("core.reactDomClient");
  return p as unknown as Record<string, unknown>;
}
