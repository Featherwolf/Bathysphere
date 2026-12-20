// SPDX-License-Identifier: GPL-2.0-or-later
// Adversarial checks of the L3 points on the fake webpack-era page (SPEC §7.3, §6.6):
// - a lookup that fails pauses only the point that needs it, including the live lookups a point
//   checks on the page (the Quick Access tabs host, the game page's overview); the other points
//   report healthy and work, and Steam's own content is untouched;
// - the game-page slot never covers Play, at 1280x800, 1920x1200 and 2560x1600 (a window taller
//   than the page's scroll container), with a tall tree, scrolled or not, and its own hit test (a
//   failure pauses the point and unmounts the slot) passes at every scroll position;
// - held D-pad at Steam's 50 ms cadence through the slot both ways, with tree pushes landing
//   mid-sequence: no focus trap (the slot never swallows a press past its edge), focus restored
//   by key after each push, and no ghost ring: no stop in the slot draws an outline, box-shadow or
//   highlight while Steam's focus is elsewhere, for every kind of stop (buttons, toggles, readable
//   text and callout stops, richText chunks).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { after, before, test } from "node:test";
import type { Browser, BrowserContext } from "playwright";
import { CLSTAMP, MOUNTS, openFakeSteam, PLUGIN, QAM_KEY } from "./fakepage";
import type { Hostd } from "./hostd";
import { testPack } from "./packs";

const playwright = require("playwright") as typeof import("playwright");
const SHOTS = join(dirname(fileURLToPath(import.meta.url)), "..", ".test-out");
const PROBE = readFileSync(join(SHOTS, "probe.js"), "utf8");

let browser: Browser;
before(async () => {
  browser = await playwright.chromium.launch();
});
after(async () => {
  await browser?.close();
});

type Pack = { lookups: { id: string; find?: Record<string, unknown> }[] };

/**
 * The test pack with one lookup's markers changed so it resolves to nothing. (Ambiguous and blocked
 * lookups fail a point the same way; test/resolver.test.ts covers those statuses.)
 */
function brokenPack(id: string, how: "missing"): Record<string, unknown> {
  const p = testPack("webpack") as unknown as Pack;
  const l = p.lookups.find((x) => x.id === id);
  assert.ok(l?.find, id);
  if (how === "missing") l.find = { ...l.find, strings: ["__bathysphere_test_no_such_marker__"] };
  return p as unknown as Record<string, unknown>;
}

/** A slot tree with every kind of stop the slot can draw, `rows` extra text lines tall. */
function slotTree(appid: unknown, rows = 0, rev = 0): unknown {
  return {
    type: "panel",
    children: [
      { type: "text", key: "title", text: `Stops for ${String(appid)} r${rev}`, variant: "heading" },
      { type: "row", children: [{ type: "button", key: "b1", label: "First", onClick: "h:1" }, { type: "button", key: "b2", label: "Second", onClick: "h:2" }] },
      { type: "toggle", key: "t1", label: "Toggle", value: rev % 2 === 0, onChange: "h:3" },
      { type: "text", key: "read", text: "A readable stop", focusStop: true },
      { type: "callout", key: "call", title: "Note", text: "A readable callout", focusStop: true },
      { type: "richText", key: "rich", chunk: 1100, doc: { v: 1, blocks: [{ t: "p", inl: [{ t: "text", s: "Rich text chunk." }] }] } },
      ...Array.from({ length: rows }, (_, i) => ({ type: "text", key: `row${i}`, text: `Line ${i}` })),
      { type: "slider", key: "s1", label: "Slider", min: 0, max: 10, step: 1, value: 5, onChange: "h:4" },
    ],
  };
}
const SLOT_STOPS = ["k:b1", "k:t1", "k:read", "k:call", "rich", "k:s1"];

async function start(context: BrowserContext, pack: unknown): Promise<{ host: Hostd; page: import("playwright").Page; errors: string[] }> {
  const o = await openFakeSteam(context);
  await o.host.injectShim();
  await o.host.until(() => o.host.ops("hello").length > 0, "hello");
  const status = await o.host.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack });
  assert.match(status, /started/);
  await o.host.push("l3.mounts", MOUNTS);
  // (Quick Access health comes once the menu has drawn our tab: `works` opens it)
  for (const p of ["resolver", "gamePage", "contextMenu"]) await o.host.until(() => o.host.lastHealth(p), `${p} health`);
  return o;
}

