// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Update history: Steam's posts and their modal, and a Switch game's history from
// perfectly-nintendo.com (S15, S16, X3, X6, B1).
import assert from "node:assert/strict";
import { test } from "node:test";
import type { FakeHost, NetRoute } from "../../../packages/fake-host/dist/index.js";
import { hasheousObject, hasheousRoutes, MARIO_KART, storeSearchRoute, SWITCH_APPID } from "./fixtures/nonsteam.js";
import { ARTICLE, release, results } from "./fixtures/pn.js";
import { steamRoutes } from "./fixtures/steam.js";
import { byKey, fetchedUrls, finish, listFiles, MODE, startHost, until } from "./helpers.js";

test("Steam news: the two developer feeds, a dated row per post, braces in feed names kept literal", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "news-list"));
  const q = new URL(fetchedUrls(host).find((u) => u.includes("GetNewsForApp"))!).searchParams;
  assert.equal(q.get("feeds"), "steam_community_announcements,steam_updates");
  assert.equal(q.get("appid"), "570");
  assert.equal(q.get("count"), "10");
  const n1 = byKey(s.tree, "news-n1")!;
  assert.equal(n1.label, "Patch 7.40");
  assert.equal(n1.description, "Community { } Announcements · {}");
  assert.equal(n1.date, 1_763_000_000);
  assert.equal(byKey(s.tree, "news-n2")!.description, "Product Update · {}");
  await finish(host);
});

test("a post opens in the modal; View online opens it through the host and closes the modal; an http link gets no button", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) }, dialogs: { openUrl: [true] } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "news-n1"));
  await s.click({ key: "news-n1" });
  await until(host, () => !!host.modal?.open);
  const m = host.modal!;
  assert.equal(m.tree.title, "Patch 7.40");
  const body = byKey(m.tree, "detail-text")!;
  assert.equal(body.type, "richText");
  assert.match(String(body.html), /<p>Fixed \{\} braces<\/p><ul><li>One<\/li><\/ul>/);
  assert.equal(byKey(m.tree, "detail-meta")!.date, 1_763_000_000);
  assert.equal(byKey(m.tree, "detail-open")!.label, "View online");
  await m.click({ key: "detail-open" });
  await until(host, () => !host.modal?.open);
  assert.deepEqual(
    host.callsTo("ui.openUrl").map((c) => (c.params as { url: string }).url),
    ["https://store.steampowered.com/news/app/570/view/1"],
  );

  await s.click({ key: "news-n2" });
  await until(host, () => host.modal?.tree.title === "Update notes");
  assert.equal(byKey(host.modal!.tree, "detail-open"), undefined);
  assert.match(String(byKey(host.modal!.tree, "detail-text")!.html), /<li>Fixed things<\/li>/);
  await finish(host);
});

// --- a Switch game -------------------------------------------------------------------------------

const PN = "https://www.perfectly-nintendo.com";
const ARTICLE_URL = `${PN}/mario-kart-8-deluxe-switch-software-updates/`;
const SEARCH = /^https:\/\/www\.perfectly-nintendo\.com\/\?s=Mario\+Kart\+8\+Deluxe$/;
const switchCtx = { appid: SWITCH_APPID, isShortcut: true, name: "Mario Kart 8 Deluxe", installed: true };
const searchPage = results([`${PN}/mario-kart-8-deluxe-review/`, "Mario Kart 8 Deluxe review"], [ARTICLE_URL, "Mario Kart 8 Deluxe: all the updates"]);

