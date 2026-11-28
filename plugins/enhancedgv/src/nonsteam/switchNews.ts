// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Update history of Switch games from perfectly-nintendo.com, which keeps one hand-written "all the
 * updates" article per game. The site has no API, so its search page and the article are scraped:
 * only the newest three releases' changes are kept, under their version headings, with a link to
 * the full article. Pages can be several MiB and their markup is not trusted: every scan below reads
 * each stretch of the page a bounded number of times (no pattern that rescans to the end from each
 * tag, which a page of unclosed tags turns into hours), and yields to the runtime every 64 KiB so
 * the sandbox's 2 s watchdog never trips.
 */
import { cached, type Result } from "../cache/cached.js";
import type { News, NewsItem } from "../model/types.js";
import { fetchPinnedPage } from "../net/pinned.js";
import { isNews } from "../steam/news.js";
import { Yielder } from "../util/async.js";
import { labelOf } from "../util/bounds.js";
import { fitHtml, MAX_RICH_TEXT_BYTES } from "../util/richText.js";
import { escapeText, nintendoSlug, stripTags, unescapeHtml } from "../util/text.js";
import { httpsUrl, pinnedUrl } from "../util/url.js";

export const PN_HOSTS: ReadonlySet<string> = new Set(["www.perfectly-nintendo.com", "perfectly-nintendo.com"]);
const PN_BASE = "https://www.perfectly-nintendo.com";
export const PN_MAX_RELEASES = 3;
/** The site's edge drops about 30% of handshakes, then answers the next try. */
export const PN_RETRY = { attempts: 3, delayMs: 2000 };

