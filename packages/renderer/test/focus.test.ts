// SPDX-License-Identifier: MIT
/** Focus engine on the headless renderer: reading order, spatial rules, restore across re-renders, repeat. */
import assert from "node:assert/strict";
import { afterEach, describe, test } from "node:test";
import { pick, type Rect } from "../src/focus.js";
import { createHeadlessRenderer, type HeadlessRenderer } from "../src/headless.js";
import { REPEAT_DELAY_MS, REPEAT_INTERVAL_MS } from "../src/input.js";

type N = Record<string, unknown>;
const panel = (...children: N[]): N => ({ type: "panel", children });
const btn = (key: string): N => ({ type: "button", key, label: key, onClick: `h:${key.length}` });
const item = (key: string): N => ({ type: "listItem", key, label: key, onClick: "h:1" });

const live: HeadlessRenderer[] = [];
afterEach(() => {
  for (const r of live.splice(0)) r.destroy();
});
function make(tree: N): HeadlessRenderer {
  const r = createHeadlessRenderer({});
  live.push(r);
  r.render(tree);
  return r;
}

describe("navigation", () => {
  test("first stop is focused on render; down/up follow reading order; rows go left/right", () => {
    const r = make(panel(btn("a"), { type: "row", children: [btn("b1"), btn("b2"), btn("b3")] }, btn("c")));
    const seq: (string | null)[] = [r.test.focusedId()];
    for (const b of ["down", "right", "right", "right", "down", "up", "left"] as const) {
      r.test.press(b);
      seq.push(r.test.focusedId());
    }
    assert.deepEqual(seq, ["k:a", "k:b1", "k:b2", "k:b3", "k:b3", "k:c", "k:b3", "k:b2"]);
  });

  test("vertical moves keep the column (MAINTAIN_X): row → full-width → back up lands on the same column", () => {
    const r = make(panel({ type: "row", children: [btn("l"), btn("m"), btn("r")] }, btn("wide"), { type: "row", children: [btn("x"), btn("y"), btn("z")] }));
    r.test.focus("k:r");
    r.test.press("down");
    assert.equal(r.test.focusedId(), "k:wide");
    r.test.press("down");
    assert.equal(r.test.focusedId(), "k:z", "the right column is kept through the full-width stop");
    r.test.press("up");
    r.test.press("up");
    assert.equal(r.test.focusedId(), "k:r");
  });

  test("closed sections and the other tabs' content are skipped", () => {
    const r = make(panel(btn("top"), { type: "section", key: "s", collapsible: true, defaultOpen: false, children: [btn("hidden")] }, btn("bottom")));
    r.test.press("down");
    assert.equal(r.test.focusedId(), "k:s/header");
    r.test.press("down");
    assert.equal(r.test.focusedId(), "k:bottom");
  });

  test("the edge of the surface does not wrap", () => {
    const r = make(panel(btn("a"), btn("b")));
    r.test.press("up");
    assert.equal(r.test.focusedId(), "k:a");
    r.test.press("down");
    r.test.press("down");
    assert.equal(r.test.focusedId(), "k:b");
  });
});

