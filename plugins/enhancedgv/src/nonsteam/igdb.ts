// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * IGDB with the user's own Twitch application: an app access token from id.twitch.tv (form body,
 * so the secret is never in a URL), then Apicalypse queries to api.igdb.com with `Client-ID` and
 * `Authorization: Bearer`. A redirect on any of these requests is refused, never followed.
 */
import { host } from "@bathysphere/sdk";
import { postWithCredentials } from "../net/http.js";
import { labelOf } from "../util/bounds.js";
import { logWarn } from "../util/log.js";
import { normTitle } from "../util/text.js";
import { platformNameIs, platformsFromHint } from "./platform.js";
import { igdbCredentials, SECRET_IGDB_TOKEN } from "./credentials.js";
import { igdbParentId, igdbPick, igdbPlatformNames, igdbYear, isObj, type Obj, type ProviderMatch } from "./igdbShape.js";

const IGDB_API = "https://api.igdb.com/v4";
const TOKEN_URL = "https://id.twitch.tv/oauth2/token";
/** A token is renewed this long before it expires. */
const TOKEN_MARGIN_MS = 10 * 60_000;

/** One expanded query covers everything the panel shows (covers, shots, genres, companies inline). */
export const IGDB_GAME_FIELDS =
  "fields name,summary,url,first_release_date,platforms.name,cover.image_id,screenshots.image_id,artworks.image_id," +
  "genres.name,involved_companies.developer,involved_companies.publisher,involved_companies.company.name;";

interface StoredToken {
  clientId: string;
  accessToken: string;
  expiresAt: number;
}

/** An app access token: the stored one while it has 10 minutes left, else a new one (stored encrypted). */
export async function igdbToken(clientId: string, clientSecret: string, now = Date.now()): Promise<string> {
  try {
    const saved = JSON.parse((await host.secrets.get(SECRET_IGDB_TOKEN)) ?? "null") as StoredToken | null;
    if (saved && saved.clientId === clientId && saved.accessToken && saved.expiresAt - TOKEN_MARGIN_MS > now) return saved.accessToken;
  } catch {
    // no usable token stored
  }
  const body = new URLSearchParams({ client_id: clientId, client_secret: clientSecret, grant_type: "client_credentials" }).toString();
  const got = await postWithCredentials(TOKEN_URL, { "content-type": "application/x-www-form-urlencoded" }, body);
  const accessToken = isObj(got) && typeof got.access_token === "string" ? got.access_token : "";
  if (!accessToken) throw new Error("no access_token in the token response");
  const expiresIn = isObj(got) && typeof got.expires_in === "number" ? got.expires_in : 0;
  const token: StoredToken = { clientId, accessToken, expiresAt: now + expiresIn * 1000 };
  await host.secrets.set(SECRET_IGDB_TOKEN, JSON.stringify(token)).catch(() => undefined);
  return accessToken;
}

/** One Apicalypse query; IGDB always answers with an array. */
export async function igdbPost(endpoint: string, body: string, clientId: string, token: string): Promise<Obj[]> {
  const got = await postWithCredentials(`${IGDB_API}/${endpoint}`, { "content-type": "text/plain", "Client-ID": clientId, Authorization: `Bearer ${token}` }, body);
  return Array.isArray(got) ? got.filter(isObj) : [];
}

/** The client ID and a token when the user's IGDB account is set up and answers, else undefined. */
export async function igdbReady(): Promise<{ clientId: string; token: string } | undefined> {
  const creds = await igdbCredentials();
  if (!creds) return undefined;
  try {
    return { clientId: creds.clientId, token: await igdbToken(creds.clientId, creds.clientSecret) };
  } catch (e) {
    logWarn(`igdb: no token: ${e instanceof Error ? e.message : String(e)}`);
    return undefined;
  }
}

export async function igdbGame(id: number, clientId: string, token: string): Promise<Obj | undefined> {
  return (await igdbPost("games", `${IGDB_GAME_FIELDS} where id = ${Math.trunc(id)}; limit 1;`, clientId, token))[0];
}

/** Title → candidate games (IGDB indexes games; Hasheous indexes ROM dumps and misses modern releases). */
export async function igdbSearch(title: string, limit = 8): Promise<Obj[]> {
  const ready = await igdbReady();
  const safe = [...title.replaceAll('"', " ").trim()].slice(0, 120).join("");
  if (!ready || !safe) return [];
  const body = `search "${safe}"; fields name,first_release_date,platforms.name,category,game_type,version_parent,parent_game; limit ${limit};`;
  try {
    return await igdbPost("games", body, ready.clientId, ready.token);
  } catch (e) {
    logWarn(`igdb search failed: ${e instanceof Error ? e.message : String(e)}`);
    return [];
  }
}

/**
 * Title → IGDB game (port of `_igdb_resolve`). With the system known, only games released on it
 * count; an exact title is pulled forward, a main game before a DLC or an edition of it.
 */
export async function igdbResolve(title: string, hint = ""): Promise<ProviderMatch> {
  const nt = normTitle(title);
  // A result without an id cannot become a match (it would be saved as IGDB game 0 for good).
  let games = (await igdbSearch(title)).filter((g) => {
    const id = igdbPick(g, "id");
    return typeof id === "number" && Number.isSafeInteger(id) && id > 0;
  });
  if (!games.length) return { ok: false, error: "no igdb match" };
  const wanted = platformsFromHint(hint);
  if (wanted.length) {
    games = games.filter((g) => igdbPlatformNames(g).some((n) => platformNameIs(n, wanted)));
    if (!games.length) return { ok: false, error: `no igdb match on ${wanted.join(" or ")}` };
  }
  const rank = (g: Obj): number[] => [
    normTitle(igdbPick(g, "name")) === nt ? 0 : 1,
    Number(igdbPick(g, "category") ?? 0) === 0 ? 0 : 1,
    igdbParentId(g) > 0 ? 1 : 0,
  ];
  const best = [...games].sort((a, b) => {
    const ra = rank(a);
    const rb = rank(b);
    for (let i = 0; i < ra.length; i++) if (ra[i] !== rb[i]) return ra[i]! - rb[i]!;
    return 0;
  })[0]!;
  const plats = igdbPlatformNames(best);
  const shown = plats.find((n) => wanted.length && platformNameIs(n, wanted)) ?? plats[0] ?? "";
  return {
    ok: true,
    provider: "igdb",
    id: igdbPick(best, "id") as number,
    name: labelOf(String(igdbPick(best, "name") ?? title)),
    year: igdbYear(igdbPick(best, "first_release_date")),
    platform: labelOf(shown),
    exact: normTitle(igdbPick(best, "name")) === nt,
  };
}
