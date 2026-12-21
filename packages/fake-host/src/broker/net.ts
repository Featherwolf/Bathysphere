// SPDX-License-Identifier: MIT
/**
 * `net.fetch` (§5.4) against a mock table or a local server. The host rules are hostd's: https
 * only, the host must be one of the manifest's `network` hosts (ASCII case-insensitive, no
 * subdomains; a `when` host only while its toggle is on) or a non-group `media` host, port 443
 * only, no redirects followed, dropped and host-set headers, 5 MiB decoded body limit (50 MiB with `saveTo`), the inline
 * rule (else `saveTo`), `ETIMEDOUT`, `ENET`, and at most 8 in flight (the broker's limiter).
 */
import { request as httpRequest } from "node:http";
import { request as httpsRequest } from "node:https";
import { isIP } from "node:net";
import { appendFileSync, mkdirSync, renameSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { brotliDecompressSync, gunzipSync, inflateSync } from "node:zlib";
import { BrokerError } from "../errors.js";
import type { NetRequest, NetResponse, NetRoute } from "../fixtures.js";
import { fromBase64, inlineSize, isValidUtf8, MAX_INLINE_BYTES, parseWebUrl, toBase64, utf8 } from "../rules.js";
import { PROTO_TABLES } from "../tables.js";
import type { MethodContext, MethodImpl } from "./broker.js";
import { filesUsage } from "./data.js";
import { HOST_RELEASE_VERSION } from "../version.js";

const DROPPED = new Set(["host", "connection", "cookie", "accept-encoding", "content-length", "transfer-encoding", "te", "upgrade", "keep-alive", "user-agent"]);
const RESPONSE_MAX = 5 * 1024 * 1024;
/** With `saveTo`: the saved body (the files/ quota). */
const SAVED_MAX = 50 * 1024 * 1024;
const FILES_QUOTA = 50 * 1024 * 1024;
const MEDIA_GROUPS = PROTO_TABLES.mediaGroups as Record<string, readonly string[]>;

/** IPv4 ranges hostd refuses (crates/bathys-hostd/src/broker/net/addr.rs `is_public_v4`). */
const BLOCKED_V4: readonly (readonly [number, number])[] = [
  [0x00000000, 8], // "this network", unspecified
  [0x0a000000, 8], // private
  [0x64400000, 10], // CGNAT
  [0x7f000000, 8], // loopback
  [0xa9fe0000, 16], // link-local
  [0xac100000, 12], // private
  [0xc0000000, 24], // IETF protocol assignments
  [0xc0000200, 24], // TEST-NET-1
  [0xc0586300, 24], // 6to4 relay anycast
  [0xc0a80000, 16], // private
  [0xc6120000, 15], // benchmarking
  [0xc6336400, 24], // TEST-NET-2
  [0xcb007100, 24], // TEST-NET-3
  [0xe0000000, 4], // multicast
  [0xf0000000, 4], // reserved, broadcast
];

function publicV4(n: number): boolean {
  return !BLOCKED_V4.some(([net, prefix]) => ((n ^ net) >>> (32 - prefix)) === 0);
}

/** The eight 16-bit groups of an IPv6 address `isIP` accepted (`::` and a dotted IPv4 tail expanded). */
function v6Groups(ip: string): number[] {
  let s = ip.toLowerCase();
  const dotted = /(\d+)\.(\d+)\.(\d+)\.(\d+)$/.exec(s);
  if (dotted) {
    const [a, b, c, d] = dotted.slice(1).map(Number) as [number, number, number, number];
    s = `${s.slice(0, dotted.index)}${((a << 8) | b).toString(16)}:${((c << 8) | d).toString(16)}`;
  }
  const [head, tail] = s.includes("::") ? (s.split("::") as [string, string]) : [s, undefined];
  const h = head === "" ? [] : head.split(":");
  const t = tail === undefined || tail === "" ? [] : tail.split(":");
  const groups = tail === undefined ? h : [...h, ...Array<string>(8 - h.length - t.length).fill("0"), ...t];
  return groups.map((g) => parseInt(g, 16));
}

/**
 * Is `ip` a public address that `net.fetch` may connect to? hostd's rule (§5.4,
 * crates/bathys-hostd/src/broker/net/addr.rs `is_public`): loopback, private, link-local, CGNAT,
 * multicast, unspecified, broadcast, reserved, documentation and benchmarking ranges, IETF
 * protocol assignments, 6to4 relay anycast, unique-local and site-local v6, v4-mapped and
 * v4-compatible v6, discard-only v6, and NAT64 / 6to4 addresses whose embedded IPv4 address is
 * not public are refused. test/units.test.ts checks it against hostd's own tests.
 */
export function isPublicIp(ip: string): boolean {
  const kind = isIP(ip);
  if (kind === 4) {
    const [a, b, c, d] = ip.split(".").map(Number) as [number, number, number, number];
    return publicV4(((a << 24) | (b << 16) | (c << 8) | d) >>> 0);
  }
  if (kind !== 6) return false;
  const g = v6Groups(ip);
  const v4At = (i: number) => ((g[i]! << 16) | g[i + 1]!) >>> 0;
  if (g.every((x) => x === 0)) return false; // unspecified
  if (g.slice(0, 7).every((x) => x === 0) && g[7] === 1) return false; // loopback
  // ::/96 (v4-compatible) and ::ffff:0:0/96 (v4-mapped): never.
  if (g.slice(0, 5).every((x) => x === 0) && (g[5] === 0 || g[5] === 0xffff)) return false;
  // 64:ff9b::/96 (NAT64) only for a public IPv4; 64:ff9b:1::/48 (local-use NAT64) never.
  if (g[0] === 0x64 && g[1] === 0xff9b && g.slice(2, 6).every((x) => x === 0)) return publicV4(v4At(6));
  if (g[0] === 0x64 && g[1] === 0xff9b && g[2] === 1) return false;
  // 2002::/16 (6to4) only for a public embedded IPv4.
  if (g[0] === 0x2002) return publicV4(v4At(1));
  const first = g[0]!;
  const blocked = (first & 0xff00) === 0xff00 // multicast ff00::/8
    || (first & 0xfe00) === 0xfc00 // unique local fc00::/7
    || (first & 0xffc0) === 0xfe80 // link-local fe80::/10
    || (first & 0xffc0) === 0xfec0 // site-local fec0::/10
    || (first === 0x0100 && g.slice(1, 4).every((x) => x === 0)) // discard-only 100::/64
    || (first === 0x2001 && g[1]! < 0x0200) // IETF protocol assignments 2001::/23 (Teredo included)
    || (first === 0x2001 && g[1] === 0x0db8) // documentation 2001:db8::/32
    || (first === 0x3fff && g[1]! < 0x1000) // documentation 3fff::/20
    || first === 0x5f00; // SRv6 SIDs 5f00::/16
  return !blocked;
}

/** Which manifest entry allows fetching `host` (or why not). */
export function fetchAllowed(ctx: MethodContext, host: string): void {
  const m = ctx.host.manifest;
  for (const entry of m.network ?? []) {
    const h = typeof entry === "string" ? entry : entry.host;
    if (h.toLowerCase() !== host) continue;
    if (typeof entry !== "string" && entry.when !== undefined) {
      if (ctx.host.settings()[entry.when] !== true) ctx.fail("EPERM", `\`${host}\` is allowed only while setting \`${entry.when}\` is on`);
    }
    return;
  }
  for (const h of [...(m.media?.images ?? []), ...(m.media?.video ?? [])]) {
    if (!h.startsWith("@") && h.toLowerCase() === host) return;
  }
  ctx.fail("EPERM", `\`${host}\` is not in the manifest's network hosts`);
}

/**
 * Does `route` answer this request? A route matches the URL as the plugin wrote it or its
 * canonical form (lowercase host, no explicit `:443`), since both reach the same server: a route
 * for `https://api.example.com/v1` answers `https://API.example.com:443/v1` too.
 */
function matches(route: NetRoute, urls: readonly string[], method: string): boolean {
  if (route.method !== undefined && route.method.toUpperCase() !== method) return false;
  return urls.some((url) => {
    if (typeof route.url === "string") return route.url === url;
    route.url.lastIndex = 0; // a /g or /y pattern keeps state between test() calls
    return route.url.test(url);
  });
}

function sleep(ctx: MethodContext, ms: number): Promise<void> {
  return new Promise((r) => ctx.host.clock.set(ms, r));
}

interface RawResponse {
  status: number;
  headers: Record<string, string | string[]>;
  body: Uint8Array;
}

function fromFixture(r: NetResponse): RawResponse {
  const headers: Record<string, string | string[]> = { ...(r.headers ?? {}) };
  let body: Uint8Array;
  if (r.body === undefined) body = new Uint8Array(0);
  else if (typeof r.body === "string") body = utf8(r.body);
  else if (r.body instanceof Uint8Array) body = r.body;
  else {
    body = utf8(JSON.stringify(r.body));
    if (!Object.keys(headers).some((k) => k.toLowerCase() === "content-type")) headers["content-type"] = "application/json";
  }
  return { status: r.status ?? 200, headers, body };
}

function forward(server: string, req: NetRequest, host: string, timeoutMs: number, max: number): Promise<RawResponse> {
  const target = new URL(server);
  const u = new URL(req.url);
  const send = target.protocol === "https:" ? httpsRequest : httpRequest;
  return new Promise((resolve, reject) => {
    const r = send(
      {
        protocol: target.protocol,
        hostname: target.hostname,
        port: target.port,
        method: req.method,
        path: `${u.pathname}${u.search}`,
        headers: { ...req.headers, host },
        rejectUnauthorized: false,
      },
      (res) => {
        const chunks: Buffer[] = [];
        let size = 0;
        res.on("data", (c: Buffer) => {
          size += c.length;
          if (size > max * 2) {
            r.destroy(new BrokerError("EQUOTA", `the response body is over ${max >> 20} MiB`));
            return;
          }
          chunks.push(c);
        });
        res.on("end", () => {
          const headers: Record<string, string | string[]> = {};
          for (const [k, v] of Object.entries(res.headers)) if (v !== undefined) headers[k] = v;
          resolve({ status: res.statusCode ?? 0, headers, body: new Uint8Array(Buffer.concat(chunks)) });
        });
        res.on("error", reject);
      },
    );
    r.setTimeout(timeoutMs, () => r.destroy(new BrokerError("ETIMEDOUT", `no response within ${timeoutMs} ms`)));
    r.on("error", (e) => reject(e instanceof BrokerError ? e : new BrokerError("ENET", `connection failed: ${e.message}`)));
    r.end(Buffer.from(req.body));
  });
}

function decodeBody(raw: RawResponse, max: number): RawResponse {
  const enc = Object.entries(raw.headers).find(([k]) => k.toLowerCase() === "content-encoding")?.[1];
  const e = (Array.isArray(enc) ? enc.join(",") : (enc ?? "")).trim().toLowerCase();
  if (e === "" || e === "identity") return raw;
  let body: Buffer;
  try {
    if (e === "gzip" || e === "x-gzip") body = gunzipSync(raw.body, { maxOutputLength: max + 1 });
    else if (e === "br") body = brotliDecompressSync(raw.body, { maxOutputLength: max + 1 });
    else if (e === "deflate") body = inflateSync(raw.body, { maxOutputLength: max + 1 });
    else return raw;
  } catch (err) {
    if ((err as { code?: string }).code === "ERR_BUFFER_TOO_LARGE") throw new BrokerError("EQUOTA", `the response body is over ${max >> 20} MiB`);
    throw new BrokerError("ENET", `could not decode the ${e} response body`);
  }
  const headers = Object.fromEntries(Object.entries(raw.headers).filter(([k]) => !["content-encoding", "content-length"].includes(k.toLowerCase())));
  return { status: raw.status, headers, body: new Uint8Array(body) };
}

function resultHeaders(h: Record<string, string | string[]>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(h)) {
    const name = k.toLowerCase();
    if (name === "set-cookie") continue;
    const value = Array.isArray(v) ? v.join(", ") : v;
    out[name] = out[name] === undefined ? value : `${out[name]}, ${value}`;
  }
  return Object.fromEntries(Object.entries(out).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
}

export const netMethods: Record<string, MethodImpl> = {
  "net.fetch": async (p, ctx) => {
    const url = p.url as string;
    const parsed = parseWebUrl(url, 2048);
    if (typeof parsed === "string") return ctx.fail("EINVAL", `\`url\`: ${parsed}`);
    const host = parsed.host;
    fetchAllowed(ctx, host);
    if (p.saveTo !== undefined && !ctx.host.granted.has("files.plugin")) ctx.fail("EPERM", "`saveTo` needs permission `files.plugin`");
    const method = (p.method as string | undefined) ?? "GET";
    const timeoutMs = (p.timeoutMs as number | undefined) ?? 15_000;
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries((p.headers as Record<string, string> | undefined) ?? {})) {
      const l = k.toLowerCase();
      if (DROPPED.has(l) || l.startsWith("proxy-")) continue;
      headers[l] = v;
    }
    const body = p.body === undefined ? new Uint8Array(0) : p.bodyEncoding === "base64" ? (p.body === "" ? new Uint8Array(0) : fromBase64(p.body as string)) : utf8(p.body as string);
    // §5.4: the release version (hostd's CARGO_PKG_VERSION, `hello.hostVersion`), not the API version.
    headers["user-agent"] = `Bathysphere/${HOST_RELEASE_VERSION} (${ctx.host.manifest.id})`;
    headers["accept-encoding"] = "gzip, br";
    if (body.length > 0 || ["POST", "PUT", "PATCH"].includes(method)) headers["content-length"] = String(body.length);
    const req: NetRequest = { url, method, headers, body };
    const max = p.saveTo === undefined ? RESPONSE_MAX : SAVED_MAX;
    const record: (typeof ctx.state.fetches)[number] = { url, method, headers: { ...headers } };
    ctx.state.fetches.push(record);
    try {
      const ip = ctx.state.net.dns?.[host];
      if (ip !== undefined && !isPublicIp(ip)) ctx.fail("ENET", `\`${host}\` resolves to ${ip}, which is not a public address`);
      let raw: RawResponse;
      const canonical = `https://${host}${parsed.tail}`;
      const route = (ctx.state.net.routes ?? []).find((r) => matches(r, canonical === url ? [url] : [url, canonical], method));
      if (route) {
        const work = (async (): Promise<RawResponse> => {
          if (route.delayMs) await sleep(ctx, route.delayMs);
          if (route.error === "ETIMEDOUT") throw new BrokerError("ETIMEDOUT", `no response within ${timeoutMs} ms`);
          if (route.error) throw new BrokerError(route.error, `fetching ${url} failed (fixture)`);
          const r = typeof route.response === "function" ? await route.response(req) : (route.response ?? {});
          return fromFixture(r);
        })();
        const timeout = new Promise<never>((_, reject) => ctx.host.clock.set(timeoutMs, () => reject(new BrokerError("ETIMEDOUT", `no response within ${timeoutMs} ms`))));
        raw = await Promise.race([work, timeout]);
      } else if (ctx.state.net.server) {
        raw = await forward(ctx.state.net.server, req, host, timeoutMs, max);
      } else {
        return ctx.fail("ENET", `the fake host has no route for ${method} ${url} (fixtures.net.routes)`);
      }
      raw = decodeBody(raw, max);
      if (raw.body.length > max) ctx.fail("EQUOTA", `the response body is over ${max >> 20} MiB`);
      record.status = raw.status;
      const out: Record<string, unknown> = { status: raw.status, headers: resultHeaders(raw.headers) };
      if (p.saveTo !== undefined) {
        const rel = p.saveTo as string;
        const full = join(ctx.state.filesDir, rel);
        let existing = 0;
        try {
          const st = statSync(full);
          if (st.isDirectory()) ctx.fail("EINVAL", `${rel} is a directory`);
          existing = st.size;
        } catch (e) {
          if (e instanceof BrokerError) throw e;
        }
        if (filesUsage(ctx.state.filesDir) - existing + raw.body.length > FILES_QUOTA) ctx.fail("EQUOTA", "files/ is at most 50 MiB per plugin");
        mkdirSync(dirname(full), { recursive: true });
        const tmp = `${full}.bathys-tmp-${process.pid}`;
        writeFileSync(tmp, new Uint8Array(0));
        appendFileSync(tmp, raw.body);
        renameSync(tmp, full);
        return { ...out, body: "", bodyEncoding: "utf8", saved: { path: rel, size: raw.body.length } };
      }
      const utf = isValidUtf8(raw.body);
      const text = utf ? new TextDecoder().decode(raw.body) : toBase64(raw.body);
      if (inlineSize(text) > MAX_INLINE_BYTES) ctx.fail("EQUOTA", "the response body is over the 768 KiB inline limit; use saveTo");
      return { ...out, body: text, bodyEncoding: utf ? "utf8" : "base64" };
    } catch (e) {
      record.error = e instanceof BrokerError ? e.code : String(e);
      throw e;
    }
  },
};

/** The members of a media group (`@steam-media`). */
export function mediaGroup(name: string): readonly string[] {
  return MEDIA_GROUPS[name] ?? [];
}
