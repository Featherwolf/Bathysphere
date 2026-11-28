// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Synthetic Steam replies (shapes of store.steampowered.com and api.steampowered.com as of
 * 2026-11), and a route table that answers every Steam request of one game from them.
 */
import type { NetRequest, NetResponse, NetRoute } from "../../../../packages/fake-host/dist/index.js";

export const CDN = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps";

/** Steam sends the long description twice, as `detailed_description` and `about_the_game`. */
export function appdetailsData(appid: number, over: Record<string, unknown> = {}): Record<string, unknown> {
  const about = `<h2>The most-played game on Steam.</h2><p>Every day, millions of players.</p><img src="${CDN}/${appid}/extras/hero.avif?t=1"><img src="${CDN}/${appid}/extras/clip.poster.avif">`;
  return {
    steam_appid: appid,
    name: "Dota 2",
    type: "game",
    short_description: "Every day, millions of players worldwide enter battle as one of over a hundred &quot;Dota heroes&quot;.",
    detailed_description: typeof over.about_the_game === "string" ? over.about_the_game : about,
    about_the_game: about,
    header_image: `${CDN}/${appid}/header.jpg?t=1`,
    developers: ["Valve"],
    publishers: ["Valve"],
    release_date: { coming_soon: false, date: "9 Jul, 2013" },
    platforms: { windows: true, mac: true, linux: true },
    controller_support: "full",
    genres: [
      { id: "1", description: "Action" },
      { id: "37", description: "Free To Play" },
    ],
    categories: [
      { id: 1, description: "Multi-player" },
      { id: 49, description: "PvP" },
    ],
    screenshots: [
      { id: 0, path_thumbnail: `${CDN}/${appid}/ss_0.600x338.jpg`, path_full: `${CDN}/${appid}/ss_0.1920x1080.jpg` },
      { id: 1, path_thumbnail: `${CDN}/${appid}/ss_1.600x338.jpg`, path_full: `${CDN}/${appid}/ss_1.1920x1080.jpg` },
    ],
    movies: [
      {
        id: 256692021,
        name: "Dota 2 - Trailer",
        thumbnail: `${CDN}/${appid}/movie.293x165.jpg`,
        dash_av1: "https://video.akamai.steamstatic.com/store_trailers/256692021/dash_av1.mpd",
        dash_h264: "https://video.akamai.steamstatic.com/store_trailers/256692021/dash_h264.mpd",
        hls_h264: "https://video.akamai.steamstatic.com/store_trailers/256692021/hls_264_master.m3u8",
      },
    ],
    metacritic: { score: 90, url: "https://www.metacritic.com/game/pc/dota-2" },
    price_overview: { final_formatted: "$0.00", initial_formatted: "", discount_percent: 0 },
    achievements: { total: 0 },
    supported_languages: "English<strong>*</strong>, Portuguese - Brazil<br><strong>*</strong>languages with full audio support",
    ...over,
  };
}

export function appdetailsReply(appid: number, over: Record<string, unknown> = {}): Record<string, unknown> {
  return { [String(appid)]: { success: true, data: appdetailsData(appid, over) } };
}

export interface ReviewFixture {
  id: string;
  up: boolean;
  text: string;
  deck?: boolean;
}

export function reviewObj(r: ReviewFixture): Record<string, unknown> {
  return {
    recommendationid: r.id,
    author: { playtime_forever: 600, deck_playtime_at_review: r.deck ? 120 : 0 },
    review: r.text,
    timestamp_created: 1_763_000_000,
    voted_up: r.up,
    votes_up: 3,
    primarily_steam_deck: !!r.deck,
    written_during_early_access: false,
  };
}

export function reviewsReply(summary: { desc: string; score: number; pos: number; neg: number }, reviews: ReviewFixture[] = []): Record<string, unknown> {
  return {
    success: 1,
    query_summary: {
      num_reviews: reviews.length,
      review_score: summary.score,
      review_score_desc: summary.desc,
      total_positive: summary.pos,
      total_negative: summary.neg,
      total_reviews: summary.pos + summary.neg,
    },
    reviews: reviews.map(reviewObj),
  };
}

