// SPDX-License-Identifier: MIT
/**
 * `net.fetch` (§5.4) against a mock table or a local server. The host rules are hostd's: https
 * only, the host must be one of the manifest's `network` hosts (ASCII case-insensitive, no
 * subdomains; a `when` host only while its toggle is on) or a non-group `media` host, port 443
 * only, no redirects followed, dropped and host-set headers, 5 MiB decoded body limit, the inline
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
const FILES_QUOTA = 50 * 1024 * 1024;
const MEDIA_GROUPS = PROTO_TABLES.mediaGroups as Record<string, readonly string[]>;

/** Is `ip` a public address (not loopback, private, link-local, CGNAT, multicast, unspecified, ULA, mapped v4)? */
export function isPublicIp(ip: string): boolean {
  const kind = isIP(ip);
  if (kind === 4) {
    const [a, b] = ip.split(".").map(Number) as [number, number, number, number];
    if (a === 0 || a === 10 || a === 127 || a >= 224) return false;
    if (a === 100 && b >= 64 && b <= 127) return false;
    if (a === 169 && b === 254) return false;
    if (a === 172 && b >= 16 && b <= 31) return false;
    if (a === 192 && b === 168) return false;
    if (a === 192 && b === 0) return false;
    if (a === 198 && (b === 18 || b === 19)) return false;
    return true;
  }
  if (kind === 6) {
    const l = ip.toLowerCase();
    if (l === "::" || l === "::1") return false;
    if (l.startsWith("::ffff:")) return false;
    if (/^f[cd]/.test(l) || /^fe[89ab]/.test(l) || l.startsWith("ff")) return false;
    return true;
  }
  return false;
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

function forward(server: string, req: NetRequest, host: string, timeoutMs: number): Promise<RawResponse> {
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
          if (size > RESPONSE_MAX * 4) {
            r.destroy(new BrokerError("EQUOTA", "the response body is over 5 MiB"));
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

function decodeBody(raw: RawResponse): RawResponse {
  const enc = Object.entries(raw.headers).find(([k]) => k.toLowerCase() === "content-encoding")?.[1];
  const e = (Array.isArray(enc) ? enc.join(",") : (enc ?? "")).trim().toLowerCase();
  if (e === "" || e === "identity") return raw;
  let body: Buffer;
  try {
    if (e === "gzip" || e === "x-gzip") body = gunzipSync(raw.body, { maxOutputLength: RESPONSE_MAX + 1 });
    else if (e === "br") body = brotliDecompressSync(raw.body, { maxOutputLength: RESPONSE_MAX + 1 });
    else if (e === "deflate") body = inflateSync(raw.body, { maxOutputLength: RESPONSE_MAX + 1 });
    else return raw;
  } catch (err) {
    if ((err as { code?: string }).code === "ERR_BUFFER_TOO_LARGE") throw new BrokerError("EQUOTA", "the response body is over 5 MiB");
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
        raw = await forward(ctx.state.net.server, req, host, timeoutMs);
      } else {
        return ctx.fail("ENET", `the fake host has no route for ${method} ${url} (fixtures.net.routes)`);
      }
      raw = decodeBody(raw);
      if (raw.body.length > RESPONSE_MAX) ctx.fail("EQUOTA", "the response body is over 5 MiB");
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
