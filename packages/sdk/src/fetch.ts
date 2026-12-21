// SPDX-License-Identifier: MIT
/**
 * `host.net.fetch`: a `fetch`-like API over the `net.fetch` broker call (SPEC §5.3, §5.4).
 *
 * Differences from WHATWG fetch, all imposed by the host: https only, hosts from the manifest's
 * `network` list only (a `when` host only while its toggle is on), port 443 only, methods GET, HEAD,
 * POST, PUT, PATCH and DELETE, no redirects followed (3xx is returned; read `Location` yourself), no
 * cookies, request body ≤ 768 KiB encoded, response ≤ 5 MiB, or 50 MiB with `saveTo` (bodies over 768 KiB encoded
 * need `saveTo`), timeout ≤ 30 s (default 15 s), at most 8 fetches in flight.
 */
import { decodeBase64, encodeBase64, isBinary, toBytes, utf8Decode, utf8Encode } from "./encoding.js";
import { HostError } from "./errors.js";
import { inlineBytes, isRecord, MAX_INLINE_BYTES, utf8Length } from "./internal/json.js";
import type { FsEncoding, RawFetchResult } from "./types.js";

/** Request headers: a record, `[name, value]` pairs, or anything with `forEach(value, name)` (Map, Headers). */
export type HeadersInput =
  | Record<string, string | number | readonly string[]>
  | ReadonlyArray<readonly [string, string]>
  | { forEach(callback: (value: string, name: string) => void): void };

export type BodyInput = string | Uint8Array | ArrayBuffer | ArrayBufferView;

export interface FetchInit {
  /** `GET` (default), `HEAD`, `POST`, `PUT`, `PATCH` or `DELETE` (case-insensitive). */
  method?: string;
  /** At most 64 headers and 16 KiB; values visible ASCII, space and tab. */
  headers?: HeadersInput;
  /** Strings are sent as UTF-8, binary data as base64 (`bodyEncoding: "base64"`); ≤ 768 KiB encoded. */
  body?: BodyInput | null;
  /** Milliseconds, at most 30,000 (default 15,000). */
  timeoutMs?: number;
  /**
   * Stream the body (of any status) to this path under the plugin's `files/` dir instead of
   * returning it (needs `files.plugin`; counts against the 50 MiB quota). The response then has
   * `saved: {path, size}` and an empty body; read the file with `host.fs.read(path, {offset, length})`.
   */
  saveTo?: string;
}

