// SPDX-License-Identifier: MIT
/**
 * Visual smoke screenshots of the sample panel in both themes at both handheld resolutions
 * (Steam Deck 1280×800, OXP3 1920×1200), deviceScaleFactor 1, saved under test/screenshots/.
 * Each shot also checks that nothing overflows horizontally and that the legend is drawn.
 */
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { PKG } from "../paths.js";
import { sample } from "./sample.js";
import { launch, mount, openPage, type Env } from "./util.js";

const OUT = join(PKG, "test/screenshots");
let env: Env;
before(async () => {
  mkdirSync(OUT, { recursive: true });
  env = await launch();
});
after(async () => {
  await env.close();
});

const SIZES = [
  [1280, 800],
  [1920, 1200],
] as const;

for (const theme of ["dark", "light"] as const) {
  for (const [w, h] of SIZES) {
    test(`sample panel, ${theme}, ${w}×${h}`, async () => {
      const { page, console: logs } = await openPage(env, { width: w, height: h, colorScheme: theme });
      await mount(page, sample(), { theme });
      // Focus the slider so the shot shows a focus ring and a legend.
      await page.evaluate(() => window.__bs.r!.test.focus("k:tdp"));
      await page.waitForFunction(() => [...document.querySelectorAll(".bs-legend-item")].length >= 1);
      await page.evaluate(() => Promise.all([...document.images].map((i) => (i.complete ? null : new Promise((r) => i.addEventListener("load", r, { once: true }))))));
      const overflow = await page.evaluate(() => document.querySelector(".bs-surface")!.scrollWidth - document.querySelector(".bs-surface")!.clientWidth);
      assert.ok(overflow <= 0, `horizontal overflow of ${overflow}px`);
      await page.screenshot({ path: join(OUT, `sample-${theme}-${w}x${h}.png`) });
      // A second shot further down: gallery, tabs, list and card.
      await page.evaluate(() => window.__bs.r!.test.focus("k:gallery/hero"));
      await page.evaluate(() => new Promise((r) => setTimeout(r, 50)));
      await page.screenshot({ path: join(OUT, `sample-${theme}-${w}x${h}-media.png`) });
      await page.evaluate(() => window.__bs.r!.test.focus("k:g2"));
      await page.evaluate(() => new Promise((r) => setTimeout(r, 50)));
      await page.screenshot({ path: join(OUT, `sample-${theme}-${w}x${h}-list.png`) });
      assert.deepEqual(logs, []);
      await page.context().close();
    });
  }
}

test("host dialog over the surface (dark, 1280×800)", async () => {
  const { page } = await openPage(env, { width: 1280, height: 800 });
  await mount(page, sample());
  await page.evaluate(() => window.__bs.r!.test.focus("k:stop"));
  await page.keyboard.press("y");
  await page.evaluate(() => new Promise((r) => setTimeout(r, 30)));
  assert.deepEqual(await page.evaluate(() => window.__bs.r!.test.layers()), ["surface", "dialog"]);
  await page.screenshot({ path: join(OUT, "dialog-dark-1280x800.png") });
  await page.context().close();
});