function switchHost(pnRoutes: NetRoute[], opts: Parameters<typeof startHost>[1] = {}): Promise<FakeHost> {
  return startHost(
    {
      settings: { nonSteamSources: true },
      steam: { apps: [MARIO_KART] },
      storage: { [`match:${SWITCH_APPID}`]: { provider: "hasheous", providerId: 9001, name: "Mario Kart 8 Deluxe", year: "2017", source: "manual", ts: 1 } },
      net: { routes: [storeSearchRoute({}), ...hasheousRoutes({ objects: { 9001: hasheousObject({ name: "Mario Kart 8 Deluxe", platform: "Nintendo Switch", description: "Race." }) } }), ...pnRoutes] },
    },
    opts,
  );
}
const pnFetches = (host: FakeHost) => host.callsTo("net.fetch").filter((c) => (c.params as { url: string }).url.includes("perfectly-nintendo.com"));

test("a Switch game's history: the article's newest releases, read back from a file in ranges, the file removed", async () => {
  const host = await switchHost([
    { url: SEARCH, response: { status: 200, body: searchPage } },
    { url: ARTICLE_URL, response: { status: 200, body: ARTICLE }, delayMs: 600 },
  ]);
  const s = await host.render("gamePageSection", "store", switchCtx);
  await until(host, () => !!byKey(s.tree, "news-loading"));
  assert.match(String(byKey(s.tree, "news-loading")!.text), /^Still fetching the update history/);
  await until(host, () => !!byKey(s.tree, "news-list"));
  const row = byKey(s.tree, "news-mario-kart-8-deluxe")!;
  assert.equal(row.label, "Game: all the updates (latest: Ver. 5.0)");
  assert.equal(row.date, Date.parse("2026-11-20T10:00:00Z") / 1000);
  assert.equal(byKey(s.tree, "news")!.subtitle, "1");
  for (const c of pnFetches(host)) assert.match(String((c.params as { saveTo?: string }).saveTo), /^tmp\/page-\d+\.html$/);
  assert.ok(host.callsTo("fs.read").some((c) => (c.params as { path: string }).path.startsWith("tmp/page-")));
  assert.deepEqual(listFiles(host, "tmp"), []);

  await s.click({ key: "news-mario-kart-8-deluxe" });
  await until(host, () => !!host.modal?.open);
  const html = String(byKey(host.modal!.tree, "detail-text")!.html);
  assert.deepEqual([...html.matchAll(/<h3>(.*?)<\/h3>/g)].map((m) => m[1]), ["Game – Ver. 5.0 Hotfixes", "Game – Ver. 5.0", "Game – Ver. 4.1"]);
  assert.equal(byKey(host.modal!.tree, "detail-open")!.label, "Read the full article on perfectly-nintendo.com");
  await finish(host);
});

test("a 3 MiB article is read in 512 KiB ranges and parsed without tripping the 2 s watchdog", async () => {
  const big = `<h1 class="cm-entry-title">Big: all the updates</h1><div class="cm-entry-summary">${release("Ver. 9.0", "latest changes")}${"<div><p>older release text, kept out of the panel</p></div>".repeat(60_000)}</div>`;
  assert.ok(Buffer.byteLength(big) > 3 * 1024 * 1024);
  const host = await switchHost(
    [
      { url: SEARCH, response: { status: 200, body: searchPage } },
      { url: ARTICLE_URL, response: { status: 200, body: big } },
    ],
    // vm mode's TextDecoder stand-in builds its result one character at a time, and the resulting
    // string tree needs far more heap than the native runtime's decoder: give it room there.
    { watchdogMs: 2000, memoryLimitMb: MODE === "vm" ? 256 : 64 },
  );
  const s = await host.render("gamePageSection", "store", switchCtx);
  await until(host, () => !!byKey(s.tree, "news-list"), 20000);
  const reads = host
    .callsTo("fs.read")
    .map((c) => c.params as { path: string; length?: number })
    .filter((p) => p.path.startsWith("tmp/"))
    .map((p) => p.length ?? 0);
  assert.ok(reads.length >= 7, `${reads.length} reads`);
  assert.ok(reads.every((n) => n > 0 && n <= 512 * 1024));
  assert.deepEqual(host.crashes, []);
  await finish(host);
});

