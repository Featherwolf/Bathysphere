// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * The connection and the flows around it, in Chromium against the fake hostd:
 * - token handling (§8.1, D-WEB-AUTH): `?token=` once, then sessionStorage; stripped from the URL;
 *   never in a later request or the WebSocket URL; no cookie anywhere; the upgrade offers the token
 *   as the `bathysphere.token.` subprotocol next to `bathysphere.v1`, which hostd selects; assets
 *   fetched with `Authorization: Bearer` and drawn from `blob:` URLs; `/` and `/app/*` without a
 *   token; checking the token with Bearer on `GET /` after a refused upgrade; a token hostd no
 *   longer accepts;
 * - reconnects: a dropped socket, hostd down for a while, re-opened surfaces with a new `inst`;
 * - consent (§4, §8.2): installs and updates start here and wait for the handheld; the page has no
 *   way to answer, never sends `consent.answer`/`consent.pending`, and hostd refuses them anyway;
 *   `consent.resolved` ends the wait (allowed, or declined or withdrawn);
 * - host settings, store search, pushes (toast with its `durationMs`, plugins.changed,
 *   health.changed with `focusAppid`, `media` and hardware warnings, overlay).
 */
import assert from "node:assert/strict";
import { after, before, beforeEach, describe, test } from "node:test";
import * as fx from "../fake-hostd/fixtures.js";
import type { FakeHostd } from "../fake-hostd/server.js";
import { browser, closeBrowser, connected, DESKTOP, fake, open, PHONE, sentOps, shot, waitFor } from "./util.js";

after(() => closeBrowser());

