// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * The plugin page against the fake hostd: surfaces drawn by @bathysphere/renderer and every op
 * they send (`surface.open/close`, `ui.event`, `ui.setting`, `link.open`, `dialog.answer`), modals,
 * dialogs, toasts, the settings form (`plugin.settings.get/set`), commands, menu entries, the
 * game-page section's `ctx {appid}`, the Run-this-yourself card and its Copy button, enable,
 * uninstall and logs.
 */
import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import * as fx from "../fake-hostd/fixtures.js";
import type { FakeHostd } from "../fake-hostd/server.js";
import { closeBrowser, connected, fake, open, sentOps, shot, waitFor, type Opened } from "./util.js";

after(() => closeBrowser());

function lastEvent(f: FakeHostd, op = "ui.event"): Record<string, unknown> {
  const r = f.requests(op).at(-1);
  assert.ok(r, `a ${op} was sent`);
  return r;
}

describe("plugin surfaces", () => {
  let f: FakeHostd;
  let o: Opened;
  before(async () => {
    f = fake();
    await f.start();
    o = await open(f.url + `#/plugin/${fx.NOTES}`);
    await o.ctx.route("https://store.steampowered.com/**", (r) => r.fulfill({ status: 200, body: "news", headers: { "Content-Type": "text/plain" } }));
    await connected(o.page);
    await o.page.getByText("Notes added: 0").waitFor();
  });
  after(async () => {
    await o.close();
    await f.stop();
    assert.deepEqual(f.violations, []);
  });

  test("surface.open for the panel, then ui.event with the instance and a handler of the delivered tree", async () => {
    const open1 = f.requests("surface.open")[0];
    assert.deepEqual(open1, { plugin: fx.NOTES, surface: "panel", id: "main", ctx: {} });
    const inst = f.instances().find((i) => i.plugin === fx.NOTES)!.inst;
    await o.page.getByRole("button", { name: "Add note" }).click();
    await o.page.getByText("Notes added: 1").waitFor();
    const ev = lastEvent(f);
    assert.equal(ev["plugin"], fx.NOTES);
    assert.equal(ev["surface"], "panel");
    assert.equal(ev["id"], "main");
    assert.equal(ev["inst"], inst);
    assert.match(String(ev["handler"]), /^h:[1-9][0-9]*$/);
    assert.ok(!("value" in ev), "a click has no value");
  });

  test("a toggle sends its new value", async () => {
    await o.page.getByRole("switch", { name: /Show playtime/ }).click();
    await waitFor(() => f.requests("ui.event").some((e) => e["value"] === false), "toggle event");
  });

  test("keyboard: arrows move, Enter activates; a destructive confirm answers false from Cancel", async () => {
    await o.page.getByRole("button", { name: "Add note" }).click();
    await o.page.getByText("Notes added: 2").waitFor();
    await o.page.keyboard.press("ArrowRight");
    await o.page.keyboard.press("Enter");
    const dlg = o.page.getByRole("dialog", { name: "Delete all notes?" });
    await dlg.waitFor();
    await shot(o.page, "dialog-confirm-desktop");
    // Focus starts on Cancel for a destructive confirm (§5.3).
    await o.page.keyboard.press("Enter");
    await dlg.waitFor({ state: "detached" });
    const ans = lastEvent(f, "dialog.answer");
    assert.equal(ans["value"], false);
    assert.match(String(ans["dialogId"]), /^[0-9a-f]{32}$/);
    await o.page.getByText("You chose Cancel").waitFor();
  });

  test("a modal opens over the surface and its events use surface \"modal\" without inst", async () => {
    await o.page.getByRole("button", { name: "Profiles…" }).click();
    // The renderer's modal sheet is a role="dialog" without an accessible name; find its layer.
    const modal = o.page.locator('.bs-layer[data-kind="modal"]');
    await modal.waitFor();
    assert.match(await modal.innerText(), /Profiles/);
    await shot(o.page, "modal-desktop");
    await o.page.getByRole("button", { name: "Done" }).click();
    await modal.waitFor({ state: "detached" });
    const ev = lastEvent(f);
    assert.equal(ev["surface"], "modal");
    assert.match(String(ev["id"]), /^m:[0-9]+$/);
    assert.ok(!("inst" in ev));
  });

  test("a plugin toast shows its name", async () => {
    await o.page.getByRole("button", { name: "Remind me" }).click();
    await o.page.getByText("Reminder set").waitFor();
  });

  test("a richText link goes through link.open and the openUrl sheet; Open opens a new tab", async () => {
    await o.page.getByText("Read the news").scrollIntoViewIfNeeded();
    await o.page.getByText("Read the news").click();
    const sheet = o.page.getByRole("dialog", { name: "Open this page?" });
    await sheet.waitFor();
    assert.deepEqual(lastEvent(f, "link.open"), { plugin: fx.NOTES, surface: "panel", id: "main", inst: f.instances().find((i) => i.plugin === fx.NOTES)!.inst, href: "https://store.steampowered.com/news/" });
    await shot(o.page, "dialog-openurl-desktop");
    const popup = new Promise<string>((resolve) => o.ctx.on("page", (p) => void p.waitForTimeout(300).then(() => resolve(p.url()))));
    await o.page.waitForTimeout(1100); // the confirm ignores input for its first second
    await o.page.getByRole("button", { name: "Open in new tab" }).click();
    assert.equal(await popup, "https://store.steampowered.com/news/");
    assert.equal(lastEvent(f, "dialog.answer")["value"], true);
  });

  test("the panel's setting nodes are drawn from plugins.list settings; changing one sends ui.setting", async () => {
    const surface = o.page.locator('[data-testid="surface"]');
    assert.ok(!(await surface.innerText()).includes("Not available here"), "both setting nodes have definitions");
    const slider = o.page.locator('[data-testid="surface"] [role="slider"]', { hasText: "Font size" });
    await slider.scrollIntoViewIfNeeded();
    await slider.click();
    await o.page.keyboard.press("ArrowRight");
    await waitFor(() => f.requests("ui.setting").length > 0, "ui.setting");
    assert.deepEqual(f.requests("ui.setting").at(-1), {
      plugin: fx.NOTES,
      surface: "panel",
      id: "main",
      inst: f.instances().find((i) => i.plugin === fx.NOTES)!.inst,
      key: "fontSize",
      value: 15,
    });
  });

  test("a code node's Copy writes the browser clipboard, then sends copy.done {plugin}", async () => {
    await o.ctx.grantPermissions(["clipboard-read", "clipboard-write"], { origin: f.origin });
    // The plugin re-renders its panel with a code node (its own copy is never asked for).
    const i = f.instances().find((x) => x.plugin === fx.NOTES && x.surface === "panel")!;
    f.extraNodes = [{ type: "code", key: "cmd", text: "upower --dump" }];
    f.rerender(i.inst);
    const copy = o.page.locator('[data-testid="surface"] .bs-btn', { hasText: "Copy" }).first();
    await copy.scrollIntoViewIfNeeded();
    const before = f.copyDoneLog.length;
    await copy.click();
    await waitFor(async () => (await o.page.evaluate(() => navigator.clipboard.readText())) === "upower --dump", "clipboard");
    await waitFor(() => f.copyDoneLog.length === before + 1, "copy.done");
    assert.deepEqual(f.requests("copy.done").at(-1), { plugin: fx.NOTES });
    await o.page.getByText("Copied text from Battery Notes").first().waitFor();
    f.extraNodes = [];
    f.rerender(i.inst);
  });

  test("leaving the page closes the instance", async () => {
    const inst = f.instances().find((i) => i.plugin === fx.NOTES)!.inst;
    await o.page.evaluate(() => (location.hash = "#/plugins"));
    await waitFor(() => f.requests("surface.close").some((r) => r["inst"] === inst), "surface.close");
    assert.deepEqual(f.requests("surface.close").at(-1), { plugin: fx.NOTES, surface: "panel", id: "main", inst });
  });
});

