// SPDX-License-Identifier: GPL-2.0-or-later
// manifest.json v1 validation (§3.2) and the optional JSON Schema path.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { hostProblem, topLevelKeyCounts, validateManifest } from "../src/manifest.js";
import { parseRange, parseSemver, satisfies } from "../src/semver.js";
import { manifestJson, tmpDir } from "./helpers.js";

const files = (extra: string[] = []) => new Map([["main.js", Buffer.from("")], ["assets/icon.png", Buffer.from("")], ...extra.map((e) => [e, Buffer.from("")] as [string, Buffer])]);
const rules = (over: Record<string, unknown>, f = files()) => validateManifest(manifestJson(over), f, { schemaPath: null }).findings.map((x) => x.rule);

// The example manifest from docs/spec/SPEC.md §3.2, with the paths it references present.
const SPEC_EXAMPLE = {
  manifestVersion: 1, id: "io.github.alice.battery-notes", name: "Battery Notes", version: "1.2.0", description: "Keep notes per game.",
  authors: ["alice"], license: "MIT", source: "https://github.com/alice/battery-notes", api: "^1.0", main: "main.js", icon: "assets/icon.png",
  categories: ["utilities"],
  contributes: {
    panels: [{ id: "main", title: "Battery Notes", icon: "assets/icon.png" }], gamePageSections: [{ id: "notes", title: "Notes" }],
    quickAccessTabs: [{ id: "qam", title: "Battery Notes", icon: "assets/icon.png" }], libraryContextMenu: [{ id: "open-notes", label: "Notes…" }],
    commands: [{ id: "toggle", title: "Toggle notes" }], background: false, themes: [{ id: "midnight", title: "Midnight", tokens: "assets/midnight.json" }],
    looks: [{ id: "warm", title: "Warm", lut: "assets/warm.cube" }],
  },
  permissions: ["storage", "steam.apps.read", "network"], network: ["api.example.com"],
  settings: [
    { key: "showPlaytime", type: "toggle", label: "Show playtime", default: true },
    { key: "fontSize", type: "slider", label: "Font size", min: 10, max: 24, step: 1, default: 14 },
    { key: "mode", type: "select", label: "Mode", options: [{ value: "a", label: "A" }], default: "a" },
    { key: "name", type: "text", label: "Name", default: "" },
  ],
};

