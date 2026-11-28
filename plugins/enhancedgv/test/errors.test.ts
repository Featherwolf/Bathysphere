// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// What each failure looks like, and which ones are tried again (S3, S17, D1, error mapping).
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import type { NetRoute } from "../../../packages/fake-host/dist/index.js";
import { steamRoutes } from "./fixtures/steam.js";
import { byKey, fetchedUrls, finish, startHost, until } from "./helpers.js";

const DETAILS = /\/api\/appdetails\?appids=570&/;
const detailsCount = (urls: string[]) => urls.filter((u) => DETAILS.test(u)).length;

async function statusFor(route: NetRoute): Promise<string> {
  const host = await startHost({ net: { routes: [route, ...steamRoutes({ appid: 570 })] } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => byKey(s.tree, "status")?.tone === "warn");
  const text = String(byKey(s.tree, "status")!.text);
  assert.equal(byKey(s.tree, "status")!.focusStop, true);
  await finish(host);
  return text;
}

test("store details that cannot be had say why", async () => {
  assert.equal(await statusFor({ url: DETAILS, error: "ENET" }), "Store content unavailable (could not reach store.steampowered.com)");
  assert.equal(await statusFor({ url: DETAILS, error: "ETIMEDOUT" }), "Store content unavailable (store.steampowered.com did not answer in time)");
  assert.equal(await statusFor({ url: DETAILS, response: { status: 200, body: "" } }), "Store content unavailable (store.steampowered.com sent an empty reply (often rate limiting))");
  assert.equal(
    await statusFor({ url: DETAILS, response: { status: 200, headers: { "content-type": "text/html" }, body: "<!doctype html><title>Steam</title>" } }),
    "Store content unavailable (store.steampowered.com sent a web page instead of data; the endpoint may have moved)",
  );
  assert.equal(await statusFor({ url: DETAILS, response: { status: 302, headers: { location: "https://store.steampowered.com/?x=1" } } }), "Store content unavailable (store.steampowered.com sent a web page instead of data (redirected to store.steampowered.com/))");
  assert.equal(await statusFor({ url: DETAILS, response: { status: 200, body: { "570": { success: false } } } }), "Store content unavailable (no store data (success=false))");
});

test("a network failure is tried again after its 120 s; a game without a store page is not", async () => {
  const host = await startHost({ net: { routes: [{ url: DETAILS, error: "ENET" }, ...steamRoutes({ appid: 570 })] } });
  let s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => byKey(s.tree, "status")?.tone === "warn");
  // Time passes: the negative entry and the in-memory failure have both run out.
  const file = join(host.state.filesDir, "cache/v1-0/appdetails/570_english_us.json");
  const e = JSON.parse(readFileSync(file, "utf8")) as { fetchedAt: number };
  writeFileSync(file, JSON.stringify({ ...e, fetchedAt: Date.now() - 121_000 }));
  host.state.net.routes!.shift();
  await host.restart();
  s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "short"));
  assert.equal(detailsCount(fetchedUrls(host)), 2);
  assert.ok(host.pluginLogs().some((l) => l.msg === "GET: store.steampowered.com/api/appdetails: could not reach store.steampowered.com"));
  await finish(host);

  const gone = await startHost({ net: { routes: [{ url: DETAILS, response: { status: 200, body: { "570": { success: false } } } }, ...steamRoutes({ appid: 570 })] } });
  const g = await gone.render("gamePageSection", "store", { appid: 570 });
  await until(gone, () => byKey(g.tree, "status")?.tone === "warn");
  await g.rerender();
  await gone.settle();
  assert.equal(detailsCount(fetchedUrls(gone)), 1);
  await finish(gone);
});

test("one late part failing leaves the others: Reviews says it couldn't load", async () => {
  const host = await startHost({ net: { routes: [{ url: /\/ajaxappreviews\/570\?/, error: "ETIMEDOUT" }, ...steamRoutes({ appid: 570 })] } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "reviews-failed") && byKey(s.tree, "news")?.subtitle === "2");
  assert.equal(byKey(s.tree, "reviews-failed")!.text, "Couldn't load this section. Try again in a minute.");
  assert.equal(byKey(s.tree, "reviews")!.subtitle, undefined);
  assert.equal(byKey(s.tree, "header-reviews"), undefined);
  assert.ok(byKey(s.tree, "short") && byKey(s.tree, "deck-badge") && byKey(s.tree, "news-list"));
  await finish(host);
});
