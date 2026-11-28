// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Broker failures, bursts of page opens, a crowded memory cache and presses that overlap: the game
// on screen still gets its store panel, and nothing fails without saying why.
import assert from "node:assert/strict";
import { rmSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BrokerError, type FakeHost, type NetRoute } from "../../../packages/fake-host/dist/index.js";
import { hasheousRoutes, IGDB_CLIENT_ID, IGDB_CLIENT_SECRET, IGDB_SECRETS, IGDB_TOKEN, igdbRoutes, PC_APPID, PC_GAME, SNES_APPID, storeSearchRoute, SUPER_METROID, SUPER_METROID_OBJECT, SUPER_METROID_SEARCH } from "./fixtures/nonsteam.js";
import { appdetailsReply, deckReply, newsReply, reviewsReply, steamRoutes } from "./fixtures/steam.js";
import { byKey, fetchedUrls, finish, startHost, text, until } from "./helpers.js";

const json = (body: unknown) => ({ status: 200, body: body as never });

/** Answers every Steam request of any appid (the store details name the game by its id), after `delay(appid)` ms. */
function anyGameRoutes(delay: (appid: number) => number = () => 0): NetRoute[] {
  const appidOf = (url: string) => Number(new URL(url).searchParams.get("appids") ?? new URL(url).searchParams.get("nAppID") ?? new URL(url).searchParams.get("appid") ?? /\/ajaxappreviews\/(\d+)/.exec(url)?.[1]);
  const after = (body: (appid: number) => unknown): NetRoute["response"] => async (req) => {
    const appid = appidOf(req.url);
    if (delay(appid)) await new Promise((done) => setTimeout(done, delay(appid)));
    return json(body(appid));
  };
  return [
    { url: /^https:\/\/store\.steampowered\.com\/api\/appdetails\?/, response: after((appid) => appdetailsReply(appid, { name: `Game ${appid}` })) },
    { url: /^https:\/\/store\.steampowered\.com\/ajaxappreviews\/\d+\?/, response: after(() => reviewsReply({ desc: "Positive", score: 7, pos: 80, neg: 20 })) },
    { url: /^https:\/\/api\.steampowered\.com\/ISteamNews\/GetNewsForApp\/v2\/\?/, response: after((appid) => newsReply(appid, [])) },
    { url: /^https:\/\/store\.steampowered\.com\/saleaction\/ajaxgetdeckappcompatibilityreport\?/, response: after(() => deckReply(3)) },
  ];
}

/** A game-page section's ctx for a Steam game that is not in the fake library. */
const steamGame = (appid: number) => ({ appid, name: `Game ${appid}`, isShortcut: false, installed: true });
const detailsFetches = (host: FakeHost, appid?: number) => fetchedUrls(host).filter((u) => u.includes(appid === undefined ? "/api/appdetails?" : `/api/appdetails?appids=${appid}&`));

test("a Steam game whose saved match cannot be read still shows its own store page", async () => {
  let host: FakeHost | undefined;
  host = await startHost({
    net: { routes: steamRoutes({ appid: 570 }) },
    responders: {
      "storage.get": (p: { key: string }) => {
        if (p.key.startsWith("match:")) throw new BrokerError("EBUSY", "storage is busy");
        return host!.state.storage.get(p.key) ?? null;
      },
    },
  });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "short"));
  assert.doesNotMatch(text(s.tree), /isn't matched/);
  await finish(host);
});

