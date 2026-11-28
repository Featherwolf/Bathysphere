// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Store-panel details for a game Steam doesn't sell: a Hasheous listing (keyless) with IGDB
 * artwork and facts layered on top, or an IGDB game on its own. The IGDB part is cached alone,
 * never merged: a merge made against one Hasheous baseline must not be served over another.
 */
import type { Result } from "../cache/cached.js";
import { readEntry, writeEntry } from "../cache/disk.js";
import type { AppDetails, Ref, Screenshot } from "../model/types.js";
import { emptyDetails } from "../steam/appdetails.js";
import { labelOf, labelsOf, MAX_TEXT_BYTES } from "../util/bounds.js";
import { logWarn } from "../util/log.js";
import { fitHtml, MAX_RICH_TEXT_BYTES } from "../util/richText.js";
import { isArrayOf, isObj, isString } from "../util/shape.js";
import { escapeText, summarize, truncateUtf8 } from "../util/text.js";
import { httpsUrl } from "../util/url.js";
import { credentialPresence, hasheousKey } from "./credentials.js";
import { fetchHasheousGame } from "./hasheous.js";
import { igdbGame, igdbReady } from "./igdb.js";
import {
  IGDB_SIZE_COVER,
  IGDB_SIZE_FULL,
  IGDB_SIZE_THUMB,
  igdbImg,
  igdbList,
  igdbPick,
  igdbPlatformNames,
  igdbReleaseDate,
  type Obj,
} from "./igdbShape.js";
import { hasheousIgdbGame } from "./proxy.js";

/** Screenshots and artworks carried into the gallery. */
export const IGDB_MAX_SHOTS = 12;

/** What IGDB adds; every field is optional. */
export interface IgdbDelta {
  name?: string;
  headerImage?: string;
  screenshots?: Screenshot[];
  genres?: string[];
  developers?: string[];
  publishers?: string[];
  summaryHtml?: string;
  summaryText?: string;
  website?: string;
  releaseDate?: string;
  categories?: string[];
}

