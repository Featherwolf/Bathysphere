// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The on-disk cache under the plugin's `files/` (port of main.py's cache): one JSON file per
 * resource, `cache/<version>-<generation>/<kind>/<key>.json` holding `{fetchedAt, negative, data}`.
 *
 * - Per-kind TTLs; failures ("negative" entries) live 120 s (switch_news 1 h); a good entry is still
 *   served for 7 days past its TTL while a refresh runs (stale-while-revalidate).
 * - Clearing switches to a new generation directory, so it is instant; the old directory and those
 *   of earlier cache versions are deleted in the background, slower than the broker's budget allows
 *   (one `fs.delete` per file, and `fs.list` is not recursive).
 * - An index of path → {fetchedAt, bytes} is kept in memory and in `index.json`; above 24 MiB the
 *   oldest entries go until 16 MiB remain, leaving the 50 MiB files quota room for page downloads.
 */
import { host, isHostError } from "@bathysphere/sdk";
import { sleep } from "../util/async.js";
import { fnv1a64 } from "../util/hash.js";
import { logWarn } from "../util/log.js";
import { utf8Length } from "../util/text.js";
import { TMP_DIR } from "../net/saved.js";

/** Bump when cached shapes change: the new version starts from an empty directory. */
export const CACHE_VERSION = "v1";
const ROOT = "cache";
const GEN_KEY = "cacheGen";

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
/** Time to live of a good entry, per kind (main.py TTL). Unlisted kinds: 1 h. */
const TTL: Record<string, number> = {
  appdetails: DAY,
  deck: DAY,
  reviews_sum: HOUR,
  reviews_30d: HOUR,
  reviews_deck: HOUR,
  news_posts: HOUR,
  storesearch: HOUR,
  hasheous: 7 * DAY,
  igdb: 7 * DAY,
  switch_news: DAY,
};
const NEGATIVE_TTL = 120_000;
/** An entry dated further ahead than this was written while the device clock was ahead. */
const CLOCK_SKEW_MS = 5 * 60_000;
const NEGATIVE_TTL_OVERRIDE: Record<string, number> = { switch_news: HOUR };
const STALE_GRACE = 7 * DAY;
const EVICT_ABOVE = 24 * 1024 * 1024;
const EVICT_TO = 16 * 1024 * 1024;
/** fs.write carries its data inline (768 KiB encoded); bigger entries are not cached. */
const MAX_ENTRY_BYTES = 700 * 1024;
/** Background deletes per second: well under the broker's 50 calls/s. */
const DELETES_PER_SECOND = 20;
const INDEX_FLUSH_MS = 10_000;

export interface Entry {
  fetchedAt: number;
  negative: boolean;
  data: unknown;
}

export type Freshness = "fresh" | "stale" | "expired";

/** How usable an entry is at `now`: fresh, servable while it refreshes, or useless. */
export function freshness(entry: Entry, kind: string, now: number): Freshness {
  const age = now - entry.fetchedAt;
  // Its real age is unknown: a failure is worth nothing, good data is shown while it refreshes.
  if (age < -CLOCK_SKEW_MS) return entry.negative ? "expired" : "stale";
  const ttl = entry.negative ? (NEGATIVE_TTL_OVERRIDE[kind] ?? NEGATIVE_TTL) : (TTL[kind] ?? HOUR);
  if (age < ttl) return "fresh";
  // A stale failure is worthless; only a good entry is served while it refreshes.
  return !entry.negative && age < ttl + STALE_GRACE ? "stale" : "expired";
}

/** A file name segment (SPEC §3.2 package paths): [A-Za-z0-9_.-], starting with an alphanumeric. */
export function safeSegment(s: string): string {
  const cleaned = s.replace(/[^A-Za-z0-9_.-]/g, "_");
  const seg = /^[A-Za-z0-9]/.test(cleaned) ? cleaned : `k${cleaned}`;
  return seg.length <= 120 ? seg : `${seg.slice(0, 100)}_${fnv1a64(s)}`;
}

interface IndexRecord {
  at: number;
  bytes: number;
}

let generation = 0;
let index = new Map<string, IndexRecord>();
let indexDirty = false;
let flushTimer: ReturnType<typeof setTimeout> | undefined;

function dir(): string {
  return `${ROOT}/${CACHE_VERSION}-${generation}`;
}

function entryPath(kind: string, key: string): string {
  return `${dir()}/${safeSegment(kind)}/${safeSegment(key)}.json`;
}

// --- background deletion -------------------------------------------------------------------

const deleteQueue: string[] = [];
let janitorRunning = false;

/** Deletes `path` (a file or a whole directory tree) at the background pace. */
function scheduleDelete(path: string): void {
  deleteQueue.push(path);
  if (!janitorRunning) void runJanitor();
}

async function deleteTree(path: string): Promise<void> {
  let entries: Array<{ name: string; dir: boolean }>;
  try {
    entries = await host.fs.list(path);
  } catch (e) {
    if (isHostError(e, "ENOENT")) return;
    await host.fs.delete(path).catch(() => undefined); // a file, not a directory
    return;
  }
  for (const e of entries) {
    const child = `${path}/${e.name}`;
    if (e.dir) await deleteTree(child);
    else {
      await host.fs.delete(child).catch(() => undefined);
      await sleep(1000 / DELETES_PER_SECOND);
    }
  }
  await host.fs.delete(path).catch(() => undefined);
}

async function runJanitor(): Promise<void> {
  janitorRunning = true;
  try {
    for (let next = deleteQueue.shift(); next !== undefined; next = deleteQueue.shift()) {
      try {
        await deleteTree(next);
      } catch (e) {
        logWarn(`cache cleanup of ${next} stopped: ${e instanceof Error ? e.message : String(e)}`);
      }
    }
  } finally {
    janitorRunning = false;
  }
}

