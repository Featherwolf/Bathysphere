// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * A phone on the LAN port (§8.5), HTTPS with a self-signed certificate: the pairing page (served
 * without a token, §8.1), a wrong and a right code, the device token (in localStorage only when
 * "Remember this phone" is ticked; offered as the WebSocket subprotocol and sent as `Authorization:
 * Bearer` for assets, never a cookie), what a paired phone may not do (§8.2 "Not for remote
 * devices", the refusal shown where the page still offers the action), and a revoked pairing
 * sending the phone back to the pairing page.
 */
import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import * as fx from "../fake-hostd/fixtures.js";
import type { FakeHostd } from "../fake-hostd/server.js";
import { closeBrowser, DESKTOP, fake, open, PHONE, sentOps, shot, waitFor, type Opened } from "./util.js";

after(() => closeBrowser());

describe("phone pairing on the LAN port", () => {
  let f: FakeHostd;
  let o: Opened;
  before(async () => {
    f = fake({ lan: true });
    await f.start();
  });
  after(async () => {
    await o?.close();
    await f.stop();
    assert.deepEqual(f.violations, []);
  });

  test("an unpaired phone gets the pairing page and sends nothing but remote.pair.complete", async () => {
    o = await open(`${f.origin}/`, { viewport: PHONE, lan: true, mobile: true });
    await o.page.getByTestId("pair").waitFor();
    await o.page.waitForSelector('[data-testid="conn"][data-state="pairing"]');
    assert.equal(await o.page.locator("nav.nav").isVisible(), false, "no navigation before pairing");
    assert.equal(await o.page.getByTestId("pair-name").evaluate((e) => (e as HTMLInputElement).value), "Android phone");
    await shot(o.page, "pair-phone");
    assert.deepEqual(sentOps(o), [], "not even hello (§8.2: unpaired connections may only pair)");

    // hostd refuses anything else from an unpaired connection.
    const reply = await o.page.evaluate(async () => {
      const ws = new WebSocket(`wss://${location.host}/api/ws`);
      return await new Promise<string>((resolve) => {
        ws.onopen = () => ws.send(JSON.stringify({ id: 9, op: "plugins.list", p: {} }));
        ws.onmessage = (e) => {
          resolve(String(e.data));
          ws.close();
        };
      });
    });
    assert.match(reply, /"code":"EPERM"/);
  });

  test("a wrong code is refused with a clear message; the right one pairs and remembers the phone", async () => {
    const code = f.startPairing();
    const wrong = code === "000000" ? "111111" : "000000";
    await o.page.getByTestId("pair-code").fill(wrong);
    await o.page.getByTestId("pair-submit").click();
    await o.page.getByTestId("pair-error").waitFor();
    assert.match(await o.page.getByTestId("pair-error").innerText(), /did not work/);
    await shot(o.page, "pair-error-phone");

    await o.page.getByTestId("pair-code").fill(code);
    await o.page.getByTestId("pair-name").fill("Test phone");
    assert.equal(await o.page.getByTestId("pair-remember").isChecked(), false, "remembering is opt-in (§8.5)");
    await o.page.getByTestId("pair-remember").check();
    await o.page.getByTestId("pair-submit").click();
    await o.page.waitForSelector('[data-testid="conn"][data-state="open"]');
    await o.page.locator(`li[data-plugin="${fx.NOTES}"]`).waitFor();
    assert.deepEqual(
      f.requests("remote.pair.complete").map((p) => p["deviceName"]),
      ["Android phone", "Test phone"],
    );
    assert.equal(f.devices.length, 1);
    const stored = await o.page.evaluate(() => JSON.parse(localStorage.getItem("bathys.device") ?? "null") as { name: string } | null);
    assert.equal(stored?.name, "Test phone", "remembered on this browser");
    assert.ok(
      f.http.some((r) => r.method === "UPGRADE" && r.status === 101 && r.auth === "protocol" && r.protocol === "bathysphere.v1"),
      "the paired socket offered the device token as its subprotocol",
    );
    await o.page.locator(`li[data-plugin="${fx.NOTES}"] .avatar img`).waitFor();
    const assets = f.http.filter((r) => r.url.startsWith("/plugin-assets/"));
    assert.ok(assets.length > 0 && assets.every((r) => r.auth === "bearer" && r.status === 200), "icons fetched with the device token");
    assert.deepEqual(await o.ctx.cookies(), [], "no cookie");
    assert.ok(!o.urls.some((u) => /token=/.test(u)), "the device token is never in a URL");
    assert.deepEqual(f.connections().map((c) => c.cls), ["remote"]);
    await shot(o.page, "paired-plugins-phone");
  });

  test("a paired phone can look but not install, enable, update or change settings", async () => {
    await o.page.locator(`li[data-plugin="${fx.OLD}"]`).waitFor();
    assert.equal(await o.page.getByTestId(`toggle-${fx.OLD}`).isDisabled(), true, "enable is not for remote devices");
    assert.equal(await o.page.getByTestId(`toggle-${fx.NOTES}`).isDisabled(), false, "disable is");

    await o.page.evaluate((id) => (location.hash = `#/store/${id}`), fx.WEATHER);
    await o.page.getByTestId("install-unavailable").waitFor();
    assert.equal(await o.page.getByTestId("install").count(), 0);
    await shot(o.page, "paired-store-details-phone");

    await o.page.evaluate(() => (location.hash = "#/updates"));
    await o.page.getByTestId("update-list").waitFor();
    assert.equal(await o.page.locator('[data-testid^="apply-"]').count(), 0);
    assert.equal(await o.page.locator("#auto-update").isDisabled(), true);

    await o.page.evaluate(() => (location.hash = "#/settings"));
    await o.page.locator('[data-setting="autoUpdate"]').waitFor();
    assert.equal(await o.page.locator('[data-setting="autoUpdate"]').getAttribute("data-readonly"), "true");
    await o.page.getByTestId("forget-device").waitFor();
    await shot(o.page, "paired-settings-phone");

    // A plugin page works as on the handheld.
    await o.page.evaluate((id) => (location.hash = `#/plugin/${id}`), fx.NOTES);
    await o.page.getByText("Notes added: 0").waitFor();
    await o.page.getByRole("button", { name: "Add note" }).click();
    await o.page.getByText("Notes added: 1").waitFor();

    // Steam functions paused: re-enabling them is plugin.enable, which a phone may not send (§8.2);
    // the page says so instead of hiding why.
    await o.page.evaluate((id) => (location.hash = `#/plugin/${id}/about`), fx.LAUNCH);
    await o.page.getByTestId("shim-reenable").click();
    await o.page.getByTestId("shim-error").waitFor();
    assert.match(await o.page.getByTestId("shim-error").innerText(), /Not from this device/);
    await shot(o.page, "paired-shim-paused-phone");

    const forbidden = ["install.start", "plugin.enable", "plugin.uninstall", "update.apply", "settings.set", "remote.devices", "consent.answer", "consent.pending"];
    assert.deepEqual(sentOps(o).filter((op) => forbidden.includes(op)), []);
  });

  test("the pairing survives a reload; a revoked phone is sent back to pairing", async () => {
    await o.page.reload();
    await o.page.waitForSelector('[data-testid="conn"][data-state="open"]');
    f.revokeDevice(f.devices[0]!.deviceId);
    await o.page.getByTestId("pair").waitFor({ timeout: 10_000 });
    await o.page.getByText("This phone needs to be paired again").waitFor();
    assert.equal(await o.page.evaluate(() => localStorage.getItem("bathys.device")), null);
    await waitFor(() => f.connections().every((c) => c.cls === "unpaired"), "unpaired again");
  });
});

describe("a phone paired without Remember this phone", () => {
  test("keeps its device token in sessionStorage only", async () => {
    const f = fake({ lan: true });
    await f.start();
    const o = await open(`${f.origin}/`, { viewport: PHONE, lan: true, mobile: true });
    try {
      await o.page.getByTestId("pair").waitFor();
      await o.page.getByTestId("pair-code").fill(f.startPairing());
      await o.page.getByTestId("pair-submit").click();
      await o.page.waitForSelector('[data-testid="conn"][data-state="open"]');
      const stored = await o.page.evaluate(() => ({ local: localStorage.getItem("bathys.device"), session: sessionStorage.getItem("bathys.device") }));
      assert.equal(stored.local, null, "not in localStorage");
      assert.ok(stored.session && JSON.parse(stored.session).token, "in sessionStorage");
      await o.page.evaluate(() => (location.hash = "#/settings"));
      await o.page.getByText("Until this tab closes").waitFor();
      assert.deepEqual(f.violations, []);
    } finally {
      await o.close();
      await f.stop();
    }
  });
});

describe("pairing page on a desktop browser", () => {
  test("screenshot", async () => {
    const f = fake({ lan: true });
    await f.start();
    const o = await open(`${f.origin}/`, { viewport: DESKTOP, lan: true });
    try {
      await o.page.getByTestId("pair").waitFor();
      await shot(o.page, "pair-desktop");
    } finally {
      await o.close();
      await f.stop();
    }
  });
});
