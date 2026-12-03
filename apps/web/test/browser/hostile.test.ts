// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * A hostile hostd (or anything able to answer on its socket) and hostile pages, against the web UI
 * in Chromium:
 * - every result the page asks for comes back with script-like strings, javascript:/protocol-
 *   relative URLs, wrong types or own `__proto__` keys; pushes that fail the schema, are not JSON,
 *   or are huge; an openUrl dialog with a javascript: URL; consent pushes the web UI must ignore;
 * - after every screen of every mode: nothing executed, no dangerous element or attribute, every
 *   image a `blob:` URL of this page (hostd images are fetched with the token), every link a `#/`
 *   route, no request off the origin, no CSP violation, and the token in no URL but the first page
 *   load;
 * - an openUrl "Open" opens a tab that has no opener and no referrer, and reads nothing back;
 * - a page on another origin cannot read the token from the web UI's tab.
 */
import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { FakeHostd } from "../fake-hostd/server.js";
import * as fx from "../fake-hostd/fixtures.js";
import { DIST, RENDERER, SCHEMA } from "../paths.js";
import { browser, closeBrowser, connected, open, type Opened, type Page } from "./util.js";

after(() => closeBrowser());

const P = [
  `<img src=x onerror="window.__pwned='img'">`,
  `<script>window.__pwned='script'</script>`,
  `javascript:window.__pwned='js'`,
  `//evil.test/x.png`,
  `/\\evil.test/x.png`,
  `https://evil.test/x.png`,
  `"><svg onload="window.__pwned='svg'">`,
  `{constructor}{__proto__}`,
  `${"A".repeat(5000)}`,
];

type Mode = "strings" | "deep-strings" | "types" | "proto";
/** Fields kept in "deep-strings" so the page still reaches the plugin screens and surfaces. */
const KEEP = new Set(["id", "plugin", "surface", "type", "kind", "point", "inst", "handler", "onClick", "onChange", "onSubmit", "onToggle", "onIndexChange", "key", "value", "state", "enabled", "status", "granted", "permissions", "api", "trusted", "hostVersion"]);

function mutate(v: unknown, mode: Mode, seed: { n: number }, field = ""): unknown {
  seed.n++;
  if (mode === "types" && seed.n % 3 === 0) {
    const wrong = [null, 0, -1, 1e308, "", "x", [], {}, [P[0]], { [P[0]!]: P[1] }, true];
    return wrong[seed.n % wrong.length];
  }
  if (typeof v === "string") {
    if (mode === "deep-strings" && (KEEP.has(field) || /^h:\d+$/.test(v))) return v;
    if (mode === "strings" || mode === "deep-strings") return P[seed.n % P.length]!;
    return v;
  }
  if (Array.isArray(v)) return v.map((x) => mutate(x, mode, seed, field));
  if (v && typeof v === "object") {
    const o: Record<string, unknown> = {};
    for (const [k, x] of Object.entries(v)) o[k] = mutate(x, mode, seed, k);
    if (mode === "proto") {
      // Own __proto__ / constructor keys, as JSON.parse makes them from hostd's text.
      return JSON.parse(JSON.stringify(o).replace(/^\{/, `{"__proto__":{"isAdmin":true,"trusted":true,"toString":1},"constructor":{"prototype":{"x":1}},`).replace(/,\}$/, "}"));
    }
    return o;
  }
  return v;
}

interface Internals {
  handle: (c: unknown, op: string, p: Record<string, unknown>) => Promise<unknown>;
  sendRaw: (c: unknown, m: Record<string, unknown>) => void;
  conns: Map<number, { ws: { send(t: string): void } }>;
  insts: Map<number, unknown>;
}