// --- index -----------------------------------------------------------------------------------

function markDirty(): void {
  indexDirty = true;
  if (flushTimer === undefined) {
    flushTimer = setTimeout(() => {
      flushTimer = undefined;
      void flushIndex();
    }, INDEX_FLUSH_MS);
  }
}

export async function flushIndex(): Promise<void> {
  if (flushTimer !== undefined) {
    clearTimeout(flushTimer);
    flushTimer = undefined;
  }
  if (!indexDirty) return;
  indexDirty = false;
  const entries: Record<string, [number, number]> = {};
  for (const [path, r] of index) entries[path] = [r.at, r.bytes];
  try {
    await host.fs.write(`${dir()}/index.json`, JSON.stringify({ v: 1, entries }));
  } catch (e) {
    logWarn(`cache index not saved: ${e instanceof Error ? e.message : String(e)}`);
  }
}

async function loadIndex(): Promise<void> {
  index = new Map();
  try {
    const raw = JSON.parse(await host.fs.read(`${dir()}/index.json`)) as { entries?: Record<string, [number, number]> };
    for (const [path, rec] of Object.entries(raw.entries ?? {})) {
      if (Array.isArray(rec) && typeof rec[0] === "number" && typeof rec[1] === "number") index.set(path, { at: rec[0], bytes: rec[1] });
    }
  } catch {
    // No index yet (or a damaged one): entries written before a crash are found again as they are read.
  }
}

function totalBytes(): number {
  let n = 0;
  for (const r of index.values()) n += r.bytes;
  return n;
}

/** Drops the oldest entries until the cache is under 16 MiB (called above 24 MiB or on EQUOTA). */
async function evict(): Promise<void> {
  const byAge = [...index.entries()].sort((a, b) => a[1].at - b[1].at);
  let total = totalBytes();
  for (const [path, r] of byAge) {
    if (total <= EVICT_TO) break;
    index.delete(path);
    total -= r.bytes;
    markDirty();
    await host.fs.delete(path).catch(() => undefined);
  }
}

// --- public API ---------------------------------------------------------------------------------

/** Reads the generation and the index, and schedules the removal of directories no longer used. */
export async function initCache(): Promise<void> {
  const g = await host.storage.get<number>(GEN_KEY).catch(() => null);
  generation = typeof g === "number" && Number.isSafeInteger(g) && g >= 0 ? g : 0;
  await loadIndex();
  void host.fs
    .list(ROOT)
    .then((entries) => {
      const current = `${CACHE_VERSION}-${generation}`;
      for (const e of entries) if (e.name !== current) scheduleDelete(`${ROOT}/${e.name}`);
    })
    .catch(() => undefined);
  scheduleDelete(TMP_DIR);
}

export async function readEntry(kind: string, key: string, now = Date.now()): Promise<{ data: unknown; fresh: boolean } | undefined> {
  const path = entryPath(kind, key);
  let entry: Entry;
  try {
    entry = JSON.parse(await host.fs.read(path)) as Entry;
  } catch {
    return undefined;
  }
  if (typeof entry !== "object" || entry === null || typeof entry.fetchedAt !== "number") return undefined;
  if (!index.has(path)) {
    index.set(path, { at: entry.fetchedAt, bytes: 0 });
    markDirty();
  }
  const state = freshness(entry, kind, now);
  return state === "expired" ? undefined : { data: entry.data, fresh: state === "fresh" };
}

export async function writeEntry(kind: string, key: string, data: unknown, negative = false): Promise<void> {
  const path = entryPath(kind, key);
  const fetchedAt = Date.now();
  const body = JSON.stringify({ fetchedAt, negative, data } satisfies Entry);
  const bytes = utf8Length(body);
  if (bytes > MAX_ENTRY_BYTES) return;
  const write = () => host.fs.write(path, body);
  try {
    await write();
  } catch (e) {
    if (!isHostError(e, "EQUOTA")) {
      logWarn(`cache write failed (${kind}): ${e instanceof Error ? e.message : String(e)}`);
      return;
    }
    await evict();
    try {
      await write();
    } catch {
      return;
    }
  }
  index.set(path, { at: fetchedAt, bytes });
  markDirty();
  if (totalBytes() > EVICT_ABOVE) void evict();
}

/** Caches a failure, unless a good entry is on disk: a failed refresh never replaces good data. */
export async function writeNegative(kind: string, key: string, data: unknown): Promise<void> {
  try {
    const existing = JSON.parse(await host.fs.read(entryPath(kind, key))) as Entry;
    if (existing && existing.negative === false) return;
  } catch {
    // nothing there
  }
  await writeEntry(kind, key, data, true);
}

/** Forgets every cached file at once (a new generation) and deletes the old ones in the background. */
export async function clearCache(): Promise<number> {
  const removed = index.size;
  const old = dir();
  await host.storage.set(GEN_KEY, generation + 1);
  generation += 1;
  index = new Map();
  indexDirty = false;
  scheduleDelete(old);
  return removed;
}

/** Deletes every entry of one kind now (IGDB data when the credentials that fetched it go). */
export async function deleteKind(kind: string): Promise<void> {
  const prefix = `${dir()}/${safeSegment(kind)}/`;
  for (const path of [...index.keys()]) if (path.startsWith(prefix)) index.delete(path);
  markDirty();
  await deleteTree(prefix.slice(0, -1));
}

export function cacheStats(): { entries: number; bytes: number; dir: string } {
  return { entries: index.size, bytes: totalBytes(), dir: dir() };
}