test("a character cut in two by a range boundary is decoded whole", async () => {
  // "é" is two bytes in UTF-8; place them on either side of the first 512 KiB read.
  const lead = '<h1 class="cm-entry-title">Caf';
  const pad = 512 * 1024 - 1 - Buffer.byteLength(`<!---->${lead}`);
  const page = `<!--${"x".repeat(pad)}-->${lead}é: all the updates</h1>` + ARTICLE.slice(ARTICLE.indexOf("<time"));
  assert.equal(Buffer.from(page).subarray(512 * 1024 - 1, 512 * 1024 + 1).toString(), "é");
  const host = await switchHost([
    { url: SEARCH, response: { status: 200, body: searchPage } },
    { url: ARTICLE_URL, response: { status: 200, body: page } },
  ]);
  const s = await host.render("gamePageSection", "store", switchCtx);
  await until(host, () => !!byKey(s.tree, "news-list"));
  assert.equal(byKey(s.tree, "news-mario-kart-8-deluxe")!.label, "Café: all the updates");
  await finish(host);
});

test("redirects are followed only within the site; one to another host is refused", async () => {
  const ok = await switchHost([
    { url: SEARCH, response: { status: 301, headers: { location: "https://perfectly-nintendo.com/?s=Mario+Kart+8+Deluxe" } } },
    { url: "https://perfectly-nintendo.com/?s=Mario+Kart+8+Deluxe", response: { status: 200, body: searchPage } },
    { url: ARTICLE_URL, response: { status: 200, body: ARTICLE } },
  ]);
  const s = await ok.render("gamePageSection", "store", switchCtx);
  await until(ok, () => !!byKey(s.tree, "news-list"));
  await finish(ok);

  const bad = await switchHost([
    { url: SEARCH, response: { status: 302, headers: { location: "https://evil.example/steal" } } },
    { url: /^https:\/\/evil\.example\//, response: { status: 200, body: searchPage } },
  ]);
  const s2 = await bad.render("gamePageSection", "store", switchCtx);
  await until(bad, () => !!byKey(s2.tree, "news-none"));
  assert.ok(!fetchedUrls(bad).some((u) => u.includes("evil.example")));
  assert.equal(byKey(s2.tree, "news-none")!.text, "No recent updates.");
  await finish(bad);
});

test("the site's dropped connections are tried three times", async () => {
  const host = await switchHost([{ url: SEARCH, error: "ENET" }]);
  const s = await host.render("gamePageSection", "store", switchCtx);
  await until(host, () => !!byKey(s.tree, "news-none"), 15000);
  assert.equal(pnFetches(host).length, 3);
  await finish(host);
});

test("history is cached for a day, a missing article for an hour", async () => {
  const found = await switchHost([
    { url: SEARCH, response: { status: 200, body: searchPage } },
    { url: ARTICLE_URL, response: { status: 200, body: ARTICLE } },
  ]);
  let s = await found.render("gamePageSection", "store", switchCtx);
  await until(found, () => !!byKey(s.tree, "news-list"));
  const before = pnFetches(found).length;
  await found.restart();
  s = await found.render("gamePageSection", "store", switchCtx);
  await until(found, () => !!byKey(s.tree, "news-list"));
  assert.equal(pnFetches(found).length, before);
  await finish(found);

  const missing = await switchHost([{ url: SEARCH, response: { status: 200, body: results([`${PN}/splatoon-3-software-updates/`, "Splatoon 3: all the updates"]) } }]);
  s = await missing.render("gamePageSection", "store", switchCtx);
  await until(missing, () => !!byKey(s.tree, "news-none"));
  assert.equal(pnFetches(missing).length, 1);
  await missing.restart();
  s = await missing.render("gamePageSection", "store", switchCtx);
  await until(missing, () => !!byKey(s.tree, "news-none"));
  assert.equal(pnFetches(missing).length, 1);
  await finish(missing);
});