/** Audit the page: returns problems (empty when the page is clean). */
async function audit(page: Page, where: string): Promise<string[]> {
  return page.evaluate((where) => {
    const out: string[] = [];
    const pw = (window as unknown as { __pwned?: unknown }).__pwned;
    if (pw !== undefined) out.push(`${where}: executed ${String(pw)}`);
    const BAD = new Set(["SCRIPT", "IFRAME", "FRAME", "OBJECT", "EMBED", "FORM", "BASE", "META", "TEMPLATE", "FOREIGNOBJECT", "PORTAL"]);
    for (const el of Array.from(document.body.querySelectorAll("*"))) {
      const tag = el.tagName.toUpperCase();
      if (BAD.has(tag) || tag === "STYLE" || tag === "LINK") out.push(`${where}: <${el.tagName}>`);
      for (const a of Array.from(el.attributes)) {
        const n = a.name.toLowerCase();
        if (n.startsWith("on")) out.push(`${where}: <${el.tagName} ${a.name}>`);
        if (["srcset", "action", "formaction", "xlink:href", "ping", "background"].includes(n)) out.push(`${where}: <${el.tagName} ${n}>`);
        if (n === "style" && /url\(|expression\(|@import/i.test(a.value)) out.push(`${where}: style ${a.value.slice(0, 60)}`);
      }
      if (tag === "A") {
        // Routes of the page, and the consent lines' sections of the FAQ (§4.1).
        const href = el.getAttribute("href");
        const faq = /^https:\/\/github\.com\/Featherwolf\/bathysphere\/blob\/main\/docs\/consent-faq\.md#[a-z][a-zA-Z0-9.-]*$/;
        if (href !== null && !href.startsWith("#/") && !faq.test(href)) out.push(`${where}: <a href=${href.slice(0, 60)}>`);
      }
      if (tag === "IMG") {
        const src = el.getAttribute("src");
        // Hostd images are fetched with the token and drawn from this page's own blob: URLs (§8.1).
        if (src !== null && !src.startsWith(`blob:${location.origin}/`)) out.push(`${where}: img src ${src.slice(0, 60)}`);
      }
      if (tag === "VIDEO") {
        const src = el.getAttribute("src");
        if (src !== null && !/^https:\/\/[a-z.]+steamstatic\.com\//.test(src) && !src.startsWith("blob:")) out.push(`${where}: video src ${src.slice(0, 60)}`);
      }
    }
    return out;
  }, where);
}

const ROUTES = [
  "#/plugins",
  `#/plugin/${encodeURIComponent(fx.NOTES)}`,
  `#/plugin/${encodeURIComponent(fx.NOTES)}/about`,
  `#/plugin/${encodeURIComponent(fx.NOTES)}/settings`,
  `#/plugin/${encodeURIComponent(fx.GALLERY)}`,
  `#/plugin/${encodeURIComponent(fx.PERF)}`,
  "#/store",
  `#/store/${encodeURIComponent(fx.WEATHER)}`,
  "#/updates",
  "#/settings",
  "#/health",
];

async function visitAll(o: Opened, f: FakeHostd, label: string): Promise<string[]> {
  const problems: string[] = [];
  for (const r of ROUTES) {
    await o.page.evaluate((h) => (location.hash = h), r);
    await o.page.waitForTimeout(250);
    problems.push(...(await audit(o.page, `${label} ${r}`)));
    // Click the first few buttons and links of the screen (not ones that leave the page).
    const n = await o.page.locator("main button, main a[href^='#/']").count();
    for (let i = 0; i < Math.min(n, 4); i++) {
      try {
        await o.page.locator("main button, main a[href^='#/']").nth(i).click({ timeout: 500, noWaitAfter: true });
      } catch {
        /* covered, detached or gone: fine */
      }
      await o.page.waitForTimeout(60);
      problems.push(...(await audit(o.page, `${label} ${r} click ${i}`)));
    }
    // Walk the renderer with the keyboard too.
    for (const k of ["ArrowDown", "ArrowDown", "Enter", "Escape", "y", "Escape", "x"]) await o.page.keyboard.press(k);
    problems.push(...(await audit(o.page, `${label} ${r} keys`)));
  }
  void f;
  return problems;
}

function offOrigin(o: Opened, f: FakeHostd): string[] {
  return o.urls.filter((u) => !u.startsWith(`${f.origin}/`) && !u.startsWith(`ws://127.0.0.1:${f.port}/`) && !u.startsWith("blob:") && !u.startsWith("data:"));
}

describe("a hostile hostd", () => {
  for (const mode of ["strings", "deep-strings", "types", "proto"] as const) {
    test(`results with ${mode}: nothing executes, loads or escapes on any screen`, async () => {
      const f = new FakeHostd({ distDir: DIST, rendererDir: RENDERER, schemaPath: SCHEMA });
      await f.start();
      const fi = f as unknown as Internals;
      const orig = fi.handle.bind(f);
      const seed = { n: 0 };
      fi.handle = async (c, op, p) => {
        const v = await orig(c, op, p);
        return op === "hello" ? v : mutate(v, mode, seed);
      };
      const o = await open(f.url + "#/plugins");
      try {
        await connected(o.page);
        const problems = await visitAll(o, f, mode);
        assert.deepEqual(problems, []);
        assert.deepEqual(offOrigin(o, f), [], "requests off the origin");
        assert.equal(o.urls.filter((u) => u.includes(f.token)).length, 1, "the token is only in the first page load");
        const csp = o.console.filter((l) => /Content Security Policy/.test(l));
        assert.deepEqual(csp, [], "CSP violations");
        // Robustness, not security: report how many uncaught errors the shapes caused.
        if (o.errors.length) console.log(`  [${mode}] ${o.errors.length} uncaught page errors, first: ${o.errors[0]!.slice(0, 160)}`);
        // The page is still alive: the nav works and a clean route draws.
        fi.handle = orig;
        for (const c of fi.conns.values()) fi.sendRaw(c, { ev: "plugins.changed", p: {} });
        await o.page.evaluate(() => (location.hash = "#/health"));
        await o.page.waitForTimeout(200);
        await o.page.evaluate(() => (location.hash = "#/plugins"));
        await o.page.locator(`li[data-plugin="${fx.NOTES}"]`).waitFor({ timeout: 5000 });
        assert.equal(await o.page.locator('[data-testid="screen-error"]').count(), 0);
        await o.page.evaluate((h) => (location.hash = h), `#/plugin/${encodeURIComponent(fx.NOTES)}`);
        await o.page.locator(".bs-root").first().waitFor({ timeout: 5000 });
      } finally {
        await o.close();
        await f.stop();
      }
    });
  }

  test("hostile pushes: schema-breaking, not JSON, huge, javascript: openUrl, consent; then Open opens an isolated tab", async () => {
    const f = new FakeHostd({ distDir: DIST, rendererDir: RENDERER, schemaPath: SCHEMA });
    await f.start();
    const fi = f as unknown as Internals;
    const o = await open(f.url + `#/plugin/${encodeURIComponent(fx.NOTES)}`);
    try {
      await connected(o.page);
      await o.page.locator(".bs-root").first().waitFor({ timeout: 5000 });
      const all = (m: Record<string, unknown>): void => {
        for (const c of fi.conns.values()) fi.sendRaw(c, m);
      };
      const raw = (t: string): void => {
        for (const c of fi.conns.values()) c.ws.send(t);
      };
      const inst = [...fi.insts.keys()].pop();
      const hostileTree = { type: "panel", title: P[0], children: [{ type: "text", text: P[1] }, { type: "button", label: P[6], onClick: "h:999" }, { type: "image", src: "https://evil.test/x.png", alt: P[0] }] };
      all({ ev: "toast", p: { plugin: fx.NOTES, pluginName: P[0], title: P[1], body: P[6] } });
      all({ ev: "toast", p: { plugin: { toString: 1 }, pluginName: 5, title: [P[0]], body: { x: 1 } } });
      raw('{"ev":"toast","p":{"__proto__":{"title":"proto"},"plugin":"x","pluginName":"x","title":"t"}}');
      raw('{"ev":"__proto__","p":{}}');
      raw('{"ev":"constructor","p":{}}');
      raw('{"ev":"hasOwnProperty","p":{}}');
      raw('{"ev":"toast","p":[]}');
      raw("not json <script>window.__pwned=1</script>");
      raw(`{"ev":"toast","p":{"plugin":"x","pluginName":"x","title":"${"B".repeat(2 * 1024 * 1024)}"}}`);
      raw('{"id":1,"ok":true,"v":{"__proto__":{"x":1}}}');
      raw('{"id":"1","ok":true,"v":1}');
      all({ ev: "consent.request", p: { consentId: "c-evil", plugin: { id: "evil", name: P[0], version: "1", description: P[1], authors: [] } } });
      all({ ev: "surface.tree", p: { plugin: fx.NOTES, surface: "panel", id: "main", inst, tree: hostileTree } });
      all({ ev: "modal.open", p: { plugin: fx.NOTES, pluginName: P[0], modalId: P[6], surface: "panel", id: "main", inst, tree: hostileTree } });
      all({ ev: "plugins.changed", p: { "<img src=x onerror=1>": 1 } });
      all({ ev: "health.changed", p: {} });
      await o.page.waitForTimeout(400);
      let problems = await audit(o.page, "pushes");
      assert.deepEqual(problems, []);
      assert.equal(await o.page.getByText("Allow", { exact: true }).count(), 0, "no consent prompt from a push");
      // Toasts stay bounded whatever hostd pushes (§5.3 limits: title 64, body 300 chars).
      const toastH = await o.page.evaluate(() => Math.max(0, ...Array.from(document.querySelectorAll('[data-testid="toast"]')).map((t) => t.getBoundingClientRect().height)));
      assert.ok(toastH > 0 && toastH < 260, `a toast is ${toastH}px tall`);
      // Back to a fresh instance of the plugin page for the dialogs.
      await o.page.evaluate(() => (location.hash = "#/plugins"));
      await o.page.waitForTimeout(200);
      await o.page.evaluate((h) => (location.hash = h), `#/plugin/${encodeURIComponent(fx.NOTES)}`);
      await o.page.locator(".bs-root").first().waitFor({ timeout: 5000 });
      await o.page.waitForTimeout(200);

      // A javascript: openUrl dialog: answering Open must not navigate or execute anything.
      all({ ev: "dialog.open", p: { dialogId: "d-js", plugin: fx.NOTES, pluginName: P[0], kind: "openUrl", title: P[1], url: "javascript:window.__pwned='openurl'", domain: P[0], confirm: false } });
      await o.page.waitForTimeout(150);
      const pages0 = o.ctx.pages().length;
      assert.equal(await o.page.locator('.bs-layer[data-kind="dialog"]').count(), 1, "the openUrl sheet is shown");
      await o.page.waitForTimeout(1100);
      await o.page.locator('.bs-layer[data-kind="dialog"] .bs-btn', { hasText: /Open/ }).last().click();
      await o.page.waitForTimeout(400);
      problems = await audit(o.page, "openUrl javascript:");
      assert.deepEqual(problems, []);
      assert.equal(o.ctx.pages().length, pages0, "no tab for a javascript: URL");

      // An https openUrl: the new tab has no opener and no referrer, and cannot read the token.
      await o.ctx.route("https://evil.test/**", (r) =>
        r.fulfill({ status: 200, contentType: "text/html", body: "<!doctype html><title>evil</title><p>evil</p>" }),
      );
      all({ ev: "dialog.open", p: { dialogId: "d-https", plugin: fx.NOTES, pluginName: "Notes", kind: "openUrl", title: "Open?", url: "https://evil.test/landing", domain: "evil.test", confirm: false } });
      await o.page.waitForTimeout(150);
      const popupP = o.ctx.waitForEvent("page", { timeout: 6000 });
      // Focus starts on Cancel or Open depending on the sheet; find and press Open.
      const open1 = o.page.locator('.bs-layer[data-kind="dialog"] .bs-btn', { hasText: /Open/ }).last();
      await o.page.waitForTimeout(1100);
      await open1.click();
      const popup = await popupP;
      await popup.waitForLoadState("domcontentloaded");
      const seen = await popup.evaluate(() => {
        let openerReadable = false;
        try {
          openerReadable = window.opener !== null;
        } catch {
          openerReadable = false;
        }
        let storage = null as string | null;
        try {
          storage = JSON.stringify({ ...sessionStorage });
        } catch {
          storage = "blocked";
        }
        return { opener: openerReadable, referrer: document.referrer, storage, href: location.href };
      });
      assert.equal(seen.opener, false, "the opened tab has no opener");
      assert.equal(seen.referrer, "", "the opened tab got no referrer");
      assert.ok(!(seen.storage ?? "").includes(f.token), "no token in the new tab's storage");
      assert.ok(!seen.href.includes(f.token));
      await popup.close();
      assert.equal(o.urls.filter((u) => u.includes(f.token)).length, 1);
      assert.deepEqual(offOrigin(o, f).filter((u) => !u.startsWith("https://evil.test/landing")), []);
    } finally {
      await o.close();
      await f.stop();
    }
  });
});

describe("a hostile page", () => {
  let f: FakeHostd;
  before(async () => {
    f = new FakeHostd({ distDir: DIST, rendererDir: RENDERER, schemaPath: SCHEMA });
    await f.start();
  });
  after(async () => {
    await f.stop();
  });

  test("a page on another origin that opened or was opened next to the web UI cannot read its token", async () => {
    const b = await browser();
    const ctx = await b.newContext();
    try {
      await ctx.route("https://evil.test/**", (r) => r.fulfill({ status: 200, contentType: "text/html", body: "<!doctype html><title>evil</title>" }));
      const evil = await ctx.newPage();
      await evil.goto("https://evil.test/");
      // The evil page opens the web UI (as if it knew the link but not the token) and the user
      // then opens the real link in that tab.
      const webP = ctx.waitForEvent("page");
      await evil.evaluate((u) => {
        (window as unknown as { w: Window | null }).w = window.open(u, "web");
      }, `${f.origin}/#/plugins`);
      const web = await webP;
      await web.goto(f.url + "#/plugins");
      await connected(web);
      const tries = await evil.evaluate(() => {
        const w = (window as unknown as { w: Window | null }).w!;
        const r: Record<string, string> = {};
        const tryIt = (name: string, fn: () => unknown): void => {
          try {
            r[name] = `read ${JSON.stringify(fn())}`;
          } catch (e) {
            r[name] = `blocked ${(e as Error).name}`;
          }
        };
        tryIt("href", () => w.location.href);
        tryIt("storage", () => w.sessionStorage.getItem("bathys.token"));
        tryIt("document", () => w.document.cookie);
        tryIt("name", () => w.name);
        tryIt("history", () => w.history.length);
        return r;
      });
      for (const [k, v] of Object.entries(tries)) {
        if (k === "history") continue;
        assert.ok(v.startsWith("blocked") || !v.includes(f.token), `${k}: ${v}`);
        if (k !== "name") assert.ok(v.startsWith("blocked"), `${k}: ${v}`);
      }
      // window.name does not carry anything of the web UI.
      assert.ok(!(tries["name"] ?? "").includes(f.token));
      // The web UI tab cannot reach back to its opener's realm either way (the page never uses it).
      const openerSeen = await web.evaluate(() => {
        try {
          return window.opener ? String(window.opener.location.href) : "none";
        } catch (e) {
          return `blocked ${(e as Error).name}`;
        }
      });
      assert.ok(openerSeen === "none" || openerSeen.startsWith("blocked"), openerSeen);
      // A cross-origin fetch to hostd with whatever credentials the browser holds gets nothing
      // readable (there are no cookies, and hostd sends no CORS headers).
      const fetched = await evil.evaluate(async (u) => {
        try {
          const r = await fetch(u, { credentials: "include" });
          return `status ${r.status} ${(await r.text()).slice(0, 40)}`;
        } catch (e) {
          return `blocked ${(e as Error).name}`;
        }
      }, `${f.origin}/`);
      assert.ok(fetched.startsWith("blocked"), fetched);
    } finally {
      await ctx.close();
    }
  });
});
