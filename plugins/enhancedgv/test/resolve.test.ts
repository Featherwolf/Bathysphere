// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Which store page or listing a library game shows (M1, M3, M4, M7, D6-D9, D13, C4, X7, B5, S7).
import assert from "node:assert/strict";
import { test } from "node:test";
import type { FakeHost } from "../../../packages/fake-host/dist/index.js";
import {
  HASHEOUS_APP_KEY,
  hasheousRoutes,
  PC_APPID,
  PC_GAME,
  SNES_APPID,
  storeSearchRoute,
  SUPER_METROID,
  SUPER_METROID_OBJECT,
  SUPER_METROID_SEARCH,
  type HasheousGame,
} from "./fixtures/nonsteam.js";
import { steamRoutes } from "./fixtures/steam.js";
import { byKey, fetchedUrls, finish, startHost, text, until } from "./helpers.js";

const SNES = "Super Nintendo Entertainment System";
const metroidCtx = { appid: SNES_APPID, isShortcut: true, name: "Super Metroid", installed: true };
const hadesCtx = { appid: PC_APPID, isShortcut: true, name: "Hades", installed: true };
const matchWrites = (host: FakeHost) => host.callsTo("storage.set").filter((c) => String((c.params as { key: string }).key).startsWith("match:"));
const saved = (host: FakeHost, appid: number) => host.state.storage.get(`match:${appid}`) as Record<string, unknown> | undefined;
const WHEN_HOSTS = /hasheous\.org|api\.igdb\.com|id\.twitch\.tv|perfectly-nintendo\.com/;
const hasheousWorld = { search: { "Super Metroid": SUPER_METROID_SEARCH }, objects: { 6292: SUPER_METROID_OBJECT } };

test("a Steam game is its own store page: one storage read, nothing written", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "short"));
  assert.deepEqual(
    host.callsTo("storage.get").map((c) => (c.params as { key: string }).key).filter((k) => k.startsWith("match:")),
    ["match:570"],
  );
  assert.equal(matchWrites(host).length, 0);
  await finish(host);
});

test("a saved choice wins: no title search", async () => {
  const host = await startHost({
    steam: { apps: [PC_GAME] },
    storage: { [`match:${PC_APPID}`]: { storeAppid: 570, name: "Dota 2", year: "2013", source: "manual", ts: 1 } },
    net: { routes: [storeSearchRoute({}), ...steamRoutes({ appid: 570 })] },
  });
  const s = await host.render("gamePageSection", "store", hadesCtx);
  await until(host, () => !!byKey(s.tree, "short"));
  assert.ok(!fetchedUrls(host).some((u) => u.includes("storesearch")));
  assert.match(text(s.tree), /Dota heroes/);
  await finish(host);
});

test("a shortcut with an exact Steam title is matched to it and the match is saved (generation 3)", async () => {
  const host = await startHost({
    steam: { apps: [PC_GAME] },
    net: { routes: [storeSearchRoute({ Hades: [[1145361, "Hades II"], [1145360, "HADES™"]] }), ...steamRoutes({ appid: 1145360, details: { name: "Hades", release_date: { coming_soon: false, date: "17 Sep, 2020" } } })] },
  });
  const s = await host.render("gamePageSection", "store", hadesCtx);
  await until(host, () => !!byKey(s.tree, "short"));
  const rec = saved(host, PC_APPID)!;
  assert.equal(rec.storeAppid, 1145360);
  assert.equal(rec.source, "auto");
  assert.equal(rec.gen, 3);
  assert.equal(rec.name, "Hades");
  assert.equal(rec.year, "2020");
  assert.match(fetchedUrls(host).find((u) => u.includes("storesearch"))!, /term=Hades&l=english&cc=us/);
  // A PC game: no system, so its launch command is never part of any request.
  assert.ok(!fetchedUrls(host).some((u) => u.includes("Hades.exe")));
  await finish(host);
});

test("no exact title and non-Steam sources off: Steam's best guess, and no request to a non-Steam host", async () => {
  const host = await startHost({
    steam: { apps: [SUPER_METROID] },
    net: { routes: [storeSearchRoute({ "Super Metroid": [[1000, "Super Metroid Fan Remake"]] }), ...steamRoutes({ appid: 1000 })] },
  });
  const s = await host.render("gamePageSection", "store", metroidCtx);
  await until(host, () => !!byKey(s.tree, "short"));
  assert.equal(saved(host, SNES_APPID)!.storeAppid, 1000);
  assert.ok(!fetchedUrls(host).some((u) => WHEN_HOSTS.test(u)));
  await finish(host);
});

