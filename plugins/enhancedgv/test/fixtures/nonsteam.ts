// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Synthetic non-Steam world: shortcuts with emulator launch commands, Steam's title search,
 * Hasheous (MCP search, ByHash, DataObjects, the IGDB proxy) and IGDB with a Twitch token. Shapes
 * follow the replies recorded in /home/user/EnhancedGV/scripts/check_*.py.
 */
import type { AppFixture, NetRequest, NetResponse, NetRoute } from "../../../../packages/fake-host/dist/index.js";

/** Values a test must never find in a log line or a tree. */
export const IGDB_CLIENT_ID = "testclientid0123456789";
export const IGDB_CLIENT_SECRET = "testsecretvalue-9f8e7d6c5b";
export const IGDB_TOKEN = "testaccesstoken-abcdef123456";
export const HASHEOUS_APP_KEY = "HKEY-0123456789abcdef0123456789abcdef";

export const SNES_APPID = 3_100_000_001;
export const SWITCH_APPID = 3_100_000_002;
export const PC_APPID = 3_100_000_003;

export function shortcut(appid: number, name: string, exe: string, launchOptions: string, startDir = ""): AppFixture {
  return { appid, name, isShortcut: true, installed: true, shortcut: { exe, startDir, launchOptions } };
}

export const SUPER_METROID = shortcut(SNES_APPID, "Super Metroid", '"/home/deck/Emulation/tools/launchers/retroarch.sh"', '-L cores/snes9x_libretro.so "/home/deck/Emulation/roms/snes/Super Metroid (USA).sfc"');
export const MARIO_KART = shortcut(SWITCH_APPID, "Mario Kart 8 Deluxe", '"/home/deck/Emulation/tools/launchers/ryujinx.sh"', '"/home/deck/Emulation/roms/switch/Mario Kart 8 Deluxe.nsp"');
export const PC_GAME = shortcut(PC_APPID, "Hades", '"/home/deck/Games/Hades/Hades.exe"', "");

const json = (body: unknown, status = 200): NetResponse => ({ status, body: body as NetResponse["body"] });
const bodyText = (req: NetRequest): string => new TextDecoder().decode(req.body);