/** Every "all the updates" article URL carries this segment (sometimes with a version tail). */
const UPDATES_URL_RE = /-(?:switch-)?(?:software-updates|all-the-updates)(?:-|\/|$)/;
const RESULT_OPEN = '<h2 class="cm-entry-title">';
const TITLE_OPEN = '<h1 class="cm-entry-title">';
/** The article title's text is looked for this far after its opening tag. */
const MAX_TITLE_SCAN = 4096;
/** Of one release's block, what is read: past it, the text is longer than a richText node holds anyway. */
const MAX_BLOCK_CHARS = 2 * MAX_RICH_TEXT_BYTES;
const RESULT_LINK_RE = /\s*<a href="([^"]+)" title="([^"]*)">/y;

/** Every word of our title appears in the candidate's slug, in order, gaps allowed (bundled articles). */
export function pnTitleMatches(wantWords: readonly string[], got: string): boolean {
  const gotWords = got.split("-");
  let i = 0;
  for (const w of wantWords) {
    const at = gotWords.indexOf(w, i);
    if (at < 0) return false;
    i = at + 1;
  }
  return true;
}

/** The game's update article from a search-results page, or "" (port of `_parse_pn_search`). */
export async function parsePnSearch(html: string, title: string): Promise<string> {
  const want = nintendoSlug(title);
  if (!want) return "";
  const words = want.split("-");
  const y = new Yielder();
  for (let at = html.indexOf(RESULT_OPEN); at >= 0; at = html.indexOf(RESULT_OPEN, at + RESULT_OPEN.length)) {
    await y.step(RESULT_OPEN.length + 256);
    RESULT_LINK_RE.lastIndex = at + RESULT_OPEN.length;
    const m = RESULT_LINK_RE.exec(html);
    if (!m) continue;
    const href = m[1]!;
    if (UPDATES_URL_RE.test(href) && pnTitleMatches(words, nintendoSlug(unescapeHtml(m[2]!)))) return href;
  }
  return "";
}

const isWordChar = (c: string | undefined): boolean => c !== undefined && /[A-Za-z0-9_]/.test(c);

/**
 * The end of the `<div>` opened just before `from`, found by nesting depth (port of
 * `_pn_extract_div_content`). The next `<div` and the next `</div` are each searched for again
 * only once passed, so neither search covers a stretch twice.
 */
async function divEnd(html: string, from: number, y: Yielder): Promise<number> {
  let depth = 1;
  let pos = from;
  let open = html.indexOf("<div", pos);
  let close = html.indexOf("</div", pos);
  for (;;) {
    if (close < 0 && open < 0) return html.length;
    const opening = open >= 0 && (close < 0 || open < close);
    const at = opening ? open : close;
    const nameEnd = at + (opening ? 4 : 5);
    const gt = html.indexOf(">", nameEnd);
    await y.step(Math.max(1, (gt < 0 ? html.length : gt) - pos));
    if (gt < 0) return html.length;
    pos = gt + 1;
    if (open >= 0 && open < pos) open = html.indexOf("<div", pos);
    if (close >= 0 && close < pos) close = html.indexOf("</div", pos);
    if (isWordChar(html[nameEnd])) continue; // <divider>, not <div>
    depth += opening ? 1 : -1;
    if (depth === 0) return at;
  }
}

interface Heading {
  start: number;
  end: number;
  text: string;
}

/** An `<hN` or `</hN` tag name (the digit not followed by more name). */
const HEADING_TAG = /<(\/?)h([1-6])\b/gi;

/**
 * The next release heading at or after `from`: an <hN> naming a version ("Game – Ver. 4.0.1"). One
 * forward scan over heading tags: a heading is the text between an opening tag and its closing
 * tag before any other heading opens, and one left unclosed is passed over.
 */
async function nextRelease(body: string, from: number, y: Yielder): Promise<Heading | undefined> {
  const tags = new RegExp(HEADING_TAG); // its own lastIndex: parses of two games can interleave
  tags.lastIndex = from;
  let scanned = from;
  let open: { level: string; start: number; content: number } | undefined;
  for (let m = tags.exec(body); m; m = tags.exec(body)) {
    if (m[1] !== "/") {
      const gt = body.indexOf(">", m.index);
      // No `>` from here on: no tag after this point is complete either.
      if (gt < 0) return undefined;
      open = { level: m[2]!, start: m.index, content: gt + 1 };
      tags.lastIndex = gt + 1;
    } else if (open && m[2] === open.level && body[tags.lastIndex] === ">") {
      const heading = open;
      open = undefined;
      tags.lastIndex += 1;
      const inner = body.slice(heading.content, m.index);
      await y.step(tags.lastIndex - scanned);
      scanned = tags.lastIndex;
      if (!/\bVer\./i.test(inner)) continue;
      const text = labelOf(unescapeHtml(stripTags(inner)).trim());
      // "Ver. 7.01" on its own is a sub-version inside a hotfix release, not a release.
      if (text.toLowerCase().startsWith("ver.")) continue;
      return { start: heading.start, end: tags.lastIndex, text };
    }
    await y.step(tags.lastIndex - scanned);
    scanned = tags.lastIndex;
  }
  return undefined;
}

// Attributes are `[^<>]*`, not `[^>]*`: with the latter, every `<li` of a page without a `>` would
// rescan to its end.
const PATCH_NOTES_LABEL_RE = /<li\b[^<>]*>\s*(?:<(?:strong|b)>\s*)?Patch notes\s*(?:<\/(?:strong|b)>\s*)?:?/i;
const TRAILER_LABEL_RE = /<li\b[^<>]*>\s*(?:<(?:strong|b)>\s*)?(?:Additional notes|Official website|Source)\b/gi;
const RULE_RE = /<hr\b[^<>]*>/gi;
const VISIBLE_RE = /<[^<>]+>|&nbsp;|\s/g;
const DATE_RE = /<time\b[^<>]*\bdatetime="([^"<>]{1,64})"/;

/**
 * The changes in one release block: what lies between its two metadata lists (port of
 * `_pn_release_changes`). A one-line "Patch notes: …" value is kept as a paragraph.
 */
