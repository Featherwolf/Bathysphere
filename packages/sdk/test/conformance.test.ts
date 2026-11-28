// SPDX-License-Identifier: MIT
// The SDK's tree rules against SPEC §6 itself and against the cases of bathys-proto's own UI unit
// tests (crates/bathys-proto/src/ui/tests.rs): the node table parsed from SPEC.md must match the
// SDK's prop table, and the image-source and prop-value cases the host accepts and refuses must
// get the same verdict here.
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  ERROR_CODES,
  EVENT_NAMES,
  EVENT_PERMISSIONS,
  HOST_API_VERSION,
  ICON_NAMES,
  LEASED_KNOBS,
  LIMITS,
  NODE_PROPS,
  NODE_TYPES,
  PERMISSION_BASE_LAYER,
  PERMISSIONS,
  SURFACE_KINDS,
  TreeError,
  treeContextFromManifest,
  validateWireTree,
  type HardwareChangeReason,
  type HardwareKnob,
} from "@bathysphere/sdk";
import { MANIFEST } from "../scripts/fixtures/sdk-sample.js";

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const spec = readFileSync(join(repo, "docs", "spec", "SPEC.md"), "utf8");
const panel = (...children: unknown[]) => ({ type: "panel", children });
const code = (tree: unknown): string | undefined => {
  try {
    validateWireTree(tree);
    return undefined;
  } catch (e) {
    assert.ok(e instanceof TreeError);
    return e.code;
  }
};

describe("SPEC §6 tables", () => {
  test("§6.1: node types, in order, and each type's props", () => {
    const section = spec.slice(spec.indexOf("## 6. UI trees"), spec.indexOf("## 7. L2 contract"));
    const types: string[] = [];
    for (const line of section.split("\n").filter((l) => l.startsWith("| `"))) {
      // | types | props | since | focusable |: cut the first column and the last two off.
      const cells = line.trim().replace(/^\||\|$/g, "");
      const first = cells.indexOf("|");
      const typesCol = cells.slice(0, first);
      const rest = cells.slice(first + 1);
      const propsCol = rest.slice(0, rest.lastIndexOf("|", rest.lastIndexOf("|") - 1));
      const names = typesCol.split("`").filter((_, i) => i % 2 === 1);
      const props = propsCol
        .split("`")
        .filter((_, i) => i % 2 === 1)
        .map((c) => c.split(/[:? ]/)[0]!)
        .filter((p) => /^[A-Za-z]+$/.test(p) && !["asset", "data", "listItem"].includes(p));
      for (const name of names) {
        types.push(name);
        const ours = NODE_PROPS[name];
        assert.ok(ours, `SPEC type ${name} is unknown to the SDK`);
        assert.deepEqual([...ours].sort(), [...new Set(props)].sort(), `${name}: SDK props vs SPEC`);
      }
    }
    assert.deepEqual(types, [...NODE_TYPES]);
  });

  test("§6.7: every icon name of the SPEC is accepted, and only those", () => {
    const s = spec.slice(spec.indexOf("### 6.7 Icons"), spec.indexOf("## 7. L2 contract"));
    const names = s.split("`").filter((_, i) => i % 2 === 1).filter((n) => n !== "icon");
    assert.deepEqual([...ICON_NAMES], names);
  });
});