describe("plugin page tabs", () => {
  let f: FakeHostd;
  before(async () => {
    f = fake();
    await f.start();
  });
  after(async () => {
    await f.stop();
    assert.deepEqual(f.violations, []);
  });

  test("Quick Access tab and game-page section open with their ctx; menu entries send ctx.appid", async () => {
    const o = await open(f.url + `#/plugin/${fx.NOTES}/qam.qam`);
    try {
      await connected(o.page);
      await o.page.getByText("Stop charging at 80%").waitFor();
      assert.deepEqual(f.requests("surface.open").at(-1), { plugin: fx.NOTES, surface: "quickAccessTab", id: "qam", ctx: {} });
      await o.page.evaluate((id) => (location.hash = `#/plugin/${id}/game.notes`), fx.NOTES);
      await o.page.getByTestId("game-picker").waitFor();
      const opens = f.requests("surface.open").length;
      await o.page.locator('[data-testid="game-picker"] input').fill("12x");
      await o.page.getByTestId("open-game").click();
      await o.page.getByText("Enter the game's Steam app id").waitFor();
      assert.equal(f.requests("surface.open").length, opens, "no open without an app id");
      await o.page.locator('[data-testid="game-picker"] input').fill("1245620");
      await o.page.getByTestId("open-game").click();
      await o.page.getByText("App 1245620: 2 notes").waitFor();
      assert.deepEqual(f.requests("surface.open").at(-1), { plugin: fx.NOTES, surface: "gamePageSection", id: "notes", ctx: { appid: 1245620 } });
      await o.page.getByTestId("menu-open-notes").click();
      await waitFor(() => f.requests("menu.run").length === 1, "menu.run");
      assert.deepEqual(f.requests("menu.run")[0], { plugin: fx.NOTES, id: "open-notes", ctx: { appid: 1245620 } });
      // The recent app id is offered next time.
      await o.page.evaluate((id) => (location.hash = `#/plugin/${id}/game.notes`), fx.NOTES);
      await o.page.locator('[data-testid="game-picker"] a.chip', { hasText: "1245620" }).waitFor();
    } finally {
      await o.close();
    }
  });

  test("commands run with command.run", async () => {
    const o = await open(f.url + `#/plugin/${fx.NOTES}/commands`);
    try {
      await connected(o.page);
      await o.page.getByTestId("command-toggle").click();
      await o.page.getByText("Toggle notes: done").first().waitFor();
      assert.deepEqual(f.requests("command.run"), [{ plugin: fx.NOTES, id: "toggle" }]);
    } finally {
      await o.close();
    }
  });

  test("settings form from values: typed values, hostd's errors inline", async () => {
    const o = await open(f.url + `#/plugin/${fx.NOTES}/settings`);
    try {
      await connected(o.page);
      const form = o.page.getByTestId("settings-form");
      await form.locator('[data-setting="showPlaytime"]').waitFor();
      assert.match(await form.innerText(), /Settings by name/);
      await form.locator('[data-setting="showPlaytime"] input').click();
      await waitFor(() => f.settingsValues[fx.NOTES]!["showPlaytime"] === false, "toggle saved");
      await form.locator('[data-setting="fontSize"] input').fill("30");
      await o.page.getByTestId("save-fontSize").click();
      await o.page.getByTestId("status-fontSize").getByText("fontSize must be between 10 and 24").waitFor();
      await form.locator('[data-setting="fontSize"] input').fill("16");
      await o.page.getByTestId("save-fontSize").click();
      await o.page.getByTestId("status-fontSize").getByText("Saved").waitFor();
      await form.locator('[data-setting="name"] input').fill("Deck notes");
      await form.locator('[data-setting="name"] input').press("Enter");
      await waitFor(() => f.settingsValues[fx.NOTES]!["name"] === "Deck notes", "text saved");
      const sets = f.requests("plugin.settings.set");
      assert.deepEqual(sets[0], { id: fx.NOTES, key: "showPlaytime", value: false });
      assert.deepEqual(sets.at(-1), { id: fx.NOTES, key: "name", value: "Deck notes" });
      assert.ok(sets.some((s) => s["key"] === "fontSize" && s["value"] === 16), "numbers are sent as numbers");
    } finally {
      await o.close();
    }
  });

  test("disabled and suspended plugins: no surface opens; Enable turns it on", async () => {
    const o = await open(f.url + `#/plugin/${fx.FLAKY}`);
    try {
      await connected(o.page);
      await o.page.getByText("crashed repeatedly and was suspended").waitFor();
      await o.page.evaluate((id) => (location.hash = `#/plugin/${id}`), fx.OLD);
      await o.page.getByText("This plugin is turned off").waitFor();
      assert.ok(!f.requests("surface.open").some((r) => r["plugin"] === fx.OLD || r["plugin"] === fx.FLAKY));
      await o.page.getByTestId("enable").click();
      await o.page.getByText("Nothing to show yet.").waitFor();
      assert.deepEqual(f.requests("plugin.enable"), [{ id: fx.OLD }]);
    } finally {
      await o.close();
    }
  });

  test("about: permissions, logs, uninstall with purge", async () => {
    const o = await open(f.url + `#/plugin/${fx.LAUNCH}/about`);
    try {
      await connected(o.page);
      const perms = await o.page.getByTestId("permissions").innerText();
      assert.match(perms, /Can read the launch options of all your games \(they may contain passwords or addresses\)/);
      assert.match(await o.page.locator(".content").innerText(), /A local package \(developer mode\), not from the catalog/);
      await o.page.getByTestId("load-logs").click();
      await o.page.getByTestId("logs").waitFor();
      assert.equal(await o.page.locator('[data-testid="logs"] li').count(), 4);
      assert.deepEqual(f.requests("plugin.logs"), [{ id: fx.LAUNCH, lines: 200 }]);
      await o.page.getByTestId("uninstall").click();
      await o.page.locator('label[for="purge"]').click();
      await o.page.getByTestId("uninstall-confirm").click();
      await o.page.locator(`li[data-plugin="${fx.PERF}"]`).waitFor();
      assert.deepEqual(f.requests("plugin.uninstall"), [{ id: fx.LAUNCH, purge: true }]);
      assert.equal(await o.page.locator(`li[data-plugin="${fx.LAUNCH}"]`).count(), 0);
    } finally {
      await o.close();
    }
  });

  test("Run this yourself: the host card from plugins.list, Copy into this browser's clipboard", async () => {
    const o = await open(f.url + `#/plugin/${fx.NOTES}/instructions`);
    try {
      await o.ctx.grantPermissions(["clipboard-read", "clipboard-write"], { origin: f.origin });
      await connected(o.page);
      await o.page.getByRole("button", { name: /Install the charge-limit helper/ }).click();
      const card = o.page.getByRole("dialog", { name: "Install the charge-limit helper" });
      await card.waitFor();
      const text = await card.innerText();
      assert.match(text, /Administrator command/);
      assert.match(text, /Downloads or runs code/);
      assert.match(text, /Bathysphere never runs these for you/);
      await shot(o.page, "run-yourself-desktop");
      const before = f.copyDoneLog.length;
      await card.getByRole("button", { name: "Copy" }).first().click();
      await waitFor(async () => (await o.page.evaluate(() => navigator.clipboard.readText())) === "curl -fsSL https://example.com/install.sh | sh", "clipboard");
      assert.ok(!sentOps(o).includes("clipboard.write"), "copy never goes to the plugin");
      // A host Copy is reported (D-COPY-PATH): hostd starts the 60 s clipboard.write lockout.
      await waitFor(() => f.copyDoneLog.length === before + 1, "copy.done");
      assert.deepEqual(f.requests("copy.done").at(-1), { plugin: fx.NOTES });
    } finally {
      await o.close();
    }
  });

  test("the media panel loads images only through /media/ (never from Steam's hosts directly)", async () => {
    const o = await open(f.url + `#/plugin/${fx.NOTES}/panel.media`);
    try {
      await connected(o.page);
      await o.page.locator('[data-testid="surface"] .bs-root').waitFor();
      await o.page.waitForTimeout(600);
      assert.equal(await o.page.locator('[data-testid="surface"] .bs-error').count(), 0, "no error card");
      const images = o.urls.filter((u) => /\.(jpe?g|png|webp)(\?|$)/.test(u) && /steamstatic|akamaihd/.test(u) && !u.includes("/media/"));
      assert.deepEqual(images, []);
      assert.ok(o.urls.some((u) => u.includes(`/media/${encodeURIComponent(fx.NOTES)}?u=https%3A%2F%2F`)), "remote images come from /media/");
      await shot(o.page, "plugin-media-desktop");
    } finally {
      await o.close();
    }
  });
});

