// SPDX-License-Identifier: MIT
/**
 * The shared fixtures (schemas/fixtures): every valid tree, delivered as hostd would deliver it,
 * renders without an error and with a focus stop for every focusable node; every invalid tree is
 * stopped by the gate with the host's error code and pointer and never reaches the views; the SDK's
 * diff corpus agrees; richText docs and instruction commands match their fixtures.
 */
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";
import { isFocusableNode, validateWireTree } from "@bathysphere/sdk";
import { checkDeliveredTree, checkDoc } from "../src/gate.js";
import { createHeadlessRenderer } from "../src/headless.js";
import { adminReason, runsCode, tokenize } from "../src/shell.js";
import { deliver, RICH_DOCS } from "./deliver.js";
import { FIXTURES } from "./paths.js";

type Obj = Record<string, unknown>;

const UI = join(FIXTURES, "ui-trees");
const read = (p: string): unknown => JSON.parse(readFileSync(p, "utf8"));
const utf8 = (s: string): number => Buffer.byteLength(s, "utf8");

/**
 * Whether the tree has a string of 4 KiB + 1 to 4 KiB + 128 bytes: invalid in a plugin tree, valid in
 * a delivered one (hostd's date/number formatting may lengthen strings by up to 128 bytes, §6.2).
 */
function inDeliveredBand(v: unknown): boolean {
  if (typeof v === "string") return utf8(v) > 4096 && utf8(v) <= 4224;
  if (Array.isArray(v)) return v.some(inDeliveredBand);
  if (typeof v === "object" && v !== null) return Object.values(v).some(inDeliveredBand);
  return false;
}

function hostCheck(tree: unknown): { code: string; pointer: string } | null {
  try {
    validateWireTree(tree);
    return null;
  } catch (e) {
    const err = e as { code: string; pointer?: string };
    return { code: err.code, pointer: err.pointer ?? "" };
  }
}
const jsonFiles = (dir: string): string[] => readdirSync(dir).filter((f) => f.endsWith(".json")).sort();

/** Base stop ids of every focusable node a renderer must offer (closed sections hide their children). */
function expectedStops(tree: unknown): string[] {
  const out: string[] = [];
  const walk = (n: unknown, path: string, hidden: boolean): void => {
    if (typeof n !== "object" || n === null) return;
    const o = n as Obj;
    if (!hidden && isFocusableNode(o)) {
      const empty = o.type === "richText" && !("clamp" in o) && Array.isArray((o.doc as Obj | undefined)?.blocks) && ((o.doc as Obj).blocks as unknown[]).length === 0;
      if (!empty) out.push(o.type === "setting" ? `s:${o.key as string}` : o.key !== undefined ? `k:${o.key as string}` : `p:${path}`);
    }
    const closed = o.type === "section" && o.collapsible === true && o.defaultOpen === false;
    if (Array.isArray(o.children)) o.children.forEach((c, i) => walk(c, `${path}/children/${i}`, hidden || closed));
  };
  walk(tree, "", false);
  return out;
}

function renderDelivered(tree: unknown, name: string): ReturnType<typeof createHeadlessRenderer> {
  const r = createHeadlessRenderer({ pluginName: "Fixture", media: (ref) => `/media/test?u=${encodeURIComponent(ref)}`, linksEnabled: true });
  r.render(tree);
  assert.equal(r.test.error(), null, `${name}: drew the error card: ${JSON.stringify(r.test.error())}`);
  return r;
}

function assertStops(r: ReturnType<typeof createHeadlessRenderer>, tree: unknown, name: string): void {
  const ids = r.test.stops().map((s) => s.id);
  for (const base of expectedStops(tree)) {
    assert.ok(
      ids.some((id) => id === base || id.startsWith(`${base}/`) || id.startsWith(`${base}#`)),
      `${name}: focusable node ${base} has no focus stop (stops: ${ids.join(", ")})`,
    );
  }
}

describe("shared valid fixtures, delivered", () => {
  const dirs = ["valid", "sdk-generated"];
  for (const dir of dirs) {
    for (const f of jsonFiles(join(UI, dir))) {
      test(`${dir}/${f}`, () => {
        const tree = deliver(read(join(UI, dir, f)));
        assert.equal(checkDeliveredTree(tree), null, `${f} is not a valid delivered tree`);
        const r = renderDelivered(tree, f);
        assertStops(r, tree, f);
        // Every stop is reachable and the legend always offers B.
        const before = r.test.focusedId();
        r.update(tree);
        assert.equal(r.test.focusedId(), before, "focus survives an identical re-render");
        assert.ok(r.test.legend().some((l) => l.button === "b"));
        // Walk the whole surface with the D-pad without errors.
        for (let i = 0; i < 80; i++) r.test.press("down");
        for (let i = 0; i < 80; i++) r.test.press("up");
        r.destroy();
      });
    }
  }
});

describe("delivered fixtures (test/fixtures/delivered)", () => {
  const dir = join(FIXTURES, "../../packages/renderer/test/fixtures/delivered");
  test("are up to date with the shared fixtures (npm run fixtures:delivered) and pass the gate", () => {
    const files = jsonFiles(dir);
    assert.ok(files.length >= 20);
    for (const f of files) {
      const [src, name] = f.split("--") as [string, string];
      const fresh = deliver(read(join(UI, src, name)));
      assert.deepEqual(read(join(dir, f)), fresh, `${f} is stale`);
      assert.equal(checkDeliveredTree(fresh), null, f);
    }
  });
});