describe("bathys-proto ui/tests.rs cases", () => {
  test("image sources", () => {
    const img = (src: string) => panel({ type: "image", src, alt: "a" });
    for (const ok of ["asset:assets/cover.png", "asset:a.webp", "asset:x/y.jpeg", "data:image/png;base64,iVBORw0KGgo=", "data:image/webp;base64,AAAA", "data:image/jpeg;base64,AA==", "https://example.com/a.png"]) {
      assert.equal(code(img(ok)), undefined, ok);
    }
    for (const bad of [
      "http://example.com/a.png",
      "https://user@example.com/a.png",
      "https://127.0.0.1/a.png",
      "asset:/etc/passwd.png",
      "asset:../a.png",
      "asset:a.gif",
      "asset:",
      "data:image/gif;base64,AAAA",
      "data:image/png,AAAA",
      "data:image/png;base64,",
      "data:image/png;base64,AAA",
      "data:image/png;base64,A===",
      "data:image/png;base64,AA=A",
      "data:image/svg+xml;base64,AAAA",
      "file:///a.png",
    ]) {
      assert.equal(code(img(bad)), "invalid-prop", bad);
    }
    const data = (n: number) => `data:image/png;base64,${"A".repeat(n)}`;
    const maxPayload = Math.floor((LIMITS.maxImageDataBytes - "data:image/png;base64,".length) / 4) * 4;
    assert.equal(code(img(data(maxPayload))), undefined);
    assert.equal(code(img(data(maxPayload + 4))), "string-too-long");
    assert.equal(code(img(`asset:${"a".repeat(5000)}.png`)), "string-too-long");
  });

  test("structure rules", () => {
    assert.equal(code({ type: "section" }), "root-not-panel");
    assert.equal(code(panel({ type: "panel" })), "panel-not-root");
    assert.equal(code([]), "not-an-object");
    assert.equal(code({ title: "x" }), "missing-type");
    assert.equal(code({ type: 3 }), "missing-type");
    assert.equal(code(panel({ type: "marquee" })), "unknown-type");
    assert.equal(code(panel({ type: "list", children: [{ type: "text", text: "x" }] })), "invalid-child");
    assert.equal(code(panel({ type: "text", text: "x", children: [{ type: "divider" }] })), "children-not-allowed");
    assert.equal(code(panel({ type: "text", text: "x", children: [] })), undefined);
    assert.equal(code({ type: "panel", children: {} }), "invalid-prop");
    assert.equal(code(panel({ type: "button", label: "b", onclick: "h:1" })), "unknown-prop");
    assert.equal(code(panel({ type: "button", label: "b" })), "missing-prop");
    assert.equal(code(panel({ type: "button", label: "b", onClick: "h:01" })), "invalid-handler");
    assert.equal(code({ type: "panel", title: null }), "invalid-prop");
    assert.equal(code({ type: "panel", key: 1 }), "invalid-prop");
  });

  test("prop values", () => {
    const one = (n: unknown) => code(panel(n));
    assert.equal(one({ type: "row", gap: 4, align: "center" }), undefined);
    assert.notEqual(one({ type: "row", gap: 5 }), undefined);
    assert.notEqual(one({ type: "row", gap: 1.5 }), undefined);
    assert.notEqual(one({ type: "column", align: "stretch" }), undefined);
    assert.equal(one({ type: "progress", value: null }), undefined);
    assert.equal(one({ type: "progress", value: 0 }), undefined);
    assert.equal(one({ type: "progress", value: 1 }), undefined);
    assert.notEqual(one({ type: "progress", value: 1.01 }), undefined);
    assert.notEqual(one({ type: "progress" }), undefined);
    assert.equal(one({ type: "slider", label: "s", min: 0, max: 10, step: 1, value: 3, onChange: "h:1", notches: [{ value: 0, label: "lo" }] }), undefined);
    assert.notEqual(one({ type: "slider", label: "s", min: 10, max: 10, step: 1, value: 3, onChange: "h:1" }), undefined);
    assert.notEqual(one({ type: "slider", label: "s", min: 0, max: 10, step: 0, value: 3, onChange: "h:1" }), undefined);
    assert.notEqual(one({ type: "slider", label: "s", min: 0, max: 10, step: 1, value: 3, onChange: "h:1", notches: [{ value: "0", label: "lo" }] }), undefined);
    assert.equal(one({ type: "tabs", tabs: [{ id: "a", label: "A" }], value: "a", onChange: "h:2" }), undefined);
    assert.notEqual(one({ type: "tabs", tabs: [{ id: "a", label: "A", icon: "x" }], value: "a", onChange: "h:2" }), undefined);
    assert.notEqual(one({ type: "button", label: "Go", icon: "rocket", onClick: "h:1" }), undefined);
    assert.notEqual(one({ type: "image", src: "asset:a.png", alt: "", width: 0 }), undefined);
    assert.notEqual(one({ type: "text", text: "x", variant: "loud" }), undefined);
    assert.equal(one({ type: "badge", text: "x", tone: "good" }), undefined);
    assert.equal(one({ type: "textField", label: "l", value: "", secret: true }), undefined);
    assert.equal(one({ type: "listItem", label: "l" }), undefined);
  });

  test("limits: strings in UTF-8 bytes, keys and nested strings, serialized size", () => {
    const max = LIMITS.maxStringBytes;
    const s = (n: number) => panel({ type: "text", text: "a".repeat(n) });
    assert.equal(code(s(max)), undefined);
    assert.equal(code(s(max + 1)), "string-too-long");
    const e = (n: number) => panel({ type: "text", text: "é".repeat(n) });
    assert.equal(code(e(2048)), undefined);
    assert.equal(code(e(2049)), "string-too-long");
    assert.equal(code(panel({ type: "divider", key: "k".repeat(max + 1) })), "string-too-long");
    assert.equal(
      code(panel({ type: "select", label: "s", value: "a", onChange: "h:1", options: [{ value: "a", label: "x".repeat(max + 1) }] })),
      "string-too-long",
    );
    const many = (n: number) => panel(...Array.from({ length: n }, () => ({ type: "text", text: "a".repeat(max) })));
    assert.equal(code(many(130)), "tree-too-large");
    assert.ok(validateWireTree(many(120)).bytes <= LIMITS.maxTreeBytes);
  });

  test("the host's 'everything' tree is valid with 8 handlers", () => {
    const everything = {
      type: "panel",
      title: "All",
      key: "root",
      children: [
        { type: "section", title: "S", children: [{ type: "row", gap: 2, align: "end", children: [{ type: "text", text: "hello", variant: "heading", wrap: false }, { type: "badge", text: "new", tone: "good" }] }, { type: "column", children: [{ type: "spacer" }, { type: "divider" }] }] },
        { type: "image", src: "data:image/png;base64,AAAA", alt: "dot", width: 16, height: 16.5 },
        { type: "progress", value: null, label: "busy" },
        { type: "progress", value: 0.25 },
        { type: "button", label: "Go", icon: "play", variant: "danger", disabled: true, onClick: "h:1", key: "go" },
        { type: "toggle", label: "T", description: "d", value: true, onChange: "h:2" },
        { type: "slider", label: "S", min: 0, max: 1, step: 0.1, value: 0.5, valueLabel: "50%", notches: [{ value: 0, label: "0" }, { value: 1, label: "1" }], onChange: "h:3" },
        { type: "select", label: "Sel", options: [{ value: "a", label: "A" }], value: "a", onChange: "h:4" },
        { type: "textField", label: "Name", value: "x", placeholder: "p", onChange: "h:5", onSubmit: "h:6", secret: true },
        { type: "list", children: [{ type: "listItem", label: "one", description: "d", icon: "info", trailing: "t", onClick: "h:7" }, { type: "listItem", label: "two" }] },
        { type: "tabs", tabs: [{ id: "a", label: "A" }, { id: "b", label: "B" }], value: "b", onChange: "h:8", children: [{ type: "text", text: "tab b" }] },
      ],
    };
    assert.equal(validateWireTree(everything).handlers, 8);
  });
});

