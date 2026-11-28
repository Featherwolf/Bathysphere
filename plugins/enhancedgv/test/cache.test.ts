// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// The disk cache: TTLs, stale-while-revalidate, failures, old cache versions, shared fetches,
// the request limit and a full quota (B1, B2, B3, B6).
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import type { FakeHost, NetRoute } from "../../../packages/fake-host/dist/index.js";
import { emptyDetails } from "../src/steam/appdetails.js";
import { steamRoutes } from "./fixtures/steam.js";
import { byKey, fetchedUrls, finish, listFiles, startHost, until } from "./helpers.js";

const DETAILS = "cache/v1-0/appdetails/570_english_us.json";
const detailsFetches = (host: FakeHost) => fetchedUrls(host).filter((u) => u.includes("/api/appdetails?appids=570&"));
const readEntry = (host: FakeHost, rel: string) => JSON.parse(readFileSync(join(host.state.filesDir, rel), "utf8")) as { fetchedAt: number; negative: boolean; data: { ok: boolean; name?: string } };
function age(host: FakeHost, rel: string, ms: number): void {
  const e = readEntry(host, rel);
  writeFileSync(join(host.state.filesDir, rel), JSON.stringify({ ...e, fetchedAt: Date.now() - ms }));
}
const HOUR = 3_600_000;

async function loaded(host: FakeHost, appid = 570) {
  const s = await host.render("gamePageSection", "store", { appid });
  await until(host, () => !!byKey(s.tree, "news") && byKey(s.tree, "reviews")?.subtitle !== "…" && byKey(s.tree, "news")?.subtitle !== "…");
  return s;
}

test("within its TTL an entry answers without a request, after a restart too", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } });
  await loaded(host);
  const kinds = listFiles(host, "cache/v1-0").map((f) => f.split("/")[2]);
  for (const k of ["appdetails", "reviews_sum", "reviews_30d", "reviews_deck", "reviews_list_all_english", "news_posts", "deck"]) assert.ok(kinds.includes(k), k);
  const before = host.callsTo("net.fetch").length;
  await host.restart();
  await loaded(host);
  assert.equal(host.callsTo("net.fetch").length, before);
  await finish(host);
});

test("a stale entry is shown at once and refreshed once in the background; a failed refresh keeps it", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } });
  await loaded(host);
  age(host, DETAILS, 25 * HOUR);
  await host.restart();
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "short"));
  await until(host, () => detailsFetches(host).length === 2);
  await host.settle();
  assert.ok(Date.now() - readEntry(host, DETAILS).fetchedAt < 60_000, "the refresh landed on disk");
  await finish(host);

  const failing = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } });
  await loaded(failing);
  age(failing, DETAILS, 25 * HOUR);
  failing.state.net.routes!.unshift({ url: /\/api\/appdetails\?appids=570&/, error: "ENET" });
  await failing.restart();
  const s2 = await failing.render("gamePageSection", "store", { appid: 570 });
  await until(failing, () => !!byKey(s2.tree, "short"));
  await until(failing, () => detailsFetches(failing).length === 2);
  await failing.settle();
  const kept = readEntry(failing, DETAILS);
  assert.equal(kept.negative, false);
  assert.equal(kept.data.name, "Dota 2");
  await finish(failing);
});

test("a failure is cached for 120 s only", async () => {
  const fail: NetRoute = { url: /\/api\/appdetails\?appids=570&/, response: { status: 503, body: "busy" } };
  const host = await startHost({ net: { routes: [fail, ...steamRoutes({ appid: 570 })] } });
  let s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => byKey(s.tree, "status")?.tone === "warn");
  assert.equal(byKey(s.tree, "status")!.text, "Store content unavailable (HTTP 503)");
  assert.equal(readEntry(host, DETAILS).negative, true);
  await host.restart();
  s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => byKey(s.tree, "status")?.tone === "warn");
  assert.equal(detailsFetches(host).length, 1, "the negative entry answers");
  age(host, DETAILS, 121_000);
  host.state.net.routes!.shift();
  await host.restart();
  s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "short"));
  assert.equal(detailsFetches(host).length, 2);
  await finish(host);
});

test("an older cache version and leftover temp files are ignored and removed in the background", async () => {
  const old = JSON.stringify({ fetchedAt: Date.now(), negative: false, data: { ok: true, name: "Old Name" } });
  const host = await startHost({
    files: { "cache/v0-0/appdetails/570_english_us.json": old, "cache/v1-3/news_posts/570.json": old, "tmp/page-9.html": "<html>" },
    net: { routes: steamRoutes({ appid: 570 }) },
  });
  const s = await loaded(host);
  assert.equal(detailsFetches(host).length, 1);
  assert.notEqual(s.tree.title, "Old Name");
  await until(host, () => listFiles(host, "cache/v0-0").length === 0 && listFiles(host, "cache/v1-3").length === 0 && listFiles(host, "tmp").length === 0);
  assert.ok(listFiles(host, "cache/v1-0").length > 0);
  await finish(host);
});

