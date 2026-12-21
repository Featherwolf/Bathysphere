// SPDX-License-Identifier: GPL-2.0-or-later
// The element look's pure parts (SPEC §6.8, §6.9): class tokens, checked CSS as shim-l3 applies it
// (tokens in class selectors only, host media as blob: URLs), and the `value` of an event (rule 6).
import assert from "node:assert/strict";
import { test } from "node:test";
import { Elements, Styles } from "../src/elements";
import { componentValue, eventValue, Target, untrackMoves } from "../src/render/elements";
import type { Resolution } from "../src/resolver";
import { KIND_NAMES } from "../src/render/budget";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const res = (values: Record<string, unknown>): Resolution => ({ value: (id: string) => values[id] }) as unknown as Resolution;
const E = new Elements(res({ "classes.gamepadDialogClasses": { FieldLabel: "a1-b", Field: "c2" }, "component.dialogBody": "DialogBody" }), undefined, () => null);

test("class tokens: a mapped token becomes Steam's class; an unmapped one, or another class, stays", () => {
  assert.equal(E.classes("x bs-gamepadDialogClasses-FieldLabel  bs-staticClasses-Title bs-gamepadDialogClasses-Nope"), "x a1-b bs-staticClasses-Title bs-gamepadDialogClasses-Nope");
  assert.equal(E.classes(3), undefined);
  assert.equal(E.steam.get("DialogBody"), "DialogBody");
  assert.match(E.missing()!, /drawn as a div: Focusable, .*class tokens as written: staticClasses, quickAccessMenuClasses/);
  assert.doesNotMatch(E.missing()!, /DialogBody\b|gamepadDialogClasses/);
});

test("checked CSS: class selectors' tokens mapped, never inside strings; host media as blob: URLs or about:invalid", () => {
  const media = (r: string): string | null => (r === "asset:a.png" ? "blob:https://steamloopback.host/1" : null);
  const css = `@scope ([data-bs-plugin="p"]) { :scope .bs-gamepadDialogClasses-FieldLabel.bs-gamepadDialogClasses-Field, :scope .bs-gamepadDialogClasses-FieldLabelX { content: ".bs-gamepadDialogClasses-Field"; background: url("asset:a.png"), url("data-sha256:${"0".repeat(64)}"), image-set("asset:b.png" 1x); } }`;
  assert.equal(
    E.css(css, media),
    `@scope ([data-bs-plugin="p"]) { :scope .a1-b.c2, :scope .bs-gamepadDialogClasses-FieldLabelX { content: ".bs-gamepadDialogClasses-Field"; background: url("blob:https://steamloopback.host/1"), url("about:invalid"), image-set("about:invalid" 1x); } }`,
  );
  // a string that only looks like a reference stays; an escaped quote does not end a string
  assert.equal(E.css(`a { content: "x\\" .bs-gamepadDialogClasses-Field"; }`, media), `a { content: "x\\" .bs-gamepadDialogClasses-Field"; }`);
  // an escaped quote outside a string (an ident's) starts none: a `@scope` breakout
  const breakout = `@scope ([data-bs-plugin="p"]) { :scope .a\\"asset:hover { color: red } :scope .b::before { content: "x" } :scope .bs-gamepadDialogClasses-Field { color: lime } }`;
  assert.equal(E.css(breakout, media), breakout.replace(".bs-gamepadDialogClasses-Field", ".c2"));
});

test("class tokens of a map several modules bundle: every module's class in a `class`, `:is(…)` in a selector; a composed value is `.a.b`", () => {
  const M = new Elements(res({ "classes.quickAccessControlsClasses": { PanelSection: ["q1", "q2 q3"], PanelSectionTitle: "t1 t2", Row: ["r1"] } }), undefined, () => null);
  assert.equal(M.classes("bs-quickAccessControlsClasses-PanelSection x"), "q1 q2 q3 x");
  assert.equal(
    M.css(".bs-quickAccessControlsClasses-PanelSection > .bs-quickAccessControlsClasses-PanelSectionTitle, .bs-quickAccessControlsClasses-Row {}", () => null),
    ":is(.q1, .q2.q3) > .t1.t2, .r1 {}",
  );
  assert.doesNotMatch(M.missing() ?? "", /quickAccessControlsClasses/);
});