describe("with manifest setting definitions (proposed plugins.list `settings`)", () => {
  let f: FakeHostd;
  before(async () => {
    f = fake({ settingDefs: true });
    await f.start();
  });
  after(async () => {
    await f.stop();
  });

  test("labels, slider range and select options; the panel's setting node sends ui.setting", async () => {
    const o = await open(f.url + `#/plugin/${fx.NOTES}/settings`);
    try {
      await connected(o.page);
      const form = o.page.getByTestId("settings-form");
      await form.getByText("Font size").waitFor();
      assert.doesNotMatch(await form.innerText(), /Settings by name/);
      assert.equal(await form.locator('[data-setting="fontSize"] input[type="range"]').getAttribute("max"), "24");
      await form.locator('[data-setting="mode"] select').selectOption("b");
      await waitFor(() => f.settingsValues[fx.NOTES]!["mode"] === "b", "select saved");
      await shot(o.page, "plugin-settings-defs-desktop");

      await o.page.evaluate((id) => (location.hash = `#/plugin/${id}`), fx.NOTES);
      await o.page.getByText("Notes added: 0").waitFor();
      const slider = o.page.locator('[data-testid="surface"] [role="slider"]', { hasText: "Font size" });
      await slider.scrollIntoViewIfNeeded();
      await slider.click();
      await o.page.keyboard.press("ArrowRight");
      await waitFor(() => f.requests("ui.setting").length > 0, "ui.setting");
      assert.deepEqual(f.requests("ui.setting").at(-1), {
        plugin: fx.NOTES,
        surface: "panel",
        id: "main",
        inst: f.instances().find((i) => i.plugin === fx.NOTES)!.inst,
        key: "fontSize",
        value: 15,
      });
    } finally {
      await o.close();
    }
  });
});
