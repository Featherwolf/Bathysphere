// SPDX-License-Identifier: GPL-2.0-or-later
// The home suggestion's place in Steam's recent-games row (points/home.ts).
import assert from "node:assert/strict";
import { test } from "node:test";
import { isRow, withFirst } from "../src/points/home";

test("the suggestion goes first, or after the running game and its separator", () => {
  assert.deepEqual(withFirst([570, 620], 413150), [413150, 570, 620]);
  assert.deepEqual(withFirst([570, 413150, 620], 413150), [413150, 570, 620], "once");
  assert.deepEqual(withFirst([570, 0, 620, 440], 413150), [570, 0, 413150, 620, 440], "the running game stays first");
  assert.deepEqual(withFirst([570, 0, 620], 570), [570, 0, 620], "the running game itself");
  assert.deepEqual(withFirst([570, 0, 620, 413150], 413150), [570, 0, 413150, 620]);
  assert.deepEqual(withFirst([], 413150), [413150]);
});

test("a row is known by its games, focus callback and featured flag, with no name", () => {
  assert.equal(isRow({ games: [], onItemFocus: () => {}, showFeaturedItem: true }), true);
  assert.equal(isRow({ games: [], onItemFocus: () => {}, showFeaturedItem: true, name: "x" }), false, "the carousel itself");
  assert.equal(isRow({ games: [], onItemFocus: () => {} }), false);
});

test("the bundle holds no /home/ path, which the release check refuses (a build path would leak through it)", async () => {
  const { readFileSync } = await import("node:fs");
  const { join } = await import("node:path");
  const src = readFileSync(join(process.cwd(), "dist", "shim-l3.js"), "utf8");
  assert.equal(src.includes("/home/"), false);
});
