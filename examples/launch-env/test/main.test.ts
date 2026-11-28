// SPDX-License-Identifier: BSD-3-Clause
// Launch Env under @bathysphere/fake-host (`bathys-plugin test`, vm and native mode). The fake
// host rewrites launch options with bathys-proto's parser rules (SPEC §5.3), refuses writes while
// the game runs or while L2 is unhealthy, and records every dialog.
import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeHost, textContent, type AppFixture, type FakeHostOptions } from "@bathysphere/fake-host";

const pluginDir = process.env.BATHYS_PLUGIN_DIR ?? "dist";
const mode = (process.env.BATHYS_FAKE_HOST_MODE ?? "auto") as NonNullable<FakeHostOptions["mode"]>;

const SHORTCUT = 3_000_000_000;
const apps: AppFixture[] = [
  { appid: 570, name: "Dota 2", installed: true, launchOptions: "" },
  { appid: 730, name: "Broken Quotes", installed: true, launchOptions: 'FOO="bar %command%' },
  { appid: 1091500, name: "Cyberpunk 2077", installed: true, launchOptions: "XESS=1 %command% -dx12" },
  { appid: 1245620, name: "Elden Ring", installed: true, launchOptions: "gamemoderun %command% -windowed" },
  { appid: 440, name: "Team Fortress 2", installed: false, launchOptions: "" },
  { appid: SHORTCUT, name: "Emulator", installed: true, isShortcut: true, shortcut: { exe: "/usr/bin/emu", startDir: "/usr/bin", launchOptions: "" } },
];

async function withPlugin(opts: Omit<FakeHostOptions, "pluginDir" | "mode" | "fixtures"> & { fixtures?: FakeHostOptions["fixtures"] }, fn: (host: FakeHost) => Promise<void>): Promise<void> {
  const fixtures = { ...opts.fixtures, steam: { apps, ...opts.fixtures?.steam } };
  const host = await FakeHost.start({ pluginDir, mode, ...opts, fixtures });
  try {
    await fn(host);
  } finally {
    await host.stop();
  }
}

const panelNode = (host: FakeHost, key: string) => host.surface("panel", "main")?.find({ key });
const launchText = (host: FakeHost, appid: number) => host.state.apps.get(appid)?.launchOptions;
const sets = (host: FakeHost) => host.callsTo("steam.apps.launchOptions.set").map((c) => c.params);

test("turning switches on writes only the declared variables and argument, after a confirm", async () => {
  await withPlugin({}, async (host) => {
    const panel = await host.render("panel", "main");
    assert.equal(panel.errorCard, undefined);
    // No game on screen or running: the first installed game is picked.
    assert.equal(panelNode(host, "game")?.value, "570");
    assert.deepEqual((panelNode(host, "game")?.options as Array<{ label: string }>).map((o) => o.label), ["Dota 2", "Broken Quotes", "Cyberpunk 2077", "Elden Ring"]);
    assert.equal(panelNode(host, "apply")?.disabled, true, "nothing to change yet");

    await host.click("XeSS upscaling");
    await host.click("DirectX 12");
    await host.change("Layer log", "2");
    await host.settle();
    assert.equal(panelNode(host, "apply")?.disabled, false);

    host.dialogs.confirm(true);
    await host.click("Apply…");
    await host.settle();
    assert.deepEqual(sets(host), [{ appid: 570, vars: { XESS: "1", XESS_LOG: "2" }, args: { add: ["-dx12"] } }]);
    assert.equal(launchText(host, 570), "XESS=1 XESS_LOG=2 %command% -dx12");

    const dialog = host.dialogs.log[0]!.request as { kind: string; title: string; lines?: string[]; destructive?: boolean };
    assert.equal(dialog.kind, "confirm");
    assert.equal(dialog.title, "Change launch options of Dota 2?");
    assert.deepEqual(dialog.lines, ["Set XESS=1", "Set XESS_LOG=2", "Add -dx12", "Now: (empty)"]);
    assert.equal(dialog.destructive, undefined);

    // The panel shows what was read back, and the switches match it.
    assert.equal(panelNode(host, "text")?.text, "XESS=1 XESS_LOG=2 %command% -dx12");
    assert.equal(panelNode(host, "status")?.tone, "good");
    assert.equal(panelNode(host, "xess")?.value, true);
    assert.equal(panelNode(host, "apply")?.disabled, true);
  });
});

test("Cancel in the confirm changes nothing", async () => {
  await withPlugin({}, async (host) => {
    await host.render("panel", "main");
    await host.click("XeSS upscaling");
    host.dialogs.confirm(false);
    await host.click("Apply…");
    await host.settle();
    assert.deepEqual(sets(host), []);
    assert.equal(launchText(host, 570), "");
    assert.equal(panelNode(host, "status")?.text, "Nothing changed.");
  });
});

