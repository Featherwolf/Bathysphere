// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * HTML pages from a site that has no API (perfectly-nintendo.com). Links scraped from such a page
 * could point anywhere, so every URL and every redirect target must be https on the pinned hosts
 * (port of `_pinned_url` / `_PinnedRedirect`). Pages can be larger than the 768 KiB a reply may
 * carry inline (SPEC §5.2), so the body is saved to a file and read back in ranges.
 */
import { sleep } from "../util/async.js";
import { hostOf, pinnedUrl } from "../util/url.js";
import { FetchError, request } from "./http.js";
import { discardSaved, readSaved, tmpPath } from "./saved.js";

const MAX_HOPS = 5;

export interface PinnedOptions {
  /** Tries per request when the connection fails (ENET/ETIMEDOUT). */
  attempts: number;
  delayMs: number;
}

async function fetchOnce(url: string, hosts: ReadonlySet<string>): Promise<string> {
  let current = url;
  for (let hop = 0; hop <= MAX_HOPS; hop++) {
    if (!pinnedUrl(current, hosts)) throw new FetchError(`refusing to fetch ${hostOf(current)}: not a pinned host`, { transient: false });
    const path = tmpPath("page", "html");
    const res = await request(current, { saveTo: path, headers: { accept: "text/html" } });
    const size = res.saved?.size ?? 0;
    if (res.status >= 300 && res.status < 400) {
      await discardSaved(path);
      const loc = res.headers.get("location") ?? "";
      let next = "";
      try {
        next = new URL(loc, current).href;
      } catch {
        next = "";
      }
      if (!pinnedUrl(next, hosts)) throw new FetchError(`${hostOf(current)} redirected outside its pinned site`, { transient: false, status: res.status });
      current = next;
      continue;
    }
    if (res.status >= 400) {
      await discardSaved(path);
      throw new FetchError(`HTTP ${res.status}`, { transient: res.status === 429 || res.status >= 500, status: res.status });
    }
    return readSaved(path, size);
  }
  throw new FetchError(`${hostOf(url)} redirected too many times`, { transient: false });
}

/** The page at `url`, retried on connection failures (that site's edge drops ~30% of handshakes). */
export async function fetchPinnedPage(url: string, hosts: ReadonlySet<string>, opts: PinnedOptions): Promise<string> {
  for (let attempt = 1; ; attempt++) {
    try {
      return await fetchOnce(url, hosts);
    } catch (e) {
      const retry = e instanceof FetchError && (e.code === "ENET" || e.code === "ETIMEDOUT") && attempt < opts.attempts;
      if (!retry) throw e;
      await sleep(opts.delayMs);
    }
  }
}