test("two views of one game share one request per resource", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, delays: { details: 300 } }) } });
  const [a, b] = await Promise.all([host.render("gamePageSection", "store", { appid: 570 }), host.render("panel", "game", { appid: 570 })]);
  await until(host, () => !!byKey(a.tree, "short") && !!byKey(b.tree, "short"));
  assert.equal(detailsFetches(host).length, 1);
  assert.equal(fetchedUrls(host).filter((u) => u.includes("GetNewsForApp")).length, 1);
  await finish(host);
});

test("never more than 6 requests at once", async () => {
  let active = 0;
  let peak = 0;
  const slow = (r: NetRoute): NetRoute => ({
    ...r,
    response: async (req) => {
      peak = Math.max(peak, ++active);
      await new Promise((done) => setTimeout(done, 150));
      active--;
      return typeof r.response === "function" ? r.response(req) : r.response!;
    },
  });
  const routes = [440, 570].flatMap((appid) => steamRoutes({ appid }).map(slow));
  const host = await startHost({ net: { routes } });
  await Promise.all([host.render("gamePageSection", "store", { appid: 440 }), host.render("gamePageSection", "store", { appid: 570 }), host.render("quickAccessTab", "qam", { appid: 570 })]);
  await until(host, () => fetchedUrls(host).length >= 14 && active === 0, 15000);
  assert.ok(peak >= 2 && peak <= 6, `peak ${peak}`);
  await finish(host);
});

test("a full files quota evicts the oldest entries and the write goes through", async () => {
  let refused = 0;
  const host = await startHost({
    files: {
      "cache/v1-0/index.json": JSON.stringify({ entries: { "cache/v1-0/deck/1.json": [1, 30 * 1024 * 1024] } }),
      "cache/v1-0/deck/1.json": JSON.stringify({ fetchedAt: 1, negative: false, data: { ok: true } }),
    },
    net: { routes: steamRoutes({ appid: 570 }) },
    responders: {
      // The first cache write meets a full quota; later ones are written as the host would.
      "fs.write": (p: { path: string; data: string }, ctx: { state: { filesDir: string }; fail(code: string, msg: string): never }) => {
        if (p.path.startsWith("cache/v1-0/appdetails/") && refused++ === 0) ctx.fail("EQUOTA", "the plugin's files are over the 50 MiB quota");
        const full = join(ctx.state.filesDir, p.path);
        mkdirSync(dirname(full), { recursive: true });
        writeFileSync(full, p.data);
        return {};
      },
    },
  });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "short"));
  await until(host, () => listFiles(host).includes(DETAILS));
  assert.equal(refused, 2, "refused once, then written");
  assert.ok(!listFiles(host).includes("cache/v1-0/deck/1.json"), "the oldest entry was evicted");
  assert.ok(listFiles(host).includes(DETAILS));
  await finish(host);
});

test("a cached entry of the wrong shape is a miss: fetched again, never an unhandled rejection", async () => {
  const now = Date.now();
  const entry = (data: unknown) => JSON.stringify({ fetchedAt: now, negative: false, data });
  const cases: Array<Record<string, string>> = [
    { [DETAILS]: entry(null) },
    { [DETAILS]: entry({ ok: true }) },
    { [DETAILS]: entry({ ok: true, name: "Dota 2", screenshots: "none" }) },
    { "cache/v1-0/deck/570.json": entry({ ok: true, category: 3, notes: "x" }) },
    { "cache/v1-0/news_posts/570.json": entry({ ok: true, items: {} }) },
  ];
  for (const files of cases) {
    const host = await startHost({ files, net: { routes: steamRoutes({ appid: 570 }) } });
    const s = await loaded(host);
    await until(host, () => !!byKey(s.tree, "deck-badge") && !!byKey(s.tree, "news-list"));
    assert.equal(byKey(s.tree, "short")!.type, "callout", Object.keys(files)[0]);
    await finish(host);
  }
});

test("an entry written while the clock was ahead does not stay fresh: a cached failure from the future is fetched again", async () => {
  const future = Date.now() + 365 * 24 * HOUR;
  const host = await startHost({
    files: { [DETAILS]: JSON.stringify({ fetchedAt: future, negative: true, data: { ok: false, error: "old failure", transient: true } }) },
    net: { routes: steamRoutes({ appid: 570 }) },
  });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "short"));
  assert.equal(detailsFetches(host).length, 1);
  await finish(host);
});

test("a tree that would break a §6.3 limit draws a warning instead of freezing on the skeleton", async () => {
  // A cached entry is not normalised again on reading: a name past 4 KiB reaches the tree.
  const data = { ...emptyDetails("x".repeat(5000)), ok: true, shortDescription: "Short.", headerImage: "https://shared.akamai.steamstatic.com/h.jpg" };
  const host = await startHost({
    files: { [DETAILS]: JSON.stringify({ fetchedAt: Date.now(), negative: false, data }) },
    net: { routes: steamRoutes({ appid: 570 }) },
  });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => String(byKey(s.tree, "status")?.text).startsWith("Couldn't draw the store panel"));
  assert.equal(byKey(s.tree, "status")!.tone, "warn");
  assert.match(String(byKey(s.tree, "status")!.text), /longer than 4096 bytes/);
  await finish(host);
});
