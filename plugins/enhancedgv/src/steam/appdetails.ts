// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** Steam's appdetails: the store page's text, media and facts for one app. */
import { cached, type Result } from "../cache/cached.js";
import type { AppDetails } from "../model/types.js";
import { getLargeJson } from "../net/http.js";
import { labelOf, labelsOf, MAX_LIST_ITEMS, textOf, wholeNumber } from "../util/bounds.js";
import { fitHtml } from "../util/richText.js";
import { hasAll, isArrayOf, isBoolean, isNumber, isObj, isString, type Obj } from "../util/shape.js";
import { unescapeHtml } from "../util/text.js";
import { httpsUrl, imageUrl, steamMediaUrl } from "../util/url.js";
import { deriveMovie } from "./media.js";

/** Steam's own answer that an app has no store data: the one failure a retry won't fix. */
export const NO_STORE_PAGE = "no store data (success=false)";
/** Steam's supported-languages list is a few KiB; this keeps it far from the tree's size limit. */
const MAX_LANGUAGES_BYTES = 16 * 1024;

const str = (v: unknown): string => (typeof v === "string" ? v : "");

/**
 * This app's envelope in an appdetails reply (port of `_appdetails_envelope`). Steam often labels
 * the reply with another appid (275850 comes back under "3380990", one of its DLC) while the data
 * describes the requested game, so the data decides: the envelope whose `steam_appid` is ours, then
 * the one under our key (redirected appids work that way), then a lone envelope with no data (a
 * genuine failure). An envelope describing another app is never taken.
 */
export function pickEnvelope(raw: unknown, appid: number | string): Obj | undefined {
  if (!isObj(raw)) return undefined;
  const entries = Object.values(raw).filter(isObj);
  for (const env of entries) {
    const data = env.data;
    if (isObj(data) && String(data.steam_appid ?? "") === String(appid)) return env;
  }
  const direct = raw[String(appid)];
  if (isObj(direct)) return direct;
  if (entries.length === 1 && !isObj(entries[0]!.data)) return entries[0];
  return undefined;
}

/**
 * Steam serves store images as `<img src="….avif">`, which Steam's own browser may not decode, and
 * the host keeps only `<img>` (no `<picture>`/`srcset` fallback). Steam's CDN serves the original
 * PNG/JPEG without the extension, so the `.avif` is dropped; `.poster.avif` has no such original.
 */
