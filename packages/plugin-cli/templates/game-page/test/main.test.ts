// SPDX-License-Identifier: MIT
// Run with `bathys-plugin test`: it builds the plugin first and sets BATHYS_PLUGIN_DIR.
import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeHost, textContent } from "@bathysphere/fake-host";

const pluginDir = process.env.BATHYS_PLUGIN_DIR ?? "dist";
const mode = (process.env.BATHYS_FAKE_HOST_MODE ?? "auto") as "auto" | "native" | "vm";

test("the game page section shows the game's details", async () => {
  const host = await FakeHost.start({ pluginDir, mode });
  try {
    // The fake library has Dota 2 (570, installed) and Team Fortress 2 (440, not installed).
    const section = await host.render("gamePageSection", "info", { appid: 570 });
    const text = textContent(section.tree);
    assert.match(text, /Dota 2/);
    assert.match(text, /dota 2 beta/);
    assert.deepEqual(host.callsTo("steam.apps.details").map((c) => c.params), [{ appid: 570 }]);
  } finally {
    await host.stop();
  }
});

test("the panel lists installed games only", async () => {
  const host = await FakeHost.start({ pluginDir, mode });
  try {
    const panel = await host.render("panel", "main");
    const text = textContent(panel.tree);
    assert.match(text, /Dota 2/);
    assert.doesNotMatch(text, /Team Fortress 2/);
  } finally {
    await host.stop();
  }
});
