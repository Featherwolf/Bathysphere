// SPDX-License-Identifier: GPL-2.0-or-later
/** What the page keeps from hostd: plugin entries it can draw, and bounded toasts. */
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { pluginEntryProblem, readPluginEntries } from "../../src/model/wire.js";
import { clip, PLUGIN_TOAST_LIMITS } from "../../src/ui/toasts.js";
import { installedPlugins } from "../fake-hostd/fixtures.js";

describe("plugins.list entries", () => {
  test("every fixture entry is accepted as is", () => {
    const all = installedPlugins();
    const r = readPluginEntries(structuredClone(all));
    assert.equal(r.dropped, 0);
    assert.deepEqual(r.entries, all);
  });

  test("an entry with a wrong type, an unknown enum or a prototype key is dropped, the rest kept", () => {
    const base = installedPlugins()[0]!;
    const bad: [string, unknown][] = [
      ["null", null],
      ["array", []],
      ["name null", { ...base, name: null }],
      ["empty id", { ...base, id: "" }],
      ["enabled string", { ...base, enabled: "true" }],
      ["state unknown", { ...base, state: "pwned" }],
      ["state __proto__", { ...base, state: "__proto__" }],
      ["state toString", { ...base, state: "toString" }],
      ["robustness constructor", { ...base, robustness: "constructor" }],
      ["source", { ...base, source: "web" }],
      ["contributes string", { ...base, contributes: "x" }],
      ["panels object", { ...base, contributes: { panels: {} } }],
      ["panel id number", { ...base, contributes: { panels: [{ id: 1, title: "x" }] } }],
      ["instructions steps", { ...base, contributes: { instructions: [{ id: "a", title: "t", admin: false, steps: [{ text: 5 }] }] } }],
      ["permissions", { ...base, permissions: [1] }],
      ["surfaces", { ...base, surfaces: [{ surface: "panel", id: "m", title: "t", status: "hasOwnProperty" }] }],
      ["surface kind", { ...base, surfaces: [{ surface: "modal", id: "m", title: "t", status: "works" }] }],
      ["lateReplies", { ...base, lateReplies: "0" }],
      ["settings", { ...base, settings: [{ key: 1 }] }],
      ["settings object", { ...base, settings: { key: "a", type: "toggle", label: "A", default: true } }],
      ["icon number", { ...base, icon: 7 }],
      ["shimCallsSuspended string", { ...base, shimCallsSuspended: "true" }],
      ["proto state", JSON.parse(JSON.stringify(base).replace(/"state":"[a-z]+"/, '"__proto__":{"state":"running"}'))],
    ];
    for (const [label, v] of bad) assert.notEqual(pluginEntryProblem(v), null, label);
    const r = readPluginEntries([base, ...bad.map(([, v]) => v), base]);
    assert.equal(r.entries.length, 1, "the good entry once (a repeated id is dropped)");
    assert.equal(r.dropped, bad.length + 1);
    assert.deepEqual(readPluginEntries({ length: 1, 0: base }), { entries: [], dropped: 1 });
  });

  test("a setting definition the form cannot draw keeps the plugin (the form leaves it out)", () => {
    const base = installedPlugins()[0]!;
    const odd = { ...base, settings: [...(base.settings ?? []), { key: "hue", type: "colour", label: "Hue", default: "red" }] };
    assert.equal(pluginEntryProblem(odd), null);
  });
});

describe("toast text", () => {
  test("is clipped to the §5.3 limits on code points, with an ellipsis", () => {
    assert.equal(clip("short", 64), "short");
    const long = "x".repeat(65);
    assert.equal(clip(long, PLUGIN_TOAST_LIMITS.title), `${"x".repeat(63)}…`);
    assert.equal(Array.from(clip("😀".repeat(400), PLUGIN_TOAST_LIMITS.body)).length, PLUGIN_TOAST_LIMITS.body);
    assert.equal(clip("😀".repeat(64), 64), "😀".repeat(64), "64 astral characters are 128 UTF-16 units but 64 chars");
  });
});
