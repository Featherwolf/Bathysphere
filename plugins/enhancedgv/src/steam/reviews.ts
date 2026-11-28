// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Review scores and the newest reviews. Steam's documented /appreviews/ answers every request with
 * a redirect to the store front page since 2026-11, so this uses /ajaxappreviews/, which the
 * store's own review section loads from (same parameters, same JSON).
 */
import { cached, type Failure, type Result } from "../cache/cached.js";
import type { ReviewItem, ReviewList, Reviews, ReviewScore } from "../model/types.js";
import { getJson } from "../net/http.js";
import { finite, keyId, labelOf, unixSeconds, wholeNumber } from "../util/bounds.js";
import { fitMarkup } from "../util/richText.js";
import { hasAll, isArrayOf, isBoolean, isNumber, isObj, isString, type Obj } from "../util/shape.js";

export type ReviewChip = "all" | "positive" | "negative" | "deck";
export const REVIEW_CHIPS: readonly ReviewChip[] = ["all", "positive", "negative", "deck"];

/** Steam answering with `success` other than 1: no reviews to show, which is not a failure. */
const NO_REVIEWS: Failure = { ok: false, error: "no reviews", transient: false, empty: true };

function reviewsUrl(appid: number, params: Record<string, string | number>): string {
  const q = new URLSearchParams(Object.fromEntries(Object.entries(params).map(([k, v]) => [k, String(v)])));
  return `https://store.steampowered.com/ajaxappreviews/${appid}?${q}`;
}

/** The summary query; `num_per_page=1` because the endpoint ignores 0 and would send 20 reviews. */
export function summaryUrl(appid: number, extra: Record<string, string | number> = {}): string {
  return reviewsUrl(appid, { json: 1, language: "all", purchase_type: "all", num_per_page: 1, filter: "all", review_type: "all", ...extra });
}

/** The newest ten reviews for one chip; the deck chip is all reviews by people who played mostly on a Deck. */
export function listUrl(appid: number, chip: ReviewChip, language: string): string {
  const q: Record<string, string | number> = { json: 1, language, purchase_type: "all", num_per_page: 10, filter: "recent", review_type: chip };
  if (chip === "deck") Object.assign(q, { review_type: "all", playtime_type: "deck" });
  return reviewsUrl(appid, q);
}

function scoreOf(raw: Obj): ReviewScore {
  const qs = isObj(raw.query_summary) ? raw.query_summary : {};
  return {
    desc: labelOf(qs.review_score_desc),
    score: wholeNumber(qs.review_score),
    positive: wholeNumber(qs.total_positive),
    negative: wholeNumber(qs.total_negative),
    total: wholeNumber(qs.total_reviews),
  };
}

const round1 = (minutes: number): number => Math.round((minutes / 60) * 10) / 10;

function itemOf(r: Obj): ReviewItem {
  const author = isObj(r.author) ? r.author : {};
  return {
    id: keyId(r.recommendationid),
    votedUp: r.voted_up === true,
    // The full review is BBCode the host converts, one line break per node pair.
    text: typeof r.review === "string" ? fitMarkup(r.review.trim()) : "",
    playtimeHours: round1(finite(author.playtime_forever)),
    timestamp: unixSeconds(r.timestamp_created),
    votesUp: wholeNumber(r.votes_up),
    steamDeck: r.primarily_steam_deck === true,
    deckHours: round1(finite(author.deck_playtime_at_review)),
    earlyAccess: r.written_during_early_access === true,
  };
}

const isScore = (v: unknown): boolean => isObj(v) && isString(v.desc) && hasAll(v, ["score", "positive", "negative", "total"], isNumber);
const isReview = (v: unknown): boolean =>
  isObj(v) && isString(v.id) && isString(v.text) && hasAll(v, ["votedUp", "steamDeck", "earlyAccess"], isBoolean) && hasAll(v, ["playtimeHours", "timestamp", "votesUp", "deckHours"], isNumber);

async function summary(kind: string, appid: number, url: string): Promise<Result<ReviewScore>> {
  return cached<ReviewScore>(
    kind,
    String(appid),
    async () => {
      const raw = await getJson(url);
      if (!isObj(raw)) return { ok: false, error: "reviews unreadable", transient: true };
      return raw.success === 1 ? { ok: true, ...scoreOf(raw) } : NO_REVIEWS;
    },
    { accept: isScore },
  );
}

/** A filter chip's failed list is not cached: choosing the chip again tries again. */
async function listIn(appid: number, chip: ReviewChip, language: string): Promise<Result<ReviewList>> {
  return cached<ReviewList>(
    `reviews_list_${chip}_${language}`,
    String(appid),
    async () => {
      const raw = await getJson(listUrl(appid, chip, language));
      if (!isObj(raw)) return { ok: false, error: "reviews unreadable", transient: true };
      if (raw.success !== 1) return NO_REVIEWS;
      const list = (Array.isArray(raw.reviews) ? raw.reviews.filter(isObj) : []).slice(0, 30).map(itemOf);
      return { ok: true, list, lang: language, summary: scoreOf(raw) };
    },
    { cacheFailures: chip === "all", accept: (d) => isArrayOf(d.list, isReview) && isString(d.lang) && isScore(d.summary) },
  );
}

/**
 * The newest reviews for a chip in the user's language, or in English when that language has none.
 * Only an empty answer falls back: after a failure a second request would usually fail the same way.
 */
export async function fetchReviewList(appid: number, chip: ReviewChip, lang: string): Promise<Result<ReviewList>> {
  const res = await listIn(appid, chip, lang);
  if (lang !== "english" && res.ok && res.list.length === 0) return listIn(appid, chip, "english");
  return res;
}

/** The store page's score rows (all time, last 30 days, Steam Deck players) and the newest reviews. */
export async function fetchReviews(appid: number, lang: string, nowSeconds = Math.floor(Date.now() / 1000)): Promise<Result<Reviews>> {
  // date_range_type=include limits the summary to the window, as the store's "Recent Reviews" row
  // is; Steam labels it itself ("3 user reviews" when there are too few to score).
  const last30 = { date_range_type: "include", start_date: nowSeconds - 30 * 86400, end_date: nowSeconds };
  const [all, recent, deck, texts] = await Promise.all([
    summary("reviews_sum", appid, summaryUrl(appid)),
    summary("reviews_30d", appid, summaryUrl(appid, last30)),
    summary("reviews_deck", appid, summaryUrl(appid, { playtime_type: "deck" })),
    fetchReviewList(appid, "all", lang),
  ]);
  if (!all.ok && !texts.ok) {
    // Nothing to show only when Steam said so for both; otherwise the request that failed decides.
    if (all.empty && texts.empty) return NO_REVIEWS;
    const failed = all.empty ? texts : all;
    return { ok: false, error: failed.error, ...(failed.transient !== undefined ? { transient: failed.transient } : {}) };
  }
  const score = (r: Result<ReviewScore>): ReviewScore | null => (r.ok ? { desc: r.desc, score: r.score, positive: r.positive, negative: r.negative, total: r.total } : null);
  return {
    ok: true,
    summary: score(all) ?? { desc: "", score: 0, positive: 0, negative: 0, total: 0 },
    recent: score(recent),
    deck: score(deck),
    // The "<Language> Reviews" row comes with the list, but only when it is in the user's language.
    langSummary: texts.ok && texts.lang === lang ? texts.summary : null,
    lang,
    list: texts.ok ? texts.list : [],
  };
}
