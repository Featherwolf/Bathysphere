// SPDX-License-Identifier: BSD-3-Clause
// The plugin's tests (`npm test`). FakeHost's default device has a TDP of 10 W in 3–15 W;
// fixtures.device changes it (a knob set to null has no backend: ENOTSUP).
import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeHost, type FakeHostOptions } from "@bathysphere/fake-host";

const pluginDir = process.env.BATHYS_PLUGIN_DIR ?? "dist";
const mode = (process.env.BATHYS_FAKE_HOST_MODE ?? "auto") as NonNullable<FakeHostOptions["mode"]>;

async function withPlugin(opts: Omit<FakeHostOptions, "pluginDir" | "mode">, fn: (host: FakeHost) => Promise<void>): Promise<void> {
  const host = await FakeHost.start({ pluginDir, mode, ...opts });
  try {
    await fn(host);
  } finally {
    await host.stop();
  }
}

const slider = (host: FakeHost) => {
  const n = host.surface("panel", "main")?.find({ key: "tdp" });
  return n && { value: n.value, valueLabel: n.valueLabel, min: n.min, max: n.max };
};

test("moving the slider sets the TDP and shows the value read back", async () => {
  await withPlugin({}, async (host) => {
    await host.render("panel", "main");
    assert.deepEqual(slider(host), { value: 10, valueLabel: "10 W", min: 3, max: 15 });
    await host.change("TDP", 12);
    await host.settle(); // the re-rendered tree arrives after the handler's reply
    assert.deepEqual(host.callsTo("system.tdp.set").map((c) => c.params), [{ watts: 12 }]);
    assert.equal(host.state.knobs.tdp?.watts, 12);
    assert.deepEqual(slider(host), { value: 12, valueLabel: "12 W", min: 3, max: 15 });
  });
});

test("a value someone else overwrote is reported, not hidden", async () => {
  // The next TDP write reads back a different value: Steam changed it.
  await withPlugin({ fixtures: { device: { readBack: { tdp: "Steam" } } } }, async (host) => {
    const panel = await host.render("panel", "main");
    await host.change("TDP", 12);
    await host.settle();
    assert.match(String(panel.find({ key: "problem" })?.text), /Something else changed the TDP/);
    assert.equal(slider(host)?.value, 10, "the panel shows what the device really has");
  });
});

test("a device without TDP control gets a message instead of the slider", async () => {
  await withPlugin({ fixtures: { device: { knobs: { tdp: null } } } }, async (host) => {
    const panel = await host.render("panel", "main");
    assert.equal(slider(host), undefined);
    assert.equal(panel.find({ key: "problem" })?.text, "This device has no TDP control.");
  });
});

test("hardware.changed re-reads the knob but never writes it", async () => {
  await withPlugin({}, async (host) => {
    const panel = await host.render("panel", "main");
    host.state.knobs.tdp!.watts = 7; // Steam's own slider moved it
    assert.equal(await host.events.emit("hardware.changed", { knob: "tdp", reason: "changed" }), true);
    await host.settle();
    assert.equal(panel.find({ key: "change" })?.text, "Last change: changed");
    assert.equal(slider(host)?.value, 7);
    assert.deepEqual(host.callsTo("system.tdp.set"), []);
  });
});

test("the device section follows its setting", async () => {
  await withPlugin({}, async (host) => {
    const panel = await host.render("panel", "main");
    assert.ok(panel.find({ label: "Model" }));
    await host.setSetting("showDevice", false);
    await host.settle(); // this panel renders asynchronously (it awaits system.info)
    assert.equal(panel.find({ label: "Model" }), undefined);
  });
});
