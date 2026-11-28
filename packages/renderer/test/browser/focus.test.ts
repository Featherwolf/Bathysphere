// SPDX-License-Identifier: MIT
/**
 * The focus engine in Chromium with real layout (SPEC §6.6): navigation order on the sample panel,
 * spatial rows and MAINTAIN_X, centring, restore by key after a re-render, the 400/50 ms repeat
 * from the keyboard and from the Gamepad API, host-owned gallery left/right, text fields, pointer.
 */
import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { sample } from "./sample.js";
import { events, focusedId, key, launch, layers, mount, openPage, type Env, type Page } from "./util.js";

let env: Env;
before(async () => {
  env = await launch();
});
after(async () => {
  await env.close();
});

async function walk(page: Page, k: string, n: number): Promise<(string | null)[]> {
  const out: (string | null)[] = [];
  for (let i = 0; i < n; i++) {
    await key(page, k);
    out.push(await focusedId(page));
  }
  return out;
}

const FAKE_PAD = `
  window.__pad = { id: "Fake pad", index: 0, connected: true, mapping: "standard", timestamp: 0,
    axes: [0, 0, 0, 0], buttons: Array.from({ length: 17 }, () => ({ pressed: false, touched: false, value: 0 })) };
  navigator.getGamepads = () => [window.__pad, null, null, null];
  window.__padSet = (i, on) => { window.__pad.buttons[i] = { pressed: on, touched: on, value: on ? 1 : 0 }; window.__pad.timestamp++; };
`;

describe("navigation with real layout", () => {
  test("down walks the sample panel in reading order; rows go left/right; up keeps the column", async () => {
    const { page } = await openPage(env);
    await mount(page, sample());
    assert.equal(await focusedId(page), "k:warn", "the first stop has focus after render");
    const down = await walk(page, "ArrowDown", 17);
    assert.deepEqual(down, [
      "k:apply",
      "k:fan",
      "k:tdp",
      "k:profile",
      "k:store/header",
      "k:gallery/hero",
      "k:gallery/thumb:s1",
      "k:filter/chip:all",
      "k:about/chunk:0",
      "k:about/more",
      "k:tabs/tab:games",
      "k:g1",
      "k:g2",
      "k:g3",
      "k:card",
      "k:cmd/copy",
      "k:token",
    ]);
    // Rows: the three buttons, then down from the last keeps its column on the way back up.
    await page.evaluate(() => window.__bs.r!.test.focus("k:apply"));
    assert.deepEqual(await walk(page, "ArrowRight", 3), ["k:reset", "k:stop", "k:stop"]);
    assert.deepEqual(await walk(page, "ArrowDown", 1), ["k:fan"]);
    assert.deepEqual(await walk(page, "ArrowUp", 1), ["k:stop"], "MAINTAIN_X: back to the column we came from");
    // Thumbnails are a horizontal row; tabs too.
    await page.evaluate(() => window.__bs.r!.test.focus("k:gallery/thumb:s1"));
    assert.deepEqual(await walk(page, "ArrowRight", 3), ["k:gallery/thumb:s2", "k:gallery/thumb:s3", "k:gallery/thumb:s3"]);
    await page.evaluate(() => window.__bs.r!.test.focus("k:tabs/tab:games"));
    assert.deepEqual(await walk(page, "ArrowRight", 2), ["k:tabs/tab:logs", "k:tabs/tab:about"]);
    await page.context().close();
  });

  test("a focused stop is scrolled into view, centred", async () => {
    const { page } = await openPage(env);
    await mount(page, sample());
    await walk(page, "ArrowDown", 12);
    const m = await page.evaluate(() => {
      const el = document.querySelector(".bs-focused")!.getBoundingClientRect();
      const s = document.querySelector(".bs-surface")!.getBoundingClientRect();
      return { el: (el.top + el.bottom) / 2, surface: (s.top + s.bottom) / 2 };
    });
    assert.ok(Math.abs(m.el - m.surface) < 4, `focused centre ${m.el} vs surface centre ${m.surface}`);
    await page.context().close();
  });

  test("the legend follows the focused node: A with actionLabel, X, Y, LB/RB, B", async () => {
    const { page } = await openPage(env);
    await mount(page, sample());
    await page.evaluate(() => window.__bs.r!.test.focus("k:reset"));
    await page.evaluate(() => new Promise((r) => setTimeout(r, 0)));
    const legend = await page.locator(".bs-legend").innerText();
    assert.match(legend.replace(/\s+/g, " "), /A Select X Factory LB RB Switch tab B Back/);
    await page.evaluate(() => window.__bs.r!.test.focus("k:apply"));
    await page.evaluate(() => new Promise((r) => setTimeout(r, 0)));
    assert.match((await page.locator(".bs-legend").innerText()).replace(/\s+/g, " "), /A Apply now/);
    await page.evaluate(() => window.__bs.r!.test.focus("k:warn"));
    await page.evaluate(() => new Promise((r) => setTimeout(r, 0)));
    assert.doesNotMatch(await page.locator(".bs-legend").innerText(), /^A/m, "a readable stop has no A legend");
    await page.context().close();
  });
});

