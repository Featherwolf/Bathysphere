// SPDX-License-Identifier: GPL-2.0-or-later
// The Quick Access point's live scan: Steam mounts the menu renderer only once its main window is
// up, which can take longer than the first 10 s after injection.
import assert from "node:assert/strict";
import { test } from "node:test";
import { scanTick } from "../src/points/qam";

test("the live scan looks every 250 ms for 10 s, then every 2 s, and gives up 3 minutes in", () => {
  const steps = Array.from({ length: 720 }, (_, i) => scanTick(i + 1));
  assert.deepEqual(steps.slice(0, 40), Array(40).fill("look"));
  assert.deepEqual(steps.slice(40, 48), [...Array(7).fill("wait"), "look"]);
  assert.equal(steps.filter((s) => s === "look").length, 40 + 84);
  assert.equal(steps.indexOf("last"), 719, "the last tick is 720 × 250 ms = 3 minutes");
});