// schemas/gen/proto-tables.json is dumped from bathys-proto by crates/bathys-proto/tests/tables.rs.
const tablesPath = join(repo, "schemas", "gen", "proto-tables.json");
const tables = existsSync(tablesPath) ? (JSON.parse(readFileSync(tablesPath, "utf8")) as Record<string, any>) : undefined;
const phaseH = tables !== undefined && Array.isArray(tables.knobs);

describe("bathys-proto tables (schemas/gen/proto-tables.json)", () => {
  const skip = phaseH ? false : "schemas/gen/proto-tables.json is missing or predates Phase H";

  test("version, error codes, surfaces, icons", { skip }, () => {
    assert.equal(tables!.hostApiVersion, HOST_API_VERSION);
    assert.deepEqual(tables!.errorCodes, [...ERROR_CODES]);
    assert.deepEqual(tables!.surfaceKinds, [...SURFACE_KINDS]);
    assert.deepEqual(tables!.icons, [...ICON_NAMES]);
  });

  test("permissions in order, with the same base layer", { skip }, () => {
    assert.deepEqual(
      tables!.permissions.map((p: { name: string; layer: string }) => [p.name, p.layer]),
      PERMISSIONS.map((p) => [p, PERMISSION_BASE_LAYER[p]]),
    );
  });

  test("events in order, with the same permission", { skip }, () => {
    assert.deepEqual(tables!.eventNames, [...EVENT_NAMES]);
    assert.deepEqual(
      tables!.events.map((e: { name: string; permission: string | null }) => [e.name, e.permission]),
      EVENT_NAMES.map((n) => [n, EVENT_PERMISSIONS[n]]),
    );
  });

  test("node types in order, each with the same prop names", { skip }, () => {
    const nodes = tables!.nodes as Array<{ type: string; props: Array<{ name: string }> }>;
    assert.deepEqual(nodes.map((n) => n.type), [...NODE_TYPES]);
    for (const n of nodes) assert.deepEqual([...NODE_PROPS[n.type]!].sort(), n.props.map((p) => p.name).sort(), n.type);
  });

  test("UI limits", { skip }, () => {
    const ui = tables!.ui as Record<string, number>;
    assert.equal(ui.maxNodes, LIMITS.maxNodes);
    assert.equal(ui.maxDepth, LIMITS.maxDepth);
    assert.equal(ui.maxStringBytes, LIMITS.maxStringBytes);
    assert.equal(ui.maxTreeBytes, LIMITS.maxTreeBytes);
    assert.equal(ui.maxHandlers, LIMITS.maxHandlers);
    assert.equal(ui.maxImageDataBytes, LIMITS.maxImageDataBytes);
    assert.equal(ui.maxRichTextHtmlBytes, LIMITS.maxRichTextBytes);
  });

  test("broker methods: proto, SPEC §5.3 and the SDK's recorded calls name the same set", { skip }, () => {
    const proto = new Set<string>(tables!.methods.map((m: { name: string }) => m.name));
    const calls = JSON.parse(readFileSync(join(repo, "schemas", "fixtures", "broker", "sdk-calls.json"), "utf8")) as { calls: Array<{ m: string }> };
    const sdk = new Set(calls.calls.map((c) => c.m));
    assert.deepEqual([...sdk].sort(), [...proto].sort(), "scripts/fixtures/sdk-sample.tsx calls every proto method once at least");
    const block = spec.slice(spec.indexOf("### 5.3 Broker methods")).split("```")[1]!;
    const specNames = new Set(
      block
        .split("\n")
        .flatMap((l) => l.split(" ; "))
        .map((e) => /^\s*([a-zA-Z][a-zA-Z.]*)\s/.exec(e)?.[1])
        .filter((m): m is string => m !== undefined),
    );
    assert.deepEqual([...specNames].sort(), [...proto].sort());
  });

  test("enum and int props: every proto value is accepted and out-of-range values refused, on real nodes", { skip }, (t) => {
    type ProtoProp = { name: string; kind: string; values?: string[]; min?: number; max?: number };
    const byType = new Map<string, ProtoProp[]>((tables!.nodes as Array<{ type: string; props: ProtoProp[] }>).map((n) => [n.type, n.props]));
    // Cross-checks both validators make on top of the prop range (bathys-proto ui/mod.rs, SDK validate.ts).
    const crossChecked = new Set(["mediaGallery.startIndex=63"]); // a valid index of `items`
    const context = treeContextFromManifest(MANIFEST);
    const verdict = (tree: unknown): string => {
      try {
        validateWireTree(tree, context);
        return "ok";
      } catch (e) {
        assert.ok(e instanceof TreeError, String(e));
        return `${e.code} at ${e.pointer}`;
      }
    };
    const dir = join(repo, "schemas", "fixtures", "ui-trees", "sdk-generated");
    const seen = new Set<string>();
    const mismatches: string[] = [];
    for (const f of readdirSync(dir).filter((x) => x.endsWith(".json")).sort()) {
      const root = JSON.parse(readFileSync(join(dir, f), "utf8"));
      assert.equal(verdict(root), "ok", f);
      const walk = (n: any, path: Array<string | number>): void => {
        for (const p of byType.get(n.type) ?? []) {
          const id = `${n.type}.${p.name}`;
          if (!(p.name in n) || seen.has(id) || (p.kind !== "enum" && p.kind !== "int")) continue;
          seen.add(id);
          const tries: Array<[unknown, boolean]> =
            p.kind === "enum"
              ? [...p.values!.map((v): [unknown, boolean] => [v, true]), ["not-a-value", false]]
              : [[p.min, true], [p.max, true], [p.min! - 1, false], [p.max! + 1, false], [p.min! + 0.5, false]];
          for (const [value, ok] of tries) {
            if (crossChecked.has(`${id}=${JSON.stringify(value)}`)) continue;
            const copy = JSON.parse(JSON.stringify(root));
            let target = copy;
            for (const k of path) target = target[k];
            target[p.name] = value;
            const got = verdict(copy);
            if ((got === "ok") !== ok) mismatches.push(`${f}: ${id} = ${JSON.stringify(value)}: bathys-proto ${ok ? "accepts" : "refuses"}, SDK ${got}`);
          }
        }
        (n.children ?? []).forEach((c: any, i: number) => walk(c, [...path, "children", i]));
      };
      walk(root, []);
    }
    const all = [...byType].flatMap(([type, props]) => props.filter((p) => p.kind === "enum" || p.kind === "int").map((p) => `${type}.${p.name}`));
    const missed = all.filter((x) => !seen.has(x));
    t.diagnostic(`${seen.size} of ${all.length} enum and int props exercised${missed.length ? `; not present in the sample trees: ${missed.join(", ")}` : ""}`);
    assert.deepEqual(mismatches, []);
    assert.ok(seen.size >= all.length - 2, `only ${seen.size} of ${all.length} props exercised`);
  });

  test("hardware knobs, leases and hardware.changed reasons (Phase H)", { skip }, () => {
    // Records keyed by the SDK's union types: tsc fails if a member is missing or extra.
    const knobs: Record<HardwareKnob, true> = {
      tdp: true, gpu: true, gpuPowerProfile: true, profile: true, cpuBoost: true, chargeLimit: true, governor: true, energy: true,
      boost: true, epp: true, cpuLimits: true, socBalance: true, gpuRange: true, fan: true, chargeBehaviour: true, packagePower: true,
    };
    const reasons: Record<HardwareChangeReason, true> = {
      "lease-ended": true, rule: true, "not-applied": true, changed: true, available: true, unavailable: true, "reasserted-ac": true,
      "reasserted-resume": true, overridden: true, "capped-battery": true, "raised-with-sustained": true, "reverted-temperature": true,
      "reverted-sensor": true, "reverted-sleep": true, "reverted-disconnect": true, "reverted-stop": true,
    };
    const protoKnobs = tables!.knobs as Array<{ name: string; leased: boolean }>;
    assert.deepEqual(protoKnobs.map((k) => k.name), Object.keys(knobs));
    assert.deepEqual(protoKnobs.filter((k) => k.leased).map((k) => k.name), [...LEASED_KNOBS]);
    assert.deepEqual(tables!.changeReasons, Object.keys(reasons));
  });
});
