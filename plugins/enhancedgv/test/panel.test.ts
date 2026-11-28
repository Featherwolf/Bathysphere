// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// The per-game page in Bathysphere Home (S20, M5) and the prefetch on a game page (B4).
import assert from "node:assert/strict";
import { test } from "node:test";
import { steamRoutes } from "./fixtures/steam.js";
import { byKey, fetchedUrls, finish, startHost, until } from "./helpers.js";

const routes = () => [...steamRoutes({ appid: 570 }), ...steamRoutes({ appid: 440, details: { name: "Team Fortress 2" } })];

test("the page follows the game on screen in Steam", async () => {
  const host = await startHost({ net: { routes: routes() } });
  await host.openGamePage(570);
  const p = await host.render("panel", "game");
  await until(host, () => !!byKey(p.tree, "short"));
  assert.equal(p.tree.title, "Dota 2");
  assert.ok(byKey(p.tree, "this-game"));
  assert.equal(byKey(p.tree, "store")!.title, "Store");
  assert.equal(byKey(p.tree, "pick-again"), undefined);
  await host.openGamePage(440);
  await until(host, () => p.tree.title === "Team Fortress 2" && !!byKey(p.tree, "short"));
  await finish(host);
});

test("with no game on screen: recently played games to pick from; the pick stays until Back", async () => {
  const host = await startHost({ net: { routes: routes() } });
  const p = await host.render("panel", "game");
  assert.equal(byKey(p.tree, "no-game")!.type, "callout");
  const recent = byKey(p.tree, "recent-list")!.children!;
  assert.deepEqual(
    recent.map((n) => n.key),
    ["recent-570", "recent-440"],
  );
  assert.equal(recent[0]!.date, 1_700_000_000);
  assert.equal(recent[0]!.description, "{}");
  await p.click({ key: "recent-570" });
  await until(host, () => p.tree.title === "Dota 2" && !!byKey(p.tree, "short"));
  assert.ok(byKey(p.tree, "pick-again"));
  await p.click({ key: "pick-again" });
  await until(host, () => !!byKey(p.tree, "no-game"));
  await finish(host);
});

test("opening a game page in Steam starts its store fetch before any view asks", async () => {
  const host = await startHost({ net: { routes: routes() } });
  await host.openGamePage(570);
  await until(host, () => fetchedUrls(host).some((u) => u.includes("/api/appdetails?appids=570&")));
  assert.equal(host.openSurfaces.length, 0);
  // A view opened next finds the data already there.
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "short"));
  assert.equal(fetchedUrls(host).filter((u) => u.includes("/api/appdetails")).length, 1);
  await finish(host);
});