describe("restore after re-render", () => {
  test("same key after the list is reordered and grows; the next one when it is gone", async () => {
    const { page } = await openPage(env);
    const tree = sample();
    await mount(page, tree);
    await page.evaluate(() => window.__bs.r!.test.focus("k:g2"));
    const next = JSON.parse(JSON.stringify(tree));
    const list = next.children[3].children[0];
    list.children = [{ type: "listItem", key: "g0", label: "New game", onClick: "h:20" }, list.children[2], list.children[1], list.children[0]];
    next.children.unshift({ type: "text", text: "A banner the plugin added" });
    await page.evaluate((t) => window.__bs.r!.update(t), next);
    assert.equal(await focusedId(page), "k:g2");
    const visible = await page.evaluate(() => {
      const r = document.querySelector(".bs-focused")!.getBoundingClientRect();
      return r.top >= 0 && r.bottom <= innerHeight;
    });
    assert.ok(visible, "the restored stop is on screen");
    list.children = list.children.filter((c: { key: string }) => c.key !== "g2");
    await page.evaluate((t) => window.__bs.r!.update(t), next);
    assert.equal(await focusedId(page), "k:g1", "the next one in reading order");
    await page.context().close();
  });

  test("domFocus false: the host's element keeps DOM focus through moves and re-renders; no stop gets a tabindex", async () => {
    const { page } = await openPage(env);
    const tree = sample();
    // The host owns DOM focus (shim-l3: Steam's Focusable around the renderer).
    await page.evaluate(() => {
      const outer = document.createElement("div");
      outer.id = "host-focus";
      outer.tabIndex = 0;
      document.body.appendChild(outer);
    });
    await mount(page, tree, { domFocus: false, input: { keyboard: false, gamepad: false, pointer: true } });
    await page.evaluate(() => {
      const outer = document.getElementById("host-focus")!;
      outer.appendChild(document.querySelector(".bs-root")!);
      outer.focus();
    });
    const state = () =>
      page.evaluate(() => ({
        active: document.activeElement?.id ?? document.activeElement?.tagName,
        tabindexed: document.querySelectorAll("[data-bs-stop][tabindex]").length,
        focused: window.__bs.r!.test.focusedId(),
      }));
    for (const b of ["down", "down", "right", "down"] as const) await page.evaluate((b) => window.__bs.r!.press(b), b);
    const moved = await state();
    assert.equal(moved.active, "host-focus");
    assert.equal(moved.tabindexed, 0);
    assert.ok(moved.focused);
    for (let i = 0; i < 5; i++) {
      const next = JSON.parse(JSON.stringify(tree));
      next.children.unshift({ type: "text", text: `Update ${i}` });
      await page.evaluate((t) => window.__bs.r!.update(t), next);
      const st = await state();
      assert.deepEqual(st, { ...moved, focused: moved.focused }, `after update ${i}`);
    }
    await page.context().close();
  });
});

