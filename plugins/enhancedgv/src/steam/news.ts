// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** A Steam game's update history: the developer's announcements and Valve's update notes. */
import { cached, type Result } from "../cache/cached.js";
import type { News, NewsItem } from "../model/types.js";
import { getJson } from "../net/http.js";
import { keyId, labelOf, unixSeconds } from "../util/bounds.js";
import { fitHtml } from "../util/richText.js";
import { hasAll, isArrayOf, isBoolean, isNumber, isObj, isString, type Obj } from "../util/shape.js";
import { httpsUrl } from "../util/url.js";
import { bbcodeToHtml } from "./bbcode.js";

/** The posts asked for: each is a row with a handler, so a reply never gets more. */
const NEWS_COUNT = 10;

export function newsUrl(appid: number): string {
  // Unfiltered, press coverage filled the list (all ten items for Baldur's Gate 3 were articles
  // from gaming sites); these two feeds are the developer's posts and Valve's update notes.
  const q = new URLSearchParams({ appid: String(appid), count: String(NEWS_COUNT), maxlength: "0", format: "json", feeds: "steam_community_announcements,steam_updates" });
  return `https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?${q}`;
}

/** One news item; announcements are BBCode (feed_type 1), Valve's update notes HTML (feed_type 0). */
export function newsItemOf(n: Obj): NewsItem {
  const contents = typeof n.contents === "string" ? n.contents : "";
  return {
    gid: keyId(n.gid),
    title: labelOf(n.title),
    html: fitHtml(n.feed_type === 0 ? contents : bbcodeToHtml(contents)),
    date: unixSeconds(n.date),
    url: httpsUrl(n.url),
    feedlabel: labelOf(n.feedlabel),
    excerpt: false,
  };
}

/** Whether cached news has the shape the panel reads (Steam's and perfectly-nintendo.com's). */
export function isNews(d: Obj): boolean {
  return isArrayOf(d.items, (n) => isObj(n) && hasAll(n, ["gid", "title", "html", "url", "feedlabel"], isString) && isNumber(n.date) && isBoolean(n.excerpt));
}

/** A reply without `appnews` is Steam saying there is no history (the original's "No recent updates."). */
export function fetchNews(appid: number): Promise<Result<News>> {
  return cached<News>(
    "news_posts",
    String(appid),
    async () => {
      const raw = await getJson(newsUrl(appid));
      if (!isObj(raw)) return { ok: false, error: "news unreadable", transient: true };
      if (!("appnews" in raw)) return { ok: false, error: "no news", transient: false, empty: true };
      const news = isObj(raw.appnews) && Array.isArray(raw.appnews.newsitems) ? raw.appnews.newsitems : [];
      return { ok: true, items: news.filter(isObj).slice(0, NEWS_COUNT).map(newsItemOf) };
    },
    { accept: isNews },
  );
}
