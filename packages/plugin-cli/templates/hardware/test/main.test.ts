// SPDX-License-Identifier: MIT
// Run with `bathys-plugin test`: it builds the plugin first and sets BATHYS_PLUGIN_DIR.
import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeHost, textContent } from "@bathysphere/fake-host";

const pluginDir = process.env.BATHYS_PLUGIN_DIR ?? "dist";
const mode = (process.env.BATHYS_FAKE_HOST_MODE ?? "auto") as "auto" | "native" | "vm";

const pick = (n: Record<string, unknown> | undefined) => (n ? { value: n.value, valueLabel: n.valueLabel, min: n.min, max: n.max } : undefined);

test("moving the slider sets the TDP", async () => {
  const host = await FakeHost.start({ pluginDir, mode });
  try {
    const panel = await host.render("panel", "main");
    // The fake device's TDP is 10 W in 3..15 W.
    assert.deepEqual(pick(panel.find({ type: "slider" })), { value: 10, valueLabel: "10 W", min: 3, max: 15 });
    await host.change("TDP", 12);
    await host.settle(); // the re-rendered tree arrives after the handler's reply
    assert.deepEqual(host.callsTo("system.tdp.set").map((c) => c.params), [{ watts: 12 }]);
    assert.deepEqual(pick(panel.find({ type: "slider" })), { value: 12, valueLabel: "12 W", min: 3, max: 15 });
  } finally {
    await host.stop();
  }
});

test("a device without TDP control gets a message instead of the slider", async () => {
  const host = await FakeHost.start({ pluginDir, mode, fixtures: { device: { knobs: { tdp: null } } } });
  try {
    const panel = await host.render("panel", "main");
    assert.match(textContent(panel.tree), /no TDP control/);
  } finally {
    await host.stop();
  }
});

test("hardware.changed refreshes the panel", async () => {
  const host = await FakeHost.start({ pluginDir, mode });
  try {
    const panel = await host.render("panel", "main");
    assert.equal(await host.events.emit("hardware.changed", { knob: "tdp", reason: "lease-ended" }), true);
    await host.settle();
    assert.match(textContent(panel.tree), /Last change: lease-ended/);
  } finally {
    await host.stop();
  }
});
