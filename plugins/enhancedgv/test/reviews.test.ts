// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Review scores, the language row, filter chips and the full-review modal (S12, S13, S14, D3).
import assert from "node:assert/strict";
import { test } from "node:test";
import type { NetRoute } from "../../../packages/fake-host/dist/index.js";
import { DEFAULT_REVIEWS, steamRoutes } from "./fixtures/steam.js";
import { byKey, fetchedUrls, finish, nodes, startHost, until } from "./helpers.js";

const reviewUrls = (urls: string[]) => urls.filter((u) => u.includes("/ajaxappreviews/570?")).map((u) => new URL(u).searchParams);

test("score rows: all time, the last 30 days and Steam Deck players, each with its positive share", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "reviews-all"));
  const qs = reviewUrls(fetchedUrls(host));
  const summaries = qs.filter((q) => q.get("num_per_page") === "1");
  assert.equal(summaries.length, 3);
  assert.ok(summaries.every((q) => q.get("json") === "1" && q.get("language") === "all"));
  const window = summaries.find((q) => q.get("date_range_type") === "include")!;
  assert.equal(Number(window.get("end_date")) - Number(window.get("start_date")), 30 * 86400);
  assert.ok(summaries.some((q) => q.get("playtime_type") === "deck"));
  const list = qs.find((q) => q.get("num_per_page") === "10")!;
  assert.equal(list.get("filter"), "recent");
  assert.equal(list.get("language"), "english");

  const tree = s.tree;
  const all = byKey(tree, "reviews-all")!;
  assert.equal(all.label, "All Reviews:");
  assert.equal(all.value, "Very Positive · 90% of {}");
  assert.equal(all.number, 1000);
  assert.equal(byKey(tree, "reviews-recent")!.number, 100);
  assert.equal(byKey(tree, "reviews-deck")!.number, 50);
  assert.equal(byKey(tree, "reviews-bar")!.value, 0.9);
  const counts = byKey(tree, "reviews-counts")!.children!;
  assert.deepEqual(
    counts.map((c) => [c.text, c.number]),
    [
      ["{} up", 900],
      ["{} down", 100],
    ],
  );
  // Newest first, as Steam sends them; the card shows the text without BBCode.
  const cards = nodes(tree).filter((n) => n.type === "card");
  assert.deepEqual(
    cards.map((c) => c.key),
    ["review-r1", "review-r2"],
  );
  assert.equal(byKey(tree, "review-r1-text")!.text, "Great game. Play it.");
  assert.equal(byKey(tree, "review-r1")!.tone, "good");
  assert.equal(byKey(tree, "review-r2")!.tone, "bad");
  await finish(host);
});

test("the review list falls back to English only when the user's language has none", async () => {
  const lists = { "brazilian:all:": [], "english:all:": DEFAULT_REVIEWS };
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, lists }) } }, { locale: "pt-BR", steamLanguage: "brazilian" });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "review-r1"));
  const langs = reviewUrls(fetchedUrls(host))
    .filter((q) => q.get("num_per_page") === "10")
    .map((q) => q.get("language"));
  assert.deepEqual(langs, ["brazilian", "english"]);
  // The English list is not the user's language: no "<Language> Reviews" row.
  assert.equal(byKey(s.tree, "reviews-lang"), undefined);
  await finish(host);
});

test("the language row appears only when its total differs from all reviews", async () => {
  // The list replies count 50 reviews; so does the summary here.
  const lists = { "brazilian:all:": DEFAULT_REVIEWS };
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, lists, summary: { desc: "Mostly Positive", score: 7, pos: 40, neg: 10 } }) } }, { locale: "pt-BR", steamLanguage: "brazilian" });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "review-r1"));
  assert.equal(byKey(s.tree, "reviews-lang"), undefined);
  assert.ok(!reviewUrls(fetchedUrls(host)).some((q) => q.get("language") === "english"));
  await finish(host);
});

test("a filter chip loads its newest reviews behind a skeleton; a failed one is tried again when chosen again", async () => {
  let positiveCalls = 0;
  const failingPositive: NetRoute = {
    url: /\/ajaxappreviews\/570\?.*review_type=positive/,
    response: () => (++positiveCalls === 1 ? { status: 503, body: "busy" } : { status: 200, body: { success: 1, query_summary: {}, reviews: [] } }),
  };
  const lists = { "english:all:": DEFAULT_REVIEWS, "english:negative:": [DEFAULT_REVIEWS[1]!], "english:all:deck": [DEFAULT_REVIEWS[1]!] };
  const routes = steamRoutes({ appid: 570, lists });
  const reviewsRoute = routes[1]!;
  const host = await startHost({ net: { routes: [failingPositive, { ...reviewsRoute, delayMs: 300 }, ...routes] } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "review-r1"), 12000);

  await s.change({ key: "reviews-chips" }, "negative");
  await until(host, () => !!byKey(s.tree, "reviews-chip-loading"));
  await until(host, () => !!byKey(s.tree, "review-r2") && !byKey(s.tree, "review-r1"));
  assert.equal(byKey(s.tree, "reviews-chips")!.value, "negative");
  assert.ok(reviewUrls(fetchedUrls(host)).some((q) => q.get("review_type") === "negative" && q.get("filter") === "recent"));

  await s.change({ key: "reviews-chips" }, "deck");
  await until(host, () => byKey(s.tree, "reviews-chips")?.value === "deck" && !!byKey(s.tree, "review-r2"));
  assert.ok(reviewUrls(fetchedUrls(host)).some((q) => q.get("playtime_type") === "deck" && q.get("review_type") === "all" && q.get("num_per_page") === "10"));

  await s.change({ key: "reviews-chips" }, "positive");
  await until(host, () => !!byKey(s.tree, "reviews-chip-failed"));
  await s.change({ key: "reviews-chips" }, "all");
  await until(host, () => !!byKey(s.tree, "review-r1"));
  await s.change({ key: "reviews-chips" }, "positive");
  await until(host, () => !!byKey(s.tree, "reviews-empty"));
  assert.equal(positiveCalls, 2);
  // Back on a chip already loaded: no new request.
  const before = fetchedUrls(host).length;
  await s.change({ key: "reviews-chips" }, "negative");
  await until(host, () => !!byKey(s.tree, "review-r2"));
  assert.equal(fetchedUrls(host).length, before);
  await finish(host);
});

test("a review card opens the full review in a modal; another card replaces it", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "review-r1"));
  assert.equal(byKey(s.tree, "review-r1")!.actionLabel, "Read full review");
  await s.click({ key: "review-r1" });
  await until(host, () => !!host.modal?.open);
  const first = host.modal!.tree;
  assert.equal(first.title, "Recommended");
  const text = byKey(first, "detail-text")!;
  assert.equal(text.type, "richText");
  assert.equal(text.format, "bbcode");
  assert.equal(text.html, "[b]Great[/b] game.\nPlay it.");
  assert.equal(byKey(first, "detail-helpful")!.number, 3);

  await s.click({ key: "review-r2" });
  await until(host, () => host.modal?.tree.title === "Not recommended");
  const meta = byKey(host.modal!.tree, "detail-meta")!;
  assert.ok(nodes(meta).some((n) => n.text === "{}h on Deck" && n.number === 2));
  assert.equal(host.callsTo("ui.modal.open").filter((c) => c.ok === false).length, 0);
  await finish(host);
});