test("non-Steam sources on, no key or IGDB account: Hasheous finds the game by its ROM hashes", async () => {
  const counters = { byHash: 0, mcp: 0, proxy: 0 };
  const host = await startHost({
    settings: { nonSteamSources: true },
    steam: { apps: [SUPER_METROID] },
    net: { routes: [storeSearchRoute({ "Super Metroid": [[1000, "Super Metroid Fan Remake"]] }), ...hasheousRoutes(hasheousWorld, counters)] },
  });
  const s = await host.render("gamePageSection", "store", metroidCtx);
  await until(host, () => !!byKey(s.tree, "short"));
  const rec = saved(host, SNES_APPID)!;
  assert.deepEqual([rec.provider, rec.providerId, rec.hint, rec.gen, rec.source], ["hasheous", 6292, SNES, 3, "auto"]);
  // The platform filters ("SNES" first), and the hack is ranked below the real game.
  const searches = host.callsTo("net.fetch").filter((c) => (c.params as { url: string }).url.endsWith("/Mcp"));
  assert.ok(searches.length >= 1);
  assert.equal(counters.byHash, 2, "the dead hash, then the good one");
  assert.ok(!fetchedUrls(host).some((u) => u.includes("MetadataProxy") || u.includes("igdb.com/v4")));
  // The listing: Hasheous' description (Markdown), its logo as the art, the source note.
  const tree = s.tree;
  assert.equal(byKey(tree, "header-source")!.text, "via Hasheous");
  assert.equal(byKey(tree, "media-art")!.src, "https://hasheous.org/api/v1/Images/ABCDEF0123456789");
  assert.equal(byKey(tree, "about-text")!.format, "markdown");
  assert.deepEqual(byKey(tree, "feat-tags")!.items, ["Action", "Metroidvania", SNES]);
  assert.equal(byKey(tree, "feat-publisher")!.value, "Nintendo");
  assert.equal(byKey(tree, "feat-released")!.value, "1994");
  // No reviews or Deck report for a game Steam doesn't sell.
  assert.equal(byKey(tree, "header-deck"), undefined);
  assert.equal(byKey(tree, "reviews-none")!.text, "No reviews available.");
  assert.ok(!fetchedUrls(host).some((u) => u.includes("ajaxappreviews") || u.includes("deckappcompat")));
  // Only the system's name left the sandbox, never the launch command or ROM path.
  assert.ok(!JSON.stringify(host.callsTo("net.fetch").map((c) => c.params)).includes("roms/snes"));
  await finish(host);
});

test("with a Hasheous key, the IGDB proxy is asked first and an edition stands for its game", async () => {
  const counters = { byHash: 0, mcp: 0, proxy: 0 };
  const world = {
    ...hasheousWorld,
    proxySearch: {
      19: {
        "Super Metroid": [
          { Id: 5555, Name: "Super Metroid: Collector's Edition", VersionParent: 1103, FirstReleaseDate: "1994-03-19T00:00:00" },
          { Id: 9999, Name: "Super Metroid Redesign", Category: 5, ParentGame: 1103 },
        ],
      },
    },
    proxyGames: { 1103: { Id: 1103, Name: "Super Metroid", FirstReleaseDate: "1994-03-19T00:00:00" } },
  };
  const host = await startHost({
    settings: { nonSteamSources: true },
    secrets: { hasheousKey: HASHEOUS_APP_KEY },
    steam: { apps: [SUPER_METROID] },
    net: { routes: [storeSearchRoute({ "Super Metroid": [[1000, "Super Metroid Fan Remake"]] }), ...hasheousRoutes(world, counters)] },
  });
  const s = await host.render("gamePageSection", "store", metroidCtx);
  await until(host, () => saved(host, SNES_APPID) !== undefined);
  const rec = saved(host, SNES_APPID)!;
  assert.deepEqual([rec.provider, rec.providerId, rec.name, rec.year], ["igdb", 1103, "Super Metroid", "1994"]);
  assert.equal(counters.mcp, 0, "Hasheous' own search is not needed");
  const keyed = host.callsTo("net.fetch").filter((c) => JSON.stringify((c.params as { headers?: unknown }).headers ?? {}).includes(HASHEOUS_APP_KEY));
  assert.ok(keyed.length >= 1);
  assert.ok(keyed.every((c) => new URL((c.params as { url: string }).url).hostname === "hasheous.org"));
  await until(host, () => !!byKey(s.tree, "status") || !!byKey(s.tree, "header-source"));
  await finish(host, [HASHEOUS_APP_KEY]);
});

