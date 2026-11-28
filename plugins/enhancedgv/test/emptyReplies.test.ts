// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Steam answering with nothing to give is the section's empty state, as in the original, not a
// failure to retry; only a request that failed says "Couldn't load" (main.py get_deck, get_reviews,
// get_news; DeckCompatBadge, ReviewsSection, NewsSection).
import assert from "node:assert/strict";
import { test } from "node:test";
import type { NetRoute } from "../../../packages/fake-host/dist/index.js";
import { steamRoutes } from "./fixtures/steam.js";
import { byKey, fetchedUrls, finish, startHost, until } from "./helpers.js";

const DECK = /\/saleaction\/ajaxgetdeckappcompatibilityreport\?/;
const REVIEWS = /\/ajaxappreviews\/570\?/;
const NEWS = /\/ISteamNews\/GetNewsForApp\/v2\/\?/;
const json = (body: unknown): NetRoute["response"] => ({ status: 200, body: body as never });

async function sectionWith(route: NetRoute) {
  const host = await startHost({ net: { routes: [route, ...steamRoutes({ appid: 570 })] } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  return { host, s };
}

test("a Deck report with empty results is the Unknown rating, as the original's `results or {}`", async () => {
  for (const results of [[], null]) {
    const { host, s } = await sectionWith({ url: DECK, response: json({ success: 1, results }) });
    await until(host, () => !!byKey(s.tree, "deck-badge"));
    assert.equal(byKey(s.tree, "header-deck")!.text, "Deck: Unknown");
    assert.equal(byKey(s.tree, "deck")!.subtitle, "Unknown");
    assert.equal(byKey(s.tree, "deck-failed"), undefined);
    await finish(host);
  }
});

test("no Deck report: the section says so and does not ask again", async () => {
  for (const reply of [{ success: 1 }, { success: 2 }, { success: 1, data: {} }]) {
    const { host, s } = await sectionWith({ url: DECK, response: json(reply) });
    await until(host, () => !!byKey(s.tree, "deck-none"));
    assert.equal(byKey(s.tree, "deck-none")!.text, "No Steam Deck compatibility report.");
    assert.equal(byKey(s.tree, "deck")!.subtitle, undefined);
    assert.equal(byKey(s.tree, "header-deck"), undefined);
    await s.rerender();
    await host.settle();
    assert.equal(fetchedUrls(host).filter((u) => DECK.test(u)).length, 1);
    await finish(host);
  }
});

test("no reviews: Steam's success other than 1 is 'No reviews available.'", async () => {
  const { host, s } = await sectionWith({ url: REVIEWS, response: json({ success: 2 }) });
  await until(host, () => !!byKey(s.tree, "reviews-none"));
  assert.equal(byKey(s.tree, "reviews-none")!.text, "No reviews available.");
  assert.equal(byKey(s.tree, "reviews-failed"), undefined);
  await finish(host);
});

test("no news: a reply without appnews is 'No recent updates.'", async () => {
  for (const reply of [{}, { appnews: null }]) {
    const { host, s } = await sectionWith({ url: NEWS, response: json(reply) });
    await until(host, () => !!byKey(s.tree, "news-none"));
    assert.equal(byKey(s.tree, "news-none")!.text, "No recent updates.");
    assert.equal(byKey(s.tree, "news-failed"), undefined);
    await finish(host);
  }
});

test("a request that failed still says it couldn't load", async () => {
  const { host, s } = await sectionWith({ url: DECK, error: "ENET" });
  await until(host, () => !!byKey(s.tree, "deck-failed"));
  assert.equal(byKey(s.tree, "deck-failed")!.text, "Couldn't load this section. Try again in a minute.");
  await finish(host);
});
