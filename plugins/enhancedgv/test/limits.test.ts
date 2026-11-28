// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Replies of any size or shape stay within the SPEC §6.2/§6.3 tree limits: rich text within one
// document's nodes, images and clips, strings within 4 KiB, numbers in range, media URLs without a
// port. A tree over a limit is refused whole (an error card, or a pushed tree dropped while the
// view stays on its loading skeleton), so each case here must end with the panel drawn.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { FakeHost, NetRoute, WireNode } from "../../../packages/fake-host/dist/index.js";
import { hasheousObject, SNES_APPID, storeSearchRoute, SUPER_METROID } from "./fixtures/nonsteam.js";
import { appdetailsReply, CDN, newsReply, reviewObj, reviewsReply, steamRoutes } from "./fixtures/steam.js";
import { byKey, finish, nodes, startHost, until } from "./helpers.js";

const REVIEWS = /\/ajaxappreviews\/570\?/;
const NEWS = /\/ISteamNews\/GetNewsForApp\/v2\/\?/;
const DECK = /\/saleaction\/ajaxgetdeckappcompatibilityreport\?/;
const DETAILS = /\/api\/appdetails\?appids=570&/;
const json = (body: unknown): NetRoute["response"] => ({ status: 200, body: body as never });
const LONG = "x".repeat(5000);
const MAX_STRING = 4096;

/**
 * A rough model of the document hostd parses from rich text (SPEC §6.4), written independently of
 * the plugin: a node per kept block or inline element and per text run, the images and the clips.
 */
function htmlDoc(html: string): { nodes: number; images: number; clips: number } {
  const count = (re: RegExp) => (html.match(re) ?? []).length;
  const elements = count(/<(?:p|br|hr|h[1-6]|ul|ol|li|blockquote|pre|table|tr|td|th|img|video|a|div)\b/gi);
  const texts = html.split(/<[^>]*>/).filter((t) => t.trim()).length;
  return { nodes: elements + texts, images: count(/<img\b/gi), clips: count(/<video\b/gi) };
}