describe("token handling", () => {
  let f: FakeHostd;
  before(async () => {
    f = fake();
    await f.start();
  });
  after(async () => {
    await f.stop();
    assert.deepEqual(f.violations, []);
  });

  test("?token= is moved to sessionStorage, stripped from the URL and never sent again; no cookie", async () => {
    const o = await open(f.url + "#/plugins");
    try {
      await connected(o.page);
      assert.equal(o.page.url(), `${f.origin}/#/plugins`, "the address bar has no token");
      const stored = await o.page.evaluate(() => ({
        session: sessionStorage.getItem("bathys.token"),
        local: JSON.stringify({ ...localStorage }),
        cookie: document.cookie,
      }));
      assert.equal(stored.session, f.token);
      assert.ok(!stored.local.includes(f.token), "never in localStorage");
      assert.equal(stored.cookie, "");
      assert.deepEqual(await o.ctx.cookies(), [], "hostd sets no cookie");
      const withToken = o.urls.filter((u) => u.includes(f.token));
      assert.deepEqual(withToken, [f.url], "only the first page load carries the token");
      assert.ok(o.urls.some((u) => u === `ws://127.0.0.1:${f.port}/api/ws`), "the WebSocket URL has no token");
      // The upgrade offered the token as a subprotocol; hostd selected bathysphere.v1 (never the token's).
      const up = f.http.filter((r) => r.method === "UPGRADE");
      assert.deepEqual(up.map((r) => [r.status, r.auth, r.protocol]), [[101, "protocol", "bathysphere.v1"]]);
      // The plugin icons came from /plugin-assets/ with Authorization: Bearer, drawn from blob: URLs.
      const icon = o.page.locator(`li[data-plugin="${fx.NOTES}"] .avatar img`);
      await icon.waitFor();
      await waitFor(async () => /^blob:/.test((await icon.getAttribute("src")) ?? ""), "icon from a blob: URL");
      const assets = f.http.filter((r) => r.url.startsWith("/plugin-assets/"));
      assert.ok(assets.length > 0);
      for (const r of assets) assert.deepEqual([r.auth, r.status], ["bearer", 200], r.url);
      // The static page and code loaded without a credential.
      assert.ok(f.http.some((r) => r.method === "GET" && r.url === "/app/main.js" && r.auth === "none" && r.status === 200));
      assert.deepEqual(f.violations, [], "the page never sent a Cookie header");

      // A reload (no token in the URL) signs in again from sessionStorage.
      await o.page.reload();
      await connected(o.page);
      await o.page.locator(`li[data-plugin="${fx.NOTES}"]`).waitFor();
      assert.equal(o.urls.filter((u) => u.includes(f.token)).length, 1);
      assert.deepEqual(
        f.http.filter((r) => r.method === "UPGRADE").map((r) => [r.status, r.auth, r.protocol]),
        [
          [101, "protocol", "bathysphere.v1"],
          [101, "protocol", "bathysphere.v1"],
        ],
      );
    } finally {
      await o.close();
    }
  });

  test("without a token / and /app/* load but the page holds nothing; a wrong token is refused everywhere", async () => {
    const b = await browser();
    const ctx = await b.newContext({ viewport: DESKTOP });
    try {
      const page = await ctx.newPage();
      const before = f.http.length;
      assert.equal((await page.goto(`${f.origin}/`))?.status(), 200);
      await page.getByTestId("signed-out").waitFor();
      assert.match(await page.getByTestId("signed-out").innerText(), /opened without its sign-in link/);
      const later = f.http.slice(before);
      assert.ok(!later.some((r) => r.method === "UPGRADE"), "no socket without a token");
      assert.ok(!later.some((r) => r.url.startsWith("/plugin-assets/") || r.url.startsWith("/media/")));
      assert.equal((await page.goto(`${f.origin}/app/main.js`))?.status(), 200);
      assert.equal((await page.goto(`${f.origin}/plugin-assets/${fx.NOTES}/assets/icon.png`))?.status(), 403);
      assert.equal((await page.goto(`${f.origin}/?token=${"0".repeat(64)}`))?.status(), 403);
      const bad = await page.evaluate(async (u) => (await fetch(u, { headers: { Authorization: `Bearer ${"0".repeat(64)}` }, credentials: "omit" })).status, "/app/main.js");
      assert.equal(bad, 403, "a presented credential that is not valid is refused on every path");
    } finally {
      await ctx.close();
    }
  });

  test("the page carries the §8.1 headers", async () => {
    const b = await browser();
    const ctx = await b.newContext({ viewport: DESKTOP });
    try {
      const page = await ctx.newPage();
      const res = await page.goto(f.url);
      const hd = res!.headers();
      assert.match(hd["content-security-policy"] ?? "", /script-src 'self'; style-src 'self'/);
      assert.equal(hd["referrer-policy"], "no-referrer");
      assert.equal(hd["x-frame-options"], "DENY");
      assert.equal(hd["cross-origin-resource-policy"], "same-origin");
      assert.equal(hd["set-cookie"], undefined);
    } finally {
      await ctx.close();
    }
  });

  test("a refused upgrade: the page checks its token with Bearer on GET /, then retries with the subprotocol", async () => {
    const o = await open(f.url);
    try {
      await connected(o.page);
      const before = f.http.length;
      // hostd restarts with the same token and refuses upgrades while it starts.
      f.refuseUpgrades = 503;
      await f.restart();
      await waitFor(() => f.http.slice(before).some((r) => r.method === "GET" && r.url === "/" && r.auth === "bearer"), "token check");
      f.refuseUpgrades = null;
      await waitFor(async () => (await o.page.locator('[data-testid="conn"][data-state="open"]').count()) === 1 && f.connections().length === 1, "reconnect");
      const later = f.http.slice(before);
      assert.ok(later.some((r) => r.method === "UPGRADE" && r.status === 503), "the first upgrade was refused");
      assert.ok(later.some((r) => r.method === "GET" && r.url === "/" && r.auth === "bearer" && r.status === 200), "the token was checked with Authorization");
      assert.ok(later.some((r) => r.method === "UPGRADE" && r.status === 101 && r.auth === "protocol" && r.protocol === "bathysphere.v1"), "then the upgrade carried it again");
      assert.ok(!later.some((r) => r.url.includes(f.token)), "the token was never in a URL");
      assert.deepEqual(f.violations, []);
    } finally {
      f.refuseUpgrades = null;
      await o.close();
    }
  });

  test("a token hostd no longer accepts ends the session with a clear message and stops retrying", async () => {
    const o = await open(f.url);
    try {
      await connected(o.page);
      await f.restart({ newToken: true });
      await o.page.getByTestId("signed-out").waitFor();
      assert.match(await o.page.getByTestId("signed-out").innerText(), /Open the web UI again from Bathysphere Home/);
      const upgrades = f.http.filter((r) => r.method === "UPGRADE").length;
      await o.page.waitForTimeout(2500);
      assert.equal(f.http.filter((r) => r.method === "UPGRADE").length, upgrades, "no retry loop after a refused token");
      await shot(o.page, "signed-out-desktop");
    } finally {
      await o.close();
    }
  });
});