test("a failed Steam search is shown but never saved", async () => {
  const host = await startHost({
    settings: { nonSteamSources: true },
    steam: { apps: [SUPER_METROID] },
    net: { routes: [storeSearchRoute({}, { error: "ENET" }), ...hasheousRoutes(hasheousWorld)] },
  });
  const s = await host.render("gamePageSection", "store", metroidCtx);
  await until(host, () => !!byKey(s.tree, "short"));
  assert.equal(byKey(s.tree, "header-source")!.text, "via Hasheous");
  assert.equal(saved(host, SNES_APPID), undefined);
  await finish(host);

  // Off, the same failure leaves the game unchecked for now (not "not matched"), and still nothing is saved.
  const off = await startHost({ steam: { apps: [SUPER_METROID] }, net: { routes: [storeSearchRoute({}, { error: "ENET" })] } });
  const s2 = await off.render("gamePageSection", "store", metroidCtx);
  await until(off, () => byKey(s2.tree, "status")?.text !== "Loading…");
  assert.equal(byKey(s2.tree, "status")!.text, "Couldn't check which store page this game has (could not reach store.steampowered.com). Trying again in a minute.");
  assert.equal(saved(off, SNES_APPID), undefined);
  await finish(off);
});

test("an automatic match of an older generation is redone; a decision is not", async () => {
  const routes = [storeSearchRoute({ Hades: [[1145360, "Hades"]] }), ...steamRoutes({ appid: 1145360, details: { name: "Hades" } })];
  const host = await startHost({
    steam: { apps: [PC_GAME] },
    storage: { [`match:${PC_APPID}`]: { storeAppid: 570, name: "Dota 2", year: "2013", source: "auto", gen: 2, ts: 1 } },
    net: { routes },
  });
  const s = await host.render("gamePageSection", "store", hadesCtx);
  await until(host, () => saved(host, PC_APPID)?.gen === 3);
  assert.equal(saved(host, PC_APPID)!.storeAppid, 1145360);
  await until(host, () => !!byKey(s.tree, "short"));
  await finish(host);
});

test("a provider match made for another system is redone; with the toggle off it is kept but shown unmatched", async () => {
  const record = { provider: "hasheous", providerId: 6292, name: "Super Metroid", year: "1994", hint: "Game Boy", source: "auto", gen: 3, ts: 1 };
  const counters = { byHash: 0, mcp: 0, proxy: 0 };
  const host = await startHost({
    settings: { nonSteamSources: true },
    steam: { apps: [SUPER_METROID] },
    storage: { [`match:${SNES_APPID}`]: record },
    net: { routes: [storeSearchRoute({ "Super Metroid": [] }), ...hasheousRoutes(hasheousWorld, counters)] },
  });
  const s = await host.render("gamePageSection", "store", metroidCtx);
  await until(host, () => saved(host, SNES_APPID)?.hint === SNES);
  assert.ok(counters.mcp >= 1);
  await until(host, () => !!byKey(s.tree, "short"));
  await finish(host);

  // Off: the record stays as it is (no search), the panel says not matched; on again, it is back.
  const kept = { ...record, hint: SNES };
  const h2 = await startHost({
    steam: { apps: [SUPER_METROID] },
    storage: { [`match:${SNES_APPID}`]: kept },
    net: { routes: [storeSearchRoute({ "Super Metroid": [] }), ...hasheousRoutes(hasheousWorld)] },
  });
  const s2 = await h2.render("gamePageSection", "store", metroidCtx);
  await until(h2, () => byKey(s2.tree, "status")?.tone === "neutral");
  assert.deepEqual(saved(h2, SNES_APPID), kept);
  assert.ok(!fetchedUrls(h2).some((u) => WHEN_HOSTS.test(u)));
  await h2.setSetting("nonSteamSources", true);
  await until(h2, () => byKey(s2.tree, "header-source")?.text === "via Hasheous");
  assert.ok(!fetchedUrls(h2).some((u) => u.includes("storesearch")), "the kept match is used, not searched again");
  await finish(h2);
});

test("the ROM hash walk is bounded: at most 24 lookups for one game", async () => {
  const many: HasheousGame[] = Array.from({ length: 10 }, (_, g) => ({
    name: "Super Metroid",
    platform: SNES,
    roms: Array.from({ length: 10 }, (_, r) => ({ sha1: `MISS${g}x${r}`, md5: `MD5${g}x${r}`, crc: `CRC${g}x${r}` })),
  }));
  const counters = { byHash: 0, mcp: 0, proxy: 0 };
  const host = await startHost({
    settings: { nonSteamSources: true },
    steam: { apps: [SUPER_METROID] },
    net: { routes: [storeSearchRoute({ "Super Metroid": [] }), ...hasheousRoutes({ search: { "Super Metroid": many } }, counters)] },
  });
  const s = await host.render("gamePageSection", "store", metroidCtx);
  await until(host, () => byKey(s.tree, "status")?.tone === "neutral", 20000);
  assert.equal(counters.byHash, 24);
  assert.equal(saved(host, SNES_APPID), undefined);
  await finish(host);
});