describe("shared invalid fixtures never reach the views", () => {
  const expectations = (read(join(UI, "expectations.json")) as { invalid: Record<string, { pointer: string; code: string }> }).invalid;
  for (const f of jsonFiles(join(UI, "invalid"))) {
    test(`invalid/${f}`, () => {
      const raw = read(join(UI, "invalid", f));
      const want = expectations[f];
      assert.ok(want, `no expectation for ${f}`);
      // 1. hostd validates the plugin tree first (the SDK runs the same rules) and sends an error card.
      assert.deepEqual(hostCheck(raw), { code: want.code, pointer: want.pointer }, `${f}: host check`);
      // 2. The renderer's own gate stops it as well. A string in the 4 KiB + 128 B band is legal in a
      //    delivered tree, so there the gate is shown to stop the string once it is past that band.
      let tree = raw;
      if (inDeliveredBand(raw)) {
        assert.equal(checkDeliveredTree(raw), null, `${f}: delivered trees allow 4 KiB + 128 B strings`);
        tree = JSON.parse(JSON.stringify(raw, (_k, v) => (typeof v === "string" && utf8(v) > 4096 ? v + "x".repeat(4225 - utf8(v)) : v)));
      }
      const err = checkDeliveredTree(tree);
      assert.ok(err, `${f} passed the gate`);
      assert.equal(err.code, want.code, `${f}: code`);
      assert.equal(err.pointer, want.pointer, `${f}: pointer`);
      const events: unknown[] = [];
      const r = createHeadlessRenderer({ pluginName: "Broken plugin", onEvent: (e) => events.push(e) });
      r.render(tree);
      assert.deepEqual(r.test.error(), err);
      const text = r.test.text();
      assert.match(text, /Broken plugin/);
      assert.ok(text.includes(want.pointer === "" ? "at /" : `at ${want.pointer}`), `error card shows the pointer: ${text}`);
      // The card has no plugin content: nothing to focus, A/X/Y send nothing.
      assert.equal(r.test.stops().length, 0);
      for (const b of ["a", "x", "y", "down", "a"] as const) r.test.press(b);
      assert.deepEqual(events, []);
      r.destroy();
    });
  }
});

describe("SDK diff corpus", () => {
  const lines = readFileSync(join(UI, "diff-corpus.jsonl"), "utf8").split("\n").filter(Boolean);
  test(`${lines.length} trees: SDK-valid ones render once delivered, SDK-invalid ones are stopped`, () => {
    let rendered = 0;
    let stopped = 0;
    for (const line of lines) {
      const entry = JSON.parse(line) as { i: number; base: string; tree: unknown; sdk: { ok: boolean; code?: string } };
      if (entry.sdk.ok) {
        const tree = deliver(entry.tree);
        const err = checkDeliveredTree(tree);
        assert.equal(err, null, `#${entry.i} ${entry.base}: delivered tree rejected: ${JSON.stringify(err)}`);
        const r = createHeadlessRenderer({});
        r.render(tree);
        assert.equal(r.test.error(), null, `#${entry.i} ${entry.base}`);
        assertStops(r, tree, `#${entry.i} ${entry.base}`);
        r.destroy();
        rendered++;
      } else {
        // As a delivered tree the plugin tree is invalid too (unless it only used delivered-only forms).
        // Skipped: trees only invalid against the plugin's manifest (the gate has no manifest; the
        // renderer draws "Not available here" for an instructions or setting node it has no data for),
        // and trees whose only fault is a delivered-only form.
        if (entry.sdk.code === "unknown-reference" || JSON.stringify(entry.tree).includes("data-sha256:") || inDeliveredBand(entry.tree)) continue;
        const err = checkDeliveredTree(entry.tree);
        assert.ok(err, `#${entry.i} ${entry.base}: SDK says ${entry.sdk.code}, the gate let it through`);
        stopped++;
      }
    }
    assert.ok(rendered > 100 && stopped > 100, `rendered ${rendered}, stopped ${stopped}`);
  });
});

describe("richText doc fixtures", () => {
  const exp = (read(join(FIXTURES, "richtext/expectations.json")) as { invalid: Record<string, { pointer: string }> }).invalid;
  for (const { name, doc } of RICH_DOCS) {
    test(`valid/${name} renders through a richText node`, () => {
      assert.doesNotThrow(() => checkDoc(doc));
      const tree = { type: "panel", children: [{ type: "richText", key: "rt", chunk: 80, doc }] };
      assert.equal(checkDeliveredTree(tree), null);
      const r = renderDelivered(tree, name);
      r.destroy();
    });
  }
  for (const f of jsonFiles(join(FIXTURES, "richtext/invalid"))) {
    test(`invalid/${f} is stopped at its pointer`, () => {
      const doc = read(join(FIXTURES, "richtext/invalid", f));
      const tree = { type: "panel", children: [{ type: "richText", chunk: 1100, doc }] };
      const err = checkDeliveredTree(tree);
      assert.ok(err);
      assert.equal(err.code, "invalid-prop");
      assert.equal(err.pointer, `/children/0/doc${exp[f]!.pointer}`);
    });
  }
});

describe("instruction command checks (schemas/fixtures/instructions)", () => {
  const cases = (read(join(FIXTURES, "instructions/cases.json")) as { cases: { command: string; admin?: boolean; runsCode: boolean; unparseable?: boolean }[] }).cases;
  for (const c of cases) {
    test(JSON.stringify(c.command), () => {
      assert.equal(runsCode(c.command), c.runsCode, "runsCode");
      if (c.unparseable) assert.throws(() => tokenize(c.command));
      else assert.equal(adminReason(c.command) !== undefined, c.admin === true, "admin");
    });
  }
});
