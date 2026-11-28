// SPDX-License-Identifier: MIT
// Run with `bathys-plugin test`: it builds the plugin first and sets BATHYS_PLUGIN_DIR.
import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeHost, textContent } from "@bathysphere/fake-host";

const pluginDir = process.env.BATHYS_PLUGIN_DIR ?? "dist";
const mode = (process.env.BATHYS_FAKE_HOST_MODE ?? "auto") as "auto" | "native" | "vm";

test("Add counts up by the step setting and the count is stored", async () => {
  const host = await FakeHost.start({ pluginDir, mode });
  try {
    const panel = await host.render("panel", "main");
    assert.match(textContent(panel.tree), /Count: 0/);
    await host.click("Add");
    await host.settle(); // the re-rendered tree arrives after the handler's reply
    assert.match(textContent(panel.tree), /Count: 1/);
    await host.setSetting("step", 5);
    await host.click("Add");
    await host.settle();
    assert.match(textContent(panel.tree), /Count: 6/);
    assert.equal(host.state.storage.get("count"), 6);
  } finally {
    await host.stop();
  }
});

test("Reset clears the count and shows a toast", async () => {
  const host = await FakeHost.start({ pluginDir, mode, fixtures: { storage: { count: 4 } } });
  try {
    const panel = await host.render("panel", "main");
    assert.match(textContent(panel.tree), /Count: 4/);
    await host.click("Reset");
    await host.settle();
    assert.match(textContent(panel.tree), /Count: 0/);
    assert.deepEqual(host.toasts.map((t) => t.title), ["Counter reset"]);
  } finally {
    await host.stop();
  }
});

test("the reset command works without an open panel", async () => {
  const host = await FakeHost.start({ pluginDir, mode, fixtures: { storage: { count: 2 } } });
  try {
    await host.command("reset");
    await host.settle();
    assert.equal(host.state.storage.get("count"), 0);
  } finally {
    await host.stop();
  }
});