/** Steam's store search answering `term` with these `[appid, name]` hits. */
export function storeSearchRoute(hits: Record<string, Array<[number, string]>>, opts: { error?: "ENET" } = {}): NetRoute {
  if (opts.error) return { url: /^https:\/\/store\.steampowered\.com\/api\/storesearch\//, error: opts.error };
  return {
    url: /^https:\/\/store\.steampowered\.com\/api\/storesearch\//,
    response: (req) => {
      const term = new URL(req.url).searchParams.get("term") ?? "";
      const items = (hits[term] ?? []).map(([id, name]) => ({ type: "app", id, name }));
      return json({ total: items.length, items });
    },
  };
}

// --- Hasheous -----------------------------------------------------------------------------------

export interface HasheousGame {
  name: string;
  platform: string;
  year?: string;
  /** Reference ROM hashes; the first sha1 that ByHash knows bridges to `id`. */
  roms: Array<{ sha1?: string; md5?: string; crc?: string }>;
  id?: number;
}

export interface HasheousWorld {
  /** Search results per title (every platform filter gets the same list; the plugin filters). */
  search?: Record<string, HasheousGame[]>;
  /** DataObjects/Game/<id>. */
  objects?: Record<number, Record<string, unknown>>;
  /** IGDB proxy: platform id → results per search string; game id → record; company id → name. */
  proxySearch?: Record<number, Record<string, Array<Record<string, unknown>>>>;
  proxyGames?: Record<number, Record<string, unknown>>;
  proxyCompanies?: Record<number, string>;
}

/** A DataObjects/Game record as Hasheous sends it. */
export function hasheousObject(o: { name: string; platform: string; description?: string; logo?: string; publisher?: string; year?: string; igdbId?: number; tags?: string[] }): Record<string, unknown> {
  const attributes: Array<Record<string, unknown>> = [
    { attributeName: "Platform", value: { signatureDataObjects: [{ Platform: o.platform }] } },
  ];
  if (o.description) attributes.push({ attributeName: "AIDescription", value: o.description });
  if (o.logo) attributes.push({ attributeName: "Logo", value: o.logo });
  if (o.tags) attributes.push({ attributeName: "Tags", value: [{ items: o.tags.map((text) => ({ text })) }] });
  return {
    name: o.name,
    attributes,
    publisher: o.publisher ? { name: o.publisher } : null,
    metadata: o.igdbId ? [{ source: "IGDB", status: "Mapped", id: o.igdbId, link: `https://www.igdb.com/games/${o.name.toLowerCase().replaceAll(" ", "-")}` }] : [],
    signatureDataObjects: o.year ? [{ Year: o.year }] : [],
  };
}

export const SUPER_METROID_OBJECT = hasheousObject({
  name: "Super Metroid",
  platform: "Super Nintendo Entertainment System",
  description: "## Overview\n\nSamus returns to **Zebes**.",
  logo: "ABCDEF0123456789",
  publisher: "Nintendo",
  year: "1994",
  igdbId: 1103,
  tags: ["action", "metroidvania", "Action"],
});

export const SUPER_METROID_SEARCH: HasheousGame[] = [
  { name: "Super Metroid (Hack) Redesign", platform: "Super Nintendo Entertainment System - Rom Hack", roms: [{ sha1: "HACK0001" }], id: 7777 },
  { name: "Super Metroid", platform: "Super Nintendo Entertainment System", year: "1994", roms: [{ sha1: "DEAD0001" }, { sha1: "GOOD0001", md5: "m" }], id: 6292 },
];

export function hasheousRoutes(w: HasheousWorld, counters: { byHash: number; mcp: number; proxy: number } = { byHash: 0, mcp: 0, proxy: 0 }): NetRoute[] {
  const byHash = new Map<string, { id: number; name: string }>();
  for (const games of Object.values(w.search ?? {})) {
    for (const g of games) {
      const good = g.roms.find((r) => r.sha1?.startsWith("GOOD") || r.sha1?.startsWith("HACK"));
      if (good?.sha1 && g.id) byHash.set(good.sha1, { id: g.id, name: g.name });
    }
  }
  return [
    {
      url: "https://hasheous.org/api/v1/Mcp",
      method: "POST",
      response: (req) => {
        counters.mcp++;
        const call = JSON.parse(bodyText(req)) as { params: { arguments: { name: string } } };
        const games = (w.search?.[call.params.arguments.name] ?? []).map((g) => ({ name: g.name, platform: { name: g.platform }, year: g.year, roms: g.roms }));
        return json({ jsonrpc: "2.0", id: 1, result: { content: [{ type: "text", text: JSON.stringify({ games }) }] } });
      },
    },
    {
      url: /^https:\/\/hasheous\.org\/api\/v1\/Lookup\/ByHash\/(sha1|md5|crc)\//,
      response: (req) => {
        counters.byHash++;
        const value = decodeURIComponent(req.url.split("/").pop() ?? "");
        const hit = byHash.get(value);
        return hit ? json([{ id: hit.id, name: hit.name }]) : json({ error: "not found" }, 404);
      },
    },
    {
      url: /^https:\/\/hasheous\.org\/api\/v1\/DataObjects\/Game\/\d+$/,
      response: (req) => {
        const id = Number(req.url.split("/").pop());
        const obj = w.objects?.[id];
        return obj ? json(obj) : json({ error: "not found" }, 404);
      },
    },
    {
      url: /^https:\/\/hasheous\.org\/api\/v1\/MetadataProxy\/IGDB\//,
      response: (req) => {
        counters.proxy++;
        const u = new URL(req.url);
        const path = u.pathname.replace("/api/v1/MetadataProxy/IGDB/", "");
        const search = /^Search\/Platform\/(\d+)\/Game$/.exec(path);
        if (search) {
          const hits = w.proxySearch?.[Number(search[1])]?.[u.searchParams.get("SearchString") ?? ""];
          return hits ? json(hits) : json({ error: "no games" }, 404);
        }
        const id = Number(u.searchParams.get("Id"));
        if (path === "Game") return w.proxyGames?.[id] ? json(w.proxyGames[id]) : { status: 200, body: "" };
        if (path === "Company") return w.proxyCompanies?.[id] ? json({ id, name: w.proxyCompanies[id] }) : { status: 200, body: "" };
        return json({ error: "unknown" }, 404);
      },
    },
  ];
}

// --- IGDB ---------------------------------------------------------------------------------------

/** IGDB's expanded record of Super Metroid (id 1103). */
export const IGDB_SUPER_METROID = {
  id: 1103,
  name: "Super Metroid",
  summary: "The third Metroid game.\nSamus lands on Zebes.",
  url: "https://www.igdb.com/games/super-metroid",
  first_release_date: 764035200,
  platforms: [{ id: 19, name: "Super Nintendo Entertainment System" }],
  cover: { id: 1, image_id: "co1abc" },
  screenshots: [
    { id: 10, image_id: "sc10" },
    { id: 11, image_id: "sc11" },
  ],
  artworks: [{ id: 20, image_id: "ar20" }],
  genres: [{ id: 8, name: "Platform" }, { id: 31, name: "Adventure" }],
  involved_companies: [
    { id: 1, developer: true, publisher: false, company: { id: 70, name: "Nintendo R&D1" } },
    { id: 2, developer: false, publisher: true, company: { id: 71, name: "Nintendo" } },
  ],
};

export interface IgdbWorld {
  /** Search replies per title. */
  search?: Record<string, Array<Record<string, unknown>>>;
  games?: Record<number, Record<string, unknown>>;
  /** Status for every api.igdb.com request (401, 429…), instead of the replies above. */
  apiStatus?: number;
  tokenStatus?: number;
  /** Token lifetime in seconds. */
  expiresIn?: number;
}

export function igdbRoutes(w: IgdbWorld, seen: { token: NetRequest[]; api: NetRequest[] } = { token: [], api: [] }): NetRoute[] {
  return [
    {
      url: "https://id.twitch.tv/oauth2/token",
      method: "POST",
      response: (req) => {
        seen.token.push(req);
        if (w.tokenStatus) return json({ status: w.tokenStatus, message: "invalid client secret" }, w.tokenStatus);
        return json({ access_token: IGDB_TOKEN, expires_in: w.expiresIn ?? 5_000_000, token_type: "bearer" });
      },
    },
    {
      url: /^https:\/\/api\.igdb\.com\/v4\/games$/,
      method: "POST",
      response: (req) => {
        seen.api.push(req);
        if (w.apiStatus) return json({ message: "denied" }, w.apiStatus);
        const body = bodyText(req);
        const search = /^search "([^"]*)";/.exec(body);
        if (search) return json(w.search?.[search[1]!] ?? []);
        const id = /where id = (\d+);/.exec(body);
        const game = id ? w.games?.[Number(id[1])] : undefined;
        return json(game ? [game] : []);
      },
    },
  ];
}

/** Secrets of a saved IGDB account. */
export const IGDB_SECRETS = { igdbClientId: IGDB_CLIENT_ID, igdbClientSecret: IGDB_CLIENT_SECRET };