describe("reconnect", () => {
  let f: FakeHostd;
  before(async () => {
    f = fake();
    await f.start();
  });
  after(async () => {
    await f.stop();
    assert.deepEqual(f.violations, []);
  });

  test("a dropped socket reconnects, says hello again and re-opens the surface with a new inst", async () => {
    const o = await open(f.url + `#/plugin/${fx.NOTES}`);
    try {
      await connected(o.page);
      await o.page.getByText("Notes added: 0").waitFor();
      const inst1 = f.instances().find((i) => i.plugin === fx.NOTES)!.inst;
      f.dropConnections();
      await o.page.locator('[data-testid="conn"][data-state="waiting"], [data-testid="conn"][data-state="connecting"]').first().waitFor();
      await connected(o.page);
      await waitFor(() => f.instances().some((i) => i.plugin === fx.NOTES && i.inst !== inst1), "surface re-opened");
      const inst2 = f.instances().find((i) => i.plugin === fx.NOTES)!.inst;
      assert.notEqual(inst2, inst1);
      assert.equal(sentOps(o).filter((op) => op === "hello").length, 2);
      await o.page.getByRole("button", { name: "Add note" }).click();
      await o.page.getByText("Notes added: 1").waitFor();
      const ev = f.requests("ui.event").at(-1)!;
      assert.equal(ev["inst"], inst2, "events use the new instance");
    } finally {
      await o.close();
    }
  });

  test("hostd down: the banner counts down, retries back off, and everything reloads when it is back", async () => {
    const o = await open(f.url, { viewport: PHONE, mobile: true });
    try {
      await connected(o.page);
      await f.stop();
      await o.page.getByTestId("retry").waitFor();
      assert.match(await o.page.getByTestId("banner").innerText(), /not reachable/);
      await shot(o.page, "reconnecting-phone");
      await o.page.waitForTimeout(2500);
      const listsBefore = f.requests("plugins.list").length;
      await f.start();
      await o.page.getByTestId("retry").click();
      await connected(o.page);
      await waitFor(() => f.requests("plugins.list").length > listsBefore, "plugins reloaded");
      assert.equal(await o.page.getByTestId("banner").innerText(), "");
    } finally {
      await o.close();
    }
  });
});

