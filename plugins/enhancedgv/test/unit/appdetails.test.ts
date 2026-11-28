// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// appdetails is read by its contents, not its key (port of scripts/check_appdetails_parse.py), and
// the trailer ladder, AVIF rewrite and size cut (D1, D2, S9, X6).
import assert from "node:assert/strict";
import { test } from "node:test";
import { appDetailsFromReply, NO_STORE_PAGE, normalizeAppDetails, pickEnvelope, rewriteAvif } from "../../src/steam/appdetails.js";
import { deriveMovie, galleryItems } from "../../src/steam/media.js";
import { fitHtml } from "../../src/util/richText.js";
import { utf8Length } from "../../src/util/text.js";

const GOOD = { success: true, data: { steam_appid: 275850, name: "No Man's Sky" } };
const other = { success: true, data: { steam_appid: 999, name: "Somebody Else's Game" } };

test("the envelope is found however Steam keys it", () => {
  assert.equal(pickEnvelope({ "275850": GOOD }, 275850), GOOD);
  assert.equal(pickEnvelope({ "3380990": GOOD }, 275850), GOOD);
  assert.equal(pickEnvelope({ "3380990": GOOD }, "275850"), GOOD);
  assert.equal(pickEnvelope({ "1": { success: true, data: { steam_appid: 111 } }, "3380990": GOOD }, 275850), GOOD);
});

test("never at the cost of showing the wrong game; genuine failures stay failures", () => {
  assert.equal(pickEnvelope({ "999": other }, 275850), undefined);
  assert.equal(pickEnvelope({ "1": other, "2": other }, 275850), undefined);
  const dlc = { success: true, data: { steam_appid: 3380990, name: "A DLC" } };
  assert.equal(pickEnvelope({ "275850": dlc, "3380990": GOOD }, 275850), GOOD);
  assert.equal(pickEnvelope({ "275850": { success: false }, "3380990": GOOD }, 275850), GOOD);
  const dead = { success: false };
  assert.equal(pickEnvelope({ "1070560": dead }, 1070560), dead);
  assert.equal(pickEnvelope({ "999": dead }, 1070560), dead);
  for (const bad of [null, [], "", {}, { "1": null }, { "1": "x" }, { "1": { success: true, data: null } }, { "1": { success: true, data: [] } }]) {
    assert.doesNotThrow(() => pickEnvelope(bad, 275850));
  }
});

test("the reply as a result, with each failure's message and whether a retry can fix it", () => {
  const ok = appDetailsFromReply({ "3380990": GOOD }, 275850);
  assert.ok(ok.ok && ok.name === "No Man's Sky");
  const dead = appDetailsFromReply({ "1070560": { success: false } }, 1070560);
  assert.ok(!dead.ok && dead.error === NO_STORE_PAGE && dead.transient === false);
  const wrong = appDetailsFromReply({ "999": other }, 275850);
  assert.ok(!wrong.ok && wrong.error.includes("no entry") && wrong.transient);
  const redirected = appDetailsFromReply({ "100": { success: true, data: { steam_appid: 80, name: "Counter-Strike: Condition Zero" } } }, 100);
  assert.ok(redirected.ok && redirected.name === "Counter-Strike: Condition Zero");
  for (const empty of [null, {}, []]) {
    const r = appDetailsFromReply(empty, 275850);
    assert.ok(!r.ok && r.error.includes("empty or unreadable reply") && r.transient);
  }
  const noData = appDetailsFromReply({ "275850": { success: true, data: null } }, 275850);
  assert.ok(!noData.ok && noData.error === "no store data");
});

test("trailers: legacy keys, then VP9 before H.264 by movie id, Steam's CDN only, at most 8", () => {
  const m = deriveMovie({ id: 42, name: "Trailer", thumbnail: "https://shared.akamai.steamstatic.com/t.jpg", dash_av1: "https://video.akamai.steamstatic.com/42/dash_av1.mpd", dash_h264: "https://evil.example/h264.mpd" })!;
  assert.equal(m.sources.length, 8);
  assert.deepEqual(m.sources[0], { url: "https://video.akamai.steamstatic.com/store_trailers/42/movie480_vp9.webm", type: "video/webm" });
  assert.equal(m.sources[3]!.type, "video/mp4");
  assert.equal(m.dash, "https://video.akamai.steamstatic.com/42/dash_av1.mpd");
  const legacy = deriveMovie({ id: 7, mp4: { "480": "https://cdn.akamai.steamstatic.com/legacy480.mp4", max: "https://evil.example/max.mp4" } })!;
  assert.equal(legacy.sources[0]!.url, "https://cdn.akamai.steamstatic.com/legacy480.mp4");
  assert.ok(legacy.sources.length <= 8 && legacy.sources.every((s) => s.url.includes("steamstatic.com")));
  assert.equal(deriveMovie({ name: "nothing" }), undefined);
  const dashOnly = deriveMovie({ dash_h264: "https://video.akamai.steamstatic.com/1/dash_h264.mpd" })!;
  assert.equal(dashOnly.sources.length, 0);
});

test("the gallery: trailers first, posters never missing, at most 64 items", () => {
  const shots = Array.from({ length: 80 }, (_, i) => ({ id: i, path_thumbnail: `https://shared.akamai.steamstatic.com/s${i}.jpg`, path_full: `https://shared.akamai.steamstatic.com/f${i}.jpg` }));
  const d = normalizeAppDetails({
    name: "G",
    header_image: "https://shared.akamai.steamstatic.com/header.jpg",
    movies: [{ id: 1, name: "No thumb" }, { id: 2, name: "Thumb", thumbnail: "https://shared.akamai.steamstatic.com/m2.jpg" }],
    screenshots: shots,
  });
  const items = galleryItems(d);
  assert.equal(items.length, 64);
  assert.equal(items[0]!.kind, "video");
  assert.equal(items[0]!.kind === "video" && items[0]!.poster, "https://shared.akamai.steamstatic.com/header.jpg");
  assert.equal(items[1]!.kind === "video" && items[1]!.poster, "https://shared.akamai.steamstatic.com/m2.jpg");
  assert.equal(new Set(items.map((i) => i.key)).size, 64);
});

test("store images lose .avif (not posters); descriptions are cut at a tag boundary under 256 KiB", () => {
  const html = '<p>x</p><img src="https://shared.akamai.steamstatic.com/a/b.avif?t=1"><img src="https://shared.akamai.steamstatic.com/a/c.poster.avif"><img src="https://other.example/d.avif">';
  const out = rewriteAvif(html);
  assert.ok(out.includes('src="https://shared.akamai.steamstatic.com/a/b?t=1"'));
  assert.ok(out.includes("c.poster.avif"));
  assert.ok(out.includes("other.example/d.avif"));
  const big = "<p>" + "é".repeat(200_000) + "</p><p>tail</p>";
  const cut = fitHtml(big);
  assert.ok(utf8Length(cut) <= 256 * 1024);
  assert.ok(cut.endsWith(">"));
  const d = normalizeAppDetails({ short_description: "Rock &amp; roll &quot;now&quot;", metacritic: { score: 80, url: "http://www.metacritic.com/x" }, is_free: true });
  assert.equal(d.shortDescription, 'Rock & roll "now"');
  assert.deepEqual(d.metacritic, { score: 80, url: "" });
  assert.deepEqual(d.price, { final: "Free To Play", discount: 0 });
});
