// SPDX-License-Identifier: MIT
// The SDK against the host's UI-tree contract:
// - trees the SDK produces validate against schemas/ui-tree.schema.json;
// - validateWireTree (the SDK's copy of the host rules) accepts every valid shared fixture and
//   rejects every invalid one with the code and JSON Pointer that bathys-proto reports
//   (schemas/fixtures/ui-trees/expectations.json);
// - the SDK-generated fixtures (schemas/fixtures/ui-trees/sdk-generated/) are valid.
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import { asset, declaredLayers, EVENT_NAMES, PERMISSIONS, serializeTree, TreeError, ui, validateWireTree } from "@bathysphere/sdk";
import { MANIFEST } from "../scripts/fixtures/sdk-sample.js";
import { validate } from "./helpers/mini-json-schema.js";

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const schemaPath = join(repo, "schemas", "ui-tree.schema.json");
const fixturesDir = join(repo, "schemas", "fixtures", "ui-trees");
const hasSchema = existsSync(schemaPath);
const hasFixtures = existsSync(join(fixturesDir, "expectations.json"));
const manifestSchemaPath = join(repo, "schemas", "manifest.schema.json");
const manifestSchemaV11 = existsSync(manifestSchemaPath) && readFileSync(manifestSchemaPath, "utf8").includes('"systemRead"');

const noop = (): void => {};

function sampleTrees(): Array<[string, unknown]> {
  let n = 0;
  const id = () => ++n;
  const everyNode = ui.panel(
    { title: "Everything", key: "root" },
    ui.section(
      { title: "Layout" },
      ui.row({ gap: 0, align: "start" }, ui.text("a"), ui.spacer(), ui.text("b", { variant: "muted" })),
      ui.column({ gap: 4, align: "end" }, ui.text("c", { variant: "heading", wrap: true }), ui.divider()),
    ),
    ui.section(
      {},
      ui.image({ src: asset("assets/icon.png"), alt: "Icon", width: 32, height: 32 }),
      ui.image({ src: "data:image/png;base64,iVBORw0KGgo=", alt: "" }),
      ui.progress({ value: 0.25, label: "Quarter" }),
      ui.progress({ value: null }),
      ui.badge("New", { tone: "good" }),
      ui.badge("Plain"),
    ),
    ui.section(
      { title: "Controls" },
      ui.button({ label: "Go", icon: "asset:assets/go.png", variant: "primary", disabled: false, onClick: noop }),
      ui.button({ label: "Delete", variant: "danger", onClick: () => {} }),
      ui.toggle({ label: "On", description: "desc", value: true, disabled: true, onChange: noop }),
      ui.slider({ label: "TDP", min: 3, max: 15, step: 1, value: 10, valueLabel: "10 W", notches: [{ value: 3, label: "3" }, { value: 15, label: "15" }], onChange: () => {} }),
      ui.select({ label: "Mode", options: [{ value: "a", label: "A" }, { value: "b", label: "B" }], value: "a", onChange: () => {} }),
      ui.textField({ label: "Name", value: "", placeholder: "Your name", secret: false, onChange: () => {}, onSubmit: () => {} }),
      ui.textField({ label: "Token", value: "x", secret: true }),
    ),
    ui.list(
      ui.listItem({ label: "Plain" }),
      ui.listItem({ label: "Full", description: "d", icon: "asset:assets/i.png", trailing: "3 h", onClick: () => {} }),
    ),
    ui.tabs({ tabs: [{ id: "one", label: "One" }, { id: "two", label: "Two" }], value: "one", onChange: () => {} }, ui.text("Tab one")),
  );
  return [
    ["every node type", serializeTree(everyNode, id).tree],
    ["minimal panel", serializeTree(ui.panel(), id).tree],
    ["game-page section", serializeTree(ui.panel({ title: "Notes" }, ui.text("none")), id).tree],
    ["empty list", serializeTree(ui.panel({}, ui.column({}, ui.list())), id).tree],
  ];
}