describe("consent stays on the handheld", () => {
  let f: FakeHostd;
  beforeEach(async () => {
    if (f) await f.stop();
    f = fake();
    await f.start();
  });
  after(async () => {
    await f.stop();
  });

  test("installing from the store waits for the handheld; the page cannot answer", async () => {
    const o = await open(f.url + `#/store/${fx.WEATHER}`, { viewport: PHONE, mobile: true });
    try {
      await connected(o.page);
      await o.page.getByTestId("install").click();
      await o.page.getByTestId("confirm-on-handheld").waitFor();
      const install = f.requests("install.start");
      assert.deepEqual(install, [{ source: "catalog", id: fx.WEATHER }]);
      const card = await o.page.getByTestId("confirm-on-handheld").innerText();
      assert.match(card, /Confirm on your handheld/);
      assert.match(card, /this page cannot answer for you/);
      // No control that could answer the prompt exists on the page.
      for (const name of [/^Allow$/i, /Don.t allow/i, /^Accept$/i, /^Deny$/i]) {
        assert.equal(await o.page.getByRole("button", { name }).count(), 0, `no ${name} button`);
      }
      await o.page.locator("summary", { hasText: "What the prompt on your handheld asks" }).click();
      const summary = await o.page.getByTestId("consent-summary").innerText();
      assert.match(summary, /Connect to these servers: api\.weather\.example/);
      assert.match(summary, /Run in the background whenever Game Mode starts/);
      assert.match(summary, /Make these changes in Steam: Change the resolution a game runs at/, "a Steam write by its reviewed reason");
      assert.match(summary, /Add these pages to Steam: Forecast board/);
      // Each line links to its section of the consent FAQ (§4.1), in a tab of its own.
      const lines = o.page.getByTestId("consent-summary").locator("li");
      assert.equal(await lines.locator("a").count(), await lines.count());
      const faq = lines.locator('a[href$="#background"]');
      assert.equal(await faq.getAttribute("href"), "https://github.com/Featherwolf/bathysphere/blob/main/docs/consent-faq.md#background");
      assert.equal(await faq.getAttribute("target"), "_blank");
      assert.equal(await faq.getAttribute("rel"), "noopener noreferrer");
      await shot(o.page, "consent-waiting-phone");

      // A forged consent.request push (hostd never sends one to a web client) changes nothing.
      const [c] = f.pendingConsents();
      f.push("consent.request", c as unknown as Record<string, unknown>);
      await o.page.waitForTimeout(300);
      assert.equal(await o.page.getByRole("button", { name: /^Allow$/i }).count(), 0);
      assert.ok(!sentOps(o).includes("consent.answer") && !sentOps(o).includes("consent.pending"));

      // hostd refuses consent ops from a web connection even if something on the page sent them.
      const raw = await o.page.evaluate(async (consentId) => {
        // The page's own token, offered the way the page does (§8.1): the connection is a web one.
        const ws = new WebSocket(`ws://${location.host}/api/ws`, ["bathysphere.v1", `bathysphere.token.${sessionStorage.getItem("bathys.token")}`]);
        const replies: string[] = [];
        await new Promise<void>((resolve) => {
          ws.onopen = () => {
            ws.send(JSON.stringify({ id: 1, op: "hello", p: { client: "web", version: "x" } }));
            ws.send(JSON.stringify({ id: 2, op: "consent.answer", p: { consentId, accept: true } }));
            ws.send(JSON.stringify({ id: 3, op: "consent.pending", p: {} }));
          };
          ws.onmessage = (e) => {
            replies.push(String(e.data));
            if (replies.length === 3) resolve();
          };
        });
        ws.close();
        return replies;
      }, c!.consentId);
      const byId = new Map(raw.map((r) => [(JSON.parse(r) as { id: number }).id, r]));
      assert.match(byId.get(1)!, /"ok":true/);
      assert.match(byId.get(2)!, /"ok":false.*"code":"EPERM"/);
      assert.match(byId.get(3)!, /"ok":false.*"code":"EPERM"/);
      assert.equal(f.pendingConsents().length, 1, "still pending");

      // The user allows it in Home on the handheld: the page sees the plugin appear.
      f.answerConsent(c!.consentId, true);
      await o.page.getByTestId("consent-done").waitFor();
      await o.page.getByText("Installed Weather").waitFor();
      await shot(o.page, "consent-done-phone");
      await o.page.evaluate(() => (location.hash = "#/plugins"));
      await o.page.locator(`li[data-plugin="${fx.WEATHER}"]`).waitFor();
      assert.deepEqual(o.errors, []);
    } finally {
      await o.close();
    }
  });

  test("a line the page's catalogue lacks is left out", async () => {
    // Ids outside bathys-proto's catalogue break its rules on purpose, so this fake keeps no transcript.
    const g = fake({ transcriptFile: undefined });
    await g.start();
    const gi = g as unknown as { handle: (c: unknown, op: string, p: unknown) => Promise<{ lines?: unknown[] }> };
    const orig = gi.handle.bind(g);
    gi.handle = async (c, op, p) => {
      const v = await orig(c, op, p);
      if (op === "install.start") v.lines!.unshift({ id: "nope", values: {} }, { id: "toString", values: {} });
      return v;
    };
    const o = await open(g.url + `#/store/${fx.WEATHER}`, { viewport: PHONE, mobile: true });
    try {
      await connected(o.page);
      await o.page.getByTestId("install").click();
      await o.page.locator("summary", { hasText: "What the prompt on your handheld asks" }).click();
      const first = o.page.getByTestId("consent-summary").locator("li").first();
      assert.match(await first.innerText(), /^Weather can:/);
      assert.deepEqual(o.errors, []);
    } finally {
      await o.close();
      await g.stop();
    }
  });

  test("consent.resolved: a declined or withdrawn request ends the wait and says nothing changed", async () => {
    const o = await open(f.url + `#/store/${fx.WEATHER}`, { viewport: PHONE, mobile: true });
    try {
      await connected(o.page);
      await o.page.getByTestId("install").click();
      await o.page.getByTestId("confirm-on-handheld").waitFor();
      const [c] = f.pendingConsents();
      // A push for another consent changes nothing.
      f.push("consent.resolved", { consentId: "f".repeat(32), accepted: true });
      await o.page.waitForTimeout(300);
      await o.page.getByTestId("confirm-on-handheld").waitFor();
      f.answerConsent(c!.consentId, false);
      await o.page.getByTestId("consent-declined").waitFor();
      assert.match(await o.page.getByTestId("consent-declined").innerText(), /Weather was not installed/);
      await o.page.getByText("The request was declined on the handheld or withdrawn.").waitFor();
      await shot(o.page, "consent-declined-phone");
      assert.equal(f.plugins.some((p) => p.id === fx.WEATHER), false);
      await o.page.getByTestId("dismiss-pending").click();
      await o.page.getByTestId("install").waitFor();
      assert.ok(!sentOps(o).some((op) => op.startsWith("consent.")));
      assert.deepEqual(o.errors, []);
      assert.deepEqual(f.violations, []);
    } finally {
      await o.close();
    }
  });

  test("updates: one that needs consent waits for the handheld, one that does not installs at once", async () => {
    const o = await open(f.url + "#/updates");
    try {
      await connected(o.page);
      await o.page.getByTestId(`apply-${fx.PERF}`).waitFor();
      assert.equal(await o.page.locator('a[data-testid="nav-updates"] .nav-badge').innerText(), "2");
      await o.page.getByTestId(`apply-${fx.OLD}`).click();
      await waitFor(() => f.plugins.find((p) => p.id === fx.OLD)!.version === "1.1.0", "Old Thing updated");
      await o.page.locator(`[data-update="${fx.OLD}"]`).waitFor({ state: "detached" });
      await o.page.getByTestId(`apply-${fx.PERF}`).click();
      await o.page.locator(`[data-testid="confirm-on-handheld"][data-plugin="${fx.PERF}"]`).waitFor();
      assert.equal(await o.page.getByTestId(`apply-${fx.PERF}`).isDisabled(), true);
      await shot(o.page, "updates-consent-desktop");
      const [c] = f.pendingConsents();
      assert.deepEqual(c!.update, { from: "0.4.0", addedPermissions: ["system.fan"], changed: [] });
      f.answerConsent(c!.consentId, true);
      await o.page.getByText("Performance Tuner is updated to 0.5.0").waitFor();
      assert.ok(!sentOps(o).some((op) => op.startsWith("consent.")));
      assert.deepEqual(o.errors, []);
      assert.deepEqual(f.violations, []);
    } finally {
      await o.close();
    }
  });
});

