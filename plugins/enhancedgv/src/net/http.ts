// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Every request goes through here: at most 6 at a time (the host allows 8 per plugin and answers
 * `ERATE` above that), host errors and HTTP failures turned into messages a user can act on, and
 * the redirect rules. hostd never follows redirects (SPEC §5.4); a 3xx on a request that carries a
 * credential is an error and is never re-sent anywhere.
 */
import { host, isHostError, type FetchResponse } from "@bathysphere/sdk";
import { Semaphore, sleep } from "../util/async.js";
import { logFetchFailure } from "../util/log.js";
import { hostOf } from "../util/url.js";
import { discardSaved, readSaved, tmpPath } from "./saved.js";

/** A failed request. `transient` failures may clear up on a retry (and are cached briefly). */
export class FetchError extends Error {
  override name = "FetchError";
  readonly transient: boolean;
  /** The host's error code (`ENET`, `ETIMEDOUT`, `EPERM`, …) when the request never got an answer. */
  readonly code: string | undefined;
  readonly status: number | undefined;

  constructor(message: string, opts: { transient: boolean; code?: string; status?: number }) {
    super(message);
    this.transient = opts.transient;
    this.code = opts.code;
    this.status = opts.status;
  }
}

export const REQUEST_TIMEOUT_MS = 15_000;
const gate = new Semaphore(6);

export interface RequestOptions {
  method?: "GET" | "POST";
  headers?: Record<string, string>;
  body?: string;
  saveTo?: string;
  timeoutMs?: number;
}

function hostFailure(e: unknown, url: string): FetchError {
  const where = hostOf(url);
  if (isHostError(e)) {
    switch (e.code) {
      case "ENET":
        return new FetchError(`could not reach ${where}`, { transient: true, code: e.code });
      case "ETIMEDOUT":
        return new FetchError(`${where} did not answer in time`, { transient: true, code: e.code });
      case "ERATE":
        return new FetchError(`too many requests at once to ${where}`, { transient: true, code: e.code });
      case "EPERM":
        return new FetchError(`${where} is off (Look up emulated games is off)`, { transient: false, code: e.code });
      case "EQUOTA":
        return new FetchError(`${where}: response exceeds the size limit`, { transient: false, code: e.code });
      default:
        return new FetchError(`${where}: ${e.code}`, { transient: true, code: e.code });
    }
  }
  return new FetchError(`${where}: ${e instanceof Error ? e.message : String(e)}`, { transient: true });
}

/** One `net.fetch`. `ERATE` (another part of the plugin holds the slots) waits 1 s and retries once. */
export async function request(url: string, opts: RequestOptions = {}): Promise<FetchResponse> {
  const init = {
    method: opts.method ?? "GET",
    timeoutMs: opts.timeoutMs ?? REQUEST_TIMEOUT_MS,
    ...(opts.headers ? { headers: opts.headers } : {}),
    ...(opts.body !== undefined ? { body: opts.body } : {}),
    ...(opts.saveTo ? { saveTo: opts.saveTo } : {}),
  };
  return gate.use(async () => {
    for (let attempt = 0; ; attempt++) {
      try {
        return await host.net.fetch(url, init);
      } catch (e) {
        if (attempt === 0 && isHostError(e, "ERATE")) {
          await sleep(1000);
          continue;
        }
        const failure = hostFailure(e, url);
        // A `when` host refused because its toggle is off is expected, not a failure worth a line.
        if (failure.code !== "EPERM") logFetchFailure(init.method, url, failure.message);
        throw failure;
      }
    }
  });
}

/** Where a 3xx points: `host/path`, never a query. */
function locationOf(res: FetchResponse, url: string): string {
  const loc = res.headers.get("location");
  if (!loc) return "";
  try {
    const u = new URL(loc, url);
    return `${u.host}${u.pathname}`;
  } catch {
    return "";
  }
}

/**
 * A JSON reply, with the failure messages of `_http_get_json`: 3xx (a retired endpoint redirects to
 * an ordinary page), HTTP errors, an empty 200 (what throttling looks like) and a non-JSON 200.
 * With `credentials`, a 3xx is refused outright: the request carried a secret.
 */
export async function readJson(res: FetchResponse, url: string, credentials = false): Promise<unknown> {
  try {
    return await parseReply(res, url, credentials);
  } catch (e) {
    if (e instanceof FetchError) logFetchFailure("bad reply", url, e.message);
    throw e;
  }
}

async function parseReply(res: FetchResponse, url: string, credentials: boolean, body?: () => Promise<string>): Promise<unknown> {
  const where = hostOf(url);
  if (res.status >= 300 && res.status < 400) {
    if (credentials) throw new FetchError(`${where} answered with a redirect, which was refused`, { transient: false, status: res.status });
    const to = locationOf(res, url);
    throw new FetchError(`${where} sent a web page instead of data${to ? ` (redirected to ${to})` : ""}`, { transient: true, status: res.status });
  }
  if (res.status >= 400) {
    throw new FetchError(`HTTP ${res.status}`, { transient: res.status === 429 || res.status >= 500, status: res.status });
  }
  const text = body ? await body() : await res.text();
  if (!text.trim()) throw new FetchError(`${where} sent an empty reply (often rate limiting)`, { transient: true, status: res.status });
  try {
    return JSON.parse(text);
  } catch {
    throw new FetchError(`${where} sent a web page instead of data; the endpoint may have moved`, { transient: true, status: res.status });
  }
}

export async function getJson(url: string, headers?: Record<string, string>, credentials = false): Promise<unknown> {
  return readJson(await request(url, headers ? { headers } : {}), url, credentials);
}

/**
 * A JSON reply that can be larger than the 768 KiB a reply carries inline (SPEC §5.2): asked
 * inline first, and after EQUOTA once more saved to a file and read back in ranges (up to hostd's
 * 50 MiB for a saved body, past which EQUOTA stands).
 */
export async function getLargeJson(url: string): Promise<unknown> {
  try {
    return await getJson(url);
  } catch (e) {
    if (!(e instanceof FetchError && e.code === "EQUOTA")) throw e;
  }
  const path = tmpPath("reply", "json");
  const res = await request(url, { saveTo: path });
  let read = false;
  try {
    return await parseReply(res, url, false, () => {
      read = true;
      return readSaved(path, res.saved?.size ?? 0);
    });
  } catch (e) {
    if (e instanceof FetchError) logFetchFailure("bad reply", url, e.message);
    throw e;
  } finally {
    if (!read) await discardSaved(path);
  }
}

export async function postJson(url: string, payload: unknown): Promise<unknown> {
  const res = await request(url, {
    method: "POST",
    headers: { "content-type": "application/json", accept: "application/json" },
    body: JSON.stringify(payload),
  });
  return readJson(res, url);
}

/** A credential-bearing POST (form or text body): a 3xx is an error, never followed. */
export async function postWithCredentials(url: string, headers: Record<string, string>, body: string): Promise<unknown> {
  return readJson(await request(url, { method: "POST", headers: { accept: "application/json", ...headers }, body }), url, true);
}
