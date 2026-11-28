// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Quick Access → This game: the rows, Change match, Detect again, Leave unmatched, and every open
// view of the game following the change (M5, M6, S3).
import assert from "node:assert/strict";
import { test } from "node:test";
import { hasheousRoutes, SNES_APPID, storeSearchRoute, SUPER_METROID, SUPER_METROID_OBJECT } from "./fixtures/nonsteam.js";
import { steamRoutes } from "./fixtures/steam.js";
import { byKey, finish, nodes, startHost, until } from "./helpers.js";

const SNES = "Super Nintendo Entertainment System";
const ctx = { appid: SNES_APPID, isShortcut: true, name: "Super Metroid", installed: true };
const routes = () => [
  storeSearchRoute({ "Super Metroid": [] }),
  ...steamRoutes({ appid: 730, details: { name: "Counter-Strike 2", release_date: { coming_soon: false, date: "21 Aug, 2012" } } }),
  ...steamRoutes({ appid: 570 }),
  ...hasheousRoutes({ objects: { 6292: SUPER_METROID_OBJECT } }),
];

test("This game: the shortcut, its system and its store page; a typed match is saved and every view follows", async () => {
  const host = await startHost({ steam: { apps: [SUPER_METROID], gamePage: SNES_APPID }, net: { routes: routes() } });
  const section = await host.render("gamePageSection", "store", ctx);
  const qam = await host.render("quickAccessTab", "qam", { appid: SNES_APPID });
  await until(host, () => byKey(qam.tree, "this-game-store-page")?.value === "Not matched");
  assert.equal(byKey(qam.tree, "this-game-shortcut")!.value, "Super Metroid");
  assert.equal(byKey(qam.tree, "this-game-system")!.value, SNES);
  assert.equal(byKey(qam.tree, "match")!.collapsible, true);
  assert.equal(byKey(qam.tree, "match-save")!.disabled, true, "nothing typed yet");
  await until(host, () => byKey(section.tree, "status")?.tone === "neutral");

  await qam.change({ key: "match-input" }, "730");
  await until(host, () => byKey(qam.tree, "match-save")?.disabled === false);
  await qam.click({ key: "match-save" });
  await until(host, () => byKey(qam.tree, "match-msg")?.text === "Matched to Counter-Strike 2 (2012)");
  assert.deepEqual(
    (({ storeAppid, source, name, year }) => ({ storeAppid, source, name, year }))(host.state.storage.get(`match:${SNES_APPID}`) as Record<string, unknown>),
    { storeAppid: 730, source: "manual", name: "Counter-Strike 2", year: "2012" },
  );
  await until(host, () => byKey(qam.tree, "this-game-store-page")?.value === "Counter-Strike 2 (2012) · set by you");
  assert.equal(byKey(qam.tree, "match-input")!.value, "730");
  // The game-page section, open meanwhile, re-resolved on its own.
  await until(host, () => !!byKey(section.tree, "short"));

  // A store link, submitted from the keyboard.
  await qam.submit({ key: "match-input" }, "https://store.steampowered.com/app/570/Dota_2/");
  await until(host, () => byKey(qam.tree, "match-msg")?.text === "Matched to Dota 2 (2013)");
  assert.equal((host.state.storage.get(`match:${SNES_APPID}`) as { storeAppid: number }).storeAppid, 570);
  await finish(host);
});

test("igdb: and hasheous: references need non-Steam sources; with them on, a Hasheous id is looked up", async () => {
  const host = await startHost({ steam: { apps: [SUPER_METROID] }, net: { routes: routes() } });
  const qam = await host.render("quickAccessTab", "qam", { appid: SNES_APPID });
  await until(host, () => !!byKey(qam.tree, "match-input"));
  for (const ref of ["igdb:1103", "hasheous:6292"]) {
    await qam.submit({ key: "match-input" }, ref);
    await until(host, () => byKey(qam.tree, "match-msg")?.text === "Turn on Non-Steam games first.");
    await qam.submit({ key: "match-input" }, "nonsense");
    await until(host, () => byKey(qam.tree, "match-msg")?.text === "Enter a Steam app ID or URL, or igdb:<id> / hasheous:<id>.");
  }
  await qam.submit({ key: "match-input" }, "igdb:1103");
  await until(host, () => byKey(qam.tree, "match-msg")?.text === "Turn on Non-Steam games first.");
  assert.equal(host.state.storage.get(`match:${SNES_APPID}`), undefined);

  await host.setSetting("nonSteamSources", true);
  await qam.submit({ key: "match-input" }, "igdb:1103");
  await until(host, () => byKey(qam.tree, "match-msg")?.text === "IGDB credentials not set.");
  await qam.submit({ key: "match-input" }, "hasheous:6292");
  await until(host, () => byKey(qam.tree, "match-msg")?.text === "Matched to Super Metroid (1994) · via Hasheous");
  const rec = host.state.storage.get(`match:${SNES_APPID}`) as Record<string, unknown>;
  assert.deepEqual([rec.provider, rec.providerId, rec.source], ["hasheous", 6292, "manual"]);
  await until(host, () => byKey(qam.tree, "this-game-store-page")?.value === "Super Metroid (1994) · via Hasheous");
  await finish(host);
});

test("Detect again forgets the match; Leave unmatched empties the store panel until detected again", async () => {
  const host = await startHost({
    steam: { apps: [SUPER_METROID] },
    storage: { [`match:${SNES_APPID}`]: { storeAppid: 570, name: "Dota 2", year: "2013", source: "manual", ts: 1 } },
    net: { routes: routes() },
  });
  const section = await host.render("gamePageSection", "store", ctx);
  const qam = await host.render("quickAccessTab", "qam", { appid: SNES_APPID });
  await until(host, () => !!byKey(section.tree, "short"));

  await qam.click({ key: "match-blank" });
  await until(host, () => (host.state.storage.get(`match:${SNES_APPID}`) as { source?: string } | undefined)?.source === "cleared");
  await until(host, () => (section.tree.children ?? []).length === 0);
  assert.equal(section.tree.type, "panel");
  assert.ok(nodes(qam.tree).some((n) => n.key === "match-msg"));
  await until(host, () => byKey(qam.tree, "this-game-store-page")?.value === "Not matched");

  await qam.click({ key: "match-detect" });
  await until(host, () => !host.state.storage.has(`match:${SNES_APPID}`));
  // Automatic matching ran again: no Steam title, so not matched (and nothing to save).
  await until(host, () => byKey(section.tree, "status")?.tone === "neutral");
  await finish(host);
});
