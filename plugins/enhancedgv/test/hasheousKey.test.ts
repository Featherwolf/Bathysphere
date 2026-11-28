// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// A Hasheous application key the user enters: saved only in a valid form, sent only to
// hasheous.org, and the IGDB proxy used only with it (C7, D11, X2, X8).
import assert from "node:assert/strict";
import { test } from "node:test";
import { BrokerError } from "../../../packages/fake-host/dist/index.js";
import { HASHEOUS_APP_KEY, hasheousRoutes, SNES_APPID, storeSearchRoute, SUPER_METROID, SUPER_METROID_OBJECT, SUPER_METROID_SEARCH } from "./fixtures/nonsteam.js";
import { byKey, fetchedUrls, finish, startHost, until } from "./helpers.js";

const metroidCtx = { appid: SNES_APPID, isShortcut: true, name: "Super Metroid", installed: true };

test("the key form: an invalid key is refused, a valid one saved and never drawn again, Remove deletes it", async () => {
  const host = await startHost({ settings: { nonSteamSources: true } });
  const qam = await host.render("quickAccessTab", "qam", {});
  assert.equal(byKey(qam.tree, "hasheous-key")!.title, "Hasheous application key");
  assert.equal(byKey(qam.tree, "hasheous-key-input")!.secret, true);
  await qam.change({ key: "hasheous-key-input" }, "not a key!");
  await qam.click({ key: "hasheous-key-save" });
  await until(host, () => String(byKey(qam.tree, "non-steam-note")?.text).startsWith("That doesn't look like a Hasheous key"));
  assert.equal(host.state.secrets.has("hasheousKey"), false);

  await qam.change({ key: "hasheous-key-input" }, HASHEOUS_APP_KEY);
  await qam.click({ key: "hasheous-key-save" });
  await until(host, () => byKey(qam.tree, "non-steam-note")?.text === "Key saved.");
  assert.equal(host.state.secrets.get("hasheousKey"), HASHEOUS_APP_KEY);
  assert.equal(byKey(qam.tree, "hasheous-key-input")!.value, "");
  assert.equal(byKey(qam.tree, "hasheous-key")!.title, "Hasheous application key (saved)");
  assert.equal(byKey(qam.tree, "artwork-from")!.value, "The Hasheous IGDB proxy (your key)");
  assert.ok(!JSON.stringify(qam.tree).includes(HASHEOUS_APP_KEY));

  await qam.click({ key: "hasheous-key-remove" });
  await until(host, () => byKey(qam.tree, "non-steam-note")?.text === "Key removed, with the IGDB data fetched through it.");
  assert.equal(host.state.secrets.has("hasheousKey"), false);
  await finish(host);
});

test("a key that cannot be removed says so, and nothing is purged", async () => {
  const host = await startHost({
    settings: { nonSteamSources: true },
    secrets: { hasheousKey: HASHEOUS_APP_KEY },
    responders: {
      "secrets.delete": () => {
        throw new BrokerError("EINTERNAL", "the secret store could not be written");
      },
    },
  });
  const qam = await host.render("quickAccessTab", "qam", {});
  await qam.click({ key: "hasheous-key-remove" });
  await until(host, () => !!byKey(qam.tree, "non-steam-note"));
  assert.equal(byKey(qam.tree, "non-steam-note")!.text, "Could not remove the key: the secret store could not be written");
  assert.equal(byKey(qam.tree, "hasheous-key")!.title, "Hasheous application key (saved)");
  assert.equal(host.state.secrets.get("hasheousKey"), HASHEOUS_APP_KEY);
  await finish(host, [HASHEOUS_APP_KEY]);
});

