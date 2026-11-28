// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Every screen against the fake hostd, at a phone size (390×844) and a desktop size (1280×800),
 * with screenshots (deviceScaleFactor 1) in test/screenshots/. Each screen is also checked for
 * what it must show, and no page error may occur.
 */
import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import * as fx from "../fake-hostd/fixtures.js";
import type { FakeHostd } from "../fake-hostd/server.js";
import { closeBrowser, connected, DESKTOP, fake, open, PHONE, shot, type Opened } from "./util.js";

const SIZES = [
  ["phone", PHONE],
  ["desktop", DESKTOP],
] as const;

describe("screens", () => {
  let f: FakeHostd;
  before(async () => {
    f = fake();
    await f.start();
  });
  after(async () => {
    await f.stop();
    await closeBrowser();
    assert.deepEqual(f.violations, [], "no schema or rule violations");
  });

  for (const [size, viewport] of SIZES) {
    test(`${size}: plugin list with robustness labels and live status`, async () => {
      const o = await open(f.url, { viewport, mobile: size === "phone" });
      try {
        await connected(o.page);
        await o.page.waitForSelector(`[data-plugin="${fx.NOTES}"]`);
        const row = o.page.locator(`li[data-plugin="${fx.NOTES}"]`);
        assert.match(await row.innerText(), /May pause after Steam updates/);
        assert.match(await row.innerText(), /Running/);
        assert.match(await o.page.locator(`li[data-plugin="${fx.PERF}"]`).innerText(), /Runs outside Steam/);
        assert.match(await o.page.locator(`li[data-plugin="${fx.LAUNCH}"]`).innerText(), /Uses Steam's stable API/);
        assert.match(await o.page.locator(`li[data-plugin="${fx.LAUNCH}"]`).innerText(), /Local package/);
        assert.match(await o.page.locator(`li[data-plugin="${fx.FLAKY}"]`).innerText(), /Suspended/);
        assert.match(await o.page.locator(`li[data-plugin="${fx.OLD}"]`).innerText(), /Disabled/);
        assert.equal(await row.locator('[data-status="paused"]').count(), 2, "two L3 surfaces paused");
        await shot(o.page, `plugins-${size}`);
        assert.deepEqual(o.errors, []);
      } finally {
        await o.close();
      }
    });

    test(`${size}: plugin page panel`, async () => {
      const o = await open(f.url + `#/plugin/${fx.NOTES}`, { viewport, mobile: size === "phone" });
      try {
        await connected(o.page);
        await o.page.waitForSelector('[data-testid="surface"] .bs-root');
        await o.page.getByText("Notes added: 0").waitFor();
        await shot(o.page, `plugin-panel-${size}`);
        assert.deepEqual(o.errors, []);
      } finally {
        await o.close();
      }
    });

    test(`${size}: Quick Access tab, game-page section, commands, settings, instructions, about`, async () => {
      const o = await open(f.url + `#/plugin/${fx.NOTES}/qam.qam`, { viewport, mobile: size === "phone" });
      try {
        await connected(o.page);
        await o.page.getByText("Stop charging at 80%").waitFor();
        assert.match(await o.page.getByTestId("steam-status").innerText(), /Paused on this Steam build/);
        await shot(o.page, `plugin-qam-${size}`);

        await o.page.evaluate((id) => (location.hash = `#/plugin/${id}/game.notes`), fx.NOTES);
        await o.page.getByTestId("game-picker").waitFor();
        await o.page.locator('[data-testid="game-picker"] input').fill("1245620");
        await o.page.getByTestId("open-game").click();
        await o.page.getByText("App 1245620: 2 notes").waitFor();
        await shot(o.page, `plugin-game-${size}`);

        await o.page.evaluate((id) => (location.hash = `#/plugin/${id}/commands`), fx.NOTES);
        await o.page.getByTestId("command-toggle").waitFor();
        await shot(o.page, `plugin-commands-${size}`);

        await o.page.evaluate((id) => (location.hash = `#/plugin/${id}/settings`), fx.NOTES);
        await o.page.getByTestId("settings-form").locator('[data-setting="fontSize"]').waitFor();
        await shot(o.page, `plugin-settings-${size}`);

        await o.page.evaluate((id) => (location.hash = `#/plugin/${id}/instructions`), fx.NOTES);
        await o.page.locator('[data-testid="instructions"] .bs-root').waitFor();
        await shot(o.page, `plugin-instructions-${size}`);

        await o.page.evaluate((id) => (location.hash = `#/plugin/${id}/about`), fx.NOTES);
        await o.page.getByTestId("permissions").waitFor();
        await shot(o.page, `plugin-about-${size}`);
        assert.deepEqual(o.errors, []);
      } finally {
        await o.close();
      }
    });

    test(`${size}: store browse, details, updates, settings, health`, async () => {
      const o = await open(f.url + "#/store", { viewport, mobile: size === "phone" });
      try {
        await connected(o.page);
        await o.page.locator(`[data-entry="${fx.WEATHER}"]`).waitFor();
        await shot(o.page, `store-${size}`);
        await o.page.locator(`[data-entry="${fx.WEATHER}"]`).click();
        await o.page.getByTestId("install").waitFor();
        await shot(o.page, `store-details-${size}`);

        await o.page.evaluate(() => (location.hash = "#/updates"));
        await o.page.getByTestId("update-list").waitFor();
        await shot(o.page, `updates-${size}`);

        await o.page.evaluate(() => (location.hash = "#/settings"));
        await o.page.locator('[data-setting="autoUpdate"] input').waitFor();
        await shot(o.page, `settings-${size}`);

        await o.page.evaluate(() => (location.hash = "#/health"));
        await o.page.locator('[data-layer="l3"]').waitFor();
        await shot(o.page, `health-${size}`);
        assert.deepEqual(o.errors, []);
      } finally {
        await o.close();
      }
    });
  }

  test("light theme screenshots", async () => {
    for (const [size, viewport] of SIZES) {
      const o: Opened = await open(f.url + `#/plugin/${fx.NOTES}`, { viewport, colorScheme: "light", mobile: size === "phone" });
      try {
        await connected(o.page);
        await o.page.getByText("Notes added: 0").waitFor();
        await shot(o.page, `plugin-panel-light-${size}`);
        await o.page.evaluate(() => (location.hash = "#/plugins"));
        await o.page.locator(`li[data-plugin="${fx.NOTES}"]`).waitFor();
        await shot(o.page, `plugins-light-${size}`);
        assert.deepEqual(o.errors, []);
      } finally {
        await o.close();
      }
    }
  });
});
