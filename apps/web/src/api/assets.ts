// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Plugin assets and media (SPEC §8.1, D-WEB-AUTH): `/plugin-assets/<id>/<path>` and
 * `/media/<id>?u=<ref>` need the token, and there are no cookies, so the page fetches them itself
 * with `Authorization: Bearer <token>` and `credentials: "omit"`, and draws the bytes from `blob:`
 * URLs (the page's CSP allows `img-src 'self' blob:`). An `<img src="/plugin-assets/…">` would
 * load nothing.
 *
 * - Plugin surfaces: the renderer's `mediaFetch` hook gets {@link mediaFetcher}; the renderer makes
 *   the `blob:` URLs and revokes them when it is destroyed.
 * - The host's own screens (plugin icons in lists, headers and toasts): {@link HostImages} keeps a
 *   bounded cache of `blob:` URLs and revokes the least recently used one when it is full.
 */

/** Paths hostd serves with the token: the only URLs the page fetches with it. */
export function isAuthedPath(url: string): boolean {
  return /^\/(plugin-assets|media)\//.test(url) && !url.includes("\\");
}

export interface FetchLike {
  (input: string, init: RequestInit): Promise<Pick<Response, "ok" | "status" | "headers" | "blob">>;
}

/**
 * `(url) => Blob | null` for a hostd media path: `null` (the placeholder) without a token, for any
 * other URL, for a refusal (403 when hostd no longer accepts the token, 404 when hostd does not serve
 * it) and for anything that is not an image.
 */
export function mediaFetcher(bearer: () => string | null, fetchFn: FetchLike = (u, i) => fetch(u, i)): (url: string) => Promise<Blob | null> {
  return async (url) => {
    const token = bearer();
    if (token === null || !isAuthedPath(url)) return null;
    const res = await fetchFn(url, {
      headers: { Authorization: `Bearer ${token}` },
      credentials: "omit",
      redirect: "error",
      referrerPolicy: "no-referrer",
      mode: "same-origin",
    });
    if (!res.ok) return null;
    const type = (res.headers.get("content-type") ?? "").toLowerCase();
    if (!type.startsWith("image/")) return null;
    return await res.blob();
  };
}

/** The parts of `URL` the cache uses (a fake in unit tests). */
export interface ObjectUrls {
  createObjectURL(b: Blob): string;
  revokeObjectURL(u: string): void;
}

/** Icons the host screens draw at once; the least recently used `blob:` URL is revoked first. */
export const MAX_HOST_IMAGES = 128;

/** `blob:` URLs of hostd images for the host's own screens. */
export class HostImages {
  /** URL → its `blob:` URL (or `null` when it failed), least recently used first. */
  private readonly urls = new Map<string, Promise<string | null>>();

  constructor(
    private readonly fetchBlob: (url: string) => Promise<Blob | null>,
    private readonly objectUrls: ObjectUrls = URL,
    private readonly max = MAX_HOST_IMAGES,
  ) {}

  /** The `blob:` URL of `url`'s bytes, or `null` when they cannot be had. */
  get(url: string): Promise<string | null> {
    let p = this.urls.get(url);
    if (p) {
      this.urls.delete(url);
    } else {
      p = this.fetchBlob(url).then(
        (b) => (b ? this.objectUrls.createObjectURL(b) : null),
        () => null,
      );
    }
    this.urls.set(url, p);
    const mine = p;
    // A failure is not kept: hostd may serve it later (after a reconnect, an install).
    void p.then((u) => {
      if (u === null && this.urls.get(url) === mine) this.urls.delete(url);
    });
    while (this.urls.size > this.max) {
      const [old, op] = this.urls.entries().next().value as [string, Promise<string | null>];
      this.urls.delete(old);
      void op.then((u) => u && this.objectUrls.revokeObjectURL(u));
    }
    return p;
  }

  /** Point `img` at `url`'s bytes; `onFail` when they cannot be loaded. */
  load(img: HTMLImageElement, url: string, onFail: () => void): void {
    img.addEventListener("error", onFail, { once: true });
    void this.get(url).then((u) => {
      if (u) img.src = u;
      else onFail();
    });
  }

  /** Revoke every `blob:` URL (the page is going away, or its token changed). */
  clear(): void {
    for (const p of this.urls.values()) void p.then((u) => u && this.objectUrls.revokeObjectURL(u));
    this.urls.clear();
  }
}
