// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Image references and direct video (SPEC §6.4, §8.1). The web UI never fetches a plugin-supplied
 * remote URL itself: `asset:` paths come from `/plugin-assets/<id>/<path>` and everything else
 * (`https://` URLs and `data-sha256:` references) from `/media/<id>?u=<ref>`, both re-encoded by
 * hostd's media worker. Only video plays directly, and only from `@steam-media` hosts, which the
 * page's `media-src` CSP lists.
 */
import type { MediaResolver } from "@bathysphere/renderer";

/** `@steam-media` in v1.1 (§3.2): 25 steamstatic hosts plus two akamaihd hosts. */
export const STEAM_MEDIA_HOSTS: readonly string[] = (() => {
  const out: string[] = [];
  for (const sub of ["shared", "cdn", "video", "clan", "store"]) {
    for (const cdn of ["akamai.", "fastly.", "cloudflare.", "edgecast.", ""]) out.push(`${sub}.${cdn}steamstatic.com`);
  }
  out.push("steamcdn-a.akamaihd.net", "steamstore-a.akamaihd.net");
  return out;
})();

const STEAM_MEDIA = new Set(STEAM_MEDIA_HOSTS);

/** May the web UI play this video URL itself? (https on port 443, a `@steam-media` host). */
export function canPlayVideo(url: string): boolean {
  try {
    const u = new URL(url);
    return u.protocol === "https:" && u.port === "" && u.username === "" && u.password === "" && STEAM_MEDIA.has(u.hostname);
  } catch {
    return false;
  }
}

/** `asset:assets/icon.png` → `/plugin-assets/<id>/assets/icon.png`. */
export function assetUrl(pluginId: string, path: string): string | null {
  const p = path.startsWith("asset:") ? path.slice("asset:".length) : path;
  // Package paths (§3.2): SEG(/SEG)*, no dot segments, no leading slash.
  if (!/^[A-Za-z0-9_-][A-Za-z0-9._-]*(\/[A-Za-z0-9_-][A-Za-z0-9._-]*)*$/.test(p) || p.length > 256) return null;
  return `/plugin-assets/${encodeURIComponent(pluginId)}/${p.split("/").map(encodeURIComponent).join("/")}`;
}

export function mediaResolver(pluginId: string): MediaResolver {
  return (ref) => {
    if (typeof ref !== "string" || ref.length === 0) return null;
    if (ref.startsWith("asset:")) return assetUrl(pluginId, ref);
    if (ref.startsWith("data-sha256:")) {
      return /^data-sha256:[0-9a-f]{64}$/.test(ref) ? `/media/${encodeURIComponent(pluginId)}?u=${encodeURIComponent(ref)}` : null;
    }
    if (ref.startsWith("https://")) return `/media/${encodeURIComponent(pluginId)}?u=${encodeURIComponent(ref)}`;
    return null;
  };
}

/**
 * An icon for a plugin row: a panel or Quick Access tab icon (asset paths in `contributes`;
 * `plugins.list` has no manifest `icon`).
 */
export function pluginIcon(pluginId: string, contributes: { panels?: { icon?: string }[]; quickAccessTabs?: { icon?: string }[] }): string | null {
  const path = contributes.panels?.find((p) => p.icon)?.icon ?? contributes.quickAccessTabs?.find((q) => q.icon)?.icon;
  return path ? assetUrl(pluginId, path) : null;
}

/** A hostd path (ConsentRequest `icon`, CatalogEntry `icon`) is used only when it is same-origin. */
export function hostPath(p: string | undefined): string | null {
  if (!p || !p.startsWith("/") || p.startsWith("//") || p.includes("\\")) return null;
  return p;
}