describe("repeat", () => {
  const sliderTree = { type: "panel", children: [{ type: "slider", key: "s", label: "Value", min: 0, max: 1000, step: 1, value: 0, onChange: "h:1" }] };

  test("keyboard: held ArrowRight steps once, repeats after 400 ms, then every 50 ms; key auto-repeat is ignored", async () => {
    const { page } = await openPage(env);
    await mount(page, sliderTree);
    await page.keyboard.down("ArrowRight");
    // Chromium's own key auto-repeat fires too; the renderer must ignore it.
    await page.waitForTimeout(1000);
    await page.keyboard.up("ArrowRight");
    await page.waitForTimeout(120);
    const ev = (await events(page)).map((x) => x.t);
    assert.ok(ev.length >= 12 && ev.length <= 15, `${ev.length} steps in 1 s (expected 13 ± 2)`);
    const first = ev[1]! - ev[0]!;
    assert.ok(first >= 390 && first <= 470, `first repeat after ${first.toFixed(0)} ms`);
    const gaps = ev.slice(2).map((t, i) => t - ev[i + 1]!);
    const sorted = [...gaps].sort((a, b) => a - b);
    const median = sorted[Math.floor(sorted.length / 2)]!;
    assert.ok(median >= 45 && median <= 62, `median repeat interval ${median.toFixed(1)} ms`);
    const values = (await events(page)).map((x) => x.e.value);
    assert.deepEqual(values, values.map((_, i) => i + 1), "one step per event, in order");
    await page.context().close();
  });

  test("Gamepad API: D-pad moves focus, A activates, a held D-pad repeats at the same rate, the left stick navigates", async () => {
    const { page } = await openPage(env, { init: FAKE_PAD });
    await mount(page, { type: "panel", children: [{ type: "button", key: "b1", label: "One", onClick: "h:1" }, { type: "button", key: "b2", label: "Two", onClick: "h:2" }, { type: "slider", key: "s", label: "Value", min: 0, max: 1000, step: 1, value: 0, onChange: "h:3" }] });
    const pad = async (i: number, on: boolean): Promise<void> => {
      await page.evaluate(([b, o]) => (window as unknown as { __padSet(i: number, on: boolean): void }).__padSet(b as number, o as boolean), [i, on] as const);
      await page.waitForTimeout(50);
    };
    await pad(13, true);
    await pad(13, false);
    assert.equal(await focusedId(page), "k:b2");
    await pad(0, true);
    await pad(0, false);
    assert.deepEqual((await events(page)).map((x) => x.e), [{ kind: "ui.event", handler: "h:2" }]);
    await pad(13, true);
    await pad(13, false);
    assert.equal(await focusedId(page), "k:s");
    await page.evaluate(() => (window.__bs.events.length = 0));
    await page.evaluate(() => (window as unknown as { __padSet(i: number, on: boolean): void }).__padSet(15, true));
    await page.waitForTimeout(700);
    await page.evaluate(() => (window as unknown as { __padSet(i: number, on: boolean): void }).__padSet(15, false));
    await page.waitForTimeout(100);
    const n = (await events(page)).length;
    assert.ok(n >= 6 && n <= 9, `${n} steps in 700 ms (expected 8 ± 2)`);
    // Left stick up (axis 1 negative) moves focus up.
    await page.evaluate(() => {
      (window as unknown as { __pad: { axes: number[] } }).__pad.axes[1] = -0.9;
    });
    await page.waitForTimeout(60);
    await page.evaluate(() => {
      (window as unknown as { __pad: { axes: number[] } }).__pad.axes[1] = 0;
    });
    await page.waitForTimeout(60);
    assert.equal(await focusedId(page), "k:b2");
    // B with nothing to close leaves the surface.
    await pad(1, true);
    await pad(1, false);
    assert.equal(await page.evaluate(() => window.__bs.closes), 1);
    await page.context().close();
  });
});

describe("gamepad buttons across layer changes", () => {
  test("a pad A held while it opens a select, and a pad B held while it closes it, each act once", async () => {
    const { page } = await openPage(env, { init: FAKE_PAD });
    await mount(page, {
      type: "panel",
      children: [{ type: "select", key: "sel", label: "Mode", value: "a", options: [{ value: "a", label: "A" }, { value: "b", label: "B" }, { value: "c", label: "C" }], onChange: "h:1" }],
    });
    const hold = async (i: number, ms: number): Promise<void> => {
      await page.evaluate((b) => (window as unknown as { __padSet(i: number, on: boolean): void }).__padSet(b, true), i);
      await page.waitForTimeout(ms);
      await page.evaluate((b) => (window as unknown as { __padSet(i: number, on: boolean): void }).__padSet(b, false), i);
      await page.waitForTimeout(60);
    };
    await hold(0, 250); // A, held for many frames
    assert.deepEqual(await page.evaluate(() => window.__bs.r!.test.layers()), ["surface", "popup"], "the popup is open, not opened and answered");
    assert.deepEqual(await events(page), [], "no option was picked by the still-held A");
    await hold(1, 250); // B, held for many frames
    assert.deepEqual(await page.evaluate(() => window.__bs.r!.test.layers()), ["surface"]);
    assert.equal(await page.evaluate(() => window.__bs.closes), 0, "the held B did not also close the surface");
    await hold(1, 60); // a second press does
    assert.equal(await page.evaluate(() => window.__bs.closes), 1);
    await page.context().close();
  });
});

