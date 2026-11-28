// SPDX-License-Identifier: GPL-2.0-or-later
// manifest.json v1 validation (§3.2) and the optional JSON Schema path.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { hostProblem, topLevelKeyCounts, validateManifest } from "../src/manifest.js";
import { parseRange, parseSemver, satisfies } from "../src/semver.js";
import { manifestJson, tmpDir } from "./helpers.js";

const files = (extra: string[] = []) => new Map([["main.js", Buffer.from("")], ["assets/icon.png", Buffer.from("")], ...extra.map((e) => [e, Buffer.from("")] as [string, Buffer])]);
const rules = (over: Record<string, unknown>, f = files()) => validateManifest(manifestJson(over), f, { schemaPath: null, protoWasm: null }).findings.map((x) => x.rule);

// The example manifest of docs/spec/SPEC.md §3.2 (v1.1: network objects, media, events, instructions,
// no themes), as bathys-proto's generated fixture, with the paths it references present.
const FIXTURES = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../../schemas/fixtures/manifests");
const SPEC_EXAMPLE_PATH = path.join(FIXTURES, "valid", "spec-example.json");

describe("manifest validation", () => {
  it("accepts the SPEC §3.2 example and computes layers and robustness", { skip: fs.existsSync(SPEC_EXAMPLE_PATH) ? false : "schemas/fixtures not present" }, () => {
    const r = validateManifest(fs.readFileSync(SPEC_EXAMPLE_PATH, "utf8"), files(["assets/warm.cube"]), { schemaPath: null, protoWasm: null });
    // Exactly one advisory, on its own merits: app.started wakes the plugin on every game launch and the
    // plugin may contact servers (a combination shown at consent, not a leak by itself; the data-flow
    // rules judge what the code sends). Low: a pointer for the approver, as for any plugin with both.
    assert.deepEqual(r.findings.map((f) => `${f.rule}:${f.severity}:${f.pointer}`), ["manifest.events-wakeups:low:/events"]);
    assert.equal(r.summary.valid, true);
    // L3 contributions imply L2 (shim-l3 needs the shim), as bathys-proto's declared_layers.
    assert.deepEqual(r.summary.layers, ["L0", "L1", "L2", "L3"]);
    assert.equal(r.summary.robustness, "MayPause");
    assert.deepEqual(r.summary.network, ["api.example.com", "sync.example.com"]);
    assert.deepEqual(r.summary.networkEntries[1], { host: "sync.example.com", reason: "Sync notes between devices", when: "sync" });
    assert.deepEqual(r.summary.events, ["app.started"]);
    assert.deepEqual(r.summary.instructions.map((i) => [i.id, i.admin, i.steps.map((s) => s.runsCode)]), [["battery-report", false, [false]]]);
  });

  it("refuses contributes.themes, which v1.1 reserves", () => {
    assert.ok(rules({ contributes: { themes: [{ id: "midnight", title: "Midnight", tokens: "assets/midnight.json" }] } }).includes("manifest.themes-reserved"));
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
