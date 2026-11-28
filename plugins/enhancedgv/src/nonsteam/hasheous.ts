// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Hasheous, keyless: its MCP title search (which returns reference ROM hashes), Lookup/ByHash
 * (which bridges a hash to the stable game id), and the game's DataObject (name, AI description,
 * logo, tags, publisher, platform, the IGDB id it maps to).
 */
import { cached, type Result } from "../cache/cached.js";
import type { AppDetails } from "../model/types.js";
import { getJson, postJson } from "../net/http.js";
import { emptyDetails, isAppDetails } from "../steam/appdetails.js";
import { labelOf, MAX_TEXT_BYTES } from "../util/bounds.js";
import { logWarn } from "../util/log.js";
import { fitHtml, fitMarkup } from "../util/richText.js";
import { escapeText, normTitle, summarize, truncateUtf8, yearFrom } from "../util/text.js";
import { httpsUrl } from "../util/url.js";
import { isObj, type Obj, type ProviderMatch } from "./igdbShape.js";
import { platformNameIs, platformsFromHint, PLATFORMS } from "./platform.js";

export const HASHEOUS_BASE = "https://hasheous.org/api/v1";
/** sha1("") — Hasheous' placeholder for a missing logo. */
const EMPTY_IMAGE = "DA39A3EE5E6B4B0D3255BFEF95601890AFD80709";
/** Bounds on the hash walk: one panel open must not become an unbounded request series. */
export const MAX_GAMES = 8;
export const MAX_ROMS = 8;
export const MAX_LOOKUPS = 24;
/** Platform-filtered searches tried before the unfiltered one, when the system is known. */
const MAX_FILTERS = 2;

const str = (v: unknown): string => (typeof v === "string" ? v : "");

/** MCP `hasheous_search_games`: signature game records with their reference ROM hashes. */
export async function hasheousSearch(title: string, platform = ""): Promise<Obj[]> {
  const args: Obj = { name: title, limit: 8, includeRoms: true };
  if (platform) args.platform = platform;
  const raw = await postJson(`${HASHEOUS_BASE}/Mcp`, { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "hasheous_search_games", arguments: args } });
  const content = isObj(raw) && isObj(raw.result) && Array.isArray(raw.result.content) ? raw.result.content : [];
  const text = isObj(content[0]) ? str(content[0].text) : "";
  const data: unknown = text ? JSON.parse(text) : {};
  return isObj(data) && Array.isArray(data.games) ? data.games.filter(isObj) : [];
}

const platformName = (g: Obj): string => (isObj(g.platform) ? str(g.platform.name) : "");

/**
 * Title → Hasheous game id (port of `_hasheous_resolve`). With the system known, only entries on it
 * count, searched with the system as a filter first, then without. Hasheous indexes ROM dumps, so
 * rom hacks, bootlegs, soundtracks and amiibo sit beside the real game and are ranked last; an
 * entry with no reference ROM can never bridge to an id and is skipped.
 */
export async function hasheousResolve(title: string, hint = ""): Promise<ProviderMatch> {
  const wanted = platformsFromHint(hint);
  const filters: string[] = [];
  for (const p of wanted) for (const f of PLATFORMS.get(p)?.filters ?? []) if (!filters.includes(f)) filters.push(f);
  const queries = wanted.length ? [...filters.slice(0, MAX_FILTERS), ""] : [""];
  let games: Obj[] = [];
  let error = "";
  for (const query of queries) {
    let got: Obj[];
    try {
      got = await hasheousSearch(title, query);
    } catch (e) {
      error ||= `hasheous search: ${e instanceof Error ? e.message : String(e)}`;
      continue;
    }
    if (wanted.length) got = got.filter((g) => platformNameIs(platformName(g), wanted));
    if (got.some((g) => Array.isArray(g.roms) && g.roms.length)) {
      games = got;
      break;
    }
    if (!games.length) games = got;
  }
  if (!games.length) return { ok: false, error: error || `no hasheous match${wanted.length ? ` on ${wanted.join(" or ")}` : ""}` };
  const nt = normTitle(title);
  const rank = (g: Obj): number => {
    const plat = platformName(g).toLowerCase();
    let score = normTitle(g.name) !== nt ? 4 : 0;
    if (["rom hack", "hack", "bootleg", "audio cd", "amiibo", "demo", "prototype", "memory card", "wallpaper"].some((w) => plat.includes(w))) score += 8;
    return score;
  };
  const ranked = games.filter((g) => Array.isArray(g.roms) && g.roms.length).sort((a, b) => rank(a) - rank(b));
  let attempts = 0;
  for (const g of ranked.slice(0, MAX_GAMES)) {
    for (const rom of (g.roms as unknown[]).filter(isObj).slice(0, MAX_ROMS)) {
      for (const alg of ["sha1", "md5", "crc"]) {
        const value = str(rom[alg]);
        if (!value) continue;
        if (attempts >= MAX_LOOKUPS) {
          logWarn(`hasheous: lookup budget spent (${MAX_LOOKUPS})`);
          return { ok: false, error: "no resolvable rom hash" };
        }
        attempts++;
        let res: unknown;
        try {
          res = await getJson(`${HASHEOUS_BASE}/Lookup/ByHash/${alg}/${encodeURIComponent(value)}`);
        } catch {
          continue;
        }
        const rec = Array.isArray(res) ? res[0] : res;
        const id = isObj(rec) ? Number(rec.id) : NaN;
        if (Number.isSafeInteger(id) && id > 0) {
          return {
            ok: true,
            provider: "hasheous",
            id,
            name: labelOf(str(isObj(rec) ? rec.name : "") || str(g.name) || title),
            year: yearFrom(g.year),
            platform: labelOf(platformName(g)),
            exact: normTitle(g.name) === nt,
          };
        }
      }
    }
  }
  return { ok: false, error: "no resolvable rom hash" };
}

