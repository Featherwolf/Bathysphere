// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Steam news BBCode renders as its author wrote it, and stays inert (port of scripts/check_remote_content.py) (D4).
import assert from "node:assert/strict";
import { test } from "node:test";
import { bbcodeToHtml } from "../../src/steam/bbcode.js";
import { newsItemOf } from "../../src/steam/news.js";

const news = (contents: string, feedType = 1): string => newsItemOf({ gid: "1", title: "t", contents, feed_type: feedType, url: "" }).html;

test("Steam's current BBCode renders as written", () => {
  let h = news("[p]First.[/p][p]Second.[/p]");
  assert.equal(h.split("<p>").length - 1, 2);
  assert.ok(!h.includes("[p]"));
  h = news("[list][*][p]Fixed a crash[/p][/*][*][p]Fixed a typo[/p][/*][/list]");
  assert.ok(!h.includes("[/*]"));
  assert.equal(h.split("<li>").length - 1, 2);
  h = news('[p][img src="{STEAM_CLAN_IMAGE}/44156989/abc.jpg"][/img][/p]');
  assert.ok(h.includes('<img src="https://clan.akamai.steamstatic.com/images/44156989/abc.jpg"'), h);
  h = news('[url="https://store.steampowered.com/app/553850/"]Store page[/url]');
  assert.ok(h.includes('href="https://store.steampowered.com/app/553850/"'), h);
  h = news("[p][Xbox only] Fixed trees rendering incorrectly[/p]");
  assert.ok(h.includes("[Xbox only] Fixed trees"), h);
  h = news("[p]\\[PC] Reduced hitching[/p]");
  assert.ok(h.includes("&#91;PC] Reduced hitching") && !h.includes("\\"), h);
  h = news("[p]\n[b]Hi[/b][/p]\n[p]There[/p]");
  assert.ok(!h.includes("<br>"), h);
  h = news("Line one\nLine two");
  assert.ok(h.includes("<br>"));
  h = news('An update<br/><ul style="padding-bottom: 0px;"><li>Fixed cp_wildcat</li></ul>', 0);
  assert.ok(!h.includes("&lt;") && h.includes("<li>"), "Valve's HTML notes pass as HTML");
  h = news("[previewyoutube=abc;full][/previewyoutube][spoiler]x[/spoiler][h1]Head[/h1]");
  assert.ok(!h.includes("previewyoutube") && !h.includes("[spoiler]") && h.includes("<h3>Head</h3>"), h);
});

test("text and attribute values are escaped; only http(s) links and images survive", () => {
  const HOSTILE = [
    '[img src="javascript:alert(1)"][/img]',
    '[img src="https://x/a.png" onerror="alert(1)"][/img]',
    '[url="javascript:alert(1)"]x[/url]',
    '[url="https://a.com/" onclick="x"]y[/url]',
    '[img]https://x/p.png" onerror="alert(1)[/img]',
    "[p onmouseover=alert(1)]t[/p]",
    '[url="&#106;avascript:alert(1)"]q[/url]',
    "<img src=x onerror=alert(1)>",
    '<a href="javascript:alert(1)">a</a>',
    "[url=data:text/html,<script>alert(1)</script>]z[/url]",
  ];
  for (const raw of HOSTILE) {
    const h = bbcodeToHtml(raw);
    // Attribute values are always double-quoted: blank them so only attribute names are left to read.
    const names = h.replace(/"[^"]*"/g, '""');
    assert.ok(!/<[^>]*\son\w+=/i.test(names), `${raw}: no live event handler (${h})`);
    assert.ok(!/(href|src)="\s*(javascript|data|vbscript):/i.test(h), `${raw}: no script URL (${h})`);
    assert.ok(!h.includes("<script"), raw);
  }
  assert.ok(bbcodeToHtml('[url="https://a.com/" onclick="x"]y[/url]').startsWith('<a href="https://a.com/">'));
});