async function works(host: Hostd): Promise<Record<string, boolean>> {
  await host.fake(`navigate("/routes/library/app/570")`);
  // The Quick Access menu renders a few times (opened, another tab, back).
  await host.fake("qam(true)");
  await host.fake(`qam(true, "notifications")`);
  await host.fake("qam(true)");
  await host.fake("set({ menuFor: 570 })");
  await new Promise((r) => setTimeout(r, 900));
  return {
    gamePage: await host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage]")`),
    quickAccessTab: await host.value<boolean>(`!!document.querySelector('[data-label="qamtab:${QAM_KEY}"]')`),
    contextMenu: await host.value<boolean>(`!!document.querySelector('[data-label="menu:Pin note"]')`),
    steamPlay: await host.value<boolean>(`!!document.querySelector('[data-label="play"]')`),
    steamMenu: await host.value<boolean>(`!!document.querySelector('[data-label="menu:Play"]')`),
  };
}

for (const [lookup, point, how] of [
  ["qam.tabsHost", "quickAccessTab", "missing"],
  ["contextMenu.menuItem", "contextMenu", "missing"],
  ["gamePage.overview", "gamePage", "missing"],
] as const) {
  test(`a ${how} ${lookup} pauses only ${point}; the other points work`, async () => {
    const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
    try {
      const { host, errors } = await start(context, brokenPack(lookup, how));
      // Live lookups are checked by the point on the page when it needs them: use every point first.
      const w = await works(host);
      // A point's self-tests may take their time (the game page waits up to 3 s for its anchor).
      await host.until(() => host.lastHealth(point)?.["ok"] === false, `${point} paused`, 6000).catch(() => undefined);
      const health: Record<string, unknown> = {};
      for (const p of ["resolver", "gamePage", "quickAccessTab", "contextMenu"]) health[p] = host.lastHealth(p)?.["ok"];
      assert.equal(health[point], false, `${point} must report the failure: ${JSON.stringify(health)} ${JSON.stringify(host.health(point))}`);
      assert.ok(String(host.lastHealth(point)?.["reason"] ?? "").length > 0, "with a reason");
      for (const p of ["gamePage", "quickAccessTab", "contextMenu"]) if (p !== point) assert.equal(health[p], true, `${p}: ${JSON.stringify(health)}`);
      for (const p of ["gamePage", "quickAccessTab", "contextMenu"] as const) assert.equal(w[p], p !== point, `${p} drawn: ${JSON.stringify(w)}`);
      assert.equal(w.steamPlay && w.steamMenu, true, "Steam's own content is untouched");
      assert.deepEqual(errors, []);
    } finally {
      await context.close();
    }
  });
}