export function rewriteAvif(html: string): string {
  return html.replace(/<img\b([^>]*?)\bsrc="([^"]+?)(?<!\.poster)\.avif((?:\?[^"]*)?)"([^>]*)>/g, (whole, pre: string, base: string, q: string, post: string) =>
    base.includes("steamstatic") ? `<img${pre}src="${base}${q}"${post}>` : whole,
  );
}

/** Every field the panel reads, empty. Providers fill in what they know. */
export function emptyDetails(name = ""): AppDetails {
  return {
    name,
    shortDescription: "",
    about: "",
    aboutFormat: "html",
    headerImage: "",
    developers: [],
    publishers: [],
    releaseDate: "",
    comingSoon: false,
    website: "",
    controllerSupport: "",
    platforms: { windows: false, mac: false, linux: false },
    genres: [],
    categories: [],
    screenshots: [],
    movies: [],
    metacritic: null,
    price: null,
    achievements: 0,
    languagesHtml: "",
    igdbId: 0,
    igdbEnriched: false,
  };
}

/** Only the fields the panel shows (port of `_normalize_appdetails`), each within the tree's limits. */
export function normalizeAppDetails(data: Obj): AppDetails {
  const d = emptyDetails(labelOf(data.name));
  d.shortDescription = textOf(unescapeHtml(str(data.short_description)).trim());
  // Cut first: the AVIF rewrite only shortens the HTML, and runs on at most 256 KiB of it.
  d.about = rewriteAvif(fitHtml(str(data.about_the_game)));
  d.headerImage = imageUrl(data.header_image);
  d.developers = labelsOf(data.developers);
  d.publishers = labelsOf(data.publishers);
  const rd = isObj(data.release_date) ? data.release_date : {};
  d.releaseDate = labelOf(rd.date);
  d.comingSoon = rd.coming_soon === true;
  d.website = httpsUrl(data.website);
  d.controllerSupport = labelOf(data.controller_support);
  const p = isObj(data.platforms) ? data.platforms : {};
  d.platforms = { windows: p.windows === true, mac: p.mac === true, linux: p.linux === true };
  const descriptions = (v: unknown) => labelsOf(Array.isArray(v) ? v.filter(isObj).map((g) => g.description) : []);
  d.genres = descriptions(data.genres);
  d.categories = descriptions(data.categories);
  d.screenshots = (Array.isArray(data.screenshots) ? data.screenshots.filter(isObj) : [])
    .map((s, i) => ({ id: wholeNumber(s.id) || i, thumb: steamMediaUrl(s.path_thumbnail), full: steamMediaUrl(s.path_full) }))
    .filter((s) => s.thumb)
    .slice(0, MAX_LIST_ITEMS);
  d.movies = (Array.isArray(data.movies) ? data.movies.filter(isObj) : [])
    .map(deriveMovie)
    .filter((m) => m !== undefined)
    .slice(0, MAX_LIST_ITEMS);
  const meta = data.metacritic;
  if (isObj(meta) && Number.isInteger(meta.score) && (meta.score as number) >= 0 && (meta.score as number) <= 100) {
    d.metacritic = { score: meta.score as number, url: httpsUrl(meta.url) };
  }
  const po = data.price_overview;
  if (isObj(po)) d.price = { final: labelOf(po.final_formatted), discount: Math.min(100, wholeNumber(po.discount_percent)) };
  else if (data.is_free === true) d.price = { final: "Free To Play", discount: 0 };
  d.achievements = wholeNumber(isObj(data.achievements) ? data.achievements.total : undefined);
  // Steam's list has no images; any would count toward the tree's 200 remote images.
  d.languagesHtml = fitHtml(str(data.supported_languages), { maxBytes: MAX_LANGUAGES_BYTES, maxImages: 0 });
  return d;
}

/** Whether cached data has every field the panel reads, of the right type (an entry of another shape is a miss). */
export function isAppDetails(d: Obj): boolean {
  const strings = ["name", "shortDescription", "about", "headerImage", "releaseDate", "website", "controllerSupport", "languagesHtml"];
  const lists = ["developers", "publishers", "genres", "categories"];
  const meta = d.metacritic;
  const price = d.price;
  return (
    hasAll(d, strings, isString) &&
    hasAll(d, lists, (v) => isArrayOf(v, isString)) &&
    (d.aboutFormat === "html" || d.aboutFormat === "markdown") &&
    isObj(d.platforms) &&
    hasAll(d.platforms, ["windows", "mac", "linux"], isBoolean) &&
    hasAll(d, ["comingSoon", "igdbEnriched"], isBoolean) &&
    hasAll(d, ["achievements", "igdbId"], isNumber) &&
    isArrayOf(d.screenshots, (s) => isObj(s) && isNumber(s.id) && isString(s.thumb) && isString(s.full)) &&
    isArrayOf(d.movies, (m) => isObj(m) && isNumber(m.id) && isString(m.name) && isString(m.thumb) && isString(m.dash) && isArrayOf(m.sources, (x) => isObj(x) && isString(x.url))) &&
    (meta === null || (isObj(meta) && isNumber(meta.score) && isString(meta.url))) &&
    (price === null || (isObj(price) && isString(price.final) && isNumber(price.discount)))
  );
}

/** One appdetails reply as a result, with the failure messages of main.py's `norm`. */
export function appDetailsFromReply(raw: unknown, appid: number): Result<AppDetails> {
  if (!isObj(raw) || Object.keys(raw).length === 0) {
    return { ok: false, error: "Steam sent an empty or unreadable reply (often rate limiting); try again shortly", transient: true };
  }
  const env = pickEnvelope(raw, appid);
  if (!env) return { ok: false, error: "store returned no entry for this app", transient: true };
  if (!env.success) return { ok: false, error: NO_STORE_PAGE, transient: false };
  if (!isObj(env.data)) return { ok: false, error: "no store data", transient: true };
  return { ok: true, ...normalizeAppDetails(env.data) };
}

export function appDetailsUrl(appid: number, lang: string, cc: string): string {
  return `https://store.steampowered.com/api/appdetails?${new URLSearchParams({ appids: String(appid), l: lang, cc })}`;
}

/** Steam sends the long description twice (`detailed_description`, `about_the_game`), so a big page passes the inline limit. */
export function fetchAppDetails(appid: number, lang: string, cc: string): Promise<Result<AppDetails>> {
  return cached<AppDetails>("appdetails", `${appid}_${lang}_${cc}`, async () => appDetailsFromReply(await getLargeJson(appDetailsUrl(appid, lang, cc)), appid), { accept: isAppDetails });
}