describe("host-owned gallery", () => {
  test("left/right on the hero select items and keep focus; thumbs are a focus row; fullscreen owns up/down; B leaves it", async () => {
    const { page } = await openPage(env);
    const tree = {
      type: "panel",
      children: [
        {
          type: "row",
          children: [
            { type: "button", key: "left", label: "Left of the gallery", onClick: "h:1" },
            {
              type: "mediaGallery",
              key: "g",
              dwellMs: 60000,
              items: ["hero", "shot1", "shot2"].map((n, i) => ({ kind: "image", key: `i${i}`, thumb: `https://cdn.example.com/${n}.jpg`, full: `https://cdn.example.com/${n}.jpg`, title: `Image ${i + 1}` })),
              onIndexChange: "h:9",
            },
          ],
        },
        { type: "button", key: "below", label: "Below", onClick: "h:2" },
      ],
    };
    await mount(page, tree);
    await page.evaluate(() => window.__bs.r!.test.focus("k:g/hero"));
    await key(page, "ArrowLeft");
    assert.equal(await focusedId(page), "k:g/hero", "left does not leave the hero for the button beside it");
    await key(page, "ArrowRight");
    await key(page, "ArrowRight");
    assert.deepEqual((await events(page)).map((x) => x.e.value), [2, 0, 1]);
    assert.match(await page.locator(".bs-hero .bs-media-bar").innerText(), /Image 2\s*2 \/ 3/);
    // The strip: down to the selected thumb's row, right moves focus only.
    await key(page, "ArrowDown");
    assert.match((await focusedId(page)) ?? "", /^k:g\/thumb:/);
    const before = (await events(page)).length;
    await key(page, "ArrowRight");
    assert.equal((await events(page)).length, before, "moving along the strip selects nothing");
    // Move to a thumb that is not the selected item, then A selects it.
    for (let i = 0; i < 3 && (await page.evaluate(() => document.querySelector(".bs-thumb.bs-focused")?.getAttribute("aria-current"))) === "true"; i++) await key(page, "ArrowLeft");
    const target = await page.evaluate(() => [...document.querySelectorAll(".bs-thumb")].findIndex((t) => t.classList.contains("bs-focused")));
    await key(page, "Enter");
    assert.deepEqual((await events(page)).at(-1)!.e, { kind: "ui.event", handler: "h:9", value: target }, "A on a thumb selects it");
    // Fullscreen: Y, the hero fills the renderer, up/down are consumed, Escape leaves.
    await page.evaluate(() => window.__bs.r!.test.focus("k:g/hero"));
    await key(page, "y");
    assert.deepEqual(await layers(page), ["surface", "fullscreen"]);
    const fs = await page.evaluate(() => {
      const r = document.querySelector(".bs-hero")!.getBoundingClientRect();
      return { w: r.width, h: r.height, hint: !document.querySelector(".bs-hero .bs-fs-hint")!.hasAttribute("hidden") };
    });
    assert.deepEqual(fs, { w: 1280, h: 800, hint: true });
    await key(page, "ArrowUp");
    await key(page, "ArrowDown");
    assert.equal(await focusedId(page), "k:g/hero");
    await key(page, "Escape");
    assert.deepEqual(await layers(page), ["surface"]);
    assert.equal(await focusedId(page), "k:g/hero");
    assert.equal(await page.evaluate(() => window.__bs.closes), 0, "Escape left fullscreen, not the surface");
    await page.context().close();
  });
});

