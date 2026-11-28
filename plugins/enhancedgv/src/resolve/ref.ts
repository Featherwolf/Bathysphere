// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** What the user types into "Match to": a Steam app ID or store link, igdb:ID, hasheous:ID or an igdb.com link. */
import type { Provider } from "../model/types.js";

/** A numeric appid, a Steam store URL (…/app/<id>/…), or a number of 3+ digits inside other text. */
export function parseAppid(input: unknown): number | undefined {
  const s = String(input ?? "").trim();
  const fromUrl = /\/app\/(\d+)/.exec(s);
  const digits = fromUrl?.[1] ?? (/^\d+$/.test(s) ? s : /\b(\d{3,})\b/.exec(s)?.[1]);
  if (digits === undefined) return undefined;
  const n = Number(digits);
  return Number.isSafeInteger(n) && n > 0 && n <= 4294967295 ? n : undefined;
}

/**
 * A typed source reference (port of `_parse_ref`). A bare number keeps meaning a Steam appid; a
 * prefix says "not Steam". An igdb.com/games/<slug> link gives id 0: it is resolved by name.
 */
export function parseRef(input: unknown): { provider: Provider; id: number } | undefined {
  const s = String(input ?? "").trim();
  if (!s) return undefined;
  const prefixed = /^(igdb|hasheous|steam)\s*[:/#]?\s*(\d+)$/i.exec(s);
  if (prefixed) {
    const id = Number(prefixed[2]);
    return Number.isSafeInteger(id) ? { provider: prefixed[1]!.toLowerCase() as Provider, id } : undefined;
  }
  if (/\bigdb\.com\/games\//i.test(s)) return { provider: "igdb", id: 0 };
  if (/hasheous\.org/i.test(s)) {
    const m = /\/(\d+)/.exec(s);
    return m ? { provider: "hasheous", id: Number(m[1]) } : undefined;
  }
  const appid = parseAppid(s);
  return appid ? { provider: "steam", id: appid } : undefined;
}

/** The slug of an igdb.com/games/<slug> link, as words for a search. */
export function igdbSlug(input: unknown): string {
  const m = /igdb\.com\/games\/([A-Za-z0-9\-_]+)/i.exec(String(input ?? ""));
  return m ? m[1]!.replaceAll("-", " ") : "";
}