test("with the key, IGDB data comes through the proxy: keyed requests to hasheous.org only, at most 4 company lookups", async () => {
  const counters = { byHash: 0, mcp: 0, proxy: 0 };
  const world = {
    search: { "Super Metroid": SUPER_METROID_SEARCH },
    objects: { 6292: SUPER_METROID_OBJECT },
    // The proxy's own shapes: PascalCase, list references as {"<id>": {...}}, company ids only.
    proxyGames: {
      1103: {
        Id: 1103,
        Name: "Super Metroid",
        Screenshots: { "10": { Id: 10, ImageId: "sc10" }, "11": { Id: 11, ImageId: "sc11" } },
        Cover: { Id: 1, ImageId: "co1abc" },
        Genres: { "8": { Id: 8, Name: "Platform" } },
        InvolvedCompanies: Object.fromEntries(Array.from({ length: 6 }, (_, i) => [String(i + 1), { Id: i + 1, Company: 70 + i, Developer: i < 3, Publisher: i >= 3 }])),
      },
    },
    proxyCompanies: { 70: "Nintendo R&D1", 71: "Intelligent Systems", 72: "Red Company", 73: "Nintendo", 74: "Other A", 75: "Other B" },
  };
  const host = await startHost({
    settings: { nonSteamSources: true },
    secrets: { hasheousKey: HASHEOUS_APP_KEY },
    steam: { apps: [SUPER_METROID] },
    // The match is Hasheous' (no IGDB proxy search without the system's IGDB results here).
    storage: { [`match:${SNES_APPID}`]: { provider: "hasheous", providerId: 6292, name: "Super Metroid", year: "1994", source: "manual", ts: 1 } },
    net: { routes: [storeSearchRoute({}), ...hasheousRoutes(world, counters)] },
  });
  const s = await host.render("gamePageSection", "store", metroidCtx);
  await until(host, () => !!byKey(s.tree, "media"));
  assert.equal(byKey(s.tree, "header-source")!.text, "via Hasheous + IGDB");
  const items = byKey(s.tree, "media")!.items as Array<{ full: string }>;
  assert.deepEqual(
    items.map((i) => i.full),
    ["sc10", "sc11"].map((h) => `https://images.igdb.com/igdb/image/upload/t_1080p/${h}.jpg`),
  );
  // Hasheous' baseline keeps its own publisher; IGDB fills the developers it lacks.
  assert.equal(byKey(s.tree, "feat-developer")!.value, "Nintendo R&D1, Intelligent Systems, Red Company");
  assert.equal(byKey(s.tree, "feat-publisher")!.value, "Nintendo");
  const companyCalls = fetchedUrls(host).filter((u) => u.includes("/MetadataProxy/IGDB/Company"));
  assert.equal(companyCalls.length, 4);
  for (const c of host.callsTo("net.fetch")) {
    const p = c.params as { url: string; headers?: Record<string, string> };
    const keyed = JSON.stringify(p.headers ?? {}).includes(HASHEOUS_APP_KEY);
    if (keyed) assert.equal(new URL(p.url).hostname, "hasheous.org");
    if (p.url.includes("MetadataProxy")) assert.ok(keyed, "every proxy request carries the key");
    assert.ok(!p.url.includes(HASHEOUS_APP_KEY));
  }
  await finish(host, [HASHEOUS_APP_KEY]);
});

test("without a key there is never a proxy request", async () => {
  const counters = { byHash: 0, mcp: 0, proxy: 0 };
  const host = await startHost({
    settings: { nonSteamSources: true },
    steam: { apps: [SUPER_METROID] },
    net: { routes: [storeSearchRoute({ "Super Metroid": [] }), ...hasheousRoutes({ search: { "Super Metroid": SUPER_METROID_SEARCH }, objects: { 6292: SUPER_METROID_OBJECT } }, counters)] },
  });
  const s = await host.render("gamePageSection", "store", metroidCtx);
  await until(host, () => !!byKey(s.tree, "short"));
  assert.equal(counters.proxy, 0);
  assert.equal(byKey(s.tree, "header-source")!.text, "via Hasheous");
  await finish(host);
});
