// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Pure helpers: titles, blurbs, typed references, hashes, limits, URL pins, cache and retry policy,
// the store locale and the changelog lookup (M5, D6, D14, X3, X5, X6, B1, B3, U3).
import assert from "node:assert/strict";
import { test } from "node:test";
import { freshness, safeSegment } from "../../src/cache/disk.js";
import { DATA_MAX_AGE_MS, FAILURE_RETRY_MS, partNeedsLoad } from "../../src/model/games.js";
import { needsRedo, recordToResolution, type MatchRecord } from "../../src/resolve/matches.js";
import { igdbSlug, parseAppid, parseRef } from "../../src/resolve/ref.js";
import { detectStoreLocale, localeToStoreLang } from "../../src/steam/language.js";
import { changelogSection } from "../../src/ui/patchNotes.js";
import { fnv1a64 } from "../../src/util/hash.js";
import { bbcodePreview, nintendoSlug, normTitle, safePlaceholder, summarize, truncateUtf8, unescapeHtml, utf8Length, yearFrom } from "../../src/util/text.js";
import { httpsUrl, pinnedUrl, plainUrl, steamMediaUrl } from "../../src/util/url.js";

test("titles compare with accents folded and trademark signs dropped", () => {
  assert.equal(normTitle("Pokémon™ Legends: Z-A"), "pokemon legends z a");
  assert.equal(normTitle("DOOM®"), "doom");
  assert.equal(nintendoSlug("Pokémon Brilliant Diamond / Shining Pearl"), "pokemon-brilliant-diamond-shining-pearl");
  assert.equal(yearFrom("9 Jul, 2013"), "2013");
  assert.equal(yearFrom("Coming soon"), "");
  assert.equal(unescapeHtml("&quot;Dota&quot; &amp; &#8211; &#x2014; &nbsp;&bogus;"), '"Dota" & – —  &bogus;');
});

test("a blurb ends on a sentence or a word, never mid-word", () => {
  assert.equal(summarize("Short text."), "Short text.");
  const sentences = `${"A".repeat(200)}. ${"B".repeat(100)}. ${"C".repeat(100)}.`;
  assert.equal(summarize(sentences), `${"A".repeat(200)}. ${"B".repeat(100)}.`);
  const words = Array.from({ length: 100 }, (_, i) => `word${i}`).join(" ");
  const cut = summarize(words);
  assert.ok(cut.endsWith("…"));
  assert.ok(words.startsWith(cut.slice(0, -1)));
  assert.ok(!/word\d*$/.test(cut.slice(0, -1)) || words.includes(cut.slice(0, -1) + " "));
});

test("typed references: Steam IDs and links, igdb:/hasheous: prefixes, igdb.com links", () => {
  assert.deepEqual(parseRef("730"), { provider: "steam", id: 730 });
  assert.deepEqual(parseRef("https://store.steampowered.com/app/730/CounterStrike_2/"), { provider: "steam", id: 730 });
  assert.deepEqual(parseRef("igdb:1103"), { provider: "igdb", id: 1103 });
  assert.deepEqual(parseRef("IGDB 1103"), { provider: "igdb", id: 1103 });
  assert.deepEqual(parseRef("hasheous:6292"), { provider: "hasheous", id: 6292 });
  assert.deepEqual(parseRef("https://hasheous.org/index.html?page=dataobjectdetail&type=game&id=/6292"), { provider: "hasheous", id: 6292 });
  assert.deepEqual(parseRef("https://www.igdb.com/games/super-metroid"), { provider: "igdb", id: 0 });
  assert.equal(igdbSlug("https://www.igdb.com/games/super-metroid"), "super metroid");
  assert.equal(parseRef(""), undefined);
  assert.equal(parseRef("no idea"), undefined);
  assert.equal(parseAppid("game 4000"), 4000);
  assert.equal(parseAppid("12"), 12);
  assert.equal(parseAppid("99999999999"), undefined);
});

test("FNV-1a 64 vectors and UTF-8 limits", () => {
  assert.equal(fnv1a64(""), "cbf29ce484222325");
  assert.equal(fnv1a64("a"), "af63dc4c8601ec8c");
  assert.equal(fnv1a64("foobar"), "85944171f73967e8");
  assert.notEqual(fnv1a64("ドラゴンクエストVII\nenglish\nus"), fnv1a64("ファイナルファンタジーVII\nenglish\nus"));
  const s = "ab🎮cd";
  assert.equal(truncateUtf8(s, 3), "ab");
  assert.equal(truncateUtf8(s, 6), "ab🎮");
  assert.ok(utf8Length(truncateUtf8("é".repeat(5000), 4096)) <= 4096);
  assert.equal(safePlaceholder("Fixed {} braces {}"), "Fixed { } braces { }");
  assert.equal(bbcodePreview("[b]Great[/b] game.\n[url=https://x.example]link[/url]"), "Great game. link");
});

