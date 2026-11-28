// SPDX-License-Identifier: BSD-3-Clause
// The plugin's tests. `npm test` (bathys-plugin test) builds the plugin, points BATHYS_PLUGIN_DIR
// at the built package and runs this file with node:test. FakeHost runs the plugin the way
// Bathysphere does (the native runtime when it is built, else a node:vm sandbox), answers its
// host.* calls from an in-memory device, and lets the test press buttons like a user.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { FakeHost, type FakeHostOptions } from "@bathysphere/fake-host";

const pluginDir = process.env.BATHYS_PLUGIN_DIR ?? "dist";
const mode = (process.env.BATHYS_FAKE_HOST_MODE ?? "auto") as NonNullable<FakeHostOptions["mode"]>;

/** Starts the plugin with `opts`, runs `fn`, and always stops the sandbox. */
async function withPlugin(opts: Omit<FakeHostOptions, "pluginDir" | "mode">, fn: (host: FakeHost) => Promise<void>): Promise<void> {
  const host = await FakeHost.start({ pluginDir, mode, ...opts });
  try {
    await fn(host);
  } finally {
    await host.stop();
  }
}

/** The number the panel's counter shows. */
const shown = (host: FakeHost) => host.surface("panel", "main")?.find({ key: "count" })?.number;

test("Press counts up, the count is stored and survives a restart", async () => {
  await withPlugin({}, async (host) => {
    const panel = await host.render("panel", "main");
    const manifest = JSON.parse(readFileSync(join(pluginDir, "manifest.json"), "utf8")) as { name: string };
    assert.equal(panel.tree.title, manifest.name);
    assert.equal(shown(host), 0);
    assert.equal(panel.find({ key: "reset" })?.disabled, true, "nothing to reset yet");

    await host.click("Press");
    await host.settle(); // the re-rendered tree arrives after the handler's reply
    assert.equal(shown(host), 1);
    assert.equal(host.surface("panel", "main")?.find({ key: "count" })?.text, "Pressed {} time", "one press, singular");
    assert.equal(host.state.storage.get("presses"), 1);

    await host.restart(); // a new sandbox: module variables are gone, storage is not
    assert.equal(shown(host), 1);
  });
});

test("the settings change the greeting and the step", async () => {
  await withPlugin({}, async (host) => {
    const panel = await host.render("panel", "main");
    assert.equal(panel.find({ type: "section" })?.title, "Hello!");
    // The settings are drawn by the host from the manifest; the tree only names them.
    assert.deepEqual(panel.findAll({ type: "setting" }).map((n) => n.key), ["greeting", "step", "celebrate"]);

    await host.setSetting("greeting", "Ahoy");
    await host.setSetting("step", 5);
    await host.settle();
    assert.equal(panel.find({ type: "section" })?.title, "Ahoy!");
    await host.click("Press");
    await host.settle();
    assert.equal(shown(host), 5);

    // A blank greeting falls back to the default instead of an empty title.
    await host.setSetting("greeting", "   ");
    await host.settle();
    assert.equal(panel.find({ type: "section" })?.title, "Hello!");
  });
});

test("a milestone badge appears at 10 presses unless celebrating is off", async () => {
  await withPlugin({ fixtures: { storage: { presses: 9 } } }, async (host) => {
    const panel = await host.render("panel", "main");
    assert.equal(panel.find({ key: "milestone" }), undefined);
    await host.click("Press");
    await host.settle();
    assert.equal(panel.find({ key: "milestone" })?.text, "10+");
    await host.setSetting("celebrate", false);
    await host.settle();
    assert.equal(panel.find({ key: "milestone" }), undefined);
  });
});

test("Reset clears the count and shows a toast; so does the command without a panel", async () => {
  await withPlugin({ fixtures: { storage: { presses: 4 } } }, async (host) => {
    await host.render("panel", "main");
    await host.click("Reset");
    await host.settle();
    assert.equal(shown(host), 0);
    assert.deepEqual(host.toasts.map((t) => t.title), ["Press count reset"]);
  });
  await withPlugin({ fixtures: { storage: { presses: 4 } } }, async (host) => {
    await host.command("reset");
    await host.settle();
    assert.equal(host.state.storage.get("presses"), 0);
  });
});

test("a corrupt stored value does not break the panel", async () => {
  await withPlugin({ fixtures: { storage: { presses: "lots" } } }, async (host) => {
    const panel = await host.render("panel", "main");
    assert.equal(panel.errorCard, undefined);
    assert.equal(shown(host), 0);
  });
});
