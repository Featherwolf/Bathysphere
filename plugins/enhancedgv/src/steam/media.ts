// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** Trailers and screenshots: the source ladder of a Steam movie, and the gallery items. */
import type { GalleryItem, GalleryVideo } from "@bathysphere/sdk";
import type { AppDetails, Movie, VideoSource } from "../model/types.js";
import { labelOf, wholeNumber } from "../util/bounds.js";
import { imageUrl, steamMediaUrl } from "../util/url.js";

/** SPEC §6.2: a video has 1–8 sources; a gallery 1–64 items. */
const MAX_SOURCES = 8;
const MAX_ITEMS = 64;

function typeOf(url: string): string | undefined {
  if (/\.webm(\?|$)/.test(url)) return "video/webm";
  if (/\.mp4(\?|$)/.test(url)) return "video/mp4";
  return undefined;
}

/**
 * A movie's progressive files, in the order to try (port of `_derive_movie_sources`): the legacy
 * `mp4`/`webm` keys first, then the files Steam's CDN keeps by movie id, VP9 WebM before H.264
 * (Steam's client has dropped H.264 decoding on some builds), 480p before the large variants. Only
 * Steam CDN URLs, de-duplicated; the host takes at most 8, so the tail of the ladder can be cut.
 */
export function deriveMovie(movie: Record<string, unknown>): Movie | undefined {
  // The id goes into CDN paths: only a whole number is one.
  const id = wholeNumber(typeof movie.id === "string" ? Number(movie.id) : movie.id);
  const candidates: string[] = [];
  for (const k of ["mp4", "webm"]) {
    const v = movie[k];
    if (v && typeof v === "object") {
      for (const q of ["480", "max"]) {
        const u = (v as Record<string, unknown>)[q];
        if (typeof u === "string" && u) candidates.push(u);
      }
    }
  }
  if (id > 0) {
    candidates.push(
      `https://video.akamai.steamstatic.com/store_trailers/${id}/movie480_vp9.webm`,
      `https://cdn.akamai.steamstatic.com/steam/apps/${id}/movie480_vp9.webm`,
      `https://cdn.akamai.steamstatic.com/steam/apps/${id}/movie480.webm`,
      `https://video.akamai.steamstatic.com/store_trailers/${id}/movie480.mp4`,
      `https://cdn.akamai.steamstatic.com/steam/apps/${id}/movie480.mp4`,
      `https://video.akamai.steamstatic.com/store_trailers/${id}/movie_max_vp9.webm`,
      `https://cdn.akamai.steamstatic.com/steam/apps/${id}/movie_max.webm`,
      `https://video.akamai.steamstatic.com/store_trailers/${id}/movie_max.mp4`,
    );
  }
  const sources: VideoSource[] = [];
  for (const c of candidates) {
    const url = steamMediaUrl(c);
    if (!url || sources.some((s) => s.url === url)) continue;
    const type = typeOf(url);
    sources.push(type ? { url, type } : { url });
    if (sources.length === MAX_SOURCES) break;
  }
  const dash = steamMediaUrl(movie.dash_av1) || steamMediaUrl(movie.dash_h264);
  if (!sources.length && !dash) return undefined;
  return {
    id,
    name: labelOf(movie.name),
    thumb: steamMediaUrl(movie.thumbnail),
    sources,
    dash,
  };
}

/**
 * The gallery: trailers first, then screenshots, at most 64. A trailer needs a poster (its own
 * thumbnail, else the header art) and at least one progressive source.
 */
export function galleryItems(d: AppDetails): GalleryItem[] {
  const items: GalleryItem[] = [];
  const header = imageUrl(d.headerImage);
  d.movies.forEach((m, i) => {
    const poster = m.thumb || header;
    if (!poster || !m.sources.length) return;
    const item: GalleryVideo = { kind: "video", key: `mov-${i}-${m.id}`, thumb: poster, poster, sources: m.sources };
    if (m.name) item.title = m.name;
    if (m.dash) item.dash = m.dash;
    items.push(item);
  });
  d.screenshots.forEach((s, i) => {
    const thumb = imageUrl(s.thumb);
    if (thumb) items.push({ kind: "image", key: `ss-${i}-${s.id}`, thumb, full: imageUrl(s.full) || thumb });
  });
  return items.slice(0, MAX_ITEMS);
}
