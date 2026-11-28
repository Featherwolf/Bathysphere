// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * `cached(kind, key, fetcher)`: the generic fetch of main.py's `_fetch`. A fresh entry answers at
 * once; a stale good entry answers at once and starts one background refresh; otherwise the fetch
 * runs, de-duplicated per resource, and its result is written (failures as short-lived negative
 * entries, never over a good entry). An entry read back is used only in the shape its kind stores
 * (a damaged or foreign file is a miss).
 */
import { FetchError } from "../net/http.js";
import { isBoolean, isObj, isString, type Obj } from "../util/shape.js";
import { readEntry, writeEntry, writeNegative } from "./disk.js";

export interface Failure {
  ok: false;
  error: string;
  /** May clear up on a retry (a timeout, throttling, a network error). */
  transient?: boolean;
  /** The request went to a host whose toggle is off: nothing to show, and nothing cached. */
  off?: boolean;
  /** The source answered and has nothing for this game (no Deck report, no reviews): its empty state, not a failure. */
  empty?: boolean;
}

export type Result<T> = (T & { ok: true }) | Failure;

export function failure(e: unknown): Failure {
  if (e instanceof FetchError) {
    return e.code === "EPERM" ? { ok: false, error: e.message, off: true } : { ok: false, error: e.message, transient: e.transient };
  }
  return { ok: false, error: e instanceof Error ? e.message : String(e), transient: true };
}

const inflight = new Map<string, Promise<unknown>>();

export interface CachedOptions {
  /**
   * Whether a cached good result (`{ok: true, …}`) has the shape this kind stores; one it rejects
   * is a miss (an entry of an older shape, or a hash-keyed entry for another query).
   */
  accept?: (data: Obj) => boolean;
  /** false: a failure is not written, so the next call tries again (default true). */
  cacheFailures?: boolean;
}

/** A stored result: a good one `accept` agrees with, or a failure with its message. */
function usableResult(data: unknown, accept: CachedOptions["accept"]): boolean {
  if (!isObj(data) || !isBoolean(data.ok)) return false;
  return data.ok ? (accept?.(data) ?? true) : isString(data.error);
}

export async function cached<T>(kind: string, key: string, fetcher: () => Promise<Result<T>>, opts: CachedOptions = {}): Promise<Result<T>> {
  const hit = await readEntry(kind, key);
  const usable = hit !== undefined && usableResult(hit.data, opts.accept);
  if (usable && hit.fresh) return hit.data as Result<T>;

  const id = `${kind}:${key}`;
  let running = inflight.get(id) as Promise<Result<T>> | undefined;
  if (!running) {
    running = (async (): Promise<Result<T>> => {
      let res: Result<T>;
      try {
        res = await fetcher();
      } catch (e) {
        res = failure(e);
      }
      if (res.ok) await writeEntry(kind, key, res);
      else if (!res.off && opts.cacheFailures !== false) await writeNegative(kind, key, res);
      return res;
    })().finally(() => inflight.delete(id));
    inflight.set(id, running);
  }
  // Stale-while-revalidate: the last good copy now, the refreshed one on the next read.
  if (usable) return hit.data as Result<T>;
  return running;
}
