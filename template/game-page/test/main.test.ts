// SPDX-License-Identifier: BSD-3-Clause
// The plugin's tests (`npm test`). FakeHost's default library has Dota 2 (570, installed) and
// Team Fortress 2 (440, not installed); fixtures.steam.apps replaces it.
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

test("the game-page section shows the game's details", async () => {
  await withPlugin({}, async (host) => {
    // A game-page section is rendered for one game; FakeHost fills in {appid, name, isShortcut, installed}.
    const section = await host.render("gamePageSection", "info", { appid: 570 });
    assert.equal(section.errorCard, undefined);
    assert.equal(section.tree.title, "Dota 2");
    assert.equal(section.find({ label: "App ID" })?.value, "570");
    assert.equal(section.find({ label: "Folder" })?.value, "dota 2 beta");
    assert.equal(section.find({ label: "Size on disk" })?.value, "{} GiB");
    assert.equal(typeof section.find({ label: "Last updated" })?.date, "number");

    // The setting hides the folder in every open instance.
    await host.setSetting("showFolder", false);
    await host.settle();
    assert.equal(section.find({ label: "Folder" }), undefined);
  });
});

test("one instance per game", async () => {
  await withPlugin({}, async (host) => {
    await host.render("gamePageSection", "info", { appid: 570 });
    await host.render("gamePageSection", "info", { appid: 440 });
    assert.equal(host.tree("gamePageSection", "info", 570)?.title, "Dota 2");
    assert.equal(host.tree("gamePageSection", "info", 440)?.title, "Team Fortress 2");
    assert.equal(host.surface("gamePageSection", "info", 440)?.find({ label: "Installed" })?.value, "No");
  });
});

test("the panel lists installed games only", async () => {
  await withPlugin({}, async (host) => {
    const panel = await host.render("panel", "main");
    assert.deepEqual(panel.findAll({ type: "listItem" }).map((n) => n.label), ["Dota 2"]);
  });
  await withPlugin({ fixtures: { steam: { apps: [] } } }, async (host) => {
    const panel = await host.render("panel", "main");
    assert.equal(panel.find({ key: "none" })?.text, "No installed games.");
  });
});