export const DEFAULT_REVIEWS: ReviewFixture[] = [
  { id: "r1", up: true, text: "[b]Great[/b] game.\nPlay it." },
  { id: "r2", up: false, text: "Too hard for me.", deck: true },
];

export function newsReply(appid: number, items: Array<Record<string, unknown>>): Record<string, unknown> {
  return { appnews: { appid, newsitems: items, count: items.length } };
}

export const DEFAULT_NEWS = [
  { gid: "n1", title: "Patch 7.40", url: "https://store.steampowered.com/news/app/570/view/1", is_external_url: false, author: "Valve", contents: "[p]Fixed {} braces[/p][list][*]One[/*][/list]", feedlabel: "Community {} Announcements", date: 1_763_000_000, feed_type: 1, appid: 570 },
  { gid: "n2", title: "Update notes", url: "http://insecure.example.com/notes", is_external_url: true, author: "", contents: "<ul><li>Fixed things</li></ul>", feedlabel: "Product Update", date: 1_762_000_000, feed_type: 0, appid: 570 },
];

export function deckReply(category = 3): Record<string, unknown> {
  return {
    success: 1,
    results: {
      appid: 570,
      resolved_category: category,
      resolved_items: [
        { display_type: 4, loc_token: "#SteamDeckVerified_TestResult_DefaultControllerConfigFullyFunctional" },
        { display_type: 3, loc_token: "#SteamDeckVerified_TestResult_InterfaceTextIsNotLegible" },
        { display_type: 1, loc_token: "#SteamDeckVerified_TestResult_SomeNewCheckSteamAdded" },
      ],
    },
  };
}

export interface SteamWorld {
  appid: number;
  details?: Record<string, unknown> | NetResponse;
  summary?: { desc: string; score: number; pos: number; neg: number };
  /** The newest reviews per language and filter (`${language}:${review_type}:${playtime}`), default DEFAULT_REVIEWS for every list. */
  lists?: Record<string, ReviewFixture[]>;
  news?: Array<Record<string, unknown>>;
  deck?: number;
  /** Extra latency per kind of request (host clock). */
  delays?: Partial<Record<"details" | "reviews" | "news" | "deck", number>>;
}

const json = (body: unknown): NetResponse => ({ status: 200, body: body as NetResponse["body"] });

/** Routes answering one game's appdetails, review queries, news and Deck report. */
export function steamRoutes(w: SteamWorld): NetRoute[] {
  const { appid } = w;
  const summary = w.summary ?? { desc: "Very Positive", score: 8, pos: 900, neg: 100 };
  const delay = (k: keyof NonNullable<SteamWorld["delays"]>) => (w.delays?.[k] ? { delayMs: w.delays[k] } : {});
  const details = w.details && "status" in w.details ? (w.details as NetResponse) : json(appdetailsReply(appid, (w.details as Record<string, unknown>) ?? {}));
  return [
    { url: new RegExp(`^https://store\\.steampowered\\.com/api/appdetails\\?appids=${appid}&`), response: details, ...delay("details") },
    {
      url: new RegExp(`^https://store\\.steampowered\\.com/ajaxappreviews/${appid}\\?`),
      ...delay("reviews"),
      response: (req: NetRequest) => {
        const q = new URL(req.url).searchParams;
        if (q.get("num_per_page") === "1") {
          const scale = q.get("date_range_type") === "include" ? 0.1 : q.get("playtime_type") === "deck" ? 0.05 : 1;
          return json(reviewsReply({ ...summary, pos: Math.round(summary.pos * scale), neg: Math.round(summary.neg * scale) }));
        }
        const key = `${q.get("language")}:${q.get("review_type")}:${q.get("playtime_type") ?? ""}`;
        const list = w.lists ? (w.lists[key] ?? []) : DEFAULT_REVIEWS;
        return json(reviewsReply({ ...summary, pos: 40, neg: 10 }, list));
      },
    },
    { url: /^https:\/\/api\.steampowered\.com\/ISteamNews\/GetNewsForApp\/v2\/\?/, response: json(newsReply(appid, w.news ?? DEFAULT_NEWS)), ...delay("news") },
    { url: /^https:\/\/store\.steampowered\.com\/saleaction\/ajaxgetdeckappcompatibilityreport\?/, response: json(deckReply(w.deck ?? 3)), ...delay("deck") },
  ];
}
