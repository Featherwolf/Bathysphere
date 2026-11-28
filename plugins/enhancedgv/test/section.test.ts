// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// The game-page section: loading placeholder, the full store panel, the two-stage paint, and the
// store language following the Steam client (S2, S4-S11, S17, D1, D5, D14, C2, I1).
import assert from "node:assert/strict";
import { test } from "node:test";
import { steamRoutes } from "./fixtures/steam.js";
import { byKey, fetchedUrls, finish, nodes, startHost, text, until } from "./helpers.js";

test("a Steam game: a loading placeholder that is a focus stop, then the whole store panel", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  const first = s.tree;
  assert.equal(first.type, "panel");
  assert.equal(first.title, "Store");
  const status = byKey(first, "status")!;
  assert.equal(status.type, "callout");
  assert.equal(status.focusStop, true);
  assert.deepEqual(
    nodes(first).filter((n) => n.type === "skeleton").map((n) => n.shape),
    ["hero", "strip", "lines", "bars"],
  );

  await until(host, () => !!byKey(s.tree, "news") && !text(s.tree).includes("…"));
  const tree = s.tree;
  // Header row: Steam's review summary and the Deck badge.
  const header = byKey(tree, "header")!;
  assert.match(text(header), /Very Positive/);
  const badge = byKey(tree, "header-deck")!;
  assert.equal(badge.type, "badge");
  assert.equal(badge.tone, "good");
  assert.equal(badge.icon, "deck-verified");
  assert.equal(badge.text, "Deck: Verified");
  // "What's this game about?" is plain text with Steam's entities decoded, and a readable stop.
  const short = byKey(tree, "short")!;
  assert.equal(short.title, "What's this game about?");
  assert.equal(short.focusStop, true);
  assert.match(String(short.text), /"Dota heroes"/);
  // The gallery: the trailer first, then the screenshots.
  const gallery = byKey(tree, "media")!;
  const items = gallery.items as Array<{ kind: string; key: string; sources?: Array<{ url: string; type?: string }> }>;
  assert.deepEqual(
    items.map((i) => i.kind),
    ["video", "image", "image"],
  );
  assert.match(items[0]!.sources![0]!.url, /movie480_vp9\.webm$/);
  assert.equal(items[0]!.sources![0]!.type, "video/webm");
  // Sections in the original's order; only About starts open.
  const sections = nodes(tree).filter((n) => n.type === "section" && n.collapsible);
  assert.deepEqual(
    sections.map((n) => [n.key, n.defaultOpen]),
    [
      ["about", true],
      ["features", false],
      ["deck", false],
      ["reviews", false],
      ["news", false],
    ],
  );
  assert.equal(byKey(tree, "deck")!.subtitle, "Verified");
  assert.equal(byKey(tree, "reviews")!.subtitle, "Very Positive");
  assert.equal(byKey(tree, "news")!.subtitle, "2");
  assert.equal(byKey(tree, "about-text")!.type, "richText");

  const urls = fetchedUrls(host);
  const details = urls.find((u) => u.includes("/api/appdetails"))!;
  assert.match(details, /appids=570&l=english&cc=us$/);
  assert.ok(urls.some((u) => u.includes("ajaxgetdeckappcompatibilityreport") && u.includes("nAppID=570")));
  await finish(host);
});

test("store details paint first; late reviews and news show a skeleton, then their content", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, delays: { reviews: 700, news: 700 } }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "short"));
  assert.equal(byKey(s.tree, "reviews")!.subtitle, "…");
  assert.equal(byKey(s.tree, "news")!.subtitle, "…");
  assert.equal(byKey(s.tree, "reviews-loading")!.type, "skeleton");
  assert.equal(byKey(s.tree, "news-loading")!.type, "skeleton");
  await until(host, () => byKey(s.tree, "reviews")?.subtitle === "Very Positive" && byKey(s.tree, "news")?.subtitle === "2");
  assert.equal(byKey(s.tree, "reviews-loading"), undefined);
  assert.ok(byKey(s.tree, "review-r1"));
  await finish(host);
});

test("a Brazilian Steam client gets Brazilian store content and a Portuguese panel", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } }, { locale: "pt-BR", steamLanguage: "brazilian" });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  assert.equal(byKey(s.tree, "status")!.text, "Carregando…");
  await until(host, () => !!byKey(s.tree, "news") && !text(s.tree).includes("…"));
  assert.equal(s.tree.title, "Loja");
  assert.equal(byKey(s.tree, "about")!.title, "Sobre este jogo");
  assert.equal(byKey(s.tree, "header-deck")!.text, "Deck: Verificado");
  const details = fetchedUrls(host).find((u) => u.includes("/api/appdetails"))!;
  assert.match(details, /l=brazilian&cc=br$/);
  // The reviews list asks in Brazilian, and the "<Language> Reviews" row names it in Portuguese.
  assert.ok(fetchedUrls(host).some((u) => u.includes("language=brazilian")));
  assert.match(text(byKey(s.tree, "reviews-lang")), /Avaliações em Português \(Brasil\)/);
  await finish(host);
});

test("an explicit UI language overrides the automatic one", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) }, settings: { uiLanguage: "en" } }, { locale: "pt-BR", steamLanguage: "brazilian" });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  assert.equal(s.tree.title, "Store");
  await host.setSetting("uiLanguage", "pt-BR");
  await until(host, () => s.tree.title === "Loja");
  await finish(host);
});
