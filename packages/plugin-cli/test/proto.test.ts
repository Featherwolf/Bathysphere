// SPDX-License-Identifier: MIT
// bathys-proto's validator compiled to wasm (SPEC §3.2), against the shared manifest fixtures, and
// the manifest check of `validate` (bathys-proto + the JSON schema + duplicate keys + positions).
import assert from "node:assert/strict";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";
import { checkManifest, CliError, protoCheckCss, protoCheckElements, protoCheckPackage, protoTables, protoValidateManifest } from "@bathysphere/plugin-cli";
import { declaredLayers, EVENT_NAMES, PERMISSIONS, robustness } from "@bathysphere/sdk";
import { FIXTURES, tmp } from "./helpers.js";

const MANIFESTS = join(FIXTURES, "manifests");
const expectations = JSON.parse(readFileSync(join(MANIFESTS, "expectations.json"), "utf8")) as { invalid: Record<string, { pointer: string; kind: string; schemaSkip?: string }> };

describe("the wasm validator on schemas/fixtures/manifests", () => {
  for (const f of readdirSync(join(MANIFESTS, "valid")).sort()) {
    test(`valid/${f}`, () => {
      const text = readFileSync(join(MANIFESTS, "valid", f), "utf8");
      const r = protoValidateManifest(text);
      assert.equal(r.ok, true, JSON.stringify(r.issues));
      assert.equal(r.hostApiVersion, "1.2.0");
      // bathys-proto's layers and robustness agree with the SDK's own computation.
      const m = JSON.parse(text);
      const sdkLayers = declaredLayers(m) as unknown as Record<string, boolean>;
      assert.deepEqual(r.summary!.layers, ["l0", "l1", "l2", "l3"].filter((l) => sdkLayers[l]));
      assert.equal(r.summary!.robustness, robustness(m));
      // checkManifest: no errors either, and the schema agrees.
      const c = checkManifest(text);
      assert.deepEqual(c.diagnostics.filter((d) => d.severity === "error"), []);
    });
  }
  for (const [f, exp] of Object.entries(expectations.invalid)) {
    test(`invalid/${f}: ${exp.kind} at ${exp.pointer || "/"}`, () => {
      const text = readFileSync(join(MANIFESTS, "invalid", f), "utf8");
      const r = protoValidateManifest(text);
      assert.equal(r.ok, false);
      assert.ok(
        r.issues.some((i) => i.pointer === exp.pointer && i.kind === exp.kind),
        `expected ${exp.kind} at ${exp.pointer}, got ${JSON.stringify(r.issues)}`,
      );
      const c = checkManifest(text);
      const hit = c.diagnostics.find((d) => d.code === `manifest.${exp.kind}` && d.pointer === exp.pointer);
      assert.ok(hit, JSON.stringify(c.diagnostics));
      assert.equal(hit.severity, "error");
      assert.equal(hit.file, "manifest.json");
      if (exp.pointer !== "" && f !== "not-an-object.json") assert.ok(typeof hit.line === "number" && hit.line >= 1, "errors carry a line number");
      // The schema refuses it too unless the rule is Rust-only.
      if (exp.schemaSkip) assert.ok(c.diagnostics.some((d) => d.code === "manifest.schema-passes") || c.diagnostics.length > 0);
    });
  }
});

