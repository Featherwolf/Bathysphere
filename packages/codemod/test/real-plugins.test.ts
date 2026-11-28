// SPDX-License-Identifier: MIT
// Real Decky plugins, read-only: the Decky plugin template, SDH-AnimationChanger (decky-frontend-lib
// v3: serverAPI, routes, findModule, Tabs, an npm dependency), decky-storage-cleaner (ConfirmModal,
// call(), SteamClient), EnhancedGV and OXP3Deck. Each conversion must validate and build with
// bathys-plugin, render every panel in fake-host without the error card, leave its input untouched,
// and produce the report in test/snapshots/ (UPDATE_SNAPSHOTS=1 accepts a deliberate change).
//
// Inputs: BATHYS_CODEMOD_RESEARCH (default: the research checkout these were taken from),
// BATHYS_CODEMOD_ENHANCEDGV, BATHYS_CODEMOD_OXP3DECK. A missing input skips its test.
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";
import { convert, renderPanels } from "@bathysphere/codemod";
import { errorsOf, firstDiff, pluginCli, snapshot, treeDigest, workDir } from "./helpers";

const RESEARCH = process.env.BATHYS_CODEMOD_RESEARCH ?? "/tmp/claude-0/-home-user-EnhancedGV/502f6350-967d-54d3-94c1-6f85f1101006/scratchpad/research/src";

const PLUGINS: Array<{ name: string; dir: string; expect: { panels: string[]; permissions: string[]; api: string } }> = [
  {
    name: "decky-plugin-template",
    dir: join(RESEARCH, "decky-plugin-template"),
    expect: { panels: ["main"], permissions: ["notifications"], api: "@decky/api" },
  },
  {
    name: "SDH-AnimationChanger",
    dir: join(RESEARCH, "SDH-AnimationChanger"),
    expect: { panels: ["main", "animation-manager"], permissions: ["ui.openUrl"], api: "decky-frontend-lib" },
  },
  {
    name: "decky-storage-cleaner",
    dir: join(RESEARCH, "decky-storage-cleaner"),
    expect: { panels: ["main"], permissions: ["steam.apps.read"], api: "@decky/api" },
  },
  {
    name: "EnhancedGV",
    dir: process.env.BATHYS_CODEMOD_ENHANCEDGV ?? "/home/user/EnhancedGV",
    expect: { panels: ["main"], permissions: ["network", "notifications", "steam.apps.read", "ui.openUrl"], api: "@decky/api" },
  },
  {
    name: "OXP3Deck",
    dir: process.env.BATHYS_CODEMOD_OXP3DECK ?? "/home/user/featherwolf/oxp3deck",
    expect: { panels: ["main", "oxp3deck"], permissions: ["notifications", "steam.apps.read", "storage"], api: "@decky/api" },
  },
];

for (const p of PLUGINS) {
  describe(p.name, { concurrency: false }, () => {
    const present = existsSync(join(p.dir, "plugin.json"));
    const out = workDir(`real-${p.name}`);
    let before = "";
    test("converts", { skip: present ? false : `${p.dir} is not here` }, async () => {
      before = treeDigest(p.dir);
      // Packages the plugin depends on are not installed here: stub them so the skeleton builds.
      const r = await convert({ input: p.dir, output: out, stubMissingDeps: true, inputName: p.name });
      assert.deepEqual(r.collector.failures, []);
      assert.deepEqual(r.plan.panels.map((x) => x.id), p.expect.panels);
      assert.deepEqual(r.manifest.permissions, p.expect.permissions);
      const report = JSON.parse(readFileSync(join(out, "bathysphere-port.json"), "utf8"));
      assert.equal(report.deckyApi, p.expect.api);
    });

    test("leaves the Decky plugin untouched", { skip: present ? false : "input missing" }, () => {
      assert.equal(treeDigest(p.dir), before);
    });

    test("validates and builds with bathys-plugin", { skip: present ? false : "input missing" }, () => {
      const v = pluginCli("validate", out, ["--no-review"]);
      assert.equal(v.status, 0, `validate: ${errorsOf(v).join("\n")}\n${v.stderr}`);
      assert.deepEqual(errorsOf(v), []);
      const b = pluginCli("build", out);
      assert.equal(b.status, 0, `build: ${errorsOf(b).join("\n")}\n${b.stderr}`);
      assert.ok(existsSync(join(out, "dist", "main.js")));
    });

    test("every panel renders in fake-host", { skip: present ? false : "input missing" }, async () => {
      const results = await renderPanels(join(out, "dist"), "vm");
      assert.deepEqual(results.map((r) => r.id), p.expect.panels);
      for (const r of results) {
        assert.equal(r.ok, true, `${r.surface} ${r.id}: ${r.error ?? ""}`);
        assert.ok(r.nodes >= 2, `${r.id} drew only ${r.nodes} node`);
      }
    });

    test("the report matches its snapshot", { skip: present ? false : "input missing" }, () => {
      const md = readFileSync(join(out, "BATHYSPHERE-PORT.md"), "utf8");
      const s = snapshot(`${p.name}.md`, md);
      assert.ok(s.ok, `report changed (UPDATE_SNAPSHOTS=1 to accept): ${firstDiff(md, s.expected ?? "")}`);
      // Every construct has a mapping and a confidence; every TODO points somewhere or is general.
      const json = JSON.parse(readFileSync(join(out, "bathysphere-port.json"), "utf8"));
      for (const c of json.constructs) {
        assert.ok(c.mapping && ["high", "medium", "low", "none"].includes(c.confidence), JSON.stringify(c));
      }
      assert.ok(json.todos.length > 0);
      assert.doesNotMatch(md, /\/home\/|\/tmp\//, "no absolute paths in the report");
    });
  });
}