test("values: a component's first argument and an element event, cut down to 1 KiB", () => {
  assert.equal(componentValue("ToggleField", "onChange", true), true);
  assert.equal(componentValue("SliderField", "onChange", 4), 4);
  assert.equal(componentValue("SliderField", "onChange", Number.NaN), undefined);
  assert.deepEqual(componentValue("Dropdown", "onChange", { data: 2, label: "Two", extra: { a: 1 } }), { data: 2 });
  assert.deepEqual(componentValue("DropdownItem", "onChange", { data: 0 }), { data: 0 });
  assert.deepEqual(componentValue("Focusable", "onOKButton", { detail: { button: 1, is_repeat: false }, target: {} }), { detail: { button: 1 } });
  assert.equal(componentValue("Focusable", "onActivate", { some: "object" }), undefined);
  assert.equal(componentValue("Focusable", "onActivate", undefined), undefined);
  const change = { type: "change", target: { value: "Ada", checked: false, scrollLeft: 0, scrollTop: 3, secret: "no" }, nativeEvent: { key: "a" }, view: {} };
  assert.deepEqual(componentValue("TextField", "onChange", change), { type: "change", target: { value: "Ada", checked: false }, key: "a", scrollLeft: 0, scrollTop: 3 });
  const video = { type: "timeupdate", target: { currentTime: 1.5, duration: 9, paused: false, value: undefined } };
  assert.deepEqual(eventValue(video), { type: "timeupdate", currentTime: 1.5, duration: 9, paused: false });
  // 1 KiB of UTF-8, as hostd counts it: "é" is two bytes, an emoji four (never split)
  const utf8 = (v: unknown): number => Buffer.byteLength(JSON.stringify(v));
  // a JSON escape counts as hostd counts it (six bytes for U+0001): cut to what fits, not to nothing
  for (const [c, min] of [["a", 980], ["é", 490], ["😀", 240], ["\u0001", 160]] as const) {
    const long = eventValue({ type: "input", target: { value: c.repeat(1500) } })!;
    const v = (long["target"] as { value: string }).value;
    assert.ok(utf8(long) <= 1024 && [...v].length > min && [...v].every((x) => x === c), `${c}: ${utf8(long)} bytes, ${[...v].length}`);
  }
  assert.equal(eventValue("not an event"), undefined);
});

test("teardown: the move trackers' listeners go, and so does a document's entry once its last plugin style leaves", () => {
  const on = new Map<string, number>();
  const doc = {
    defaultView: null,
    addEventListener: (t: string) => on.set(t, (on.get(t) ?? 0) + 1),
    removeEventListener: (t: string) => on.set(t, on.get(t)! - 1),
  } as unknown as Document;
  new Target("p", doc, false, () => null, () => undefined);
  new Target("q", doc, false, () => null, () => undefined);
  assert.deepEqual([...on.values()], [1, 1, 1, 1, 1], "one tracker per document");
  untrackMoves();
  assert.deepEqual([...on.values()], [0, 0, 0, 0, 0]);
  const el = { setAttribute() {}, remove() {}, textContent: "" };
  const sdoc = { createElement: () => el, head: { appendChild() {} } } as unknown as Document;
  const styles = new Styles(() => "");
  const off = [styles.attach("p", sdoc), styles.attach("q", sdoc)];
  const docs = (styles as unknown as { docs: Map<unknown, unknown> }).docs;
  off[0]!();
  assert.equal(docs.size, 1);
  off[1]!();
  assert.equal(docs.size, 0);
});

test("styles: the last write's time goes with the plugin's last element and at teardown, so the next is written at once", () => {
  const el = { setAttribute() {}, remove() {}, textContent: "" };
  const sdoc = { createElement: () => el, head: { appendChild() {} } } as unknown as Document;
  const styles = new Styles((_p, css) => css);
  styles.attach("p", sdoc)();
  styles.set("p", ["a {}"]);
  const off = styles.attach("p", sdoc);
  off();
  styles.attach("p", sdoc);
  styles.set("p", ["b {}"]);
  assert.equal(el.textContent, "b {}", "after the last element left");
  styles.clear();
  styles.attach("p", sdoc);
  styles.set("p", ["c {}"]);
  assert.equal(el.textContent, "c {}", "after teardown");
  styles.clear();
});