/** BBCode hostd converts: every line break becomes a `<br>` next to a text run, every tag may be a node. */
function bbcodeDoc(text: string): { nodes: number } {
  return { nodes: 2 * (text.split("\n").length) + (text.match(/\[/g) ?? []).length };
}

function assertFitsOneDoc(doc: { nodes: number; images?: number; clips?: number }): void {
  assert.ok(doc.nodes <= 2000, `${doc.nodes} document nodes`);
  assert.ok((doc.images ?? 0) <= 50, `${doc.images} images`);
  assert.ok((doc.clips ?? 0) <= 10, `${doc.clips} clips`);
}

/** Every string in a tree within the §6.3 limit (richText html has its own). */
function assertStringsFit(tree: WireNode): void {
  const walk = (v: unknown, path: string): void => {
    if (typeof v === "string") assert.ok(Buffer.byteLength(v) <= MAX_STRING || path.endsWith(".html"), `${path} is ${Buffer.byteLength(v)} bytes`);
    else if (Array.isArray(v)) v.forEach((x, i) => walk(x, `${path}[${i}]`));
    else if (v && typeof v === "object") for (const [k, x] of Object.entries(v)) walk(x, `${path}.${k}`);
  };
  walk(tree, "tree");
}

/**
 * The section with every part settled: details drawn and no skeleton left. A pushed tree the SDK
 * refused leaves the section on its skeleton, so a broken case ends here, named by `what`.
 */
async function settledSection(routes: NetRoute[], what = ""): Promise<{ host: FakeHost; tree: () => WireNode; s: Awaited<ReturnType<FakeHost["render"]>> }> {
  const host = await startHost({ net: { routes: [...routes, ...steamRoutes({ appid: 570 })] } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  try {
    await until(host, () => !!byKey(s.tree, "header") && !nodes(s.tree).some((n) => n.type === "skeleton"));
  } catch (e) {
    throw new Error(`${what || "the section"} never settled: ${e instanceof Error ? e.message : String(e)}`);
  }
  return { host, tree: () => s.tree, s };
}

test("About: a long description with many images and clips is cut to what one document may hold", async () => {
  const img = (i: number) => `<img src="${CDN}/570/extras/pic${i}.png">`;
  const clip = (i: number) => `<video autoplay muted loop poster="${CDN}/570/extras/c${i}.poster.avif"><source src="${CDN}/570/extras/c${i}.webm" type="video/webm"></video>`;
  const about = [
    "<p>Start of the story.</p>",
    ...Array.from({ length: 60 }, (_, i) => img(i)),
    ...Array.from({ length: 15 }, (_, i) => clip(i)),
    ...Array.from({ length: 3000 }, (_, i) => `<p>Paragraph ${i} of a long store page.</p>`),
  ].join("");
  const { host, tree } = await settledSection([{ url: DETAILS, response: json(appdetailsReply(570, { about_the_game: about })) }]);
  const html = String(byKey(tree(), "about-text")!.html);
  assertFitsOneDoc(htmlDoc(html));
  assert.ok(html.startsWith("<p>Start of the story.</p>"));
  assert.equal(htmlDoc(html).images, 50, "the first 50 images stay");
  assert.equal(htmlDoc(html).clips, 10, "the first 10 clips stay");
  assert.ok(html.includes("<p>Paragraph 0 of a long store page.</p>"), "text after the media is kept");
  assert.ok(html.endsWith("<p>…</p>"), "a cut description says so");
  await finish(host);
});

test("a 1,100-line patch note fits one document when its post opens", async () => {
  const contents = Array.from({ length: 1100 }, (_, i) => `- fixed issue number ${i}`).join("\n");
  const { host, s } = await settledSection([{ url: NEWS, response: json(newsReply(570, [{ gid: "big", title: "Patch", contents, feed_type: 1, date: 1_763_000_000, feedlabel: "Community Announcements", url: "https://store.steampowered.com/news/app/570/view/2" }])) }]);
  await s.click({ key: "news-big" });
  await until(host, () => !!host.modal?.open);
  const html = String(byKey(host.modal!.tree, "detail-text")!.html);
  assertFitsOneDoc(htmlDoc(html));
  assert.ok(html.startsWith("- fixed issue number 0<br>"));
  assert.ok(byKey(host.modal!.tree, "detail-open"), "the full post stays one press away");
  await finish(host);
});

test("a review of thousands of lines fits one document in the full view", async () => {
  const art = Array.from({ length: 3000 }, (_, i) => `line ${i}`).join("\n");
  const { host, s } = await settledSection([{ url: REVIEWS, response: (req) => json(reviewsReply({ desc: "Positive", score: 7, pos: 80, neg: 20 }, new URL(req.url).searchParams.get("num_per_page") === "1" ? [] : [{ id: "art", up: true, text: art }])) as never }]);
  await s.click({ key: "review-art" });
  await until(host, () => !!host.modal?.open);
  const text = String(byKey(host.modal!.tree, "detail-text")!.html);
  assertFitsOneDoc(bbcodeDoc(text));
  assert.ok(text.startsWith("line 0\nline 1\n"));
  await finish(host);
});

/** Replies with strings, numbers, lists and URLs no tree can carry as they are. */
const HOSTILE: Array<[string, NetRoute[]]> = [
  ["an app name of 5000 chars with no media", [{ url: DETAILS, response: json(appdetailsReply(570, { name: LONG, screenshots: [], movies: [] })) }]],
  ["800 developers", [{ url: DETAILS, response: json(appdetailsReply(570, { developers: Array.from({ length: 800 }, (_, i) => `Developer ${i}`) })) }]],
  ["a release date of 5000 chars", [{ url: DETAILS, response: json(appdetailsReply(570, { release_date: { coming_soon: true, date: LONG } })) }]],
  ["a price of 5000 chars", [{ url: DETAILS, response: json(appdetailsReply(570, { price_overview: { final_formatted: LONG, discount_percent: 50 } })) }]],
  ["a trailer name of 5000 chars", [{ url: DETAILS, response: json(appdetailsReply(570, { movies: [{ id: 5, name: LONG, thumbnail: `${CDN}/570/m.jpg` }] })) }]],
  ["a screenshot URL with :443", [{ url: DETAILS, response: json(appdetailsReply(570, { screenshots: [{ id: 1, path_thumbnail: "https://shared.akamai.steamstatic.com:443/a.jpg", path_full: "https://shared.akamai.steamstatic.com:443/b.jpg" }], movies: [] })) }]],
  ["an achievements count of 1e999", [{ url: DETAILS, response: { status: 200, headers: { "content-type": "application/json" }, body: JSON.stringify(appdetailsReply(570)).replace('"achievements":{"total":0}', '"achievements":{"total":1e999}') } }]],
  ["a review score text of 5000 chars", [{ url: REVIEWS, response: json({ ...reviewsReply({ desc: "x", score: 8, pos: 90, neg: 10 }, [{ id: "r1", up: true, text: "ok" }]), query_summary: { review_score: 8, review_score_desc: LONG, total_positive: 90, total_negative: 10, total_reviews: 100 } }) }]],
  ["more positive reviews than reviews", [{ url: REVIEWS, response: json({ ...reviewsReply({ desc: "Positive", score: 8, pos: 90, neg: 10 }), query_summary: { review_score: 8, review_score_desc: "Positive", total_positive: 120, total_negative: 0, total_reviews: 100 } }) }]],
  ["a review id of 5000 chars", [{ url: REVIEWS, response: json({ ...reviewsReply({ desc: "Positive", score: 8, pos: 90, neg: 10 }), reviews: [{ ...reviewObj({ id: "1", up: true, text: "ok" }), recommendationid: "9".repeat(5000) }] }) }]],
  ["a fractional review time", [{ url: REVIEWS, response: json({ ...reviewsReply({ desc: "Positive", score: 8, pos: 90, neg: 10 }), reviews: [{ ...reviewObj({ id: "r1", up: true, text: "ok" }), timestamp_created: 1_763_000_000.5 }] }) }]],
  ["a review time past year 9999", [{ url: REVIEWS, response: json({ ...reviewsReply({ desc: "Positive", score: 8, pos: 90, neg: 10 }), reviews: [{ ...reviewObj({ id: "r1", up: true, text: "ok" }), timestamp_created: 1e13 }] }) }]],
  ["2500 Deck checks", [{ url: DECK, response: json({ success: 1, results: { resolved_category: 2, resolved_items: Array.from({ length: 2500 }, (_, i) => ({ display_type: 4, loc_token: `#A_B_Check${i}` })) } }) }]],
  ["a Deck check token of 5000 chars", [{ url: DECK, response: json({ success: 1, results: { resolved_category: 2, resolved_items: [{ display_type: 4, loc_token: `#A_${"Ab".repeat(2500)}` }] } }) }]],
  ["600 news posts", [{ url: NEWS, response: json(newsReply(570, Array.from({ length: 600 }, (_, i) => ({ gid: `g${i}`, title: `Post ${i}`, contents: "x", feed_type: 1, date: 1_763_000_000, feedlabel: "News" })))) }]],
  ["a news title, gid and feed label of 5000 chars", [{ url: NEWS, response: json(newsReply(570, [{ gid: "9".repeat(5000), title: LONG, contents: "x", feed_type: 1, date: 1_763_000_000, feedlabel: LONG }])) }]],
];

test("hostile replies: the panel is still drawn, every string within 4 KiB and every number in range", async () => {
  for (const [name, routes] of HOSTILE) {
    const { host, tree } = await settledSection(routes, name);
    const t = tree();
    assertStringsFit(t);
    for (const n of nodes(t)) {
      if (n.type === "progress") assert.ok(typeof n.value === "number" && n.value >= 0 && n.value <= 1, `${name}: progress ${String(n.value)}`);
      if (n.date !== undefined) assert.ok(Number.isInteger(n.date) && (n.date as number) >= 0 && (n.date as number) <= 253_402_300_799, `${name}: date ${String(n.date)}`);
      if (n.number !== undefined) assert.ok(Number.isFinite(n.number), `${name}: number ${String(n.number)}`);
    }
    assert.ok(nodes(t).filter((n) => n.type === "text" && String(n.key).startsWith("deck-note-")).length <= 64, `${name}: Deck checks`);
    assert.ok((byKey(t, "news-list")?.children?.length ?? 0) <= 10, `${name}: news rows`);
    for (const item of (byKey(t, "media")?.items as Array<{ thumb: string; full?: string }> | undefined) ?? []) {
      for (const u of [item.thumb, item.full]) if (u) assert.equal(new URL(u).port, "", `${name}: ${u}`);
      assert.ok(!JSON.stringify(item).includes(":443"), `${name}: a media URL keeps its port`);
    }
    await finish(host);
  }
});

test("a Hasheous listing with a 5000-char name and a logo is drawn", async () => {
  const obj = hasheousObject({ name: LONG, platform: "Super Nintendo Entertainment System", logo: "ABCDEF0123456789", description: "A game." });
  const host = await startHost({
    settings: { nonSteamSources: true },
    steam: { apps: [SUPER_METROID] },
    storage: { [`match:${SNES_APPID}`]: { provider: "hasheous", providerId: 6292, name: "Super Metroid", year: "1994", source: "manual", ts: 1 } },
    net: { routes: [storeSearchRoute({}), { url: /^https:\/\/hasheous\.org\/api\/v1\/DataObjects\/Game\/6292$/, response: json(obj) }] },
  });
  const s = await host.render("gamePageSection", "store", { appid: SNES_APPID, isShortcut: true, name: "Super Metroid", installed: true });
  await until(host, () => !!byKey(s.tree, "media-art"));
  assertStringsFit(s.tree);
  await finish(host);
});

test("store details larger than a reply may carry inline are read from a file", async () => {
  const description = `<p>${"A long store description. ".repeat(16_000)}</p>`;
  assert.ok(Buffer.byteLength(description) * 2 > 768 * 1024);
  const { host, tree } = await settledSection([{ url: DETAILS, response: json(appdetailsReply(570, { about_the_game: description })) }]);
  const html = String(byKey(tree(), "about-text")!.html);
  assert.ok(html.startsWith("<p>A long store description."));
  assert.ok(Buffer.byteLength(html) <= 256 * 1024);
  assert.ok(host.callsTo("net.fetch").some((c) => (c.params as { saveTo?: string }).saveTo), "the second request saved the reply to a file");
  await finish(host);
});

test("the store panel inside the Home page is drawn with the same bounds", async () => {
  const details = appdetailsReply(570, { name: LONG, developers: Array.from({ length: 800 }, (_, i) => `Developer ${i}`), screenshots: [], movies: [] });
  const host = await startHost({ net: { routes: [{ url: DETAILS, response: json(details) }, ...steamRoutes({ appid: 570 })] } });
  const p = await host.render("panel", "game", { appid: 570 });
  await until(host, () => !!byKey(p.tree, "feat-developer") && !nodes(p.tree).some((n) => n.type === "skeleton"));
  assertStringsFit(p.tree);
  assert.ok(String(byKey(p.tree, "this-game-store-page")!.value).startsWith("xxx"), "the match line names the game, cut");
  await finish(host);
});
