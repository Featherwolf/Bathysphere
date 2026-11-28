// SPDX-License-Identifier: BSD-3-Clause
// TDP Presets under @bathysphere/fake-host (`bathys-plugin test`, vm and native mode). The fake
// device has a TDP of 10 W in 3–15 W, energy modes from power-profiles-daemon, a hardware provider
// with a boost limit of 8–52 W, and a battery at 80 % without the charger.
import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeHost, textContent, type FakeHostOptions } from "@bathysphere/fake-host";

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
const tdpSets = (host: FakeHost) => host.callsTo("system.tdp.set").map((c) => (c.params as { watts: number }).watts);
type Rule = { id: string; when: Record<string, unknown>; set: Record<string, unknown> };
const lastRules = (host: FakeHost) => (host.callsTo("system.profiles.set").at(-1)?.params as { rules: Rule[] } | undefined)?.rules;
/** Every `system.*.set` call the plugin made (profiles.set is configuration Bathysphere applies itself). */
const hardwareWrites = (host: FakeHost) => host.calls.filter((c) => /^system\..+\.set$/.test(c.method) && c.method !== "system.profiles.set");

test("a preset sets the Steam-owned TDP once and shows the value read back", async () => {
  await withPlugin({}, async (host) => {
    const panel = await host.render("panel", "main");
    assert.equal(panel.errorCard, undefined);
    assert.equal(node(host, "tdp-value")?.number, 10);
    assert.equal(node(host, "tdp-range")?.text, "of 3–15 W");
    assert.deepEqual(panel.findAll((n) => typeof n.key === "string" && n.key.startsWith("preset-")).map((n) => [n.label, n.disabled ?? false]), [
      ["Quiet 6 W", false],
      ["Balanced 10 W", false],
      ["Performance 15 W", false],
    ]);
    assert.equal(node(host, "tdp-backend")?.value, "steamos-manager");

    await host.click("Quiet 6 W");
    await host.settle();
    assert.deepEqual(tdpSets(host), [6]);
    const reads = host.calls.map((c) => c.method);
    assert.ok(reads.lastIndexOf("system.tdp.get") > reads.indexOf("system.tdp.set"), "read back after the write");
    assert.equal(host.state.knobs.tdp?.watts, 6);
    assert.equal(node(host, "tdp-value")?.number, 6);
    assert.equal(node(host, "tdp-note")?.tone, "good");
    assert.equal(node(host, "preset-quiet")?.variant, "primary");
  });
});

test("a different value read back is reported, and the panel shows what the device has", async () => {
  await withPlugin({ fixtures: { device: { readBack: { tdp: "Steam" } } } }, async (host) => {
    await host.render("panel", "main");
    await host.click("Performance 15 W");
    await host.settle();
    assert.equal(host.callsTo("system.tdp.set")[0]?.error?.code, "EBUSY");
    assert.equal(node(host, "tdp-note")?.tone, "warn");
    assert.match(String(node(host, "tdp-note")?.text), /Steam/);
    assert.equal(node(host, "tdp-value")?.number, 10);
  });
});

test("presets outside the device's range are off, never clamped", async () => {
  await withPlugin({ fixtures: { settings: { performanceW: 28 } } }, async (host) => {
    await host.render("panel", "main");
    assert.equal(node(host, "preset-performance")?.disabled, true);
    assert.match(String(node(host, "tdp-outside")?.text), /allows 3–15 W, so Performance is off/);
    await assert.rejects(host.click("Performance 28 W"), /disabled/);
    // Changing the preset in the settings turns it on again.
    await host.setSetting("performanceW", 14);
    await host.settle();
    assert.equal(node(host, "preset-performance")?.disabled, false);
    assert.equal(node(host, "tdp-outside"), undefined);
    assert.deepEqual(tdpSets(host), []);
  });
});

test("presses in quick succession write one value at a time, the newest last", async () => {
  await withPlugin({}, async (host) => {
    await host.render("panel", "main");
    await Promise.all([host.click("Quiet 6 W"), host.click("Balanced 10 W"), host.click("Performance 15 W")]);
    await host.settle();
    const sets = tdpSets(host);
    assert.equal(sets[0], 6);
    assert.equal(sets.at(-1), 15);
    assert.ok(sets.length <= 3);
    assert.ok(host.callsTo("system.tdp.set").every((c) => c.ok), "no ERATE: never two writes in flight");
    assert.equal(host.state.knobs.tdp?.watts, 15);
  });
});

test("a device without TDP control says so; the rest still works", async () => {
  await withPlugin({ fixtures: { device: { knobs: { tdp: null } } } }, async (host) => {
    const panel = await host.render("panel", "main");
    assert.equal(panel.errorCard, undefined);
    assert.equal(node(host, "tdp-missing")?.title, "No TDP control");
    assert.ok(node(host, "power-battery"));
  });
});