test("URL pins refuse other hosts, http, ports, userinfo and backslash tricks", () => {
  const PN = new Set(["www.perfectly-nintendo.com", "perfectly-nintendo.com"]);
  assert.equal(pinnedUrl("https://www.perfectly-nintendo.com/a/", PN), "https://www.perfectly-nintendo.com/a/");
  for (const bad of [
    "https://evil.example/x",
    "https://www.perfectly-nintendo.com.evil.example/x",
    "http://www.perfectly-nintendo.com/x",
    "https://user@www.perfectly-nintendo.com/x",
    "https://www.perfectly-nintendo.com:8443/x",
    "https://evil.example\\@www.perfectly-nintendo.com/x",
    "/relative/path",
    "javascript:alert(1)",
  ]) {
    assert.equal(pinnedUrl(bad, PN), "", bad);
  }
  assert.equal(steamMediaUrl("https://evil.example\\.steamstatic.com/a.mpd"), "");
  assert.equal(steamMediaUrl("https://cdn.akamai.steamstatic.com/a\nb.mpd"), "");
  assert.equal(steamMediaUrl("https://media.steampowered.com/a.jpg"), "");
  assert.notEqual(steamMediaUrl("https://video.akamai.steamstatic.com/store_trailers/1/dash_av1.mpd"), "");
  assert.equal(plainUrl(" https://a.example/ "), "https://a.example/");
  assert.equal(httpsUrl("http://www.metacritic.com/x"), "");
  assert.equal(httpsUrl("https://www.metacritic.com/game/pc/dota-2"), "https://www.metacritic.com/game/pc/dota-2");
});

test("cache entries: fresh, then served stale for 7 days while refreshing; failures only briefly", () => {
  const h = 3_600_000;
  const now = 1_000 * h;
  assert.equal(freshness({ fetchedAt: now - h / 2, negative: false, data: 1 }, "reviews_sum", now), "fresh");
  assert.equal(freshness({ fetchedAt: now - 2 * h, negative: false, data: 1 }, "reviews_sum", now), "stale");
  assert.equal(freshness({ fetchedAt: now - 9 * 24 * h, negative: false, data: 1 }, "reviews_sum", now), "expired");
  assert.equal(freshness({ fetchedAt: now - 23 * h, negative: false, data: 1 }, "appdetails", now), "fresh");
  assert.equal(freshness({ fetchedAt: now - 60_000, negative: true, data: 1 }, "appdetails", now), "fresh");
  assert.equal(freshness({ fetchedAt: now - 121_000, negative: true, data: 1 }, "appdetails", now), "expired");
  assert.equal(freshness({ fetchedAt: now - 30 * 60_000, negative: true, data: 1 }, "switch_news", now), "fresh");
  assert.equal(safeSegment("../x y"), "k.._x_y");
  assert.ok(safeSegment("a".repeat(500)).length <= 120);
});

test("game parts: failures retry after a minute, good data refreshes after 30 minutes", () => {
  const now = 10_000_000;
  assert.equal(partNeedsLoad(undefined, now), true);
  assert.equal(partNeedsLoad({ status: "loading", settledAt: 0 }, now), false);
  assert.equal(partNeedsLoad({ status: "error", transient: true, settledAt: now - FAILURE_RETRY_MS + 1 }, now), false);
  assert.equal(partNeedsLoad({ status: "error", transient: true, settledAt: now - FAILURE_RETRY_MS }, now), true);
  assert.equal(partNeedsLoad({ status: "error", transient: false, settledAt: 0 }, now), false);
  assert.equal(partNeedsLoad({ status: "ok", settledAt: now - DATA_MAX_AGE_MS }, now), true);
  assert.equal(partNeedsLoad({ status: "ok", settledAt: now - DATA_MAX_AGE_MS, refreshing: true }, now), false);
  // Steam's "nothing here" is an answer like good data: looked at again after 30 minutes, not a minute.
  assert.equal(partNeedsLoad({ status: "none", empty: true, settledAt: now - FAILURE_RETRY_MS }, now), false);
  assert.equal(partNeedsLoad({ status: "none", empty: true, settledAt: now - DATA_MAX_AGE_MS }, now), true);
  assert.equal(partNeedsLoad({ status: "none", settledAt: 0 }, now), false, "a toggle that is off, or a part a listing never has");
});