test("what the plugin does not manage stays as it is", async () => {
  await withPlugin({}, async (host) => {
    await host.render("panel", "main");
    await host.change("Game", "1245620");
    await host.settle();
    assert.equal(panelNode(host, "text")?.text, "gamemoderun %command% -windowed");
    assert.ok(panelNode(host, "wrapper"), "the wrapper is pointed out");
    await host.click("XeSS upscaling");
    host.dialogs.confirm(true);
    await host.click("Apply…");
    await host.settle();
    assert.equal(launchText(host, 1245620), "XESS=1 gamemoderun %command% -windowed");
  });
});

test("Remove all takes out only this plugin's options, after a destructive confirm", async () => {
  await withPlugin({ fixtures: { steam: { gamePage: 1091500 } } }, async (host) => {
    await host.render("panel", "main"); // the game page on screen is the panel's ctx
    assert.equal(panelNode(host, "game")?.value, "1091500");
    assert.equal(panelNode(host, "xess")?.value, true);
    assert.equal(panelNode(host, "dx12")?.value, true);
    assert.equal(panelNode(host, "xess-log")?.value, "off");

    host.dialogs.confirm(true);
    await host.click("Remove all");
    await host.settle();
    assert.deepEqual(sets(host), [{ appid: 1091500, vars: { XESS: null }, args: { remove: ["-dx12"] } }]);
    assert.equal((host.dialogs.log[0]!.request as { destructive?: boolean }).destructive, true);
    assert.equal(panelNode(host, "xess")?.value, false);
    assert.equal(panelNode(host, "remove")?.disabled, true);
    assert.doesNotMatch(launchText(host, 1091500) ?? "", /XESS|-dx12/);
  });
});

test("a running game cannot be changed: the panel says so, and a race ends in EBUSY", async () => {
  await withPlugin({ fixtures: { steam: { current: 570 } } }, async (host) => {
    await host.render("panel", "main");
    assert.ok(panelNode(host, "running"));
    await host.click("XeSS upscaling");
    await host.settle();
    assert.equal(panelNode(host, "apply")?.disabled, true);
  });
  // Steam reports no current game, but 570 is running: the host refuses the write.
  await withPlugin({ fixtures: { steam: { current: null, running: [570] } } }, async (host) => {
    await host.render("panel", "main");
    await host.click("XeSS upscaling");
    host.dialogs.confirm(true);
    await host.click("Apply…");
    await host.settle();
    assert.equal(host.callsTo("steam.apps.launchOptions.set")[0]?.error?.code, "EBUSY");
    assert.equal(panelNode(host, "status")?.text, "Dota 2 is running. Quit it, then try again.");
    assert.equal(launchText(host, 570), "");
  });
});

test("without L2 the options are read from Steam's files and shown read only", async () => {
  await withPlugin({ fixtures: { health: { l2: false } } }, async (host) => {
    await host.render("panel", "main");
    await host.change("Game", "1091500");
    await host.settle();
    assert.equal(panelNode(host, "text")?.text, "XESS=1 %command% -dx12");
    assert.ok(panelNode(host, "from-file"));
    assert.equal(panelNode(host, "no-l2")?.title, "Read only");
    assert.equal(panelNode(host, "remove")?.disabled, true);
    assert.deepEqual(sets(host), []);
  });
});

test("unparsable launch options and non-Steam shortcuts are left alone", async () => {
  await withPlugin({}, async (host) => {
    await host.render("panel", "main");
    await host.change("Game", "730");
    await host.settle();
    assert.ok(panelNode(host, "unparsed"));
    await host.click("XeSS upscaling");
    await host.settle();
    assert.equal(panelNode(host, "apply")?.disabled, true);
  });
  await withPlugin({ fixtures: { steam: { current: SHORTCUT } } }, async (host) => {
    const panel = await host.render("panel", "main");
    assert.equal(panel.errorCard, undefined);
    assert.match(textContent(panel.tree), /never changes the launch options of non-Steam shortcuts/);
    assert.deepEqual(host.callsTo("steam.apps.launchOptions.get"), [], "not even read");
    assert.equal(panelNode(host, "game")?.value, String(SHORTCUT));
  });
});

test("the install steps are host-drawn instruction cards from the manifest", async () => {
  await withPlugin({}, async (host) => {
    const panel = await host.render("panel", "main");
    assert.deepEqual(panel.findAll({ type: "instructions" }).map((n) => n.id), ["install-layer", "check-vulkan", "install-vulkan-tools"]);
    // The plugin never asks for a shell, a clipboard or a URL: the host shows the commands.
    assert.deepEqual([...new Set(host.calls.map((c) => c.method))].sort(), ["plugin.info", "steam.apps.current", "steam.apps.details", "steam.apps.launchOptions.get", "steam.apps.list"]);
  });
});
