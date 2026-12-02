// SPDX-License-Identifier: MIT
// Real Decky plugins, read-only: the Decky plugin template, SDH-AnimationChanger (decky-frontend-lib
// v3: serverAPI, routes, findModule, Tabs, an npm dependency), decky-storage-cleaner (ConfirmModal,
// call(), SteamClient), EnhancedGV and OXP3Deck. Each conversion must validate and build with
// bathys-plugin, render every panel in fake-host without the error card, leave its input untouched,
// and produce the report in test/snapshots/ (UPDATE_SNAPSHOTS=1 accepts a deliberate change).
//
// Inputs come only from the environment (none is assumed to be on the machine):
// BATHYS_CODEMOD_RESEARCH (a directory holding decky-plugin-template, SDH-AnimationChanger and
// decky-storage-cleaner), BATHYS_CODEMOD_ENHANCEDGV and BATHYS_CODEMOD_OXP3DECK (plugin checkouts).
// An unset or missing input skips its tests and says which variable to set. Each input is pinned:
// test/snapshots/inputs.json holds the content digest of the revision the snapshots were taken
// from; another revision still converts, validates, builds and renders, but its report snapshot is
// skipped (UPDATE_SNAPSHOTS=1 re-pins and rewrites the snapshot).
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";
import { convert, renderPanels } from "@bathysphere/codemod";
import { contentDigest, errorsOf, firstDiff, pinnedInput, pluginCli, snapshot, treeDigest, workDir } from "./helpers";

describe("input pins", () => {
  test("the content digest covers what the codemod reads, not build outputs or caches", () => {
    // Found by verification: running OXP3Deck's own tests (dist/, .test-out/) or ruff
    // (.ruff_cache/) in the input checkout changed its digest, so the report snapshot was skipped
    // although the source revision was the pinned one.
    const dir = workDir("pin-digest");
    const put = (rel: string, text: string) => {
      mkdirSync(join(dir, rel, ".."), { recursive: true });
      writeFileSync(join(dir, rel), text);
    };
    put("plugin.json", '{"name":"x"}');
    put("src/index.tsx", "export default 1;\n");
    put("main.py", "x = 1\n");
    const d0 = contentDigest(dir);
    for (const [rel, text] of [["dist/index.js", "built"], [".test-out/a.test.mjs", "built"], ["out/x.js", "built"], [".ruff_cache/0.1/x", "cache"], [".mypy_cache/x", "cache"], [".pytest_cache/x", "cache"], ["__pycache__/main.cpython-312.pyc", "cache"], ["node_modules/a/index.js", "dep"], [".bathys/x", "dev"]] as const) {
      put(rel, text);
      assert.equal(contentDigest(dir), d0, rel);
    }
    symlinkSync(join(dir, "src"), join(dir, "src-link"));
    assert.equal(contentDigest(dir), d0, "a symlink is not followed (the codemod does not read it)");
    put("src/index.tsx", "export default 2;\n");
    const d1 = contentDigest(dir);
    assert.notEqual(d1, d0, "a source change changes the digest");
    put("src/other.ts", "export {};\n");
    assert.notEqual(contentDigest(dir), d1, "a new source file changes the digest");
  });
});

const RESEARCH = process.env.BATHYS_CODEMOD_RESEARCH;
const fromResearch = (name: string) => (RESEARCH ? { dir: join(RESEARCH, name) } : { unset: "BATHYS_CODEMOD_RESEARCH" });
const fromEnv = (v: string) => (process.env[v] ? { dir: process.env[v]! } : { unset: v });

const PLUGINS: Array<{ name: string; input: { dir: string } | { unset: string }; expect: { panels: string[]; permissions: string[]; api: string } }> = [
  {
    name: "decky-plugin-template",
    input: fromResearch("decky-plugin-template"),
    expect: { panels: ["main"], permissions: ["notifications"], api: "@decky/api" },
  },
  {
    name: "SDH-AnimationChanger",
    input: fromResearch("SDH-AnimationChanger"),
    expect: { panels: ["main", "animation-manager"], permissions: ["ui.openUrl"], api: "decky-frontend-lib" },
  },
  {
    name: "decky-storage-cleaner",
    input: fromResearch("decky-storage-cleaner"),
    expect: { panels: ["main"], permissions: ["steam.apps.read"], api: "@decky/api" },
  },
  {
    name: "EnhancedGV",
    input: fromEnv("BATHYS_CODEMOD_ENHANCEDGV"),
    expect: { panels: ["main"], permissions: ["network", "notifications", "steam.apps.read", "ui.openUrl"], api: "@decky/api" },
  },
  {
    name: "OXP3Deck",
    input: fromEnv("BATHYS_CODEMOD_OXP3DECK"),
    expect: { panels: ["main", "oxp3deck"], permissions: ["notifications", "steam.apps.read", "storage"], api: "@decky/api" },
  },
];

for (const p of PLUGINS) {
  describe(p.name, { concurrency: false }, () => {
    const dir = "dir" in p.input ? p.input.dir : "";
    const why = "unset" in p.input ? `set ${p.input.unset} to run it (no input is assumed)` : existsSync(join(dir, "plugin.json")) ? false : `${p.name}: ${dir} has no plugin.json`;
    const present = why === false;
    const out = workDir(`real-${p.name}`);
    let before = "";
    test("converts", { skip: why }, async () => {
      before = treeDigest(dir);
      // Packages the plugin depends on are not installed here: stub them so the skeleton builds.
      const r = await convert({ input: dir, output: out, stubMissingDeps: true, inputName: p.name });
      assert.deepEqual(r.collector.failures, []);
      assert.deepEqual(r.plan.panels.map((x) => x.id), p.expect.panels);
      assert.deepEqual(r.manifest.permissions, p.expect.permissions);
      const report = JSON.parse(readFileSync(join(out, "bathysphere-port.json"), "utf8"));
      assert.equal(report.deckyApi, p.expect.api);
    });

    test("leaves the Decky plugin untouched", { skip: present ? false : "input missing" }, () => {
      assert.equal(treeDigest(dir), before);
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

    const pin = present ? pinnedInput(p.name, contentDigest(dir)) : { ok: false, why: "input missing" };
    test("the report matches its snapshot", { skip: pin.ok ? false : pin.why }, () => {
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