describe("host settings, store, pushes", () => {
  let f: FakeHostd;
  before(async () => {
    f = fake();
    await f.start();
  });
  after(async () => {
    await f.stop();
    assert.deepEqual(f.violations, []);
  });

  test("only autoUpdate is editable; trusted keys are shown read-only and never sent", async () => {
    const o = await open(f.url + "#/settings");
    try {
      await connected(o.page);
      const auto = o.page.locator('[data-setting="autoUpdate"] input[type="checkbox"]');
      await auto.waitFor();
      for (const key of ["catalogUrl", "layers.l2", "layers.l3", "web.enabled", "remote.enabled", "developerMode", "overlay.chord"]) {
        const row = o.page.locator(`[data-setting="${key}"]`);
        assert.equal(await row.getAttribute("data-readonly"), "true", `${key} read-only`);
        assert.equal(await row.locator("input").count(), 0);
        assert.match(await row.innerText(), /Bathysphere Home/);
      }
      await auto.click();
      await waitFor(() => f.hostSettings["autoUpdate"] === false, "autoUpdate off");
      assert.deepEqual(f.requests("settings.set"), [{ key: "autoUpdate", value: false }]);
      // Paired phones (read-only list) and the overlay buttons.
      await o.page.getByTestId("overlay-show").click();
      await o.page.getByText("The overlay is showing.").waitFor();
      assert.deepEqual(f.requests("overlay.show"), [{}]);
      assert.ok(f.requests("remote.devices").length >= 1);
    } finally {
      await o.close();
    }
  });

  test("store search and categories use store.search", async () => {
    const o = await open(f.url + "#/store");
    try {
      await connected(o.page);
      await o.page.getByTestId("store-search").fill("frame");
      await o.page.locator(`[data-entry="${fx.FPS}"]`).waitFor();
      await waitFor(async () => (await o.page.locator("[data-entry]").count()) === 1, "one result");
      assert.deepEqual(f.requests("store.search").at(-1), { q: "frame" });
      await o.page.getByTestId("store-search").fill("");
      await o.page.locator('[data-category="performance"]').click();
      await waitFor(async () => (await o.page.locator("[data-entry]").count()) === 2, "two performance plugins");
      assert.deepEqual(f.requests("store.search").at(-1), { q: "", category: "performance" });
    } finally {
      await o.close();
    }
  });

  test("pushes: toast, plugins.changed (live status), health.changed", async () => {
    const o = await open(f.url);
    try {
      await connected(o.page);
      await o.page.locator(`li[data-plugin="${fx.NOTES}"]`).waitFor();
      f.setPluginState(fx.NOTES, { state: "crashed" });
      await waitFor(async () => /Crashed, restarting/.test(await o.page.locator(`li[data-plugin="${fx.NOTES}"]`).innerText()), "live state");
      f.push("toast", { plugin: fx.NOTES, pluginName: "Battery Notes", title: "Battery at 20%", body: "Plug in soon.", durationMs: 2500 });
      const t = o.page.getByTestId("toast").first();
      await t.waitFor();
      assert.match(await t.innerText(), /Battery Notes[\s\S]*Battery at 20%[\s\S]*Plug in soon\./i);
      // The push's durationMs (§8.2), and the plugin's icon fetched with the token.
      assert.equal(await t.getAttribute("data-ttl"), "2500");
      await waitFor(async () => /^blob:/.test(await t.evaluate((el) => el.querySelector(".avatar img")?.getAttribute("src") ?? "")), "toast icon");
      await shot(o.page, "toast-desktop");
      await t.waitFor({ state: "detached", timeout: 5000 });
      // The longest a plugin may ask for (out-of-range values are clamped; unit-tested).
      f.push("toast", { plugin: fx.NOTES, pluginName: "Battery Notes", title: "Long one", durationMs: 10_000 });
      const long = o.page.getByTestId("toast").filter({ hasText: "Long one" }).first();
      await long.waitFor();
      assert.equal(await long.getAttribute("data-ttl"), "10000");

      await o.page.evaluate(() => (location.hash = "#/health"));
      await o.page.locator('[data-layer="l0"]').waitFor();
      // health.hardware.warnings, health.media and the focused game.
      assert.match(await o.page.getByTestId("hardware-warnings").innerText(), /hhd also writes the fan curve/);
      const media = o.page.getByTestId("media-health");
      assert.match(await media.innerText(), /Image worker\s*Running/);
      assert.match(await media.innerText(), /Images re-encoded\s*42/);
      assert.match(await media.innerText(), /Refused or failed\s*1/);
      assert.match(await o.page.locator(".content").innerText(), /Game in focus\s*None/);
      const n = f.requests("health").length;
      f.healthValue.layers.l2 = { state: "degraded", reason: "Steam restarted; re-injecting" };
      f.healthValue.focusAppid = 1245620;
      f.healthValue.media = { state: "unavailable", reason: "paused after repeated crashes", images: 42, errors: 3, timeouts: 1 };
      f.push("health.changed", {});
      await o.page.getByText("Steam restarted; re-injecting").waitFor();
      assert.ok(f.requests("health").length > n);
      assert.equal(await o.page.getByTestId("focus-appid").innerText(), "1245620");
      await o.page.getByText("paused after repeated crashes").waitFor();
      assert.match(await media.innerText(), /Not available/);
      await shot(o.page, "health-pushed-desktop");
    } finally {
      await o.close();
    }
  });

  test("no catalog configured: the store says where to set one", async () => {
    const g = fake({ noCatalog: true });
    await g.start();
    const o = await open(g.url + "#/store", { viewport: PHONE, mobile: true });
    try {
      await connected(o.page);
      await o.page.getByText("No catalog is set up").waitFor();
      assert.ok(!sentOps(o).includes("store.catalog"));
      await shot(o.page, "store-no-catalog-phone");
    } finally {
      await o.close();
      await g.stop();
    }
  });
});
