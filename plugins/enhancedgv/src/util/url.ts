// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * URL filters. Every URL here came from a third-party reply, so each use has a filter: media
 * URLs must be on the hosts the manifest's `media` lists (else the host draws a placeholder),
 * links must be plain https (the only scheme `ui.openUrl` takes), and scraped links are pinned to
 * the site they came from. A URL that passes is returned as the WHATWG serialisation (`:443`
 * dropped, the host lowercased, the path percent-encoded) and is checked with the SDK's own copies
 * of the host's rules, since a media URL the host refuses invalidates the whole tree.
 */
import { mediaUrlProblem, webUrlProblem } from "@bathysphere/sdk";

/** The `@steam-media` group (SPEC §3.2): what `steamMediaUrl` accepts. */
export const STEAM_MEDIA_HOSTS: ReadonlySet<string> = new Set([
  ...["shared", "cdn", "video", "clan", "store"].flatMap((p) =>
    ["akamai.", "fastly.", "cloudflare.", "edgecast.", ""].map((cdn) => `${p}.${cdn}steamstatic.com`),
  ),
  "steamcdn-a.akamaihd.net",
  "steamstore-a.akamaihd.net",
]);

/** Non-group `media.images` hosts of the manifest. */
export const PROVIDER_IMAGE_HOSTS: ReadonlySet<string> = new Set(["images.igdb.com", "hasheous.org"]);

/**
 * `u` trimmed, or "" when it holds a backslash, whitespace or a control character (port of
 * `_plain_url`): a parser and a browser can read those differently, so a host check could pass
 * here and load somewhere else there.
 */
export function plainUrl(u: unknown): string {
  const s = String(u ?? "").trim();
  for (const ch of s) {
    const c = ch.codePointAt(0)!;
    if (ch === "\\" || c <= 0x20 || c === 0x7f) return "";
  }
  return s;
}

/** `u` as an https URL with no userinfo and no port but 443, else undefined. */
function parseHttps(u: unknown): URL | undefined {
  const text = plainUrl(u);
  if (!text) return undefined;
  let url: URL;
  try {
    url = new URL(text);
  } catch {
    return undefined;
  }
  if (url.protocol !== "https:" || url.username || url.password || url.port !== "") return undefined;
  return url;
}

/** `u` when it is https on one of `hosts` (no userinfo, port 443) and a media URL the host takes, else "" (port of `_pinned_url`). */
export function pinnedUrl(u: unknown, hosts: ReadonlySet<string>): string {
  const url = parseHttps(u);
  return url && hosts.has(url.hostname) && mediaUrlProblem(url.href) === undefined ? url.href : "";
}

/**
 * A link fit for `ui.openUrl` (SPEC §5.3): https, at most 2,048 bytes, no userinfo or port, and a
 * public hostname by the §3.2 rules (no IP literal, trailing dot, `_`, label over 63 characters or
 * local suffix); else "", and no button is drawn for it.
 */
export function httpsUrl(u: unknown): string {
  const url = parseHttps(u);
  return url && typeof webUrlProblem(url.href) !== "string" ? url.href : "";
}

/** A Steam CDN media URL (`@steam-media`), else "". */
export function steamMediaUrl(u: unknown): string {
  return pinnedUrl(u, STEAM_MEDIA_HOSTS);
}

/** An image URL the host will serve for this plugin (Steam's CDN, IGDB's CDN, Hasheous), else "". */
export function imageUrl(u: unknown): string {
  return steamMediaUrl(u) || pinnedUrl(u, PROVIDER_IMAGE_HOSTS);
}

/** Scheme, host and path of `u`, never its query (for logs and error messages). */
export function describeUrl(u: string): string {
  try {
    const url = new URL(u);
    return `${url.host}${url.pathname}`;
  } catch {
    return "(invalid URL)";
  }
}

export function hostOf(u: string): string {
  try {
    return new URL(u).host;
  } catch {
    return "?";
  }
}

/** The registrable-looking site name for "Read the full article on …" ("www." dropped). */
export function siteName(u: string): string {
  return hostOf(u).replace(/^www\./, "");
}