/** RFC 9110 token, 1–256 chars (§5.4). */
const TOKEN = /^[!#$%&'*+.^_`|~0-9A-Za-z-]{1,256}$/;
/** Visible ASCII, space and tab. */
const HEADER_VALUE = /^[\t\x20-\x7e]*$/;
/** §5.4 methods. */
export const FETCH_METHODS: readonly string[] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"];
const MAX_HEADERS = 64;
const MAX_HEADER_BYTES = 16 * 1024;
/** §5.4: timeout ≤ 30 s. */
const MAX_TIMEOUT_MS = 30_000;

function invalid(message: string): HostError {
  return new HostError("EINVAL", `net.fetch: ${message}`, { method: "net.fetch" });
}

function addHeader(out: Record<string, string>, name: unknown, value: unknown): void {
  if (typeof name !== "string" || !TOKEN.test(name)) throw invalid(`invalid header name ${JSON.stringify(String(name))}`);
  const v = typeof value === "number" ? String(value) : value;
  if (typeof v !== "string" || !HEADER_VALUE.test(v)) {
    throw invalid(`invalid value for header "${name}" (visible ASCII, space and tab only; no CR, LF or NUL)`);
  }
  const key = name.toLowerCase();
  const trimmed = v.trim();
  out[key] = out[key] === undefined ? trimmed : `${out[key]}, ${trimmed}`;
}

/**
 * Normalizes request headers to a lowercase-keyed record; repeated names are joined with ", ".
 * Throws `EINVAL` for names that are not tokens, values outside visible ASCII, space and tab, and
 * more than 64 headers or 16 KiB.
 */
export function normalizeHeaders(input: HeadersInput | undefined | null): Record<string, string> {
  const out = collectHeaders(input);
  checkHeaderLimits(out);
  return out;
}

/** §5.4: at most 64 headers and 16 KiB of names and values, as the host counts them. */
function checkHeaderLimits(headers: Record<string, string>): void {
  const names = Object.keys(headers);
  if (names.length > MAX_HEADERS) throw invalid(`at most ${MAX_HEADERS} headers (got ${names.length})`);
  let bytes = 0;
  for (const n of names) bytes += n.length + utf8Length(headers[n]!);
  if (bytes > MAX_HEADER_BYTES) throw invalid(`headers are ${bytes} bytes; at most ${MAX_HEADER_BYTES}`);
}

function collectHeaders(input: HeadersInput | undefined | null): Record<string, string> {
  const out: Record<string, string> = {};
  if (input === undefined || input === null) return out;
  if (Array.isArray(input)) {
    for (const pair of input as ReadonlyArray<readonly [string, string]>) {
      if (!Array.isArray(pair) || pair.length !== 2) throw invalid("header pairs must be [name, value]");
      addHeader(out, pair[0], pair[1]);
    }
    return out;
  }
  const withForEach = input as { forEach?: unknown };
  if (typeof withForEach.forEach === "function") {
    (input as { forEach(cb: (value: string, name: string) => void): void }).forEach((value, name) =>
      addHeader(out, name, value),
    );
    return out;
  }
  if (!isRecord(input)) throw invalid("headers must be an object, an array of pairs or a Headers-like object");
  for (const name of Object.keys(input)) {
    const v = (input as Record<string, unknown>)[name];
    if (v === undefined) continue;
    if (Array.isArray(v)) for (const item of v) addHeader(out, name, item);
    else addHeader(out, name, v);
  }
  return out;
}

/** Read-only, case-insensitive response headers (iterates in name order, like `Headers`). */
export class FetchHeaders implements Iterable<[string, string]> {
  readonly #map = new Map<string, string>();

  constructor(init?: RawFetchResult["headers"] | Record<string, string> | null) {
    if (init === undefined || init === null) return;
    const add = (name: unknown, value: unknown): void => {
      if (typeof name !== "string") return;
      const values = Array.isArray(value) ? value : [value];
      for (const v of values) {
        if (v === undefined || v === null) continue;
        const key = name.toLowerCase();
        const prev = this.#map.get(key);
        const s = String(v);
        this.#map.set(key, prev === undefined ? s : `${prev}, ${s}`);
      }
    };
    if (Array.isArray(init)) {
      for (const pair of init) if (Array.isArray(pair)) add(pair[0], pair[1]);
    } else if (isRecord(init)) {
      for (const name of Object.keys(init)) add(name, (init as Record<string, unknown>)[name]);
    }
  }

  /** Value of `name` (case-insensitive), or `null`. */
  get(name: string): string | null {
    return this.#map.get(String(name).toLowerCase()) ?? null;
  }

  has(name: string): boolean {
    return this.#map.has(String(name).toLowerCase());
  }

  forEach(callback: (value: string, name: string, headers: FetchHeaders) => void): void {
    for (const [name, value] of this) callback(value, name, this);
  }

  *entries(): IterableIterator<[string, string]> {
    const names = [...this.#map.keys()].sort();
    for (const name of names) yield [name, this.#map.get(name)!];
  }

  *keys(): IterableIterator<string> {
    for (const [name] of this.entries()) yield name;
  }

  *values(): IterableIterator<string> {
    for (const [, value] of this.entries()) yield value;
  }

  [Symbol.iterator](): IterableIterator<[string, string]> {
    return this.entries();
  }

  /** Plain `{name: value}` copy. */
  toJSON(): Record<string, string> {
    return Object.fromEntries(this.entries());
  }
}

export interface FetchResponseInit {
  status: number;
  headers?: RawFetchResult["headers"] | null;
  body?: string | null;
  bodyEncoding?: FsEncoding;
  url?: string;
  saved?: { path: string; size: number } | null;
}

/**
 * Response of `host.net.fetch`, shaped like the WHATWG `Response`: `status`, `ok`, `headers`,
 * and one-shot body readers `text()`, `json()`, `arrayBuffer()`, `bytes()` (`clone()` first to read
 * twice).
 */
export class FetchResponse {
  readonly status: number;
  /** HTTP/2 has no reason phrases and the host does not send one: always `""`. */
  readonly statusText = "";
  readonly ok: boolean;
  readonly headers: FetchHeaders;
  readonly url: string;
  /** Always false: redirects are never followed. */
  readonly redirected = false;
  readonly type = "basic";
  /** With `saveTo`: where the body was written and its size; the body readers then return nothing. */
  readonly saved: { path: string; size: number } | undefined;
  readonly #body: string;
  readonly #encoding: FsEncoding;
  #used = false;

  constructor(init: FetchResponseInit) {
    if (!isRecord(init) || typeof init.status !== "number" || !Number.isInteger(init.status)) {
      throw new HostError("EINTERNAL", "net.fetch: malformed result (status)", { method: "net.fetch" });
    }
    const enc = init.bodyEncoding ?? "utf8";
    if (enc !== "utf8" && enc !== "base64") {
      throw new HostError("EINTERNAL", `net.fetch: unknown bodyEncoding "${String(enc)}"`, { method: "net.fetch" });
    }
    if (init.body !== undefined && init.body !== null && typeof init.body !== "string") {
      throw new HostError("EINTERNAL", "net.fetch: malformed result (body)", { method: "net.fetch" });
    }
    this.status = init.status;
    this.ok = init.status >= 200 && init.status <= 299;
    this.headers = new FetchHeaders(init.headers ?? undefined);
    this.url = init.url ?? "";
    this.#body = init.body ?? "";
    this.#encoding = enc;
    const saved = init.saved;
    if (saved !== undefined && saved !== null) {
      if (!isRecord(saved) || typeof saved.path !== "string" || typeof saved.size !== "number") {
        throw new HostError("EINTERNAL", "net.fetch: malformed result (saved)", { method: "net.fetch" });
      }
      this.saved = { path: saved.path, size: saved.size };
    } else {
      this.saved = undefined;
    }
  }

  /** Wraps a raw `net.fetch` broker result. */
  static fromResult(raw: unknown, url: string): FetchResponse {
    if (!isRecord(raw)) throw new HostError("EINTERNAL", "net.fetch: malformed result", { method: "net.fetch" });
    const r = raw as Partial<RawFetchResult>;
    const init: FetchResponseInit = { status: r.status as number, url };
    if (r.headers !== undefined) init.headers = r.headers;
    if (r.body !== undefined) init.body = r.body;
    if (r.bodyEncoding !== undefined) init.bodyEncoding = r.bodyEncoding;
    if (r.saved !== undefined) init.saved = r.saved;
    return new FetchResponse(init);
  }

  get bodyUsed(): boolean {
    return this.#used;
  }

  #consume(): void {
    if (this.#used) throw new TypeError("body has already been consumed");
    this.#used = true;
  }

  #bytes(): Uint8Array {
    return this.#encoding === "base64" ? decodeBase64(this.#body) : utf8Encode(this.#body);
  }

  /** Body as text (UTF-8 decoded; a leading BOM is dropped). */
  async text(): Promise<string> {
    this.#consume();
    if (this.#encoding === "base64") return utf8Decode(decodeBase64(this.#body));
    return this.#body.charCodeAt(0) === 0xfeff ? this.#body.slice(1) : this.#body;
  }

  /** Body parsed as JSON. Rejects with `SyntaxError` if it is not JSON. */
  async json<T = unknown>(): Promise<T> {
    return JSON.parse(await this.text()) as T;
  }

  /** Body bytes in a fresh `ArrayBuffer`. */
  async arrayBuffer(): Promise<ArrayBuffer> {
    this.#consume();
    const b = this.#bytes();
    const ab = new ArrayBuffer(b.byteLength);
    new Uint8Array(ab).set(b);
    return ab;
  }

  /** Body bytes. */
  async bytes(): Promise<Uint8Array> {
    this.#consume();
    return this.#bytes();
  }

  /** A copy whose body can be read independently. */
  clone(): FetchResponse {
    if (this.#used) throw new TypeError("cannot clone a response whose body has been consumed");
    return new FetchResponse({
      status: this.status,
      headers: this.headers.toJSON(),
      body: this.#body,
      bodyEncoding: this.#encoding,
      url: this.url,
      saved: this.saved ?? null,
    });
  }
}

/** Builds the `net.fetch` params for `url`/`init` (exported for tests and fake hosts). */
export function buildFetchParams(url: string, init: FetchInit = {}): Record<string, unknown> {
  if (typeof url !== "string" || url === "") throw invalid("url must be a non-empty string");
  if (typeof init !== "object" || init === null || Array.isArray(init)) throw invalid("init must be an object");
  if (init.method !== undefined && typeof init.method !== "string") throw invalid("method must be a string");
  const method = (init.method ?? "GET").toUpperCase();
  if (!FETCH_METHODS.includes(method)) throw invalid(`method must be one of ${FETCH_METHODS.join(", ")} (got "${init.method}")`);
  const params: Record<string, unknown> = { url, method };
  const headers = normalizeHeaders(init.headers);
  if (init.body !== undefined && init.body !== null) {
    if (method === "GET" || method === "HEAD") throw invalid(`a ${method} request cannot have a body`);
    if (typeof init.body === "string") {
      params.body = init.body;
      params.bodyEncoding = "utf8";
      if (headers["content-type"] === undefined) headers["content-type"] = "text/plain;charset=UTF-8";
    } else if (isBinary(init.body)) {
      params.body = encodeBase64(toBytes(init.body));
      params.bodyEncoding = "base64";
    } else {
      throw invalid("body must be a string, Uint8Array, ArrayBuffer or ArrayBufferView");
    }
  }
  if (typeof params.body === "string" && inlineBytes(params.body) > MAX_INLINE_BYTES) {
    throw new HostError("EQUOTA", `net.fetch: the request body is over ${MAX_INLINE_BYTES} bytes encoded (SPEC §5.2 inline rule)`, {
      method: "net.fetch",
    });
  }
  // The content-type added for a string body counts toward the limits as well.
  checkHeaderLimits(headers);
  if (Object.keys(headers).length > 0) params.headers = headers;
  if (init.timeoutMs !== undefined) {
    if (typeof init.timeoutMs !== "number" || !Number.isInteger(init.timeoutMs) || init.timeoutMs < 1 || init.timeoutMs > MAX_TIMEOUT_MS) {
      throw invalid(`timeoutMs must be an integer from 1 to ${MAX_TIMEOUT_MS}`);
    }
    params.timeoutMs = init.timeoutMs;
  }
  if (init.saveTo !== undefined) {
    if (typeof init.saveTo !== "string" || init.saveTo === "") throw invalid("saveTo must be a path under the plugin's files/ dir");
    params.saveTo = init.saveTo;
  }
  return params;
}