test("saved matches: old automatic ones are redone, decisions never", () => {
  const auto: MatchRecord = { storeAppid: 1, name: "x", year: "", source: "auto", gen: 2, ts: 0 };
  assert.equal(needsRedo(auto, "", false), true);
  assert.equal(needsRedo({ ...auto, gen: 3 }, "", false), false);
  assert.equal(needsRedo({ ...auto, source: "manual", gen: 1 }, "", true), false);
  const prov: MatchRecord = { provider: "hasheous", providerId: 5, hint: "Game Boy", name: "x", year: "", source: "auto", gen: 3, ts: 0 };
  assert.equal(needsRedo(prov, "Nintendo Switch", true), true);
  assert.equal(needsRedo(prov, "Nintendo Switch", false), false);
  assert.equal(needsRedo(prov, "", true), false);
  assert.equal(recordToResolution(prov, false, []).status, "unmatched");
  assert.equal(recordToResolution(prov, false, []).reason, "non-Steam sources disabled");
  assert.deepEqual(recordToResolution(prov, true, []).ref, { provider: "hasheous", id: 5 });
  assert.equal(recordToResolution({ name: "", year: "", source: "cleared", ts: 0 }, true, []).reason, "cleared");
});

test("the store language follows Steam's language name, else the locale", () => {
  assert.deepEqual(detectStoreLocale("pt-BR", "brazilian"), { lang: "brazilian", cc: "br", locale: "pt-BR", source: "steamLanguage" });
  assert.deepEqual(detectStoreLocale("en", undefined), { lang: "english", cc: "us", locale: "en", source: "locale" });
  assert.equal(detectStoreLocale("xx-YY", undefined).lang, "english");
  assert.equal(localeToStoreLang("zh-Hant-TW"), "tchinese");
  assert.equal(localeToStoreLang("zh-CN"), "schinese");
  assert.equal(localeToStoreLang("pt-PT"), "portuguese");
  assert.equal(localeToStoreLang("es-MX"), "latam");
  assert.equal(localeToStoreLang("es-ES"), "spanish");
  assert.equal(localeToStoreLang("nb-NO"), "norwegian");
});

test("patch notes: the version's section, a pre-release falling back to its base version", () => {
  const log = "# Changelog\n\n## v0.22.0\n\n- Ported.\n\n## v0.21.1\n\n- Older.\n";
  assert.equal(changelogSection(log, "0.22.0"), "- Ported.");
  assert.equal(changelogSection(log, "0.22.0-beta.1"), "- Ported.");
  assert.equal(changelogSection(log, "0.21.1"), "- Older.");
  assert.equal(changelogSection(log, "9.9.9"), "");
});

test("links follow ui.openUrl's hostname rules; media URLs are sent without a port", () => {
  assert.equal(steamMediaUrl("https://shared.akamai.steamstatic.com:443/a.jpg"), "https://shared.akamai.steamstatic.com/a.jpg");
  assert.equal(steamMediaUrl("https://SHARED.akamai.steamstatic.com/a.jpg"), "https://shared.akamai.steamstatic.com/a.jpg");
  assert.equal(steamMediaUrl("https://shared.akamai.steamstatic.com/é.jpg"), "https://shared.akamai.steamstatic.com/%C3%A9.jpg");
  assert.equal(steamMediaUrl(`https://shared.akamai.steamstatic.com/${"a".repeat(2100)}.jpg`), "", "longer than 2,048 bytes");
  assert.equal(httpsUrl("https://www.metacritic.com:443/game/pc/dota-2"), "https://www.metacritic.com/game/pc/dota-2");
  for (const bad of [
    "https://www.metacritic.com./x",
    "https://exa_mple.com/x",
    `https://${"a".repeat(64)}.com/x`,
    "https://printer.local/x",
    "https://box.internal/x",
    "https://router.lan/x",
    "https://app.localhost/x",
    "https://192.168.1.1/x",
    "https://[::1]/x",
    "https://com/x",
  ]) {
    assert.equal(httpsUrl(bad), "", bad);
  }
});

test("an entry from the future is not trusted as fresh: a failure expires, good data is refreshed", () => {
  const now = 1_000 * 3_600_000;
  const later = now + 365 * 24 * 3_600_000;
  assert.equal(freshness({ fetchedAt: later, negative: true, data: 1 }, "appdetails", now), "expired");
  assert.equal(freshness({ fetchedAt: later, negative: false, data: 1 }, "appdetails", now), "stale");
  assert.equal(freshness({ fetchedAt: now + 60_000, negative: false, data: 1 }, "appdetails", now), "fresh", "a small skew is tolerated");
});