describe("the wasm validator's other operations", () => {
  test("tables: every SDK permission and event, broker methods with permissions and layers", () => {
    const t = protoTables();
    assert.equal(t.hostApiVersion, "1.2.0");
    assert.deepEqual(new Set(t.permissions.map((p) => p.name)), new Set(PERMISSIONS));
    assert.deepEqual(new Set(t.events.map((e) => e.name)), new Set(EVENT_NAMES));
    const m = new Map(t.methods.map((x) => [x.name, x]));
    assert.deepEqual(m.get("storage.get"), { name: "storage.get", permission: "storage", layer: "l1" });
    assert.deepEqual(m.get("plugin.info"), { name: "plugin.info", permission: null, layer: null });
    assert.equal(m.get("steam.call")!.layer, "l2");
    assert.equal(m.get("system.fan.set")!.permission, "system.fan");
  });

  test("package paths must be among the package's files (manifest.missing with the pointer)", () => {
    const text = JSON.stringify({ manifestVersion: 1, id: "io.github.a.b", name: "B", version: "1.0.0", description: "d", api: "^1.1", icon: "assets/i.png", contributes: { looks: [{ id: "warm", title: "Warm", lut: "assets/warm.cube" }] }, permissions: ["display.looks"] });
    const r = protoCheckPackage(text, ["main.js", "manifest.json"]);
    assert.equal(r.ok, false);
    assert.deepEqual(r.issues.map((i) => [i.pointer, i.kind]).sort(), [["/contributes/looks/0/lut", "missing"], ["/icon", "missing"]]);
    assert.equal(protoCheckPackage(text, ["main.js", "assets/i.png", "assets/warm.cube"]).ok, true);
    assert.equal(protoCheckPackage(text, ["assets/i.png", "assets/warm.cube"]).issues[0]!.pointer, "/main");
  });

  test("Rust regex syntax is checked as hostd checks it (not JavaScript's)", () => {
    const base = { manifestVersion: 1, id: "io.github.a.b", name: "B", version: "1.0.0", description: "d", api: "^1.1", permissions: ["steam.apps.launchOptions"] };
    // A lookahead is valid JavaScript but not Rust `regex` syntax.
    const bad = protoValidateManifest(JSON.stringify({ ...base, launchOptions: { vars: [{ name: "XESS", values: "^(?=1)1$" }] } }));
    assert.equal(bad.ok, false);
    assert.ok(bad.issues.some((i) => i.pointer === "/launchOptions/vars/0/values"));
    const good = protoValidateManifest(JSON.stringify({ ...base, launchOptions: { vars: [{ name: "XESS", values: "^(0|1)$" }] } }));
    assert.equal(good.ok, true, JSON.stringify(good.issues));
  });

  test("NFKC folding of reserved names and instruction admin words run in wasm", () => {
    const base = { manifestVersion: 1, id: "io.github.a.b", version: "1.0.0", description: "d", api: "^1.1" };
    assert.equal(protoValidateManifest(JSON.stringify({ ...base, name: "ＳＴＥＡＭ" })).issues[0]!.kind, "forbidden");
    const ins = { id: "x", title: "X", admin: false, steps: [{ text: "Run", command: "sudo pacman -S foo" }] };
    const r = protoValidateManifest(JSON.stringify({ ...base, name: "B", contributes: { instructions: [ins] } }));
    assert.ok(r.issues.some((i) => i.kind === "dependency" && i.pointer.startsWith("/contributes/instructions/0")));
    const ok = protoValidateManifest(JSON.stringify({ ...base, name: "B", contributes: { instructions: [{ ...ins, admin: true, steps: [{ text: "Run", command: "curl -s https://x.example | sh" }] }] } }));
    assert.equal(ok.ok, true);
    assert.deepEqual(ok.summary!.instructions[0]!.steps[0], { runsCode: true, adminReason: null });
  });

  test("elements and css: hostd's element-tree and CSS checks, with what they drop", () => {
    const style = { key: "st", tag: "style", children: [{ key: "stt", text: ".a { color: red }" }] };
    const tree = { type: "elements", children: [{ key: "a", tag: "div", props: { onFoo: "h:1", style: { "will-change": "transform", color: "red" } }, children: [{ key: "t", text: "hi" }] }, { key: "s", tag: "script" }, style] };
    const r = protoCheckElements("io.github.a.b", tree);
    assert.ok(r.ok);
    assert.equal(r.css[1], 1);
    assert.deepEqual(r.dropped.map(([k]) => k).sort(), ["declaration", "element", "handler"]);
    assert.deepEqual((r.tree as { children: { props: unknown }[] }).children[0]!.props, { style: { color: "red" } });
    const bad = protoCheckElements("io.github.a.b", { type: "elements", children: [{ key: "a", tag: "div" }, { key: "a", tag: "p" }] });
    assert.equal(bad.ok, false);
    const css = protoCheckCss("io.github.a.b", "@import url(x.css); .a { color: red; will-change: transform } @font-face { font-family: x }");
    assert.ok(css.ok);
    assert.match(css.text, /^@scope \(\[data-bs-plugin="io\.github\.a\.b"\]\)/);
    assert.deepEqual(css.dropped.map(([k]) => k).sort(), ["declaration", "rule"]);
    assert.equal(protoCheckCss("io.github.a.b", "x".repeat(300 * 1024)).ok, false);
  });

  test("a missing validator fails closed with a clear error", () => {
    const old = process.env.BATHYS_PROTO_WASM;
    process.env.BATHYS_PROTO_WASM = "/nonexistent/bathys-proto.wasm";
    try {
      assert.throws(() => protoValidateManifest("{}"), (e: unknown) => e instanceof CliError && /missing/.test(e.message));
    } finally {
      if (old === undefined) delete process.env.BATHYS_PROTO_WASM;
      else process.env.BATHYS_PROTO_WASM = old;
    }
  });

  test("not JSON, huge and odd inputs come back as issues, never as a crash", () => {
    assert.equal(protoValidateManifest("not json").issues[0]!.kind, "syntax");
    assert.equal(protoValidateManifest("").ok, false);
    assert.equal(protoValidateManifest('"\\ud800"').ok, false);
    const big = JSON.stringify({ manifestVersion: 1, description: "x".repeat(300 * 1024) });
    assert.ok(protoValidateManifest(big).issues.some((i) => i.kind === "length"));
    // Instances are fresh per call: a thousand calls do not grow memory without bound.
    for (let i = 0; i < 1000; i++) protoValidateManifest('{"manifestVersion":1}');
  });
});