test("a shortcut whose title search failed says it could not check, and checks again by itself", async () => {
  const host = await startHost({ steam: { apps: [PC_GAME] }, net: { routes: [storeSearchRoute({}, { error: "ENET" }), ...steamRoutes({ appid: 1145360 })] } }, { clock: "manual" });
  const s = await host.render("gamePageSection", "store", { appid: PC_APPID, isShortcut: true, name: "Hades", installed: true });
  const step = async (ms: number) => {
    await host.advance(ms);
    await host.settle();
  };
  const status = () => String(byKey(s.tree, "status")?.text);
  for (let i = 0; i < 20 && !status().startsWith("Couldn't check"); i++) await step(200);
  assert.match(status(), /^Couldn't check which store page this game has \(could not reach store\.steampowered\.com\)/);
  assert.doesNotMatch(text(s.tree), /isn't matched/);
  // Steam answers again and the cached failure has run out (its 120 s go by the device clock, which
  // the manual clock does not move); a minute later the game is looked up anew by itself.
  host.state.net.routes!.splice(0, 1, storeSearchRoute({ Hades: [[1145360, "Hades"]] }));
  rmSync(join(host.state.filesDir, "cache/v1-0/storesearch"), { recursive: true, force: true });
  await step(61_000);
  for (let i = 0; i < 20 && !byKey(s.tree, "short"); i++) await step(200);
  assert.ok(byKey(s.tree, "short"), "matched and drawn after the retry");
  await finish(host);
});

test("results for a game pushed out of the memory cache still reach its view", async () => {
  // Without the call budget, which 26 games opened at once would exhaust (the burst test below).
  const host = await startHost({ net: { routes: anyGameRoutes((appid) => (appid === 570 ? 1500 : 0)) } }, { rateLimits: false });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  // 25 other games open while 570's data is on its way, pushing it out of the 24 games kept.
  for (let appid = 1001; appid <= 1025; appid++) await host.render("gamePageSection", "store", steamGame(appid));
  assert.equal(byKey(s.tree, "short"), undefined, "570 is still loading");
  await until(host, () => !!byKey(s.tree, "short"));
  assert.equal(detailsFetches(host, 570).length, 1);
  await finish(host);
});

test("a burst of page opens fetches only the page the user stays on", async () => {
  const host = await startHost({ net: { routes: anyGameRoutes() } });
  for (let appid = 2001; appid <= 2040; appid++) await host.openGamePage(appid);
  await until(host, () => detailsFetches(host, 2040).length === 1);
  await host.settle();
  assert.deepEqual(detailsFetches(host), detailsFetches(host, 2040));
  assert.ok(!host.calls.some((c) => (c as { error?: { code?: string } }).error?.code === "ERATE"), "the call budget held");
  const s = await host.render("gamePageSection", "store", steamGame(2040));
  await until(host, () => !!byKey(s.tree, "short"));
  await finish(host);
});

test("review cards pressed at once open one after another, never EBUSY", async () => {
  const lists = { "english:all:": [1, 2, 3].map((i) => ({ id: `r${i}`, up: true, text: `Review ${i}` })) };
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, lists }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "review-r3"));
  await Promise.allSettled(["r1", "r2", "r3"].map((id) => s.click({ key: `review-${id}` })));
  await host.settle();
  const opens = host.callsTo("ui.modal.open");
  assert.equal(opens.length, 3);
  assert.ok(opens.every((c) => (c as { error?: unknown }).error === undefined), JSON.stringify(opens.map((c) => (c as { error?: unknown }).error)));
  await finish(host);
});

test("an IGDB result without an id is passed over: Hasheous is asked instead", async () => {
  const host = await startHost({
    settings: { nonSteamSources: true },
    secrets: IGDB_SECRETS,
    steam: { apps: [SUPER_METROID] },
    net: {
      routes: [
        storeSearchRoute({ "Super Metroid": [] }),
        ...igdbRoutes({ search: { "Super Metroid": [{ name: "Super Metroid", platforms: [{ name: "Super Nintendo Entertainment System" }] }] } }),
        ...hasheousRoutes({ search: { "Super Metroid": SUPER_METROID_SEARCH }, objects: { 6292: SUPER_METROID_OBJECT } }),
      ],
    },
  });
  const s = await host.render("gamePageSection", "store", { appid: SNES_APPID, isShortcut: true, name: "Super Metroid", installed: true });
  await until(host, () => !!byKey(s.tree, "short"));
  const rec = host.state.storage.get(`match:${SNES_APPID}`) as Record<string, unknown>;
  assert.deepEqual([rec.provider, rec.providerId], ["hasheous", 6292]);
  await finish(host, [IGDB_CLIENT_ID, IGDB_CLIENT_SECRET, IGDB_TOKEN]);
});

test("turning Look up emulated games off and on while a shortcut is being looked up ends on the listing", async () => {
  const slowHasheous = hasheousRoutes({ search: { "Super Metroid": SUPER_METROID_SEARCH }, objects: { 6292: SUPER_METROID_OBJECT } }).map((r) => ({ ...r, delayMs: 400 }));
  const host = await startHost({ settings: { nonSteamSources: true }, steam: { apps: [SUPER_METROID] }, net: { routes: [storeSearchRoute({ "Super Metroid": [] }), ...slowHasheous] } });
  const s = await host.render("gamePageSection", "store", { appid: SNES_APPID, isShortcut: true, name: "Super Metroid", installed: true });
  await host.setSetting("nonSteamSources", false);
  await until(host, () => /isn't matched to a store page yet/.test(String(byKey(s.tree, "status")?.text)));
  await host.setSetting("nonSteamSources", true);
  await until(host, () => byKey(s.tree, "header-source")?.text === "via Hasheous");
  const rec = host.state.storage.get(`match:${SNES_APPID}`) as Record<string, unknown>;
  assert.deepEqual([rec.provider, rec.providerId], ["hasheous", 6292]);
  await finish(host);
});
