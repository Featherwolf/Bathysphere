// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** Steam store title search, for matching non-Steam shortcuts to a store page. */
import { cached, type Result } from "../cache/cached.js";
import { getJson } from "../net/http.js";
import { fnv1a64 } from "../util/hash.js";
import { isArrayOf, isNumber, isObj, isString, type Obj } from "../util/shape.js";

export interface SearchItem {
  appid: number;
  name: string;
}

interface SearchResult {
  term: string;
  lang: string;
  cc: string;
  items: SearchItem[];
}

export function searchUrl(term: string, lang: string, cc: string): string {
  return `https://store.steampowered.com/api/storesearch/?${new URLSearchParams({ term, l: lang, cc })}`;
}

/**
 * Apps and games only (bundles and packages have ids of another namespace). The cache key is a hash
 * of the exact query, and the query is stored with the answer and compared on read: a key made of
 * the normalised title once gave every Japanese title the same key, and "ドラゴンクエストVII" was
 * answered with "ファイナルファンタジーVII"'s results.
 */
export function storeSearch(term: string, lang: string, cc: string): Promise<Result<SearchResult>> {
  const key = fnv1a64(`${term}\n${lang}\n${cc}`);
  const accept = (d: Obj) => d.term === term && d.lang === lang && d.cc === cc && isArrayOf(d.items, (it) => isObj(it) && isNumber(it.appid) && isString(it.name));
  return cached<SearchResult>(
    "storesearch",
    key,
    async () => {
      const raw = await getJson(searchUrl(term, lang, cc));
      const items: SearchItem[] = [];
      for (const it of isObj(raw) && Array.isArray(raw.items) ? raw.items.filter(isObj) : []) {
        const type = String(it.type ?? "app").toLowerCase();
        if (typeof it.id === "number" && Number.isInteger(it.id) && it.id > 0 && (type === "app" || type === "game")) {
          items.push({ appid: it.id, name: typeof it.name === "string" ? it.name : "" });
        }
      }
      return { ok: true, term, lang, cc, items };
    },
    { accept },
  );
}