/** Trees with every Phase A and Phase B node and prop (SPEC v1.1 §6). */
function v11Trees(): Array<[string, unknown]> {
  let n = 0;
  const id = () => ++n;
  const png = "data:image/png;base64,iVBORw0KGgo=";
  const remote = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/570/header.jpg";
  const video = "https://video.akamai.steamstatic.com/store_trailers/570/movie480.webm";
  const phaseA = ui.panel(
    {},
    ui.section({ key: "s", title: "S", subtitle: "sub", collapsible: true, defaultOpen: false, onToggle: noop }, ui.text("t", { tone: "good", focusStop: true, icon: "info" })),
    ui.text({ date: 1700000000, dateStyle: "long" }),
    ui.text("{} GB", { number: 1.5 }),
    ui.button({ label: "b", onClick: noop, details: { title: "T", body: "B", lines: ["l"] }, actionLabel: "Go", actions: { secondary: { label: "X", handler: noop } } }),
    ui.toggle({ label: "t", value: true, onChange: noop, actions: { options: { label: "Y", handler: noop } } }),
    ui.slider({ label: "s", min: 0, max: 1, step: 1, value: 0, onChange: noop, details: { title: "T", body: "B" } }),
    ui.select({ label: "s", options: [{ value: "a", label: "A" }], value: "a", onChange: noop, actionLabel: "Pick" }),
    ui.list(ui.listItem({ label: "l", tone: "bad", description: "On {}", date: 5, actions: { secondary: { label: "X", handler: noop } } })),
    ui.code("echo hi"),
    ui.callout("c", { title: "t", tone: "warn", focusStop: true }),
    ui.instructions({ id: "report", steps: [0] }),
    ui.setting("fontSize"),
  );
  const phaseB = ui.panel(
    {},
    ui.row({ wrap: true }, ui.badge("b", { icon: "star" }), ui.progress({ value: 0.5, tone: "warn" })),
    ui.image({ src: remote, srcFull: png, alt: "", fit: "cover", aspect: "16:9", size: "hero", lazy: false, zoomable: true }),
    ui.video({ key: "v", title: "T", poster: remote, sources: [{ url: video, type: "video/webm" }], autoplay: "off", loop: true }),
    ui.richText("<p>x</p>", { format: "html", chunk: 80, clamp: 3 }),
    ui.mediaGallery({ key: "g", items: [{ kind: "image", key: "a", thumb: png, full: remote }, { kind: "video", key: "b", thumb: png, poster: png, sources: [{ url: video }] }], dwellMs: 2000, startIndex: 1, onIndexChange: noop }),
    ui.card({ tone: "good", onClick: noop, actionLabel: "Open", clampLines: 2 }, ui.text("in card"), ui.tags(["a", "b"])),
    ui.chips({ value: "a", options: [{ value: "a", label: "A" }], onChange: noop }),
    ui.skeleton({ shape: "lines", count: 2 }),
    ui.field({ label: "Size", value: "{} GB", number: 2 }),
  );
  return [
    ["Phase A nodes", serializeTree(phaseA, id).tree],
    ["Phase B nodes", serializeTree(phaseB, id).tree],
  ];
}

function readDir(rel: string): Array<{ name: string; tree: unknown }> {
  const dir = join(fixturesDir, rel);
  if (!existsSync(dir)) return [];
  return readdirSync(dir)
    .filter((f) => f.endsWith(".json"))
    .sort()
    .map((name) => ({ name, tree: JSON.parse(readFileSync(join(dir, name), "utf8")) as unknown }));
}

interface Expectation {
  pointer: string;
  code: string;
  schemaSkip?: string;
}

