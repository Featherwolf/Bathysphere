// SPDX-License-Identifier: BSD-3-Clause
// Hello Panel under @bathysphere/fake-host (`bathys-plugin test`, vm and native mode).
import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeHost, type FakeHostOptions } from "@bathysphere/fake-host";
import type { Json } from "@bathysphere/sdk";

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

const node = (host: FakeHost, key: string) => host.surface("panel", "main")?.find({ key });

test("the toggle and the slider change the greeting and are stored", async () => {
  await withPlugin({}, async (host) => {
    const panel = await host.render("panel", "main");
    assert.equal(panel.errorCard, undefined);
    assert.equal(node(host, "greeting")?.text, "Hi there!");
    assert.equal(node(host, "reset")?.disabled, true);

    await host.click("Formal greeting"); // a toggle flips on A
    await host.settle();
    assert.equal(node(host, "formal")?.value, true);
    assert.equal(node(host, "greeting")?.text, "Good day!");

    await host.change("Excitement", 3);
    await host.settle();
    assert.equal(node(host, "excitement")?.value, 3);
    assert.equal(node(host, "excitement")?.valueLabel, "!!!");
    assert.equal(node(host, "greeting")?.text, "Good day!!!");
    assert.deepEqual(host.state.storage.get("prefs"), { formal: true, excitement: 3 });
    assert.equal(node(host, "reset")?.disabled, false);

    // The host refuses slider values outside the node's range before the plugin sees them.
    await assert.rejects(host.change("Excitement", 9));
  });
});

test("the values survive the sandbox stopping and starting again", async () => {
  await withPlugin({}, async (host) => {
    await host.render("panel", "main");
    await host.change("Excitement", 0);
    await host.settle();
    assert.equal(node(host, "opened")?.number, 1);

    await host.restart(); // a fresh sandbox: module variables are gone, storage is not
    assert.equal(node(host, "greeting")?.text, "Hi there");
    assert.equal(node(host, "excitement")?.valueLabel, "calm");
    assert.equal(node(host, "opened")?.number, 2);
  });
});

test("damaged or foreign stored values fall back to the defaults instead of breaking the panel", async () => {
  const damaged: Json[] = [{ formal: "yes", excitement: 99 }, [1, 2], "hello", { excitement: 2.5 }, null];
  for (const prefs of damaged) {
    await withPlugin({ fixtures: { storage: { prefs, opened: -4 } } }, async (host) => {
      const panel = await host.render("panel", "main");
      assert.equal(panel.errorCard, undefined, JSON.stringify(prefs));
      assert.equal(node(host, "greeting")?.text, "Hi there!");
      assert.equal(node(host, "excitement")?.value, 1);
      assert.equal(node(host, "opened")?.number, 1);
    });
  }
  // A valid part is kept.
  await withPlugin({ fixtures: { storage: { prefs: { formal: true, excitement: 42 } } } }, async (host) => {
    await host.render("panel", "main");
    assert.equal(node(host, "greeting")?.text, "Good day!");
  });
});

test("Reset restores the defaults and removes the stored value", async () => {
  await withPlugin({ fixtures: { storage: { prefs: { formal: true, excitement: 4 } } } }, async (host) => {
    await host.render("panel", "main");
    assert.equal(node(host, "greeting")?.text, "Good day!!!!");
    await host.click("Reset");
    await host.settle();
    assert.equal(node(host, "greeting")?.text, "Hi there!");
    assert.equal(host.state.storage.has("prefs"), false);
    assert.deepEqual([...host.state.storage.keys()], ["opened"]);
  });
});

test("it calls only the storage methods its permission allows", async () => {
  await withPlugin({}, async (host) => {
    await host.render("panel", "main");
    await host.click("Formal greeting");
    await host.settle();
    assert.deepEqual([...new Set(host.calls.map((c) => c.method))].sort(), ["storage.get", "storage.set"]);
    assert.ok(host.calls.every((c) => c.ok));
  });
});
