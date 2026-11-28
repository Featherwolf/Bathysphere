// SPDX-License-Identifier: BSD-3-Clause
// Reading the store's appdetails answer into what the panel draws. Everything from the network is
// checked: remote media must be on the manifest's media hosts (here the @steam-media group), and
// the description must fit the rich-text limits (SPEC §6.3), because the host draws an error card
// instead of a tree that breaks them.

/** The @steam-media group's members in host API 1.1.0 (SPEC §3.2). The host keeps the list; a URL on any other host would draw a placeholder. */
export const STEAM_MEDIA_HOSTS: ReadonlySet<string> = new Set([
  ...["shared", "cdn", "video", "clan", "store"].flatMap((sub) => ["akamai.", "fastly.", "cloudflare.", "edgecast.", ""].map((cdn) => `${sub}.${cdn}steamstatic.com`)),
  "steamcdn-a.akamaihd.net",
  "steamstore-a.akamaihd.net",
]);

const MAX_URL_BYTES = 2048;
const MAX_RICH_TEXT_BYTES = 256 * 1024;
/** Gallery items drawn (a gallery takes 64; every item adds two remote images, and a tree takes 200). */
export const MAX_GALLERY = 40;
const utf8 = new TextEncoder();

/** `u` as an https URL on a @steam-media host (no userinfo, no port, ≤ 2,048 bytes), else null. */
export function mediaUrl(u: unknown): string | null {
  if (typeof u !== "string" || utf8.encode(u).length > MAX_URL_BYTES) return null;
  let url: URL;
  try {
    url = new URL(u);
  } catch {
    return null;
  }
  if (url.protocol !== "https:" || url.username !== "" || url.password !== "" || url.port !== "") return null;
  return STEAM_MEDIA_HOSTS.has(url.hostname) ? url.href : null;
}

export interface Shot {
  key: string;
  thumb: string;
  full: string;
}

export interface Trailer {
  key: string;
  title: string;
  poster: string;
  sources: Array<{ url: string; type: string }>;
  dash?: string;
}

export interface StoreMedia {
  name: string;
  short: string;
  /** The description for a richText node, or null when none fits. */
  html: string | null;
  header: string | null;
  genres: string[];
  released: string | null;
  metacritic: number | null;
  recommendations: number | null;
  developers: string[];
  publishers: string[];
  shots: Shot[];
  trailers: Trailer[];
}

const isObj = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
const str = (v: unknown, max = 4000): string | null => (typeof v === "string" && v.trim() !== "" ? [...v].slice(0, max).join("") : null);
const strings = (v: unknown, max: number): string[] =>
  (Array.isArray(v) ? v : [])
    .map((x) => (typeof x === "string" ? x : isObj(x) ? x.description : null))
    .map((x) => str(x, 64))
    .filter((x): x is string => x !== null)
    .slice(0, max);

/** Plain text from the store's short description (it may hold entities and the odd tag). */
export function plain(s: string): string {
  return s
    .replace(/<[^>]*>/g, " ")
    .replace(/&quot;/g, '"')
    .replace(/&#0?39;|&apos;/g, "'")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&nbsp;/g, " ")
    .replace(/&amp;/g, "&")
    .replace(/\s+/g, " ")
    .trim();
}

/**
 * Whether `html` stays well inside the per-richText limits: ≤ 256 KiB, ≤ 50 images, ≤ 10 clips and
 * ≤ 2,000 parsed nodes, and leaves room for the rest of the tree's 200 remote images. The host
 * parses exactly; this counts tags generously, so a description it accepts is never refused.
 */
export function richTextFits(html: string, otherImages: number): boolean {
  if (utf8.encode(html).length > MAX_RICH_TEXT_BYTES) return false;
  const images = (html.match(/<img\b/gi) ?? []).length;
  const clips = (html.match(/<video\b/gi) ?? []).length;
  const tags = (html.match(/</g) ?? []).length;
  return images <= 50 && clips <= 10 && tags <= 900 && images + otherImages <= 200;
}

function trailer(m: Record<string, unknown>, i: number): Trailer | null {
  const poster = mediaUrl(m.thumbnail);
  if (!poster) return null;
  const sources: Trailer["sources"] = [];
  const add = (u: unknown, type: string) => {
    const url = mediaUrl(u);
    if (url && sources.length < 8 && !sources.some((s) => s.url === url)) sources.push({ url, type });
  };
  // Older entries carry MP4 and WebM files; newer ones HLS and DASH manifests.
  for (const [k, type] of [["mp4", "video/mp4"], ["webm", "video/webm"]] as const) {
    const files = m[k];
    if (isObj(files)) {
      add(files.max, type);
      add(files["480"], type);
    }
  }
  add(m.hls_h264, "application/vnd.apple.mpegurl");
  const dash = mediaUrl(m.dash_h264) ?? mediaUrl(m.dash_av1);
  if (sources.length === 0) return null; // a video node needs at least one source
  const id = typeof m.id === "number" && Number.isSafeInteger(m.id) ? m.id : i;
  return { key: `movie-${id}`, title: str(m.name, 80) ?? `Trailer ${i + 1}`, poster, sources, ...(dash ? { dash } : {}) };
}

/** The store's answer for `appid`: the media, "missing" when the store has no page for it, or null when the answer is not usable. */
export function parseAppDetails(json: unknown, appid: number): StoreMedia | "missing" | null {
  if (!isObj(json)) return null;
  const entry = json[String(appid)];
  if (!isObj(entry)) return null;
  if (entry.success !== true) return "missing";
  const d = entry.data;
  if (!isObj(d)) return null;

  const shots: Shot[] = [];
  for (const [i, s] of (Array.isArray(d.screenshots) ? d.screenshots : []).entries()) {
    if (!isObj(s)) continue;
    const thumb = mediaUrl(s.path_thumbnail);
    const full = mediaUrl(s.path_full) ?? thumb;
    const id = typeof s.id === "number" && Number.isSafeInteger(s.id) ? s.id : i;
    if (thumb && full && !shots.some((x) => x.key === `shot-${id}`)) shots.push({ key: `shot-${id}`, thumb, full });
  }
  const trailers: Trailer[] = [];
  for (const [i, m] of (Array.isArray(d.movies) ? d.movies : []).entries()) {
    const t = isObj(m) ? trailer(m, i) : null;
    if (t && !trailers.some((x) => x.key === t.key)) trailers.push(t);
  }
  const header = mediaUrl(d.header_image);
  const otherImages = 1 + Math.min(MAX_GALLERY, shots.length + trailers.length) * 2;
  const html = [d.detailed_description, d.about_the_game].map((h) => (typeof h === "string" && h.trim() !== "" ? h : null)).find((h) => h !== null && richTextFits(h, otherImages)) ?? null;
  const release = isObj(d.release_date) ? str(d.release_date.date, 64) : null;
  const metacritic = isObj(d.metacritic) && typeof d.metacritic.score === "number" ? d.metacritic.score : null;
  const recommendations = isObj(d.recommendations) && typeof d.recommendations.total === "number" ? d.recommendations.total : null;

  return {
    name: str(d.name, 64) ?? `App ${appid}`,
    short: plain(str(d.short_description, 2000) ?? ""),
    html,
    header,
    genres: strings(d.genres, 12),
    released: release,
    metacritic,
    recommendations,
    developers: strings(d.developers, 8),
    publishers: strings(d.publishers, 8),
    shots,
    trailers,
  };
}
