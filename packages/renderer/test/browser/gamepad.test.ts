// SPDX-License-Identifier: MIT
/**
 * End to end with the Gamepad API only (no keyboard, no pointer), at the two handheld sizes
 * (1280x800, 1920x1200), over one tree holding every node type (the sample panel, and the shared
 * Phase A, Phase B and v1 every-node fixtures, delivered):
 * - D-pad down plus left/right reaches every focus stop of the surface, and nothing else;
 * - each focused stop is on screen, draws a visible ring (or a readable stop's bar) and has a
 *   footer legend;
 * - A then B on every stop: whatever A opens (popup, dialog, fullscreen, editing) B closes, back
 *   on the same stop; no stop traps the pad;
 * - a held D-pad steps through the stops in order (400 ms delay, then every 50 ms) without
 *   skipping one or sticking;
 * - screenshots at both sizes (top, middle, bottom, a popup, a dialog, fullscreen).
 */
import assert from "node:assert/strict";
import { mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";
import { FIXTURES, PKG } from "../paths.js";
import { sample } from "./sample.js";
import { launch, mount, openPage, type Env, type Page } from "./util.js";

const SHOTS = join(PKG, "test/screenshots");
mkdirSync(SHOTS, { recursive: true });

const FAKE_PAD = `
  window.__pad = { id: "Fake pad", index: 0, connected: true, mapping: "standard", timestamp: 0,
    axes: [0, 0, 0, 0], buttons: Array.from({ length: 17 }, () => ({ pressed: false, touched: false, value: 0 })) };
  navigator.getGamepads = () => [window.__pad, null, null, null];
  window.__padSet = (i, on) => { window.__pad.buttons[i] = { pressed: on, touched: on, value: on ? 1 : 0 }; window.__pad.timestamp++; };
`;
/** Standard mapping. */
const BTN = { a: 0, b: 1, x: 2, y: 3, lb: 4, rb: 5, up: 12, down: 13, left: 14, right: 15 } as const;

/** Prefix every `key` (and the doc-free ids that must stay unique) so trees can be merged. */
function prefixKeys(n: unknown, p: string): unknown {
  if (Array.isArray(n)) return n.map((x) => prefixKeys(x, p));
  if (!n || typeof n !== "object") return n;
  const o: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(n)) {
    if (k === "key" && typeof v === "string" && (n as { type?: string }).type !== "setting") o[k] = `${p}${v}`;
    else if (k === "items" && (n as { type?: string }).type === "mediaGallery" && Array.isArray(v)) o[k] = v.map((it: Record<string, unknown>) => ({ ...it, key: `${p}${String(it["key"])}` }));
    else o[k] = prefixKeys(v, p);
  }
  return o;
}

function fixture(name: string): { children: unknown[] } {
  return JSON.parse(readFileSync(join(FIXTURES, "ui-trees/delivered", name), "utf8")) as { children: unknown[] };
}

/** One panel with every node type. */
function everything(): Record<string, unknown> {
  const s = sample({ video: true }) as { children: unknown[] };
  const parts: [string, string][] = [
    ["a-", "sdk-generated--phase-a.json"],
    ["b-", "sdk-generated--phase-b.json"],
    ["v-", "sdk-generated--every-node-intrinsics.json"],
  ];
  const children = [...s.children];
  for (const [p, f] of parts) children.push({ type: "section", key: `${p}sec`, title: f.replace(/^sdk-generated--|\.json$/g, ""), children: prefixKeys(fixture(f).children, p) as unknown[] });
  return { type: "panel", title: "Every node", children };
}

async function pad(page: Page, b: keyof typeof BTN, holdMs = 0): Promise<void> {
  await page.evaluate((i) => (window as unknown as { __padSet(i: number, on: boolean): void }).__padSet(i, true), BTN[b]);
  await page.waitForTimeout(holdMs || 40);
  await page.evaluate((i) => (window as unknown as { __padSet(i: number, on: boolean): void }).__padSet(i, false), BTN[b]);
  await page.waitForTimeout(40);
}

interface StopState {
  id: string | null;
  layers: string[];
  editing: boolean;
  onScreen: boolean;
  centred: boolean;
  ring: boolean;
  legend: string[];
}

