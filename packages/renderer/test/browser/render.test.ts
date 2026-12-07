// SPDX-License-Identifier: MIT
/**
 * The built renderer in Chromium under the web UI's CSP (SPEC §8.1): styles apply with
 * `style-src 'self'`, no CSP violation, no console error; every shared fixture renders (delivered);
 * the readable sizes for the two handhelds; light and dark themes.
 */
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";
import { deliver } from "../deliver.js";
import { FIXTURES } from "../paths.js";
import { sample } from "./sample.js";
import { launch, mount, openPage, type Env } from "./util.js";

let env: Env;
before(async () => {
  env = await launch();
});
after(async () => {
  await env.close();
});

describe("in Chromium with the web UI's CSP", () => {
  test("styles apply (constructed stylesheet under style-src 'self'), no CSP violation or console error", async () => {
    const { page, console: logs } = await openPage(env);
    await mount(page, sample());
    const s = await page.evaluate(() => {
      const root = document.querySelector(".bs-root")!;
      const text = document.querySelector(".bs-panel-title")!;
      return { bg: getComputedStyle(root).backgroundColor, display: getComputedStyle(root).display, title: getComputedStyle(text).fontSize, violations: window.__bs.cspViolations };
    });
    assert.equal(s.bg, "rgb(14, 20, 27)");
    assert.equal(s.display, "flex");
    assert.equal(s.title, "30px");
    assert.deepEqual(s.violations, []);
    assert.deepEqual(logs, []);
    await page.context().close();
  });

  test("readable sizes: body text 20 px at 1280×800 and 30 px at 1920×1200; focus stops at least 52 logical px tall", async () => {
    for (const [w, h, body, stop] of [
      [1280, 800, "20px", 52],
      [1920, 1200, "30px", 78],
    ] as const) {
      const { page } = await openPage(env, { width: w, height: h });
      await mount(page, sample());
      const m = await page.evaluate(() => {
        const t = document.querySelector(".bs-text:not(.bs-v-heading)")!;
        const btn = document.querySelector(".bs-btn")!;
        return { font: getComputedStyle(t).fontSize, btn: btn.getBoundingClientRect().height };
      });
      assert.equal(m.font, body, `${w}x${h}`);
      assert.ok(m.btn >= stop - 0.5, `${w}x${h}: button ${m.btn}px tall`);
      await page.context().close();
    }
  });

  test("a select in a column as narrow as Quick Access: its label stays whole and its value goes under it, not into it", async () => {
    const tree = {
      type: "panel",
      title: "EnhancedGV",
      children: [
        { type: "select", key: "lang", label: "Language", value: "auto", options: [{ value: "auto", label: "Automatic (System)" }, { value: "en", label: "English" }], onChange: "h:1" },
        { type: "select", key: "compat", label: "Tool", value: "s", options: [{ value: "s", label: "SteamLinuxRuntime_sniper_compat" }], onChange: "h:2" },
      ],
    };
    const lines = (sel: string): Promise<number> =>
      page.evaluate((q) => {
        const el = document.querySelector(q)!;
        const r = document.createRange();
        r.selectNodeContents(el);
        return new Set(Array.from(r.getClientRects()).map((c) => Math.round(c.top))).size;
      }, sel);
    let { page } = await openPage(env, { width: 330, height: 800 });
    await mount(page, tree);
    assert.equal(await lines(".bs-select .bs-ctl-label"), 1, "the label on one line");
    // "Automatic" and "(System)" each whole: the value breaks between them if anywhere
    const pieces = await page.evaluate(() => {
      const t = document.querySelector(".bs-select-value")!.firstChild!;
      return [[0, 9], [10, 18]].map(([a, b]) => {
        const r = document.createRange();
        r.setStart(t, a!);
        r.setEnd(t, b!);
        return r.getClientRects().length;
      });
    });
    assert.deepEqual(pieces, [1, 1], "each word of the value on one line");
    // a value of one long word breaks inside the control rather than run out of it
    const out = await page.evaluate(() => {
      const ctl = document.querySelectorAll(".bs-select")[1]!.getBoundingClientRect();
      const r = document.createRange();
      r.selectNodeContents(document.querySelectorAll(".bs-select-value")[1]!.firstChild!);
      return Math.max(...Array.from(r.getClientRects()).map((c) => c.right)) - ctl.right;
    });
    assert.ok(out <= 0, `the long value ends ${out}px past its control`);
    await page.context().close();
    ({ page } = await openPage(env, { width: 1280, height: 800 }));
    await mount(page, tree);
    const tops = await page.evaluate(() => [".bs-select .bs-ctl-label", ".bs-select-value"].map((q) => Math.round(document.querySelector(q)!.getBoundingClientRect().top)));
    assert.ok(Math.abs(tops[0]! - tops[1]!) < 20, `wide: the value beside its label (${tops})`);
    await page.context().close();
  });

  test("light theme and auto (prefers-color-scheme)", async () => {
    const { page } = await openPage(env, { colorScheme: "light" });
    await mount(page, sample(), { theme: "light" });
    assert.equal(await page.evaluate(() => getComputedStyle(document.querySelector(".bs-root")!).backgroundColor), "rgb(238, 241, 245)");
    await mount(page, sample(), { theme: "auto" });
    assert.equal(await page.evaluate(() => getComputedStyle(document.querySelector(".bs-root")!).backgroundColor), "rgb(238, 241, 245)");
    await mount(page, sample(), { theme: { mode: "dark", tokens: { "--bs-bg": "#123456" } } });
    assert.equal(await page.evaluate(() => getComputedStyle(document.querySelector(".bs-root")!).backgroundColor), "rgb(18, 52, 86)");
    await page.context().close();
  });

  test("every shared valid fixture renders in the browser, delivered, without an error card or a console error", async () => {
    const { page, console: logs } = await openPage(env);
    for (const dir of ["valid", "sdk-generated"]) {
      for (const f of readdirSync(join(FIXTURES, "ui-trees", dir)).filter((x) => x.endsWith(".json"))) {
        const tree = deliver(JSON.parse(readFileSync(join(FIXTURES, "ui-trees", dir, f), "utf8")));
        await mount(page, tree);
        const err = await page.evaluate(() => window.__bs.r!.test.error());
        assert.equal(err, null, `${dir}/${f}`);
        // Walk it with the keyboard.
        for (let i = 0; i < 12; i++) await page.keyboard.press("ArrowDown");
      }
    }
    assert.deepEqual(logs, []);
    assert.deepEqual(await page.evaluate(() => window.__bs.cspViolations), []);
    await page.context().close();
  });

  test("images go through the media resolver only; a failed one draws the placeholder with its alt text", async () => {
    const { page } = await openPage(env);
    const seen: string[] = [];
    page.on("request", (r) => seen.push(r.url()));
    await mount(page, { type: "panel", children: [{ type: "image", src: "https://cdn.example.com/hero.jpg", alt: "Hero", size: "inline", lazy: false }, { type: "image", src: "https://cdn.example.com/missing.jpg", alt: "Gone", lazy: false }] });
    await page.waitForFunction(() => document.querySelectorAll(".bs-ph").length === 1);
    assert.equal(await page.locator(".bs-ph").textContent(), "Gone");
    assert.ok(seen.every((u) => u.startsWith(env.server.url)), `the renderer fetched ${seen.filter((u) => !u.startsWith(env.server.url)).join(", ")}`);
    await page.context().close();
  });
});
