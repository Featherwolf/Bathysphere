// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Features & details and the Steam Deck section (S10, S11, X5).
import assert from "node:assert/strict";
import { test } from "node:test";
import { steamRoutes } from "./fixtures/steam.js";
import { byKey, finish, startHost, until } from "./helpers.js";

test("Features & details: pills, facts, the achievements count as a number, prices and languages", async () => {
  const details = {
    release_date: { coming_soon: true, date: "Q3 2027" },
    achievements: { total: 77 },
    price_overview: { final_formatted: "$9.99", initial_formatted: "$19.99", discount_percent: 50 },
    controller_support: "partial",
  };
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, details }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "feat-tags"));
  const tree = s.tree;
  assert.deepEqual(byKey(tree, "feat-tags")!.items, ["Action", "Free To Play", "Multi-player", "PvP"]);
  assert.equal(byKey(tree, "feat-developer")!.value, "Valve");
  assert.equal(byKey(tree, "feat-publisher")!.value, "Valve");
  assert.equal(byKey(tree, "feat-released")!.value, "Q3 2027 (Coming soon)");
  assert.equal(byKey(tree, "feat-platforms")!.value, "Windows · macOS · Linux / SteamOS");
  assert.equal(byKey(tree, "feat-controller")!.value, "Partial support");
  const ach = byKey(tree, "feat-achievements")!;
  assert.equal(ach.number, 77);
  assert.equal(ach.value, undefined);
  assert.equal(byKey(tree, "feat-price")!.value, "$9.99  (-50%)");
  const langs = byKey(tree, "feat-languages")!;
  assert.equal(langs.type, "richText");
  assert.match(String(langs.html), /Portuguese - Brazil/);
  await finish(host);
});

test("the Metacritic row opens its https page through the host", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) }, dialogs: { openUrl: [true] } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "feat-metacritic-link"));
  const row = byKey(s.tree, "feat-metacritic-link")!;
  assert.equal(row.trailing, "90");
  assert.equal(row.actionLabel, "Open");
  await s.click({ key: "feat-metacritic-link" });
  await host.settle();
  const opened = host.callsTo("ui.openUrl").map((c) => (c.params as { url: string }).url);
  assert.deepEqual(opened, ["https://www.metacritic.com/game/pc/dota-2"]);
  await finish(host);
});

test("a Metacritic link that is not plain https is shown as a score with no link", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, details: { metacritic: { score: 71, url: "http://www.metacritic.com/game/pc/dota-2" } } }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "feat-metacritic"));
  assert.equal(byKey(s.tree, "feat-metacritic-link"), undefined);
  assert.equal(byKey(s.tree, "feat-metacritic")!.value, "71");
  await finish(host);
});

test("Steam Deck: the badge, the category as the subtitle, and every check marked pass, caution or info", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, deck: 2 }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "deck-badge"));
  const tree = s.tree;
  assert.equal(byKey(tree, "deck")!.subtitle, "Playable");
  assert.equal(byKey(tree, "deck-badge")!.tone, "warn");
  assert.equal(byKey(tree, "header-deck")!.icon, "deck-playable");
  const notes = [0, 1, 2].map((i) => byKey(tree, `deck-note-${i}`)!);
  assert.deepEqual(
    notes.map((n) => [n.icon, n.tone]),
    [
      ["check", "good"],
      ["warning", "warn"],
      ["info", "neutral"],
    ],
  );
  assert.equal(notes[1]!.text, "Some in-game text is small and may be difficult to read");
  // A check Steam added after this release reads as words, not as a token.
  assert.equal(notes[2]!.text, "Some New Check Steam Added");
  await finish(host);
});

test("Steam Deck in Portuguese: the rating and the known checks are translated", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, deck: 3 }) } }, { locale: "pt-BR", steamLanguage: "brazilian" });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "deck-badge"));
  assert.equal(byKey(s.tree, "deck")!.subtitle, "Verificado");
  assert.notEqual(byKey(s.tree, "deck-note-1")!.text, "Some in-game text is small and may be difficult to read");
  await finish(host);
});
