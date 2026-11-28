// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * In-memory state of the games on screen. Render functions never wait for the network: they read
 * this state, and a part that is missing (or old, or failed a while ago) starts loading, which pushes
 * new trees to the views that show it when it lands. The store details come first; reviews, news and
 * the Deck report land on their own behind a skeleton (the original's two-stage paint).
 */
import { host } from "@bathysphere/sdk";
import type { Result } from "../cache/cached.js";
import { fetchSwitchNews } from "../nonsteam/switchNews.js";
import { isSwitchListing, loadProviderDetails } from "../nonsteam/provider.js";
import type { Resolution } from "../resolve/matches.js";
import { resolveGame, type GameInfo } from "../resolve/resolver.js";
import { fetchAppDetails } from "../steam/appdetails.js";
import { fetchDeck } from "../steam/deck.js";
import { storeLocale } from "../steam/language.js";
import { fetchNews } from "../steam/news.js";
import { fetchReviewList, fetchReviews, type ReviewChip } from "../steam/reviews.js";
import { logWarn } from "../util/log.js";
import { Lru } from "../util/lru.js";
import { noteFetchEnd, noteFetchStart } from "./diag.js";
import { refKey, type AppDetails, type Deck, type News, type Ref, type ReviewItem, type Reviews } from "./types.js";
import { dep, notify } from "./views.js";

export type PartStatus = "loading" | "ok" | "error" | "none";

export interface Part<T> {
  status: PartStatus;
  data?: T;
  error?: string;
  transient?: boolean;
  /** A `none` part that is Steam's answer (no Deck report, no reviews): looked at again like good data. */
  empty?: boolean;
  /** Unix ms of the last settle. */
  settledAt: number;
  /** A background refresh of an answered part is running. */
  refreshing?: boolean;
}

export interface GameState {
  ref: Ref;
  details: Part<AppDetails>;
  reviews: Part<Reviews>;
  news: Part<News>;
  deck: Part<Deck>;
}

type PartName = "details" | "reviews" | "news" | "deck";

/** A failed part is tried again after this long (useAppData's FAILURE_TTL). */
export const FAILURE_RETRY_MS = 60_000;
/** A loaded part is refreshed in the background after this long (the disk cache decides if that costs a request). */
export const DATA_MAX_AGE_MS = 30 * 60_000;

/** Whether a part should (re)load now. */
export function partNeedsLoad(part: Part<unknown> | undefined, now: number): boolean {
  if (!part) return true;
  switch (part.status) {
    case "loading":
      return false;
    case "none":
      return part.empty === true && !part.refreshing && now - part.settledAt >= DATA_MAX_AGE_MS;
    case "error":
      return part.transient !== false && now - part.settledAt >= FAILURE_RETRY_MS;
    case "ok":
      return !part.refreshing && now - part.settledAt >= DATA_MAX_AGE_MS;
  }
}

/** A part holding an answer (data, or Steam's "nothing here"), which a failed refresh must not replace. */
const answered = (part: Part<unknown>): boolean => part.status === "ok" || part.empty === true;

const games = new Lru<string, GameState>(24);
const chipLists = new Lru<string, Part<ReviewItem[]>>(48);
const LOADING: Part<never> = { status: "loading", settledAt: 0 };

const message = (e: unknown): string => (e instanceof Error ? e.message : String(e));

function settle<T>(state: GameState, name: PartName, res: Result<T>): void {
  const key = refKey(state.ref);
  if (games.get(key) !== state) {
    // Dropped while loading (pushed out of memory, cache cleared, settings changed): the result is
    // in the disk cache, and the views showing the game read it from there when they draw again.
    notify(dep.ref(key));
    return;
  }
  const now = Date.now();
  const prev = state[name] as Part<T>;
  let part: Part<T>;
  if (res.ok) {
    const { ok: _ok, ...data } = res;
    part = { status: "ok", data: data as unknown as T, settledAt: now };
  } else if (res.off) part = { status: "none", settledAt: now };
  else if (answered(prev)) part = { ...prev, refreshing: false, settledAt: now };
  else if (res.empty) part = { status: "none", empty: true, settledAt: now };
  else part = { status: "error", error: res.error, transient: res.transient !== false, settledAt: now };
  (state as unknown as Record<PartName, Part<T>>)[name] = part;
  if (name === "details") noteFetchEnd(key, res.ok ? undefined : res.error);
  notify(dep.ref(key));
}

function start<T>(state: GameState, name: PartName, load: () => Promise<Result<T>>): Promise<void> {
  const part = state[name];
  if (answered(part)) part.refreshing = true;
  else (state as unknown as Record<PartName, Part<unknown>>)[name] = { ...LOADING };
  return load()
    .catch((e: unknown): Result<T> => ({ ok: false, error: message(e), transient: true }))
    .then((res) => {
      try {
        settle(state, name, res);
      } catch (e) {
        // A result of a shape nothing expected: an error part, not a part loading for good.
        settle(state, name, { ok: false, error: message(e), transient: true });
      }
    });
}

function loadSteam(state: GameState, now: number): void {
  const appid = state.ref.id;
  const { lang, cc } = storeLocale();
  if (partNeedsLoad(state.details, now)) {
    noteFetchStart(refKey(state.ref));
    void start(state, "details", () => fetchAppDetails(appid, lang, cc));
  }
  if (partNeedsLoad(state.reviews, now)) void start(state, "reviews", () => fetchReviews(appid, lang));
  if (partNeedsLoad(state.news, now)) void start(state, "news", () => fetchNews(appid));
  if (partNeedsLoad(state.deck, now)) void start(state, "deck", () => fetchDeck(appid, lang));
}

/** A non-Steam listing: details first, then (for a Switch game) its update history; no reviews or Deck report. */
function loadProvider(state: GameState, now: number): void {
  if (!partNeedsLoad(state.details, now)) return;
  noteFetchStart(refKey(state.ref));
  void start(state, "details", () => loadProviderDetails(state.ref)).then(() => {
    const d = state.details.data;
    if (state.details.status !== "ok" || !d || !isSwitchListing(d)) {
      state.news = { status: "none", settledAt: Date.now() };
      notify(dep.ref(refKey(state.ref)));
      return;
    }
    // No article, or the site failed: the section says "No recent updates", as the original did.
    void start(state, "news", async () => {
      const res = await fetchSwitchNews(d.name);
      return res.ok ? res : { ok: true as const, items: [] };
    });
  });
}

/** The state of a game's store data, starting whatever is missing, old or due a retry. */
export function gameState(ref: Ref, now = Date.now()): GameState {
  const key = refKey(ref);
  let state = games.get(key);
  if (!state) {
    // A part never loaded is a failure due a retry now, so the loaders below pick it up.
    const due = (): Part<never> => ({ status: "error", transient: true, settledAt: -Infinity });
    const none = (): Part<never> => ({ status: "none", settledAt: 0 });
    state =
      ref.provider === "steam"
        ? { ref, details: due(), reviews: due(), news: due(), deck: due() }
        : { ref, details: due(), reviews: none(), news: { ...LOADING }, deck: none() };
    games.set(key, state);
  }
  if (ref.provider === "steam") loadSteam(state, now);
  else loadProvider(state, now);
  return state;
}

/** The state of a game already in memory, without starting anything (diagnostics). */
export function peekGame(ref: Ref): GameState | undefined {
  return games.get(refKey(ref));
}

/** Forgets loaded games: all of them, or those of non-Steam sources (settings or credentials changed). */
export function forgetGames(which: "all" | "providers"): void {
  if (which === "all") {
    games.clear();
    chipLists.clear();
    return;
  }
  for (const [key, state] of [...games.entries()]) if (state.ref.provider !== "steam") games.delete(key);
}

// --- review filter chips -----------------------------------------------------------------------

const chipKey = (appid: number, chip: ReviewChip): string => `${appid}:${chip}:${storeLocale().lang}`;

export function chipPart(appid: number, chip: ReviewChip): Part<ReviewItem[]> | undefined {
  return chipLists.get(chipKey(appid, chip));
}

/**
 * Loads the newest reviews for a chip unless they are in memory. A failure is kept only until the
 * next time the chip is chosen (the original never cached a failed filter).
 */
export async function loadChip(appid: number, chip: ReviewChip): Promise<void> {
  const key = chipKey(appid, chip);
  const part = chipLists.get(key);
  if (part && (part.status === "ok" || part.status === "loading")) return;
  chipLists.set(key, { ...LOADING });
  notify(dep.chips(appid));
  const res = await fetchReviewList(appid, chip, storeLocale().lang).catch((e: unknown) => ({ ok: false as const, error: String(e) }));
  chipLists.set(key, res.ok ? { status: "ok", data: res.list, settledAt: Date.now() } : { status: "error", error: res.error, settledAt: Date.now() });
  notify(dep.chips(appid));
}

// --- resolution ------------------------------------------------------------------------------------

interface ResolutionEntry {
  state: Resolution | undefined;
  promise: Promise<void>;
}

const resolutions = new Lru<number, ResolutionEntry>(64);

/**
 * The game's resolution, or undefined while it is being worked out. A Steam game's is one storage
 * read, so it is awaited; a shortcut's may need searches, which run in the background. One that
 * failed for now (a request or a broker call) is worked out again a minute later by itself, and
 * the views showing the game redrawn: nothing else would ask while the view stays open.
 */
export async function resolution(game: GameInfo): Promise<Resolution | undefined> {
  let entry = resolutions.get(game.appid);
  if (!entry) {
    const e: ResolutionEntry = { state: undefined, promise: Promise.resolve() };
    e.promise = resolveGame(game)
      .catch((err: unknown): Resolution => ({ status: "unmatched", name: "", year: "", source: "auto", systems: [], reason: message(err), transient: true }))
      .then((r) => {
        e.state = r;
        if (resolutions.get(game.appid) !== e) return;
        notify(dep.game(game.appid));
        if (r.transient) {
          setTimeout(() => {
            if (resolutions.get(game.appid) !== e) return;
            resolutions.delete(game.appid);
            notify(dep.game(game.appid));
          }, FAILURE_RETRY_MS);
        }
      });
    resolutions.set(game.appid, e);
    entry = e;
  }
  if (!entry.state && !game.isShortcut) await entry.promise;
  return entry.state;
}

/** A resolution already worked out, without starting one (diagnostics). */
export function peekResolution(appid: number): Resolution | undefined {
  return resolutions.get(appid)?.state;
}

/** Drops resolutions so they are worked out again: one game's (its match changed) or all. */
export function forgetResolution(appid?: number): void {
  if (appid === undefined) resolutions.clear();
  else resolutions.delete(appid);
}

// --- library facts ------------------------------------------------------------------------------------

const infos = new Lru<number, { info: GameInfo; at: number }>(64);
const INFO_MAX_AGE_MS = 5 * 60_000;

/** Name and kind of a library app (`steam.apps.details`, remembered for 5 minutes). */
export async function gameInfo(appid: number): Promise<GameInfo> {
  const hit = infos.get(appid);
  if (hit && Date.now() - hit.at < INFO_MAX_AGE_MS) return hit.info;
  let info: GameInfo;
  try {
    const d = await host.steam.apps.details(appid);
    info = { appid, name: d.name, isShortcut: d.isShortcut };
  } catch {
    info = { appid, name: "", isShortcut: false };
  }
  infos.set(appid, { info, at: Date.now() });
  return info;
}

// --- prefetch ------------------------------------------------------------------------------------

/** A page must stay open this long before its store data is fetched ahead of the section. */
const PREFETCH_DELAY_MS = 500;
const PREFETCH_EVERY_MS = 10_000;
const lastPrefetch = new Lru<number, number>(64);
let prefetchTimer: ReturnType<typeof setTimeout> | undefined;
let prefetchNext: number | undefined;
let prefetching = false;

async function prefetch(appid: number): Promise<void> {
  const now = Date.now();
  if (now - (lastPrefetch.get(appid) ?? 0) < PREFETCH_EVERY_MS) return;
  lastPrefetch.set(appid, now);
  const res = await resolution(await gameInfo(appid));
  if (res?.status === "content" && res.ref) gameState(res.ref);
}

/** Runs the newest wanted prefetch, one at a time; pages left meanwhile are skipped. */
async function drainPrefetch(): Promise<void> {
  if (prefetching) return;
  prefetching = true;
  try {
    for (let appid = prefetchNext; appid !== undefined; appid = prefetchNext) {
      prefetchNext = undefined;
      await prefetch(appid).catch((e: unknown) => logWarn(`prefetch failed: ${message(e)}`));
    }
  } finally {
    prefetching = false;
  }
}

/**
 * A game page opened in Steam: its store fetch starts before the section asks, once the page has
 * stayed open for 500 ms. Scrolling through the library opens a page per step, and fetching each
 * would spend the call budget (50/s) the page the user stops on needs.
 */
export function prefetchSoon(appid: number): void {
  prefetchNext = appid;
  if (prefetchTimer !== undefined) clearTimeout(prefetchTimer);
  prefetchTimer = setTimeout(() => {
    prefetchTimer = undefined;
    void drainPrefetch();
  }, PREFETCH_DELAY_MS);
}