async function state(page: Page): Promise<StopState> {
  return page.evaluate(() => {
    const r = window.__bs.r!;
    const id = r.test.focusedId();
    const el = id ? Array.from(document.querySelectorAll("[data-bs-stop]")).find((e) => e.getAttribute("data-bs-stop") === id) ?? null : null;
    let onScreen = false;
    let centred = false;
    let ring = false;
    if (el) {
      const b = el.getBoundingClientRect();
      const legendTop = document.querySelector(".bs-legend")?.getBoundingClientRect().top ?? innerHeight;
      onScreen = b.bottom > 0 && b.top < legendTop && b.right > 0 && b.left < innerWidth;
      const mid = (b.top + b.bottom) / 2;
      // Centred when it fits: its middle within the middle half of the view (or it is taller than that).
      centred = b.height > innerHeight / 2 || (mid > innerHeight * 0.2 && mid < innerHeight * 0.8) || b.top < 120;
      const cs = getComputedStyle(el);
      const visible = (v: string): boolean => v !== "none" && [...v.matchAll(/rgba?\(([^)]*)\)/g)].some((m) => { const p = m[1]!.split(",").map((x) => parseFloat(x)); return p.length < 4 || p[3]! > 0; });
      ring = (cs.outlineStyle !== "none" && parseFloat(cs.outlineWidth) > 0) || visible(cs.boxShadow);
      if (!ring) {
        // A stop may draw its ring on a child (a thumb's frame) or as a pseudo-element.
        for (const pe of ["::before", "::after"]) {
          const ps = getComputedStyle(el, pe);
          if ((ps.outlineStyle !== "none" && parseFloat(ps.outlineWidth) > 0) || visible(ps.boxShadow) || (ps.borderTopStyle !== "none" && parseFloat(ps.borderTopWidth) > 0)) ring = true;
        }
      }
    }
    return { id, layers: r.test.layers(), editing: r.test.editing(), onScreen, centred, ring, legend: r.test.legend().map((l) => `${l.button}:${l.label}`) };
  });
}

let env: Env;
before(async () => {
  env = await launch();
});
after(async () => {
  await env.close();
});