export function releaseChanges(block: string): string {
  let start = 0;
  let inline = "";
  const label = PATCH_NOTES_LABEL_RE.exec(block);
  if (label) {
    const labelEnd = label.index + label[0].length;
    const liEnd = block.indexOf("</li>", labelEnd);
    if (liEnd >= 0) inline = stripTags(block.slice(labelEnd, liEnd)).replace(/^[ :\t\r\n]+|[ :\t\r\n]+$/g, "");
    const ulEnd = block.indexOf("</ul>", labelEnd);
    start = ulEnd >= 0 ? ulEnd + "</ul>".length : labelEnd;
  }
  let end = block.length;
  TRAILER_LABEL_RE.lastIndex = start;
  const trailer = TRAILER_LABEL_RE.exec(block);
  if (trailer) {
    const ul = block.lastIndexOf("<ul", trailer.index);
    end = ul >= start ? ul : trailer.index;
  }
  let changes = block.slice(start, end).replace(RULE_RE, "");
  if (inline) changes = `<p>${escapeText(unescapeHtml(inline))}</p>${changes}`;
  return changes;
}

export interface PnArticle {
  title: string;
  html: string;
  date: number;
}

/**
 * The newest releases' changes from an article, each under its version heading, and nothing else
 * (port of `_parse_pn_article`). An article without a recognisable release heading gives nothing.
 */
export async function parsePnArticle(html: string): Promise<PnArticle | undefined> {
  const y = new Yielder();
  const marker = '<div class="cm-entry-summary">';
  const at = html.indexOf(marker);
  if (at < 0) return undefined;
  const bodyStart = at + marker.length;
  const body = html.slice(bodyStart, await divEnd(html, bodyStart, y));
  const parts: string[] = [];
  let heading = await nextRelease(body, 0, y);
  while (heading && parts.length < PN_MAX_RELEASES) {
    const next = await nextRelease(body, heading.end, y);
    const block = body.slice(heading.end, Math.min(next ? next.start : body.length, heading.end + MAX_BLOCK_CHARS));
    const changes = releaseChanges(block);
    await y.step(block.length);
    if (changes.replace(VISIBLE_RE, "")) parts.push(`<h3>${escapeText(heading.text)}</h3>${changes}`);
    heading = next;
  }
  if (!parts.length) return undefined;
  const dateMatch = DATE_RE.exec(html);
  const ms = dateMatch ? Date.parse(dateMatch[1]!) : NaN;
  return {
    title: articleTitle(html),
    html: fitHtml(parts.join("")),
    date: Number.isFinite(ms) && ms > 0 ? Math.floor(ms / 1000) : 0,
  };
}

/** The text of the article's title heading, when it closes within a few KiB. */
function articleTitle(html: string): string {
  const at = html.indexOf(TITLE_OPEN);
  if (at < 0) return "";
  const start = at + TITLE_OPEN.length;
  const end = html.slice(start, start + MAX_TITLE_SCAN).indexOf("</h1>");
  return end < 0 ? "" : labelOf(unescapeHtml(stripTags(html.slice(start, start + end))).trim());
}

/** Search, then the article, as a one-item news list. No article: a failure (cached for an hour). */
async function lookUp(title: string): Promise<Result<News>> {
  const search = await fetchPinnedPage(`${PN_BASE}/?${new URLSearchParams({ s: title })}`, PN_HOSTS, PN_RETRY);
  const articleUrl = pinnedUrl(await parsePnSearch(search, title), PN_HOSTS);
  if (!articleUrl) return { ok: false, error: "no update article for this title", transient: false };
  const article = await parsePnArticle(await fetchPinnedPage(articleUrl, PN_HOSTS, PN_RETRY));
  if (!article) return { ok: false, error: "the update article has no release notes", transient: false };
  const item: NewsItem = {
    gid: nintendoSlug(title) || "pn-updates",
    title: article.title || labelOf(`${title}: software updates`),
    html: article.html,
    date: article.date,
    url: httpsUrl(articleUrl),
    feedlabel: "Perfectly Nintendo",
    excerpt: true,
  };
  return { ok: true, items: [item] };
}

export function fetchSwitchNews(title: string): Promise<Result<News>> {
  const slug = nintendoSlug(title);
  if (!slug) return Promise.resolve({ ok: false, error: "no title to search" });
  return cached<News>("switch_news", slug, () => lookUp(title), { accept: isNews });
}
