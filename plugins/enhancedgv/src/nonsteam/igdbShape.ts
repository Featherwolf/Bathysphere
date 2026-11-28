// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Reading IGDB game records, whether they come from IGDB's own API or from Hasheous' IGDB proxy
 * (a C# service whose field casing and list shapes differ). Shared by igdb.ts, proxy.ts and
 * provider.ts.
 */

export type Obj = Record<string, unknown>;
export const isObj = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);

export const IGDB_IMG_CDN = "https://images.igdb.com/igdb/image/upload";
export const IGDB_SIZE_COVER = "t_cover_big";
export const IGDB_SIZE_THUMB = "t_screenshot_med";
export const IGDB_SIZE_FULL = "t_1080p";

/** A title match from IGDB or Hasheous (the shape every resolver returns). */
export type ProviderMatch =
  | { ok: true; provider: "igdb" | "hasheous"; id: number; name: string; year: string; platform: string; exact: boolean }
  | { ok: false; error: string };

/**
 * The first present field among `names`, trying the spellings the proxy may use (snake_case,
 * PascalCase, camelCase, no underscores). `null` and `""` count as absent.
 */
export function igdbPick(obj: unknown, ...names: string[]): unknown {
  if (!isObj(obj)) return undefined;
  for (const n of names) {
    const pascal = n
      .split("_")
      .map((w) => w.slice(0, 1).toUpperCase() + w.slice(1))
      .join("");
    const candidates = [n, n.slice(0, 1).toUpperCase() + n.slice(1), n.slice(0, 1).toLowerCase() + n.slice(1), n.replaceAll("_", ""), n.replaceAll("_", "").toLowerCase(), pascal];
    for (const c of candidates) {
      const v = obj[c];
      if (v !== undefined && v !== null && v !== "") return v;
    }
  }
  return undefined;
}

export function igdbList(obj: unknown, name: string): Obj[] {
  const v = igdbPick(obj, name);
  return Array.isArray(v) ? v.filter(isObj) : [];
}

/** A sized image on IGDB's public CDN (keyless). */
export function igdbImg(imageHash: unknown, size: string): string {
  const h = String(imageHash ?? "").replace(/[^A-Za-z0-9_-]/g, "");
  return h ? `${IGDB_IMG_CDN}/${size}/${h}.jpg` : "";
}

function asInt(v: unknown): number {
  const id = isObj(v) ? igdbPick(v, "id") : v;
  const n = typeof id === "number" ? id : typeof id === "string" && /^\d+$/.test(id.trim()) ? Number(id) : 0;
  return Number.isSafeInteger(n) && n > 0 ? n : 0;
}

/** An add-on (DLC, expansion, bundle, mod, episode, season, pack, update) rather than a game. */
export function igdbIsAddon(game: unknown): boolean {
  return [1, 2, 3, 5, 6, 7, 13, 14].includes(asInt(igdbPick(game, "game_type", "category")));
}

/** The game an entry stands for: what it is an edition of, or what an add-on adds to; 0 for a game of its own. */
export function igdbParentId(game: unknown): number {
  const edition = asInt(igdbPick(game, "version_parent"));
  if (edition) return edition;
  return igdbIsAddon(game) ? asInt(igdbPick(game, "parent_game")) : 0;
}

/**
 * A proxy record in IGDB's own shape: the proxy writes a list reference as {"<id>": {...}} and may
 * send dates as ISO strings instead of Unix seconds.
 */
export function fromHasheousProxy(game: Obj): Obj {
  const out: Obj = {};
  for (const [k, v] of Object.entries(game)) {
    out[k] = isObj(v) && Object.keys(v).length > 0 && Object.keys(v).every((x) => /^\d+$/.test(x)) ? Object.values(v).filter(isObj) : v;
  }
  const ts = igdbPick(out, "first_release_date");
  if (typeof ts === "string" && !/^\d+$/.test(ts.trim())) {
    const iso = /[zZ]|[+-]\d\d:?\d\d$/.test(ts.trim()) ? ts.trim() : `${ts.trim()}Z`;
    const ms = Date.parse(iso);
    if (Number.isFinite(ms)) out.first_release_date = Math.floor(ms / 1000);
  }
  return out;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

function utcDate(ts: unknown): Date | undefined {
  const n = typeof ts === "number" ? ts : typeof ts === "string" && /^\d+$/.test(ts) ? Number(ts) : NaN;
  if (!Number.isFinite(n) || n <= 0) return undefined;
  const d = new Date(n * 1000);
  return Number.isNaN(d.getTime()) ? undefined : d;
}

/** IGDB's release timestamp as Steam writes dates ("20 Sep, 2019"), in English like Steam's own. */
export function igdbReleaseDate(ts: unknown): string {
  const d = utcDate(ts);
  return d ? `${String(d.getUTCDate()).padStart(2, "0")} ${MONTHS[d.getUTCMonth()]}, ${d.getUTCFullYear()}` : "";
}

export function igdbYear(ts: unknown): string {
  const d = utcDate(ts);
  return d ? String(d.getUTCFullYear()) : "";
}

export function igdbPlatformNames(game: unknown): string[] {
  return igdbList(game, "platforms")
    .map((p) => String(igdbPick(p, "name") ?? ""))
    .filter(Boolean);
}