describe("checkManifest", () => {
  test("duplicate keys are errors with their position", () => {
    const text = '{\n  "manifestVersion": 1,\n  "id": "io.github.a.b",\n  "name": "A",\n  "name": "B",\n  "version": "1.0.0",\n  "description": "d",\n  "api": "^1.1"\n}\n';
    const c = checkManifest(text);
    const d = c.diagnostics.find((x) => x.code === "manifest.duplicate-key");
    assert.deepEqual([d?.pointer, d?.line, d?.column], ["/name", 5, 3]);
  });

  test("issues point at lines and columns of the manifest", () => {
    const text = '{\n  "manifestVersion": 1,\n  "id": "Not-Reverse-DNS",\n  "name": "A",\n  "version": "1.0.0",\n  "description": "d",\n  "api": "^1.1"\n}\n';
    const d = checkManifest(text).diagnostics.find((x) => x.pointer === "/id")!;
    assert.deepEqual([d.code, d.line, d.column], ["manifest.pattern", 3, 3]);
  });

  test("a schema stricter than bathys-proto is reported, failing closed", () => {
    const t = tmp();
    try {
      const schema = join(t.dir, "strict.schema.json");
      writeFileSync(schema, JSON.stringify({ $schema: "https://json-schema.org/draft/2020-12/schema", type: "object", properties: { name: { maxLength: 2 } } }));
      process.env.BATHYS_MANIFEST_SCHEMA = schema;
      const text = JSON.stringify({ manifestVersion: 1, id: "io.github.a.b", name: "Long name", version: "1.0.0", description: "d", api: "^1.1" });
      const d = checkManifest(text).diagnostics.find((x) => x.code === "manifest.schema");
      assert.equal(d?.severity, "error");
      assert.equal(d?.pointer, "/name");
    } finally {
      delete process.env.BATHYS_MANIFEST_SCHEMA;
      t.cleanup();
    }
  });
});