describe("focus restore by key (or path) across re-renders", () => {
  test("same key after reordering and insertion", () => {
    const r = make(panel({ type: "list", children: [item("a"), item("b"), item("c")] }));
    r.test.press("down");
    assert.equal(r.test.focusedId(), "k:b");
    r.update(panel({ type: "text", text: "new header" }, { type: "list", children: [item("x"), item("c"), item("b"), item("a")] }));
    assert.equal(r.test.focusedId(), "k:b");
  });

  test("focused node gone: the next one in reading order, else the previous one", () => {
    const r = make(panel({ type: "list", children: [item("a"), item("b"), item("c")] }));
    r.test.focus("k:b");
    r.update(panel({ type: "list", children: [item("a"), item("c")] }));
    assert.equal(r.test.focusedId(), "k:c", "next");
    r.update(panel({ type: "list", children: [item("a")] }));
    assert.equal(r.test.focusedId(), "k:a", "previous");
  });

  test("unkeyed nodes restore by path", () => {
    const tree = (label: string): N => panel({ type: "button", label: "one", onClick: "h:1" }, { type: "button", label, onClick: "h:2" });
    const r = make(tree("two"));
    r.test.press("down");
    assert.equal(r.test.focusedId(), "p:/children/1");
    r.update(tree("two, renamed"));
    assert.equal(r.test.focusedId(), "p:/children/1");
    assert.equal(r.test.focused()!.label, "two, renamed");
  });

  test("host-owned parts restore too (a chip, a tab, a gallery thumb)", () => {
    const tree = (extra: boolean): N =>
      panel(...(extra ? [btn("new")] : []), { type: "chips", key: "c", value: "a", options: [{ value: "a", label: "A" }, { value: "b", label: "B" }], onChange: "h:1" });
    const r = make(tree(false));
    r.test.press("right");
    assert.equal(r.test.focusedId(), "k:c/chip:b");
    r.update(tree(true));
    assert.equal(r.test.focusedId(), "k:c/chip:b");
  });

  test("render() is a new surface: focus goes to the first stop", () => {
    const r = make(panel(btn("a"), btn("b")));
    r.test.press("down");
    r.render(panel(btn("a"), btn("b")));
    assert.equal(r.test.focusedId(), "k:a");
  });
});

describe("repeat", () => {
  test(`a held direction repeats after ${REPEAT_DELAY_MS} ms, then every ${REPEAT_INTERVAL_MS} ms; release stops it`, async () => {
    const r = createHeadlessRenderer({});
    live.push(r);
    r.render(panel({ type: "slider", label: "s", min: 0, max: 1000, step: 1, value: 0, onChange: "h:1" }));
    const t0 = Date.now();
    r.test.hold("right");
    assert.equal(r.events.length, 1, "the press itself steps once");
    await new Promise((res) => setTimeout(res, 300));
    assert.equal(r.events.length, 1, "no repeat before 400 ms");
    await new Promise((res) => setTimeout(res, 400));
    r.test.release("right");
    const held = Date.now() - t0;
    const expected = 1 + Math.floor((held - REPEAT_DELAY_MS) / REPEAT_INTERVAL_MS) + 1;
    assert.ok(Math.abs(r.events.length - expected) <= 2, `held ${held} ms: ${r.events.length} steps, expected about ${expected}`);
    const n = r.events.length;
    await new Promise((res) => setTimeout(res, 150));
    assert.equal(r.events.length, n, "release stops the repeat");
  });
});

describe("pick()", () => {
  const rect = (l: number, t: number, w: number, h: number): Rect => ({ left: l, top: t, right: l + w, bottom: t + h });
  const el = (name: string): Element => ({ name }) as unknown as Element;
  test("horizontal moves stay in the visual line", () => {
    const from = rect(0, 0, 100, 40);
    const below = { el: el("below"), r: rect(150, 100, 100, 40) };
    assert.equal(pick(from, [below], "right", 50, 20), null);
    const beside = { el: el("beside"), r: rect(150, 10, 100, 40) };
    assert.equal(pick(from, [below, beside], "right", 50, 20), beside.el);
  });
  test("a tall neighbour: right picks the stacked stop nearest the travelled y", () => {
    const hero = rect(0, 0, 400, 300);
    const c = [0, 1, 2].map((i) => ({ el: el(`b${i}`), r: rect(420, i * 100, 100, 80) }));
    assert.equal(pick(hero, c, "right", 200, 250), c[2]!.el);
    assert.equal(pick(hero, c, "right", 200, 10), c[0]!.el);
  });
  test("vertical moves prefer overlap, then the nearest line", () => {
    const from = rect(0, 0, 100, 40);
    const near = { el: el("near-offset"), r: rect(300, 50, 100, 40) };
    const far = { el: el("far-aligned"), r: rect(0, 400, 100, 40) };
    assert.equal(pick(from, [near, far], "down", 50, 20), far.el, "2 × horizontal miss outweighs the gap");
  });
});