test("charger rules are system.profiles rules for the energy mode; a quick second change waits, it is not lost", async () => {
  // A manual clock: time moves only on host.advance(), so the 1-per-second limit is exact.
  await withPlugin({ clock: "manual" }, async (host) => {
    await host.render("panel", "main");
    await host.change("On battery", "power-saver");
    await host.settle();
    assert.deepEqual(lastRules(host), [{ id: "power-battery", when: { power: "battery" }, set: { energy: "power-saver" } }]);
    // The fake device is on battery, so Bathysphere applies the rule at once.
    assert.equal(host.state.knobs.energy?.profile, "power-saver");
    assert.equal(node(host, "rule-active")?.value, "On battery");

    // Within the same second: refused with ERATE, shown as saving, and sent again a second later.
    await host.change("On AC power", "performance");
    await host.settle();
    assert.equal(host.callsTo("system.profiles.set").at(-1)?.error?.code, "ERATE");
    assert.equal(node(host, "rule-note")?.text, "Saving…");
    assert.equal(node(host, "power-ac")?.value, "performance", "the panel shows the choice while it is saved");
    await host.advance(1100);
    await host.settle();
    assert.equal(host.callsTo("system.profiles.set").at(-1)?.ok, true);
    assert.deepEqual(lastRules(host)?.map((r) => r.id), ["power-ac", "power-battery"]);
    assert.equal(node(host, "rule-note")?.text, "On AC power: energy mode performance.");

    await host.advance(1100);
    await host.change("On battery", "leave");
    await host.settle();
    assert.deepEqual(lastRules(host), [{ id: "power-ac", when: { power: "ac" }, set: { energy: "performance" } }]);
    assert.deepEqual(hardwareWrites(host), [], "the plugin itself wrote no knob");
  });
});

test("a per-game rule for the game on screen sets energy and a boost limit", async () => {
  await withPlugin({ clock: "manual", fixtures: { steam: { gamePage: 570 } } }, async (host) => {
    const panel = await host.render("panel", "main");
    assert.equal(node(host, "game")?.title, "While Dota 2 runs");
    assert.equal(node(host, "game-save")?.disabled, true);
    await host.change("Energy mode", "performance");
    await host.change("Boost limit", "25");
    await host.settle();
    await host.click("Save rule");
    await host.settle();
    assert.deepEqual(lastRules(host), [{ id: "game-570", when: { app: 570 }, set: { energy: "performance", boost: { mode: "manual", watts: 25 } } }]);
    assert.equal(node(host, "game-remove")?.disabled, false);
    assert.equal(node(host, "game-save")?.disabled, true, "saved: nothing left to save");

    await host.advance(1100); // system.profiles.set allows one call per second
    await host.click("Remove rule");
    await host.settle();
    assert.deepEqual(lastRules(host), []);
    assert.equal(panel.errorCard, undefined);
  });
});

test("without a hardware provider the per-game rule offers the energy mode only", async () => {
  await withPlugin({ fixtures: { steam: { current: 570 }, device: { provider: null } } }, async (host) => {
    await host.render("panel", "main");
    assert.equal(node(host, "game-boost"), undefined);
    assert.match(String(node(host, "game-boost-missing")?.text), /not on this device/);
    await host.change("Energy mode", "power-saver");
    await host.click("Save rule");
    await host.settle();
    assert.deepEqual(lastRules(host), [{ id: "game-570", when: { app: 570 }, set: { energy: "power-saver" } }]);
  });
});

test("refusals are shown: a lease held by another plugin, and a rule that did not apply", async () => {
  await withPlugin({ fixtures: { device: { leases: { energy: "Other Plugin" } } } }, async (host) => {
    await host.render("panel", "main");
    await host.change("On battery", "power-saver");
    await host.settle();
    assert.equal(host.callsTo("system.profiles.set")[0]?.error?.code, "EBUSY");
    assert.match(String(node(host, "rule-note")?.text), /Other Plugin/);
  });
  // The energy daemon keeps another value when the rule is applied (a read-back mismatch).
  await withPlugin({ fixtures: { device: { readBack: { energy: "tuned" } } } }, async (host) => {
    await host.render("panel", "main");
    await host.change("On battery", "power-saver");
    await host.settle();
    assert.equal(node(host, "rule-failed")?.title, "Not applied");
    assert.match(String(node(host, "rule-failed")?.text), /^energy: .*tuned/);
  });
});

test("other power managers are listed with how to deal with them", async () => {
  const conflicts = [
    { id: "hhd", name: "Handheld Daemon", kind: "blocks" as const, unit: "hhd@.service", active: true, how: "Turn off its TDP control, or stop it, before using presets." },
    { id: "power-profiles-daemon", name: "power-profiles-daemon", kind: "cpu" as const, active: false, how: "Bathysphere works with it." },
  ];
  await withPlugin({ fixtures: { device: { conflicts } } }, async (host) => {
    await host.render("panel", "main");
    const hhd = node(host, "conflict-hhd")!;
    assert.deepEqual([hhd.label, hhd.tone, hhd.trailing], ["Handheld Daemon", "bad", "Running"]);
    assert.deepEqual((hhd.details as { lines: string[] }).lines, ["Would fight power limits", "Unit: hhd@.service"]);
    assert.equal(node(host, "conflict-power-profiles-daemon")?.tone, "neutral");
  });
  await withPlugin({}, async (host) => {
    await host.render("panel", "main");
    assert.equal(node(host, "no-conflicts")?.text, "None found.");
  });
});

test("events, games and the charger never make the plugin write hardware", async () => {
  await withPlugin({ fixtures: { steam: { apps: [{ appid: 570, name: "Dota 2", installed: true }] } } }, async (host) => {
    const panel = await host.render("panel", "main");
    await host.launchGame(570);
    await host.setBattery({ percent: 40, charging: true, ac: true });
    await host.events.emit("hardware.changed", { knob: "tdp", reason: "changed" });
    await host.setBattery({ percent: 39, charging: false, ac: false });
    await host.stopGame(570);
    await host.settle();
    assert.deepEqual(hardwareWrites(host), []);
    assert.deepEqual(host.callsTo("system.profiles.set"), []);
    assert.match(textContent(panel.tree), /Battery/);
    assert.ok(host.events.subscribed.includes("power.ac") && host.events.subscribed.includes("hardware.changed"));
  });
});