for (const [w, h] of [
  [1280, 800],
  [1920, 1200],
  [2560, 1600],
] as const) {
  test(`${w}x${h}: the slot never covers Play, with a tall tree, scrolled or not`, async () => {
    const context = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: 1 });
    try {
      const { host, page, errors } = await start(context, testPack("webpack"));
      await page.addScriptTag({ content: PROBE });
      host.answers.set("surface.open", (m) => ({ inst: 500, tree: slotTree((m.p["ctx"] as { appid?: unknown })?.appid, 40) }));
      await host.fake(`navigate("/routes/library/app/570")`);
      // The tree's last stop: the slot holds the tall tree, not the placeholder.
      await host.until(() => host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage] [data-bs-stop='k:s1']")`), "the tree");
      await page.waitForTimeout(300);
      for (const scroll of [0, 60, 120, 400]) {
        // selfTest: shim-l3's own hit test on the slot as it is now. shim-l3 runs it until it first
        // passes, at whatever scroll position, and a failure pauses the point. Part of the slot is
        // on screen at every position here, so it must pass at each ("later" fails too).
        const r = await host.value<{ hit: string; overlap: boolean; inView: boolean; selfTest: string | null } | null>(`(() => {
          const sc = document.querySelector(".page-scroll"); if (sc) sc.scrollTop = ${scroll};
          const play = document.querySelector('[data-label="play"]').getBoundingClientRect();
          const el = document.querySelector("[data-bathysphere-l3-gamepage]"); if (!el) return null;
          const slot = el.getBoundingClientRect();
          const overlap = !(slot.right <= play.left || slot.left >= play.right || slot.bottom <= play.top || slot.top >= play.bottom);
          const cx = (play.left + play.right) / 2, cy = (play.top + play.bottom) / 2;
          const inView = cy > 48 && cy < innerHeight - 48; // not under Steam's top bar or footer
          const e = inView ? document.elementFromPoint(cx, cy) : null;
          return { hit: e ? (e.closest("[data-bathysphere-l3-gamepage]") ? "slot" : e.closest('[data-label="play"]') ? "play" : e.className) : "offscreen", overlap, inView, selfTest: window.__probe.slotHitTest(el) };
        })()`);
        assert.ok(r, `scroll ${scroll}: the slot is gone: ${JSON.stringify(host.lastHealth("gamePage"))}`);
        assert.equal(r.overlap, false, `scroll ${scroll}: the slot's box overlaps Play`);
        if (r.inView) assert.equal(r.hit, "play", `scroll ${scroll}: elementFromPoint at Play's centre hits ${r.hit}`);
        assert.equal(r.selfTest, null, `scroll ${scroll}: the slot's own hit test says ${r.selfTest}`);
      }
      // A slot seen only under Steam's top bar or behind its footer is not judged yet.
      const hidden = await host.value<(string | null)[]>(`[10, innerHeight - 40].map((top) => {
        const el = document.createElement("div");
        el.style.cssText = "position: fixed; left: 100px; width: 300px; height: 30px; top: " + top + "px";
        document.querySelector(".fake-steam").append(el);
        const r = window.__probe.slotHitTest(el);
        el.remove();
        return r;
      })`);
      assert.deepEqual(hidden, ["later", "later"]);
      assert.equal(host.lastHealth("gamePage")?.["ok"], true);
      await host.value("(() => { const sc = document.querySelector('.page-scroll'); if (sc) sc.scrollTop = 0; })()");
      await page.screenshot({ path: join(SHOTS, `isolation-gamepage-${w}x${h}.png`) });
      assert.deepEqual(errors, []);
    } finally {
      await context.close();
    }
  });
}

/** Ghost rings: any visible focus decoration on a slot stop while Steam's focus is not in the slot. */
const GHOSTS = `(() => {
  const out = [];
  if (document.activeElement && document.activeElement.closest("[data-bathysphere-l3-gamepage]")) return ["focus is in the slot"];
  // A box-shadow is visible when one of its layers has a colour that is not fully transparent.
  const visibleShadow = (v) => v !== "none" && /rgba?\\(([^)]*)\\)/g.test(v) && [...v.matchAll(/rgba?\\(([^)]*)\\)/g)].some((m) => { const p = m[1].split(",").map((x) => parseFloat(x)); return p.length < 4 || p[3] > 0; });
  for (const el of document.querySelectorAll("[data-bathysphere-l3-gamepage] [data-bs-stop]")) {
    const cs = getComputedStyle(el);
    const ring = (cs.outlineStyle !== "none" && parseFloat(cs.outlineWidth) > 0) || visibleShadow(cs.boxShadow);
    const bg = cs.backgroundColor;
    const parentBg = getComputedStyle(el.parentElement).backgroundColor;
    if (ring) out.push(el.getAttribute("data-bs-stop") + " ring " + cs.outlineStyle + " " + cs.boxShadow);
    if (el.classList.contains("bs-focused") && bg !== "rgba(0, 0, 0, 0)" && bg !== parentBg && el.classList.contains("bs-read")) out.push(el.getAttribute("data-bs-stop") + " highlight " + bg);
  }
  return out;
})()`;

