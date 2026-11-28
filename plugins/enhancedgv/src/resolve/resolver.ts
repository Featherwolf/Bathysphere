// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Which source a library game's store panel shows (port of `resolve_game`): a saved match wins; a
 * Steam game is its own store page; a non-Steam shortcut is searched on Steam by title, an exact
 * title winning, and otherwise (with non-Steam sources on) on IGDB and Hasheous, filtered to the
 * system its launch command names, before Steam's best guess is taken. The answer is saved, except
 * when Steam's search failed (Steam never got a say) or the page it points at has no store data.
 */
import { host } from "@bathysphere/sdk";
import type { TranslationKey } from "../i18n/en.js";
import { nonSteamSourcesOn } from "../model/settings.js";
import type { Provider } from "../model/types.js";
import { credentialPresence, hasheousKey } from "../nonsteam/credentials.js";
import { fetchHasheousGame, hasheousResolve } from "../nonsteam/hasheous.js";
import { igdbResolve } from "../nonsteam/igdb.js";
import type { ProviderMatch } from "../nonsteam/igdbShape.js";
import { detectPlatform, type Launch } from "../nonsteam/platform.js";
import { igdbDelta } from "../nonsteam/provider.js";
import { hasheousIgdbResolve } from "../nonsteam/proxy.js";
import { fetchAppDetails } from "../steam/appdetails.js";
import { storeLocale } from "../steam/language.js";
import { storeSearch } from "../steam/search.js";
import { normTitle, yearFrom } from "../util/text.js";
import {
  deleteMatch,
  dropStaleMatch,
  MATCH_GENERATION,
  needsRedo,
  readMatch,
  recordToResolution,
  writeAutoMatch,
  writeMatch,
  type MatchRecord,
  type Resolution,
} from "./matches.js";
import { igdbSlug, parseRef } from "./ref.js";

export interface GameInfo {
  appid: number;
  isShortcut: boolean;
  /** The library title (a shortcut's name is what it is searched by). */
  name: string;
}

/** A shortcut's launch command; it stays in the sandbox (only a system name is ever sent). */
async function shortcutLaunch(appid: number): Promise<Launch | undefined> {
  try {
    const s = (await host.steam.apps.details(appid)).shortcut;
    return s ? { exe: s.exe, args: s.launchOptions, dir: s.startDir } : undefined;
  } catch {
    return undefined;
  }
}

/** IGDB through the user's Hasheous key, then the user's own IGDB account, then Hasheous' ROM index. */
async function providerMatch(title: string, hint: string): Promise<ProviderMatch> {
  let h: ProviderMatch = { ok: false, error: "" };
  const key = await hasheousKey();
  if (hint && key) h = await hasheousIgdbResolve(title, hint, key);
  // The user's own account only when the proxy found no exact title, and preferred only for an exact one.
  if (credentialPresence().igdb && !(h.ok && h.exact)) {
    const own = await igdbResolve(title, hint);
    if (own.ok && (!h.ok || own.exact)) h = own;
  }
  return h.ok ? h : hasheousResolve(title, hint);
}