test("styles: a write that is slow to recalculate makes the next wait ten times as long; the latest sheets are written then", async () => {
  // reading the layout after a write takes 40 ms
  const el = {
    setAttribute() {},
    remove() {},
    textContent: "",
    get offsetHeight() {
      for (const t = performance.now(); performance.now() - t < 40; );
      return 0;
    },
  };
  const sdoc = { createElement: () => el, head: { appendChild() {} } } as unknown as Document;
  const styles = new Styles((_p, css) => css);
  styles.attach("p", sdoc);
  styles.set("p", ["a {}"]);
  // the system's clock set back meanwhile changes nothing
  const now = Date.now;
  Date.now = () => now() - 3_600_000;
  styles.set("p", ["b {}"]);
  Date.now = now;
  styles.set("p", ["c {}"]);
  await new Promise((r) => setTimeout(r, 250));
  assert.equal(el.textContent, "a {}");
  await new Promise((r) => setTimeout(r, 500));
  assert.equal(el.textContent, "c {}");
  styles.clear();
});

test("a key's ref callback is forgotten when its node goes; a window that went keeps no move tracker", () => {
  class El {}
  const counts = new Map<string, number>();
  const doc = (n: string) => {
    const d = {
      defaultView: { Element: El } as unknown,
      addEventListener: () => counts.set(n, (counts.get(n) ?? 0) + 1),
      removeEventListener: () => counts.set(n, counts.get(n)! - 1),
    };
    return d as unknown as Document & { defaultView: unknown };
  };
  const a = doc("a");
  const t = new Target("p", a, false, () => null, () => undefined);
  t.refOf("k")(new El());
  t.refOf("k")(null);
  assert.equal((t as unknown as { refs: Map<string, unknown> }).refs.size, 0);
  // the Quick Access menu's document went: the next tracker made drops its listeners
  (a as { defaultView: unknown }).defaultView = null;
  new Target("p", doc("b"), false, () => null, () => undefined);
  assert.deepEqual([counts.get("a"), counts.get("b")], [0, 5]);
  untrackMoves();
});

test("a node made again keeps one ref callback once React has swapped them, and goes clean when removed right after", () => {
  class El {}
  const doc = { defaultView: { Element: El }, addEventListener: () => undefined, removeEventListener: () => undefined } as unknown as Document;
  const inner = (t: Target) => t as unknown as { refs: Map<string, unknown>; els: Map<string, unknown> };
  const [e1, e2] = [new El(), new El()];
  // made again: React calls the render's callback with null for the old element, then with the new one
  const t = new Target("p", doc, false, () => null, () => undefined);
  const f = t.refOf("k");
  f(e1);
  f(null);
  f(e2);
  // the next render makes the key a callback again; React calls the old one with null, the new one with the element
  const g = t.refOf("k");
  f(null);
  g(e2);
  assert.deepEqual([inner(t).refs.get("k") === g, inner(t).els.get("k") === e2, t.refOf("k") === g], [true, true, true]);
  // removed in the render right after it was made again: nothing of it stays
  const u = new Target("p", doc, false, () => null, () => undefined);
  const h = u.refOf("k");
  h(e1);
  h(null);
  h(e2);
  h(null);
  assert.deepEqual([inner(u).els.size, inner(u).refs.size], [0, 0]);
  untrackMoves();
});

test("the paint budget's kinds of drop are the ones ui.paint takes (schemas/shim-protocol.schema.json)", () => {
  type Rule = { if: { properties: { op: { const: string } } }; then: { properties: { p: { properties: { drops: { items: { properties: { kind: { enum: string[] } } } } } } } } };
  const schema = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../../../schemas/shim-protocol.schema.json"), "utf8")) as { $defs: { message: { allOf: Rule[] } } };
  const paint = schema.$defs.message.allOf.find((x) => x.if.properties.op.const === "ui.paint")!;
  assert.deepEqual([...KIND_NAMES].sort(), [...paint.then.properties.p.properties.drops.items.properties.kind.enum].sort());
});