test("held D-pad through the slot at 50 ms with tree pushes mid-sequence: no trap, focus kept by key, no ghost ring", async () => {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  try {
    const { host, page, errors } = await start(context, testPack("webpack"));
    let rev = 0;
    host.answers.set("surface.open", (m) => ({ inst: 600, tree: slotTree((m.p["ctx"] as { appid?: unknown })?.appid, 0, rev) }));
    await host.fake(`navigate("/routes/library/app/570")`);
    await host.until(() => host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage] [data-bs-stop='k:s1']")`), "the tree");
    await host.value(`window.__held = (dir, n, ms) => new Promise((res) => { let i = 0; const seen = []; const t = setInterval(() => {
      window.__fake.press(dir); seen.push(window.__fake.activeIsSlot() ? "slot:" + window.__fake.slotStop() : window.__fake.focused());
      if (++i >= n) { clearInterval(t); res(seen); } }, ms); })`);
    const pushes = async (ms: number, count: number): Promise<void> => {
      for (let i = 0; i < count; i++) {
        await new Promise((r) => setTimeout(r, ms));
        rev++;
        await host.push("surface.tree", { plugin: PLUGIN, surface: "gamePageSection", id: "notes", inst: 600, tree: slotTree(570, 0, rev) });
      }
    };
    for (const [round, pushMs] of [
      [0, 0],
      [1, 70],
      [2, 35],
    ] as const) {
      assert.equal(await host.fake(`focusLabel("play")`), true);
      // Down from Play, held for longer than the slot has stops: every slot stop once, then out.
      const [down] = await Promise.all([host.value<string[]>(`window.__held("DOWN", ${SLOT_STOPS.length + 3}, 50)`), pushMs ? pushes(pushMs, 6) : Promise.resolve()]);
      const inSlot = down.filter((s) => s.startsWith("slot:")).map((s) => s.slice(5));
      assert.deepEqual(inSlot.map((s) => (/rich/.test(s) ? "rich" : s)), SLOT_STOPS, `round ${round} down: ${down.join(" > ")}`);
      const last = down[down.length - 1]!;
      assert.ok(!last.startsWith("slot:"), `round ${round}: held Down ended inside the slot (${down.join(" > ")})`);
      await page.waitForTimeout(120);
      assert.deepEqual(await host.value<string[]>(GHOSTS), [], `round ${round}: ghost ring below the slot`);
      // And back up, held: every stop in reverse, then Play.
      const [up] = await Promise.all([host.value<string[]>(`window.__held("UP", ${SLOT_STOPS.length + 3}, 50)`), pushMs ? pushes(pushMs, 6) : Promise.resolve()]);
      const upSlot = up.filter((s) => s.startsWith("slot:")).map((s) => (/rich/.test(s) ? "rich" : s.slice(5)));
      assert.deepEqual(upSlot, [...SLOT_STOPS].reverse(), `round ${round} up: ${up.join(" > ")}`);
      assert.ok(up.includes("play"), `round ${round}: held Up never reached Play (${up.join(" > ")})`);
      await page.waitForTimeout(120);
      assert.deepEqual(await host.value<string[]>(GHOSTS), [], `round ${round}: ghost ring above the slot`);
    }
    // Every kind of stop as the last one focused in the slot, then Steam's focus moves away.
    for (const stop of SLOT_STOPS) {
      await host.fake(`focusLabel("play")`);
      for (let i = 0; i < SLOT_STOPS.length + 1; i++) {
        await host.fake(`press("DOWN")`);
        const s = await host.fake<string | null>("slotStop()");
        if (s && (s === stop || (stop === "rich" && s.includes("rich")))) break;
      }
      await host.fake(`focusLabel("tab:Activity")`);
      await page.waitForTimeout(60);
      assert.deepEqual(await host.value<string[]>(GHOSTS), [], `ghost ring after leaving from ${stop}`);
    }
    // Sideways at the slot's edges: Steam decides, the slot keeps nothing it cannot move within.
    await host.fake(`focusLabel("play")`);
    await host.fake(`press("DOWN")`);
    assert.equal(await host.fake("slotStop()"), "k:b1");
    await host.fake(`press("LEFT")`);
    const leftOf = await host.value<string>(`window.__fake.activeIsSlot() ? "slot:" + window.__fake.slotStop() : String(window.__fake.focused())`);
    await host.fake(`focusLabel("play")`);
    await host.fake(`press("DOWN")`);
    await host.fake(`press("RIGHT")`);
    assert.equal(await host.fake("slotStop()"), "k:b2");
    await host.fake(`press("RIGHT")`);
    const rightOf = await host.value<string>(`window.__fake.activeIsSlot() ? "slot:" + window.__fake.slotStop() : String(window.__fake.focused())`);
    // At an edge the press goes to Steam's nav: either a Steam node or (no node there) unchanged.
    assert.ok(leftOf === "slot:k:b1" || !leftOf.startsWith("slot:"), `left of b1: ${leftOf}`);
    assert.ok(rightOf === "slot:k:b2" || !rightOf.startsWith("slot:"), `right of b2: ${rightOf}`);
    await page.screenshot({ path: join(SHOTS, "isolation-held.png") });
    assert.deepEqual(errors, []);
  } finally {
    await context.close();
  }
});