export async function resolveGame(game: GameInfo): Promise<Resolution> {
  const { lang, cc } = storeLocale();
  const on = nonSteamSourcesOn();
  const hint = game.isShortcut ? detectPlatform(await shortcutLaunch(game.appid)).join("|") : "";
  const systems = hint ? hint.split("|") : [];
  // A Steam game is its own store page; nothing needs saving for it.
  const ownPage: Resolution = { status: "content", ref: { provider: "steam", id: game.appid }, name: "", year: "", source: "auto", systems };
  let rec: MatchRecord | undefined;
  try {
    rec = await readMatch(game.appid);
  } catch (e) {
    // The saved match can't be read now (storage busy, the call budget spent): a Steam game still
    // shows its own page, and is worked out again later in case the user matched it elsewhere.
    if (!game.isShortcut) return { ...ownPage, transient: true };
    throw e;
  }
  if (rec && !needsRedo(rec, hint, on)) return recordToResolution(rec, on, systems);
  if (!game.isShortcut) return ownPage;

  const search = await storeSearch(game.name, lang, cc);
  const items = search.ok ? search.items : [];
  const nt = normTitle(game.name);
  let storeAppid = nt ? items.find((it) => normTitle(it.name) === nt)?.appid : undefined;
  if (storeAppid === undefined) {
    // No exact Steam title: an emulated game is usually the wrong Steam hit ("Sonic 4" for a
    // Genesis "Sonic the Hedgehog"), so IGDB and Hasheous get asked before Steam's guess is taken.
    if (on) {
      const h = await providerMatch(game.name, hint);
      if (h.ok) {
        const found: MatchRecord = {
          provider: h.provider,
          providerId: h.id,
          platform: h.platform,
          name: h.name,
          year: h.year,
          hint,
          source: "auto",
          gen: MATCH_GENERATION,
          ts: Date.now(),
        };
        if (!search.ok) return { ...recordToResolution(found, on, systems), transient: true };
        return recordToResolution(await writeAutoMatch(game.appid, found, hint, on), on, systems);
      }
    }
    const best = items[0];
    if (!best) {
      // A guess saved before the system was known, and nothing on that system matches now.
      if (search.ok && rec && needsRedo(rec, hint, on)) await dropStaleMatch(game.appid, hint, on);
      return search.ok
        ? { status: "unmatched", name: "", year: "", source: "auto", systems, reason: "no store match for title" }
        : { status: "unmatched", name: "", year: "", source: "auto", systems, reason: search.error, transient: true };
    }
    storeAppid = best.appid;
  }
  const details = await fetchAppDetails(storeAppid, lang, cc);
  if (!details.ok) return { status: "unmatched", name: "", year: "", source: "auto", systems, reason: details.error, transient: details.transient !== false };
  const found: MatchRecord = { storeAppid, name: details.name, year: yearFrom(details.releaseDate), source: "auto", gen: MATCH_GENERATION, ts: Date.now() };
  return recordToResolution(await writeAutoMatch(game.appid, found, hint, on), on, systems);
}

export type Lookup =
  | { ok: true; provider: Provider; id: number; name: string; year: string }
  | { ok: false; message: TranslationKey; vars?: Record<string, string> };

/** Checks what the user typed into "Match to" and finds the listing's name and year (port of `lookup_store_app`). */
export async function lookupRef(input: string): Promise<Lookup> {
  const parsed = parseRef(input);
  if (!parsed) return { ok: false, message: "lookup.badRef" };
  const { lang, cc } = storeLocale();
  if (parsed.provider === "steam") {
    const d = await fetchAppDetails(parsed.id, lang, cc);
    return d.ok
      ? { ok: true, provider: "steam", id: parsed.id, name: d.name, year: yearFrom(d.releaseDate) }
      : { ok: false, message: "lookup.noStoreData", vars: { error: d.error } };
  }
  if (!nonSteamSourcesOn()) return { ok: false, message: "lookup.nonSteamOff" };
  if (parsed.provider === "igdb") {
    if (!parsed.id) {
      const found = await igdbResolve(igdbSlug(input));
      return found.ok ? { ok: true, provider: "igdb", id: found.id, name: found.name, year: found.year } : { ok: false, message: "lookup.igdbNoLink" };
    }
    const access = credentialPresence();
    if (!access.igdb && !access.hasheousKey) return { ok: false, message: "lookup.igdbNoAccess" };
    const delta = await igdbDelta(parsed.id);
    return delta.name ? { ok: true, provider: "igdb", id: parsed.id, name: delta.name, year: yearFrom(delta.releaseDate) } : { ok: false, message: "lookup.igdbNoGame" };
  }
  const game = await fetchHasheousGame(parsed.id);
  return game.ok && game.name
    ? { ok: true, provider: "hasheous", id: parsed.id, name: game.name, year: game.releaseDate }
    : { ok: false, message: "lookup.hasheousNoGame" };
}

/** Saves the user's choice: sticky, never redone by automatic matching. */
export function setMatch(appid: number, look: Extract<Lookup, { ok: true }>): Promise<void> {
  const base = { name: look.name, year: look.year, source: "manual" as const, ts: Date.now() };
  return writeMatch(appid, look.provider === "steam" ? { ...base, storeAppid: look.id } : { ...base, provider: look.provider, providerId: look.id });
}

/** "Leave unmatched": a sticky empty match, never searched again until "Detect again". */
export function blankMatch(appid: number): Promise<void> {
  return writeMatch(appid, { name: "", year: "", source: "cleared", ts: Date.now() });
}

/** "Detect again": the saved match goes, and automatic matching runs on the next open. */
export function clearMatch(appid: number): Promise<void> {
  return deleteMatch(appid);
}