describe("ui-tree schema", () => {
  test(
    "SDK-produced trees validate against schemas/ui-tree.schema.json",
    { skip: hasSchema ? false : "schemas/ui-tree.schema.json is not present (written concurrently by the schemas owner)" },
    (t) => {
      const text = readFileSync(schemaPath, "utf8");
      const schema = JSON.parse(text);
      // The v1.1 trees are checked once the schema knows the v1.1 node types.
      const v11 = text.includes('"mediaGallery"');
      if (!v11) t.diagnostic("schemas/ui-tree.schema.json predates SPEC v1.1 (no mediaGallery): only v1 trees checked");
      for (const [name, tree] of [...sampleTrees(), ...(v11 ? v11Trees() : [])]) {
        const r = validate(schema, tree);
        if (r.unsupported.length) t.diagnostic(`keywords not checked by the test validator: ${r.unsupported.join(", ")}`);
        assert.deepEqual(r.errors, [], `${name}:\n${r.errors.join("\n")}`);
      }
    },
  );

  test(
    "fixtures: validateWireTree matches bathys-proto on every shared fixture (code and pointer)",
    { skip: hasFixtures ? false : "schemas/fixtures/ui-trees/expectations.json is not present" },
    (t) => {
      const expectations = (JSON.parse(readFileSync(join(fixturesDir, "expectations.json"), "utf8")) as { invalid: Record<string, Expectation> }).invalid;
      const schema = hasSchema ? JSON.parse(readFileSync(schemaPath, "utf8")) : undefined;
      const valid = [...readDir("valid"), ...readDir("sdk-generated").map((f) => ({ ...f, name: `sdk-generated/${f.name}` }))];
      const invalid = readDir("invalid");
      // A guard against an empty or half-written fixture directory, not a property of the rules.
      const shared = valid.length - readDir("sdk-generated").length;
      assert.ok(shared >= 3 && valid.length >= 10 && invalid.length >= 10, `too few fixtures: ${valid.length} valid (${shared} shared), ${invalid.length} invalid`);
      assert.deepEqual(invalid.map((f) => f.name), Object.keys(expectations).sort(), "invalid fixtures and expectations.json differ");
      for (const f of valid) {
        assert.doesNotThrow(() => validateWireTree(f.tree), `${f.name}: the SDK rejects a valid fixture`);
        if (schema) assert.deepEqual(validate(schema, f.tree).errors, [], `${f.name}: schema rejects a valid fixture`);
      }
      let schemaChecked = 0;
      const staleSkips: string[] = [];
      for (const f of invalid) {
        const e = expectations[f.name]!;
        assert.throws(
          () => validateWireTree(f.tree),
          (err: unknown) => {
            assert.ok(err instanceof TreeError, `${f.name}: not a TreeError: ${String(err)}`);
            assert.equal(err.code, e.code, `${f.name}: ${err.message}`);
            assert.equal(err.pointer, e.pointer, `${f.name}: ${err.message}`);
            return true;
          },
          `${f.name}: the SDK accepts an invalid fixture`,
        );
        // As crates/bathys-proto/tests/schemas.rs: the schema must reject every invalid fixture without
        // `schemaSkip`; a `schemaSkip` fixture names a rule only Rust checks, so the schema may pass it.
        if (schema) {
          const rejected = validate(schema, f.tree).errors.length > 0;
          if (!e.schemaSkip) {
            assert.ok(rejected, `${f.name}: the schema accepts an invalid fixture that has no schemaSkip`);
            schemaChecked++;
          } else if (rejected) {
            staleSkips.push(f.name);
          }
        }
      }
      if (staleSkips.length) t.diagnostic(`schemaSkip set, yet the schema rejects these too: ${staleSkips.join(", ")}`);
      t.diagnostic(`${valid.length} valid and ${invalid.length} invalid fixtures; ${schemaChecked} rejected by the schema as well`);
    },
  );

  test("the test validator itself works (sanity check on a hand-written schema)", () => {
    const schema = {
      $defs: {
        node: {
          type: "object",
          required: ["type"],
          properties: { type: { enum: ["a", "b"] }, children: { type: "array", items: { $ref: "#/$defs/node" } } },
          additionalProperties: false,
        },
      },
      $ref: "#/$defs/node",
    };
    assert.deepEqual(validate(schema, { type: "a", children: [{ type: "b" }] }).errors, []);
    assert.equal(validate(schema, { type: "a", children: [{ type: "c" }] }).errors.length, 1);
    assert.equal(validate(schema, { type: "a", extra: 1 }).errors.length, 1);
    assert.equal(validate({ oneOf: [{ type: "string" }, { maxLength: 3 }] }, "ab").errors.length, 1);
  });
});

describe("manifest schema", () => {
  const skip = manifestSchemaV11 ? false : "schemas/manifest.schema.json predates SPEC v1.1 Phase H (no systemRead)";

  test("the SDK sample manifest (every permission and v1.1 field) validates against schemas/manifest.schema.json", { skip }, (t) => {
    const schema = JSON.parse(readFileSync(manifestSchemaPath, "utf8"));
    const wire = JSON.parse(JSON.stringify(MANIFEST)) as typeof MANIFEST;
    assert.deepEqual([...(wire.permissions ?? [])].sort(), [...PERMISSIONS].sort(), "the sample requests every permission");
    const r = validate(schema, wire);
    if (r.unsupported.length) t.diagnostic(`keywords not checked by the test validator: ${r.unsupported.join(", ")}`);
    assert.deepEqual(r.errors, []);
    assert.deepEqual(declaredLayers(wire), { l0: true, l1: true, l2: true, l3: true });
    // The §3.2 limits the schema states: at most 8 contributions per kind, systemRead at most 8 entries.
    for (const [extra, field] of [
      [{ ...wire, contributes: { ...wire.contributes, panels: Array.from({ length: 9 }, (_, i) => ({ id: `p${i}`, title: "P" })) } }, "panels"],
      [{ ...wire, systemRead: Array.from({ length: 9 }, (_, i) => `/run/x${i}`) }, "systemRead"],
      [{ ...wire, permissions: [...(wire.permissions ?? []), "system.undervolt"] }, "permissions"],
    ] as const) {
      assert.notDeepEqual(validate(schema, extra).errors, [], `${field}: the schema accepted an over-limit manifest`);
    }
  });

  test("the schema's permission and event enums equal the SDK's tables, in order", { skip }, () => {
    const schema = JSON.parse(readFileSync(manifestSchemaPath, "utf8"));
    assert.deepEqual(schema.properties.permissions.items.enum, [...PERMISSIONS]);
    assert.deepEqual(schema.properties.events.items.enum, [...EVENT_NAMES]);
  });
});