describe("text fields, popups, pointer", () => {
  test("A edits a text field; typed letters are text (not X/Y); Enter submits; Escape leaves the field only", async () => {
    const { page } = await openPage(env);
    await mount(page, { type: "panel", children: [{ type: "textField", key: "t", label: "Name", value: "", onChange: "h:1", onSubmit: "h:2" }, { type: "button", key: "b", label: "B", onClick: "h:3", actions: { secondary: { label: "X action", handler: "h:4" } } }] });
    await key(page, "Enter");
    assert.equal(await page.evaluate(() => document.activeElement?.tagName), "INPUT");
    await page.keyboard.type("xyqe");
    await key(page, "Enter");
    const ev = (await events(page)).map((x) => x.e);
    assert.deepEqual(ev.at(-1), { kind: "ui.event", handler: "h:2", value: "xyqe" });
    assert.deepEqual(ev.filter((e) => e.handler === "h:1").map((e) => e.value), ["x", "xy", "xyq", "xyqe"]);
    assert.ok(!ev.some((e) => e.handler === "h:4"), "x typed into the field is not the X button");
    await key(page, "Enter");
    await key(page, "Escape");
    assert.equal(await page.evaluate(() => window.__bs.closes), 0);
    assert.equal(await page.evaluate(() => window.__bs.r!.test.editing()), false);
    await key(page, "ArrowDown");
    assert.equal(await focusedId(page), "k:b");
    await key(page, "x");
    assert.deepEqual((await events(page)).at(-1)!.e, { kind: "ui.event", handler: "h:4" });
    await page.context().close();
  });

  test("select popup with the keyboard; Escape closes the popup first, then the surface", async () => {
    const { page } = await openPage(env);
    await mount(page, sample());
    await page.evaluate(() => window.__bs.r!.test.focus("k:profile"));
    await key(page, "Enter");
    assert.deepEqual(await layers(page), ["surface", "popup"]);
    await key(page, "ArrowDown");
    await key(page, "Enter");
    assert.deepEqual((await events(page)).map((x) => x.e), [{ kind: "ui.event", handler: "h:7", value: "turbo" }]);
    await key(page, "Enter");
    await key(page, "Escape");
    assert.deepEqual(await layers(page), ["surface"]);
    assert.equal(await page.evaluate(() => window.__bs.closes), 0);
    await key(page, "Escape");
    assert.equal(await page.evaluate(() => window.__bs.closes), 1);
    await page.context().close();
  });

  test("dragging a slider setting while hostd delivers each new value again keeps going", async () => {
    const { page } = await openPage(env);
    const node = (v: number) => ({ type: "setting", key: "tdp", label: "TDP", control: "slider", value: v, min: 0, max: 100, step: 1 });
    await mount(page, { type: "panel", children: [node(10)] });
    // Like hostd: every ui.setting comes back as a new tree with that value.
    await page.evaluate(() => {
      const bs = window.__bs;
      let seen = 0;
      (window as unknown as { __echo: number }).__echo = window.setInterval(() => {
        for (const r of bs.events.slice(seen)) {
          const e = r.e as { kind: string; value?: number };
          if (e.kind === "ui.setting") bs.r!.update({ type: "panel", children: [{ type: "setting", key: "tdp", label: "TDP", control: "slider", value: e.value, min: 0, max: 100, step: 1 }] });
        }
        seen = bs.events.length;
      }, 5);
    });
    const box = (await page.locator(".bs-slider .bs-track").boundingBox())!;
    const y = box.y + box.height / 2;
    await page.mouse.move(box.x + box.width * 0.1, y);
    await page.mouse.down();
    for (let i = 1; i <= 10; i++) {
      await page.mouse.move(box.x + box.width * (0.1 + i * 0.08), y);
      await page.waitForTimeout(25);
    }
    await page.mouse.up();
    await page.waitForTimeout(50);
    await page.evaluate(() => clearInterval((window as unknown as { __echo: number }).__echo));
    const values = (await events(page)).map((x) => x.e).filter((e) => e.kind === "ui.setting").map((e) => e.value as number);
    assert.ok(values.length >= 10, `one value per move: ${JSON.stringify(values)}`);
    assert.equal(values.at(-1), 90);
    assert.equal(await page.locator(".bs-slider .bs-ctl-value").textContent(), "90");
    await page.context().close();
  });

  test("a text setting being edited keeps the caret and the typed text when a tree arrives", async () => {
    const { page } = await openPage(env);
    const tree = (tick: number) => ({ type: "panel", children: [{ type: "text", text: `tick ${tick}` }, { type: "setting", key: "name", label: "Name", control: "text", value: "Deck" }] });
    await mount(page, tree(0));
    await key(page, "Enter");
    await page.keyboard.press("End");
    await page.keyboard.type("ab");
    await page.evaluate((t) => window.__bs.r!.update(t), tree(1));
    assert.equal(await page.evaluate(() => document.activeElement?.tagName), "INPUT");
    await page.keyboard.type("cd");
    await key(page, "Enter");
    assert.deepEqual((await events(page)).map((x) => x.e).filter((e) => e.kind === "ui.setting"), [{ kind: "ui.setting", key: "name", value: "Deckabcd" }]);
    await page.context().close();
  });

  test("a click focuses and activates; Q/E switch tabs", async () => {
    const { page } = await openPage(env);
    await mount(page, sample());
    await page.locator(".bs-btn", { hasText: "Apply" }).click();
    assert.equal(await focusedId(page), "k:apply");
    assert.deepEqual((await events(page)).map((x) => x.e), [{ kind: "ui.event", handler: "h:1" }]);
    await key(page, "e");
    assert.deepEqual((await events(page)).at(-1)!.e, { kind: "ui.event", handler: "h:10", value: "logs" });
    await page.context().close();
  });
});