function attrs(obj: Obj, name: string): Obj[] {
  return (Array.isArray(obj.attributes) ? obj.attributes.filter(isObj) : []).filter((a) => a.attributeName === name);
}

/** Hasheous' nested Tags attribute as a de-duplicated list of tag texts (at most 16). */
export function hasheousTags(obj: Obj): string[] {
  const texts: string[] = [];
  const walk = (x: unknown): void => {
    if (Array.isArray(x)) x.forEach(walk);
    else if (isObj(x)) {
      if (typeof x.text === "string" && x.text.trim()) texts.push(x.text.trim());
      Object.values(x).forEach(walk);
    }
  };
  for (const a of attrs(obj, "Tags")) walk(a.value);
  const seen = new Set<string>();
  return texts.filter((t) => !seen.has(t.toLowerCase()) && seen.add(t.toLowerCase())).slice(0, 16);
}

/** A DataObjects/Game record as AppDetails (port of `_normalize_hasheous`). */
export function normalizeHasheous(obj: Obj): AppDetails {
  const d = emptyDetails(labelOf(obj.name));
  const desc = str(attrs(obj, "AIDescription")[0]?.value);
  // The description is Markdown; the host renders it (CommonMark). The blurb drops its syntax.
  d.about = fitMarkup(desc);
  d.aboutFormat = "markdown";
  d.shortDescription = truncateUtf8(summarize(desc.replace(/[#*_`>]/g, "")), MAX_TEXT_BYTES);
  for (const a of attrs(obj, "Logo")) {
    const h = String(a.value ?? "");
    // A hash: hex, so the image URL stays far within the 2,048 bytes a media URL may have.
    if (h && h.toUpperCase() !== EMPTY_IMAGE && /^[A-Za-z0-9]{1,128}$/.test(h)) {
      d.headerImage = `${HASHEOUS_BASE}/Images/${h}`;
      break;
    }
  }
  if (isObj(obj.publisher) && str(obj.publisher.name)) d.publishers = [labelOf(obj.publisher.name)];
  const plat = attrs(obj, "Platform")[0]?.value;
  const sigs = isObj(plat) && Array.isArray(plat.signatureDataObjects) ? plat.signatureDataObjects : [];
  const platform = isObj(sigs[0]) ? labelOf(sigs[0].Platform) : "";
  for (const m of Array.isArray(obj.metadata) ? obj.metadata.filter(isObj) : []) {
    if (m.source !== "IGDB" || m.status !== "Mapped") continue;
    if (!d.website) d.website = httpsUrl(m.link);
    // `id` (= immutableId) is the IGDB game id: Super Metroid (Hasheous 6292) carries 1103.
    const id = Number(m.id ?? m.immutableId ?? 0);
    if (Number.isSafeInteger(id) && id > 0) d.igdbId = id;
    if (d.website && d.igdbId) break;
  }
  for (const s of Array.isArray(obj.signatureDataObjects) ? obj.signatureDataObjects.filter(isObj) : []) {
    const y = yearFrom(s.Year);
    if (y) {
      d.releaseDate = y;
      break;
    }
  }
  const lang = attrs(obj, "Language")[0]?.value;
  if (lang) d.languagesHtml = fitHtml(escapeText(String(lang)));
  d.genres = hasheousTags(obj).map((t) => labelOf(t.slice(0, 1).toUpperCase() + t.slice(1)));
  d.categories = platform ? [platform] : [];
  return d;
}

export function fetchHasheousGame(id: number): Promise<Result<AppDetails>> {
  return cached<AppDetails>(
    "hasheous",
    String(id),
    async () => {
      const raw = await getJson(`${HASHEOUS_BASE}/DataObjects/Game/${id}`);
      if (!isObj(raw) || !str(raw.name)) return { ok: false, error: "no hasheous data", transient: false };
      return { ok: true, ...normalizeHasheous(raw) };
    },
    { accept: isAppDetails },
  );
}
