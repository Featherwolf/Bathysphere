// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// perfectly-nintendo.com: the right article, only the newest releases' changes (port of
// scripts/check_switch_news.py) (S16).
import assert from "node:assert/strict";
import { test } from "node:test";
import { parsePnArticle, parsePnSearch, PN_MAX_RELEASES, pnTitleMatches } from "../../src/nonsteam/switchNews.js";
import { ARTICLE, release, results } from "../fixtures/pn.js";

const base = "https://www.perfectly-nintendo.com/";

test("the search result picks this game's update article", async () => {
  const page = results(
    [base + "mario-kart-8-deluxe-review/", "Mario Kart 8 Deluxe review"],
    [base + "mario-kart-world-switch-2-all-the-updates/", "Mario Kart World: all the updates"],
    [base + "mario-kart-8-deluxe-software-updates/", "Mario Kart 8 Deluxe: all the updates"],
  );
  assert.equal(await parsePnSearch(page, "Mario Kart 8 Deluxe"), base + "mario-kart-8-deluxe-software-updates/");
  const bundle = results([base + "super-mario-galaxy-switch-software-updates/", "Super Mario Galaxy + Super Mario Galaxy 2: all the updates"]);
  assert.notEqual(await parsePnSearch(bundle, "Super Mario Galaxy 2"), "");
  const accented = results([base + "pokemon-legends-z-a-switch-software-updates/", "Pok&eacute;mon Legends: Z-A: all the updates"]);
  assert.notEqual(await parsePnSearch(accented, "Pokémon Legends: Z-A"), "");
  assert.equal(await parsePnSearch(page, "Splatoon 3"), "");
  const versioned = results([base + "donkey-kong-country-tropical-freeze-switch-software-updates-latest-ver-1-0-2/", "Donkey Kong Country: Tropical Freeze: all the updates"]);
  assert.notEqual(await parsePnSearch(versioned, "Donkey Kong Country: Tropical Freeze"), "");
  assert.ok(pnTitleMatches(["mario", "galaxy", "2"], "super-mario-galaxy-super-mario-galaxy-2-all-the-updates"));
  assert.ok(!pnTitleMatches(["galaxy", "mario"], "super-mario-galaxy"));
});

test("an article gives only its newest releases' changes, under their headings", async () => {
  const art = (await parsePnArticle(ARTICLE))!;
  assert.ok(art.title.startsWith("Game: all the updates"));
  assert.equal(art.date, Date.parse("2026-11-20T10:00:00+00:00") / 1000);
  const heads = [...art.html.matchAll(/<h3>(.*?)<\/h3>/g)].map((m) => m[1]);
  assert.deepEqual(heads, ["Game – Ver. 5.0 Hotfixes", "Game – Ver. 5.0", "Game – Ver. 4.1"]);
  assert.equal(heads.length, PN_MAX_RELEASES);
  const text = art.html.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
  for (const kept of ["Ver. 5.01", "fix 5.02", "Minor bug fixes", "hotfix notes", "big update"]) assert.ok(text.includes(kept), kept);
  for (const gone of ["In this post", "Click here", "Release date", "File size", "Patch notes", "Additional notes", "Source", "src.example", "old update", "Footer text"]) {
    assert.ok(!art.html.includes(gone), gone);
  }
  assert.equal(await parsePnArticle('<div class="cm-entry-summary"><h3>General</h3><p>x</p></div>'), undefined);
  assert.equal(await parsePnArticle("<p>no summary div</p>"), undefined);
});

test("a multi-MiB article parses in linear time", async () => {
  const filler = `<div class="cm-entry-summary">${release("Ver. 9.0", "latest")}${"<div><p>old release text</p></div>".repeat(100_000)}</div>`;
  const started = Date.now();
  const art = await parsePnArticle(filler);
  assert.ok(art && art.html.includes("latest"));
  assert.ok(Date.now() - started < 5000, "parsing took too long");
});

test("hostile article shapes parse in linear time: unclosed headings, list items, rules, divs and titles", async () => {
  const valid = release("Ver. 9.0", "latest");
  const summary = (inner: string) => `<div class="cm-entry-summary">${inner}</div>`;
  const shapes: Array<[string, string]> = [
    ["unclosed headings", summary(`${valid}${"<h2>x".repeat(40_000)}</h2>`)],
    ["an unclosed title over spaces", `${summary(valid)}<h1 class="cm-entry-title">${" ".repeat(400_000)}`],
    ["list items without an end", summary(`${valid.replace("</ul><hr />", `</ul>${"<li ".repeat(60_000)}<hr />`)}`)],
    ["rules without an end", summary(`${valid}${"<hr ".repeat(60_000)}`)],
    ["open brackets", summary(`${valid}${"<".repeat(300_000)}`)],
    ["times without an end", `${summary(valid)}${"<time ".repeat(60_000)}`],
    ["deep divs", summary(`${valid}${"<div>".repeat(60_000)}${"</div>".repeat(60_000)}`)],
    ["tags without an end", summary(`${valid}${"<h3 ".repeat(60_000)}`)],
  ];
  for (const [name, html] of shapes) {
    const started = Date.now();
    const art = await parsePnArticle(html);
    const took = Date.now() - started;
    assert.ok(took < 1500, `${name}: ${took} ms`);
    assert.ok(art?.html.includes("latest"), `${name}: the valid release is still found`);
    assert.ok(Buffer.byteLength(art!.title) <= 1024, `${name}: title`);
  }
});