for (const [w, h] of [
  [1280, 800],
  [1920, 1200],
] as const) {
  describe(`gamepad end to end at ${w}x${h}`, () => {
    test("every stop is reachable, visible, ringed and legended; A then B never traps; held D-pad steps in order", async () => {
      const { page, console: logs } = await openPage(env, { width: w, height: h, init: FAKE_PAD });
      const tree = everything();
      assert.equal(await page.evaluate(async (t) => ((await import([location.origin, "dist", "index.js"].join("/"))) as typeof import("../../src/index.js")).checkDeliveredTree(t), tree), null, "the merged tree is valid");
      await mount(page, tree, { input: { keyboard: false, gamepad: true, pointer: false } });
      await page.waitForTimeout(150);
      const all = await page.evaluate(() => window.__bs.r!.test.stops().map((s) => s.id));
      const types = await page.evaluate(() => [...new Set(window.__bs.r!.test.stops().map((s) => s.type))].sort());
      assert.ok(all.length > 40, `${all.length} stops`);

      // Explore: down the page; at each stop, right until it no longer moves, then back left.
      const visited = new Set<string>();
      const problems: string[] = [];
      const check = async (where: string): Promise<StopState> => {
        const st = await state(page);
        if (st.id === null) problems.push(`${where}: nothing focused`);
        else {
          visited.add(st.id);
          if (!st.onScreen) problems.push(`${st.id}: off screen`);
          if (!st.centred) problems.push(`${st.id}: not scrolled towards the centre`);
          if (!st.ring) problems.push(`${st.id}: no visible ring`);
          if (!st.legend.length) problems.push(`${st.id}: no legend`);
        }
        return st;
      };
      let st = await check("start");
      const downOrder: string[] = [st.id!];
      for (let i = 0; i < all.length + 5; i++) {
        // Sideways within the row, both ways (down lands on the horizontally nearest stop; a
        // gallery's hero owns left/right itself, so its id stays).
        for (const [there, back] of [
          ["right", "left"],
          ["left", "right"],
        ] as const) {
          let steps = 0;
          for (let j = 0; j < 20; j++) {
            const before = (await state(page)).id;
            await pad(page, there);
            const now = await check(`${there} of ${before}`);
            if (now.id === before) break;
            steps++;
          }
          for (let j = 0; j < steps; j++) await pad(page, back);
        }
        const before = (await state(page)).id;
        await pad(page, "down");
        st = await check(`down from ${before}`);
        if (st.id === before) break;
        downOrder.push(st.id!);
      }
      const missed = all.filter((id) => !visited.has(id));
      assert.deepEqual(missed, [], `stops the pad never reached (types ${types.join(", ")})`);
      assert.deepEqual([...visited].filter((id) => !all.includes(id)), [], "focus went somewhere that is not a stop");
      assert.deepEqual(problems, []);

      // Screenshots while walking back up: bottom, middle, top.
      await page.screenshot({ path: join(SHOTS, `gamepad-${w}x${h}-bottom.png`) });
      for (let i = 0; i < Math.floor(downOrder.length / 2); i++) await pad(page, "up");
      await page.screenshot({ path: join(SHOTS, `gamepad-${w}x${h}-middle.png`) });

      // A then B on every stop: back on the surface, on the same stop, nothing editing.
      const events0 = await page.evaluate(() => window.__bs.events.length);
      const stuck: string[] = [];
      for (const id of all) {
        await page.evaluate((id) => window.__bs.r!.test.focus(id), id);
        await pad(page, "a");
        const opened = await state(page);
        for (let k = 0; k < 4 && ((await state(page)).layers.length > 1 || (await state(page)).editing); k++) await pad(page, "b");
        const after = await state(page);
        if (after.layers.length !== 1 || after.editing) stuck.push(`${id}: ${after.layers.join(">")} editing=${after.editing}`);
        else if (after.id !== id && !(opened.layers.length === 1 && after.id !== null)) stuck.push(`${id}: came back to ${after.id}`);
      }
      assert.deepEqual(stuck, []);
      assert.equal(await page.evaluate(() => window.__bs.closes), 0, "B never closed the surface while a layer was open");
      assert.ok((await page.evaluate(() => window.__bs.events.length)) > events0, "A ran handlers");

      // Layers for the screenshots: a select popup, a details dialog, a gallery in fullscreen.
      const shotOn = async (id: string, b: keyof typeof BTN, name: string): Promise<void> => {
        if (!all.includes(id)) return;
        await page.evaluate((id) => window.__bs.r!.test.focus(id), id);
        await pad(page, b);
        await page.waitForTimeout(150);
        await page.screenshot({ path: join(SHOTS, `gamepad-${w}x${h}-${name}.png`) });
        for (let k = 0; k < 3 && (await state(page)).layers.length > 1; k++) await pad(page, "b");
      };
      // A focused thumbnail and chip (strips must not clip the ring), then the layers.
      if (all.includes("k:gallery/thumb:s2")) {
        await page.evaluate(() => window.__bs.r!.test.focus("k:gallery/thumb:s2"));
        await page.waitForTimeout(150);
        await page.screenshot({ path: join(SHOTS, `gamepad-${w}x${h}-thumb.png`) });
      }
      await shotOn("k:profile", "a", "popup");
      await shotOn("k:stop", "y", "dialog");
      await shotOn("k:gallery/hero", "y", "fullscreen");

      // Held D-pad from the top: the stops go by in the down order, none skipped. (A fresh
      // instance: the presses above changed selections and expanded text.)
      await mount(page, tree, { input: { keyboard: false, gamepad: true, pointer: false } });
      await page.waitForTimeout(150);
      const freshOrder = await page.evaluate(() => {
        const r = window.__bs.r!;
        const out = [r.test.focusedId()!];
        for (let i = 0; i < 200; i++) {
          r.test.press("down");
          const id = r.test.focusedId()!;
          if (id === out[out.length - 1]) break;
          out.push(id);
        }
        r.test.focus(out[0]!);
        return out;
      });
      assert.deepEqual(freshOrder, downOrder, "single presses and the pad walk agree");
      await page.evaluate(() => {
        const seen: string[] = [window.__bs.r!.test.focusedId()!];
        (window as unknown as { __seen: string[] }).__seen = seen;
        const t = setInterval(() => {
          const id = window.__bs.r!.test.focusedId();
          if (id && seen[seen.length - 1] !== id) seen.push(id);
        }, 5);
        (window as unknown as { __seenStop(): void }).__seenStop = () => clearInterval(t);
      });
      await pad(page, "down", 400 + 50 * 12 + 25);
      await page.waitForTimeout(100);
      const seen = await page.evaluate(() => {
        (window as unknown as { __seenStop(): void }).__seenStop();
        return (window as unknown as { __seen: string[] }).__seen;
      });
      assert.ok(seen.length >= 10 && seen.length <= 16, `held 1 s: ${seen.length} stops (${seen.join(" ")})`);
      assert.deepEqual(seen, freshOrder.slice(0, seen.length), "the held D-pad follows the down order without skipping");
      await page.evaluate((id) => window.__bs.r!.test.focus(id), downOrder[0]!);
      await page.waitForTimeout(100);
      await page.screenshot({ path: join(SHOTS, `gamepad-${w}x${h}-top.png`) });
      assert.deepEqual(logs.filter((l) => l.startsWith("pageerror")), []);
      await page.context().close();
    });
  });
}