/** IGDB's record: through the Hasheous proxy when the user saved a key, else with their own IGDB account. */
export async function igdbGameById(id: number): Promise<Obj | undefined> {
  const key = await hasheousKey();
  if (key) {
    try {
      const game = await hasheousIgdbGame(id, key);
      if (game) return game;
    } catch (e) {
      logWarn(`hasheous igdb proxy: game failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  const ready = await igdbReady();
  if (!ready) return undefined;
  try {
    return await igdbGame(id, ready.clientId, ready.token);
  } catch (e) {
    // 401/403: rejected credentials; 429: over IGDB's 4 requests per second.
    logWarn(`igdb: game failed: ${e instanceof Error ? e.message : String(e)}`);
    return undefined;
  }
}

/** The IGDB-derived fields of a game (port of `_igdb_delta`): cover, ≤12 shots, genres, companies, summary, facts. */
export function deltaFromGame(game: Obj): IgdbDelta {
  const delta: IgdbDelta = {};
  const cover = igdbImg(igdbPick(igdbPick(game, "cover"), "image_id"), IGDB_SIZE_COVER);
  if (cover) delta.headerImage = cover;
  const shots: Screenshot[] = [];
  for (const obj of [...igdbList(game, "screenshots"), ...igdbList(game, "artworks")]) {
    if (shots.length >= IGDB_MAX_SHOTS) break;
    const h = igdbPick(obj, "image_id");
    const thumb = igdbImg(h, IGDB_SIZE_THUMB);
    const full = igdbImg(h, IGDB_SIZE_FULL);
    if (thumb && full) shots.push({ id: Number(igdbPick(obj, "id")) || shots.length, thumb, full });
  }
  if (shots.length) delta.screenshots = shots;
  const genres = labelsOf(igdbList(game, "genres").map((g) => String(igdbPick(g, "name") ?? "")));
  if (genres.length) delta.genres = genres;
  const devs: string[] = [];
  const pubs: string[] = [];
  for (const ic of igdbList(game, "involved_companies")) {
    const name = igdbPick(igdbPick(ic, "company"), "name");
    if (!name) continue;
    if (igdbPick(ic, "developer")) devs.push(String(name));
    else if (igdbPick(ic, "publisher")) pubs.push(String(name));
  }
  if (devs.length) delta.developers = labelsOf(devs);
  if (pubs.length) delta.publishers = labelsOf(pubs);
  const summary = igdbPick(game, "summary");
  if (typeof summary === "string" && summary.trim()) {
    // Escaping grows the text (`&` is five bytes): cut it before, and the HTML after.
    delta.summaryHtml = fitHtml(`<p>${escapeText(truncateUtf8(summary, MAX_RICH_TEXT_BYTES)).replaceAll("\n", "<br>")}</p>`);
    delta.summaryText = truncateUtf8(summarize(summary), MAX_TEXT_BYTES);
  }
  const url = httpsUrl(igdbPick(game, "url"));
  if (url) delta.website = url;
  const name = igdbPick(game, "name");
  if (name) delta.name = labelOf(String(name));
  const released = igdbReleaseDate(igdbPick(game, "first_release_date"));
  if (released) delta.releaseDate = released;
  const plats = labelsOf(igdbPlatformNames(game).slice(0, 6));
  if (plats.length) delta.categories = plats;
  return delta;
}

/** Whether cached data is a delta: every field it has is of its type (an entry of another shape is a miss). */
function isDelta(v: unknown): v is IgdbDelta {
  if (!isObj(v)) return false;
  const strings = ["name", "headerImage", "summaryHtml", "summaryText", "website", "releaseDate"];
  const lists = ["genres", "developers", "publishers", "categories"];
  const shot = (x: unknown) => isObj(x) && typeof x.id === "number" && isString(x.thumb) && isString(x.full);
  return (
    strings.every((k) => v[k] === undefined || isString(v[k])) &&
    lists.every((k) => v[k] === undefined || isArrayOf(v[k], isString)) &&
    (v.screenshots === undefined || isArrayOf(v.screenshots, shot))
  );
}

/** The delta, cached for 7 days on its own (kind `igdb`); {} when nothing could be fetched. */
export async function igdbDelta(id: number): Promise<IgdbDelta> {
  const hit = await readEntry("igdb", String(id));
  const cachedDelta = hit && isDelta(hit.data) ? hit.data : undefined;
  if (cachedDelta?.name) return cachedDelta;
  const game = await igdbGameById(id);
  if (!game) return cachedDelta ?? {};
  const delta = deltaFromGame(game);
  if (Object.keys(delta).length) await writeEntry("igdb", String(id), delta);
  return delta;
}

/**
 * IGDB layered over a Hasheous baseline (port of `_igdb_enrich`): screenshots always (the baseline
 * has none), cover, website and companies only where the baseline has nothing, genres replaced
 * (Hasheous' tags are noisy), the summary only when there is no description.
 */
export function enrich(base: AppDetails, delta: IgdbDelta): AppDetails {
  if (!Object.keys(delta).length) return base;
  const out: AppDetails = { ...base, igdbEnriched: true };
  if (delta.screenshots?.length) out.screenshots = delta.screenshots;
  if (delta.headerImage && !out.headerImage) out.headerImage = delta.headerImage;
  if (delta.website && !out.website) out.website = delta.website;
  if (delta.developers?.length && !out.developers.length) out.developers = delta.developers;
  if (delta.publishers?.length && !out.publishers.length) out.publishers = delta.publishers;
  if (delta.genres?.length) out.genres = delta.genres;
  if (delta.summaryHtml && !base.about.trim()) {
    out.about = delta.summaryHtml;
    out.aboutFormat = "html";
    if (!base.shortDescription.trim()) out.shortDescription = delta.summaryText ?? "";
  }
  return out;
}

/** An IGDB game standing alone as the listing. */
export function detailsFromDelta(id: number, delta: IgdbDelta): AppDetails {
  const d = emptyDetails(delta.name ?? "");
  return {
    ...d,
    headerImage: delta.headerImage ?? "",
    screenshots: delta.screenshots ?? [],
    genres: delta.genres ?? [],
    developers: delta.developers ?? [],
    publishers: delta.publishers ?? [],
    about: delta.summaryHtml ?? "",
    aboutFormat: "html",
    shortDescription: delta.summaryText ?? "",
    website: delta.website ?? "",
    releaseDate: delta.releaseDate ?? "",
    categories: delta.categories ?? [],
    igdbId: id,
    igdbEnriched: true,
  };
}

export async function loadProviderDetails(ref: Ref): Promise<Result<AppDetails>> {
  if (ref.provider === "igdb") {
    const delta = await igdbDelta(ref.id);
    if (!Object.keys(delta).length) {
      const access = credentialPresence().igdb || credentialPresence().hasheousKey;
      return { ok: false, error: access ? "no IGDB data for that id" : "IGDB credentials not set", transient: true };
    }
    return { ok: true, ...detailsFromDelta(ref.id, delta) };
  }
  const base = await fetchHasheousGame(ref.id);
  if (!base.ok || !base.igdbId) return base;
  const { ok: _ok, ...details } = base;
  return { ok: true, ...enrich(details, await igdbDelta(base.igdbId)) };
}

/** A Switch listing: its update history can come from perfectly-nintendo.com. */
export function isSwitchListing(d: AppDetails): boolean {
  return d.categories.some((c) => c.toLowerCase().includes("switch"));
}