describe("manifest validation", () => {
  it("accepts the SPEC §3.2 example and computes layers and robustness", () => {
    const r = validateManifest(JSON.stringify(SPEC_EXAMPLE, null, 2), files(["assets/midnight.json", "assets/warm.cube"]), { schemaPath: null });
    assert.deepEqual(r.findings, []);
    assert.equal(r.summary.valid, true);
    assert.deepEqual(r.summary.layers, ["L0", "L1", "L3"]);
    assert.equal(r.summary.robustness, "MayPause");
  });

  it("reports each §3.2 rule", () => {
    assert.ok(rules({ id: "BadId" }).includes("manifest.id"));
    assert.ok(rules({ version: "1.0" }).includes("manifest.semver"));
    assert.ok(rules({ api: "^2.0" }).includes("manifest.api-unsatisfied"));
    assert.ok(rules({ api: "not a range!" }).includes("manifest.api"));
    assert.ok(rules({ name: "x".repeat(65) }).includes("manifest.name"));
    assert.ok(rules({ description: "" }).includes("manifest.description"));
    assert.ok(rules({ manifestVersion: 2 }).includes("manifest.version"));
    assert.ok(rules({ permissions: ["storage", "root"] }).includes("manifest.unknown-permission"));
    assert.ok(rules({ tier: "unrestricted" }).includes("manifest.tier"));
    assert.deepEqual(rules({ tier: "sandboxed" }), []);
    assert.ok(rules({ permissions: [], network: ["api.example.com"] }).includes("manifest.network-permission"));
    assert.ok(rules({ main: "../main.js" }).includes("manifest.path"));
    assert.ok(rules({ icon: "assets/missing.png" }).includes("manifest.path-missing"));
    assert.ok(rules({ contributes: { panels: [{ id: "Bad_Id", title: "x" }] } }).includes("manifest.contribution-id"));
    assert.ok(rules({ contributes: { panels: [{ id: "a", title: "x" }, { id: "a", title: "y" }] } }).includes("manifest.contribution-id-dup"));
    assert.ok(rules({ contributes: { panels: Array.from({ length: 9 }, (_, i) => ({ id: `p${i}`, title: "x" })) } }).includes("manifest.contribution-count"));
    assert.ok(rules({ settings: [{ key: "9bad", type: "toggle", label: "x", default: true }] }).includes("manifest.setting-key"));
    assert.ok(rules({ settings: [{ key: "s", type: "slider", label: "x", min: 5, max: 1, step: 1, default: 3 }] }).includes("manifest.setting-slider"));
    assert.ok(rules({ settings: [{ key: "s", type: "select", label: "x", options: [{ value: "a", label: "A" }], default: "b" }] }).includes("manifest.setting-select"));
    assert.ok(rules({ extra: 1 }).includes("manifest.unknown-key"));
  });

  it("finds duplicate top-level keys that JSON.parse hides", () => {
    const text = '{\n  "id": "io.github.a.b",\n  "permissions": [],\n  "permissions": ["secrets"]\n}';
    assert.equal(topLevelKeyCounts(text).get("permissions"), 2);
    const r = validateManifest(text, files(), { schemaPath: null });
    assert.ok(r.findings.some((f) => f.rule === "manifest.duplicate-key" && f.line === 3));
  });

  it("validates network hosts exactly as §3.2 says", () => {
    for (const bad of ["*.example.com", "1.2.3.4", "localhost", "printer.local", "db.internal", "nas.lan", "Api.Example.com", "api.example.com:443", "https://api.example.com", "example"]) {
      assert.notEqual(hostProblem(bad), null, bad);
    }
    for (const good of ["api.example.com", "cdn-1.example.co.uk", "xn--bcher-kva.example"]) assert.equal(hostProblem(good), null, good);
  });

  it("reports manifest.json that is missing or not JSON", () => {
    assert.equal(validateManifest(null, files()).findings[0]?.rule, "manifest.missing");
    assert.equal(validateManifest("{ nope", files()).findings[0]?.rule, "manifest.invalid-json");
  });

  it("also validates against a JSON Schema when one is given", () => {
    const dir = tmpDir();
    const schema = path.join(dir, "manifest.schema.json");
    fs.writeFileSync(schema, JSON.stringify({
      $schema: "https://json-schema.org/draft/2020-12/schema", type: "object", required: ["id", "homepage"],
      properties: { id: { type: "string" }, homepage: { type: "string", format: "uri" } },
    }));
    const r = validateManifest(manifestJson(), files(), { schemaPath: schema });
    assert.equal(r.summary.schemaChecked, true);
    assert.ok(r.findings.some((f) => f.rule === "manifest.schema" && /homepage/.test(f.message)));
    const ok = validateManifest(manifestJson({ homepage: "https://example.org/" }), files(), { schemaPath: schema });
    assert.deepEqual(ok.findings.filter((f) => f.rule === "manifest.schema"), []);
    const broken = path.join(dir, "broken.json");
    fs.writeFileSync(broken, "{");
    assert.ok(validateManifest(manifestJson(), files(), { schemaPath: broken }).findings.some((f) => f.rule === "manifest.schema-unavailable"));
  });
});

describe("semver", () => {
  it("parses SemVer 2.0", () => {
    assert.deepEqual(parseSemver("1.2.3-beta.1+build.5"), { major: 1, minor: 2, patch: 3, prerelease: ["beta", "1"] });
    assert.equal(parseSemver("01.2.3"), null);
    assert.equal(parseSemver("1.2"), null);
  });
  it("matches npm-style ranges against the host API 1.0.0", () => {
    // The Rust semver crate's grammar (bathys-proto): commas between comparators, ^ by default.
    for (const r of ["^1.0", "^1", "~1.0", ">=1.0, <2.0", ">= 1.0 , < 2", "1.x", "1.*", "*", "1.0.0", "1", ">=0.9", "=1.0"]) assert.ok(satisfies("1.0.0", r), r);
    for (const r of ["^2.0", ">1.0.0", "<1.0.0", "~0.9", "^0.1", "0.9", ">=1.1, <2.0"]) assert.ok(!satisfies("1.0.0", r), r);
    // npm-only forms are not valid manifest ranges.
    for (const r of [">=1.0 <2.0", "0.9 - 1.2", "^0.9 || ^1.0", "v1.0", "latest", "", "01.0", "1.0,"]) assert.equal(parseRange(r), null, r);
    assert.ok(!satisfies("1.0.0-rc.1", ">=1.0.0"));
  });
});
