// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Hasheous' IGDB proxy (/MetadataProxy/IGDB/*). Hasheous issues its client keys only to registered
 * applications; the original release builds carried EnhancedGV's own, which cannot ship here (no
 * build-time secrets, SPEC §9.3), so this path runs only with a key the user saved. The key goes
 * only to hasheous.org in `X-Client-API-Key`, and a redirect is refused rather than followed.
 */
import { FetchError, request } from "../net/http.js";
import { labelOf } from "../util/bounds.js";
import { logWarn } from "../util/log.js";
import { normTitle } from "../util/text.js";
import { IGDB_PLATFORM_IDS, platformsFromHint, searchTitle } from "./platform.js";
import { fromHasheousProxy, igdbIsAddon, igdbList, igdbParentId, igdbPick, igdbYear, isObj, type Obj, type ProviderMatch } from "./igdbShape.js";

const PROXY = "https://hasheous.org/api/v1/MetadataProxy/IGDB";
const EXPAND = "cover,screenshots,artworks,genres,platforms,involved_companies";
/** The proxy names companies by id only: each name costs a request, so a few at most. */
const MAX_COMPANIES = 4;
/** One IGDB search per IGDB platform of the system (mGBA's three, NES's two), at most this many. */
const MAX_SEARCHES = 3;

/** One keyed GET; an empty 200 is `null` (that is how the proxy says "nothing"). */
export async function proxyGet(endpoint: string, params: Record<string, string>, key: string): Promise<unknown> {
  const url = `${PROXY}/${endpoint}?${new URLSearchParams(params)}`;
  const res = await request(url, { headers: { accept: "application/json", "X-Client-API-Key": key } });
  if (res.status >= 300 && res.status < 400) throw new FetchError("hasheous.org answered with a redirect, which was refused", { transient: false, status: res.status });
  if (res.status >= 400) throw new FetchError(`HTTP ${res.status}`, { transient: res.status === 429 || res.status >= 500, status: res.status });
  const text = await res.text();
  if (!text.trim()) return null;
  try {
    return JSON.parse(text);
  } catch {
    throw new FetchError("hasheous.org sent a web page instead of data; the endpoint may have moved", { transient: true });
  }
}

/** IGDB's record for a game through the proxy, in IGDB's shape, with up to 4 company names (developers first). */
export async function hasheousIgdbGame(igdbId: number, key: string): Promise<Obj | undefined> {
  const got = await proxyGet("Game", { Id: String(igdbId), expandColumns: EXPAND }, key);
  if (!isObj(got) || !Object.keys(got).length) return undefined;
  const game = fromHasheousProxy(got);
  const involved = igdbList(game, "involved_companies")
    .filter((ic) => igdbPick(ic, "developer") || igdbPick(ic, "publisher"))
    .sort((a, b) => Number(!igdbPick(a, "developer")) - Number(!igdbPick(b, "developer")))
    .slice(0, MAX_COMPANIES);
  const names = await Promise.all(
    involved.map(async (ic) => {
      let comp = igdbPick(ic, "company");
      if (!isObj(comp)) {
        try {
          comp = await proxyGet("Company", { Id: String(Number(comp)) }, key);
        } catch {
          return undefined;
        }
      }
      const name = igdbPick(comp, "name");
      return name === undefined ? undefined : String(name);
    }),
  );
  game.involved_companies = involved.flatMap((ic, i) => (names[i] ? [{ ...ic, company: { name: names[i] } }] : []));
  return game;
}

/**
 * Title → IGDB game through the proxy (port of `_hasheous_igdb_resolve`): one search per IGDB
 * platform of the system, an exact title before others, a game before its DLC and editions, and an
 * edition or add-on replaced by the game it stands for (its listing has the screenshots).
 */
export async function hasheousIgdbResolve(title: string, hint: string, key: string): Promise<ProviderMatch> {
  const wanted = platformsFromHint(hint);
  const query = searchTitle(title);
  if (!key || !wanted.length || !query) return { ok: false, error: "no IGDB search without the system or the key" };
  const nt = normTitle(query);
  let searched = 0;
  for (const system of wanted) {
    for (const pid of IGDB_PLATFORM_IDS[system] ?? []) {
      if (searched >= MAX_SEARCHES) break;
      searched++;
      let got: unknown;
      try {
        got = await proxyGet(`Search/Platform/${pid}/Game`, { SearchString: query }, key);
      } catch (e) {
        // 404 is how the proxy says "no games found".
        if (!(e instanceof FetchError && e.status === 404)) logWarn(`hasheous igdb search failed: ${e instanceof Error ? e.message : String(e)}`);
        continue;
      }
      const games = (Array.isArray(got) ? got.filter(isObj) : []).map(fromHasheousProxy).filter((g) => igdbPick(g, "id") && igdbPick(g, "name"));
      if (!games.length) continue;
      const rank = (g: Obj): number[] => [normTitle(igdbPick(g, "name")) !== nt ? 1 : 0, igdbIsAddon(g) ? 1 : 0, igdbParentId(g) > 0 ? 1 : 0];
      let best = [...games].sort((a, b) => {
        const ra = rank(a);
        const rb = rank(b);
        for (let i = 0; i < ra.length; i++) if (ra[i] !== rb[i]) return ra[i]! - rb[i]!;
        return 0;
      })[0]!;
      const parent = igdbParentId(best);
      if (parent) {
        let found = games.find((g) => igdbParentId(g) === 0 && String(igdbPick(g, "id")) === String(parent));
        if (!found) {
          try {
            const p = await proxyGet("Game", { Id: String(parent) }, key);
            if (isObj(p) && Object.keys(p).length) found = fromHasheousProxy(p);
          } catch (e) {
            logWarn(`hasheous igdb: parent game failed: ${e instanceof Error ? e.message : String(e)}`);
          }
        }
        if (found && igdbPick(found, "id") && igdbPick(found, "name")) best = found;
      }
      const id = Number(igdbPick(best, "id"));
      if (!Number.isSafeInteger(id) || id <= 0) continue;
      return {
        ok: true,
        provider: "igdb",
        id,
        name: labelOf(String(igdbPick(best, "name"))),
        year: igdbYear(igdbPick(best, "first_release_date")),
        platform: system,
        exact: normTitle(igdbPick(best, "name")) === nt,
      };
    }
  }
  return { ok: false, error: `no igdb match on ${wanted.join(" or ")}` };
}
