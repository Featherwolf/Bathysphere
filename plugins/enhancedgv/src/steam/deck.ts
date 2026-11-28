// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** Steam Deck compatibility reports. */
import { cached, type Result } from "../cache/cached.js";
import type { Deck } from "../model/types.js";
import { getJson } from "../net/http.js";
import { labelOf, MAX_LIST_ITEMS } from "../util/bounds.js";
import { isArrayOf, isNumber, isObj, isString, type Obj } from "../util/shape.js";

export function deckUrl(appid: number, lang: string): string {
  return `https://store.steampowered.com/saleaction/ajaxgetdeckappcompatibilityreport?${new URLSearchParams({ nAppID: String(appid), l: lang })}`;
}

/** `#SteamDeckVerified_TestResult_InterfaceTextIsLegible` gives `InterfaceTextIsLegible`. */
export function noteToken(locToken: unknown): string {
  const tok = labelOf(String(locToken ?? "")).replace(/^#+/, "");
  return tok ? tok.split("_").pop()! : "";
}

/**
 * The report (port of `get_deck` / `_normalize_deck`). Steam answering without `results`, or with
 * `success` other than 1, has no report for the app: the section's empty state. `results` present
 * but empty is the Unknown rating, as the original's `results or {}`.
 */
export function deckFromReply(raw: unknown): Result<Deck> {
  if (!isObj(raw)) return { ok: false, error: "deck report unreadable", transient: true };
  if (raw.success !== 1 || !("results" in raw)) return { ok: false, error: "no deck report", transient: false, empty: true };
  const r = isObj(raw.results) ? raw.results : {};
  const category = typeof r.resolved_category === "number" ? r.resolved_category : 0;
  const notes = (Array.isArray(r.resolved_items) ? r.resolved_items.filter(isObj) : []).slice(0, MAX_LIST_ITEMS).map((item) => ({
    displayType: typeof item.display_type === "number" ? item.display_type : 0,
    token: noteToken(item.loc_token),
  }));
  return { ok: true, category, notes };
}

function isDeck(d: Obj): boolean {
  return isNumber(d.category) && isArrayOf(d.notes, (n) => isObj(n) && isNumber(n.displayType) && isString(n.token));
}

/** The report is the same in every language (Steam's client localises the tokens), so one cache entry per app. */
export function fetchDeck(appid: number, lang: string): Promise<Result<Deck>> {
  return cached<Deck>("deck", String(appid), async () => deckFromReply(await getJson(deckUrl(appid, lang))), { accept: isDeck });
}
