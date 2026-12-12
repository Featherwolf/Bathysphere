// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Media inside Steam (§6.4, §6.5, §7.1):
// - `@steam-media` images and video load directly (shim-l3 is the one renderer that may);
// - every other reference (`asset:`, `data-sha256:`, other https images) comes from hostd as the
//   media worker's re-encoded copy (`media.get {plugin, url} -> {mime, data}`), which shim-l3 turns
//   into a `blob:` URL, revoked when the plugin's last surface closes.
// The group's members are the v1.1 list (SPEC §3.2, bathys-proto MediaGroups::builtin); hostd
// sends no media-groups data to the shim.
import { HostError, type Host } from "./host";

/** The v1.1 `@steam-media` hosts. */
export const STEAM_MEDIA_HOSTS: readonly string[] = (() => {
  const out: string[] = [];
  for (const sub of ["shared", "cdn", "video", "clan", "store"]) {
    for (const cdn of ["akamai.", "fastly.", "cloudflare.", "edgecast.", ""]) out.push(`${sub}.${cdn}steamstatic.com`);
  }
  out.push("steamcdn-a.akamaihd.net", "steamstore-a.akamaihd.net");
  return out;
})();

const STEAM_MEDIA = new Set(STEAM_MEDIA_HOSTS);
const MIME = /^image\/(?:png|webp|jpeg)$/;
const MAX_PER_PLUGIN = 400;
const MAX_IN_FLIGHT = 4;

/** Is this an https URL on a `@steam-media` host (no userinfo, no port)? */
export function isSteamMedia(url: string): boolean {
  if (!url.startsWith("https://")) return false;
  try {
    const u = new URL(url);
    return u.protocol === "https:" && u.username === "" && u.password === "" && u.port === "" && STEAM_MEDIA.has(u.hostname);
  } catch {
    return false;
  }
}

interface Entry {
  state: "pending" | "ready" | "failed";
  url?: string;
}

export interface BlobApi {
  create(bytes: Uint8Array, mime: string): string;
  revoke(url: string): void;
}

export function blobApi(win: (Window & typeof globalThis) | null): BlobApi | null {
  const U = win?.URL ?? (typeof URL !== "undefined" ? URL : undefined);
  const B = win?.Blob ?? (typeof Blob !== "undefined" ? Blob : undefined);
  if (!U || !B || typeof U.createObjectURL !== "function") return null;
  return {
    create: (bytes, mime) => U.createObjectURL(new B([bytes as BlobPart], { type: mime })),
    revoke: (url) => U.revokeObjectURL(url),
  };
}

function base64Bytes(s: string): Uint8Array | null {
  if (!/^[A-Za-z0-9+/]*={0,2}$/.test(s) || s.length % 4 !== 0) return null;
  try {
    const bin = atob(s);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  } catch {
    return null;
  }
}

/** Per-plugin media cache with `blob:` URLs. */
export class Media {
  private readonly cache = new Map<string, Map<string, Entry>>();
  private readonly users = new Map<string, number>();
  private readonly queue: { plugin: string; ref: string }[] = [];
  private inFlight = 0;

  constructor(
    private readonly host: Host | null,
    private readonly blobs: BlobApi | null,
    private readonly ready: (plugin: string, ref: string) => void,
  ) {}

  /** A URL the renderer may load for `ref`, or null (placeholder) while it is not available. */
  resolve(plugin: string, ref: string): string | null {
    if (isSteamMedia(ref)) return ref;
    if (!(ref.startsWith("asset:") || ref.startsWith("data-sha256:") || ref.startsWith("https://"))) return null;
    let m = this.cache.get(plugin);
    if (!m) {
      m = new Map();
      this.cache.set(plugin, m);
    }
    const e = m.get(ref);
    if (e) return e.state === "ready" ? (e.url ?? null) : null;
    if (m.size >= MAX_PER_PLUGIN || !this.blobs || !this.host) return null;
    m.set(ref, { state: "pending" });
    this.queue.push({ plugin, ref });
    this.pump();
    return null;
  }

  canPlayVideo(url: string): boolean {
    return isSteamMedia(url);
  }

  private pump(): void {
    while (this.inFlight < MAX_IN_FLIGHT && this.queue.length) {
      const { plugin, ref } = this.queue.shift()!;
      this.inFlight++;
      void this.fetch(plugin, ref).finally(() => {
        this.inFlight--;
        this.pump();
      });
    }
  }

  private async fetch(plugin: string, ref: string): Promise<void> {
    const m = this.cache.get(plugin);
    const e = m?.get(ref);
    if (!m || !e) return;
    try {
      const v = (await this.host!.request("media.get", { plugin, url: ref })) as { mime?: unknown; data?: unknown };
      const mime = v?.mime;
      const bytes = typeof v?.data === "string" ? base64Bytes(v.data) : null;
      if (typeof mime !== "string" || !MIME.test(mime) || !bytes || this.cache.get(plugin) !== m) {
        e.state = "failed";
        return;
      }
      e.url = this.blobs!.create(bytes, mime);
      e.state = "ready";
      this.ready(plugin, ref);
    } catch (err) {
      e.state = "failed";
      void (err instanceof HostError);
    }
  }

  /** A surface of `plugin` opened (its blob URLs stay alive while any is open). */
  retain(plugin: string): void {
    this.users.set(plugin, (this.users.get(plugin) ?? 0) + 1);
  }

  /** A surface closed; the last one revokes the plugin's blob URLs. */
  release(plugin: string): void {
    const n = (this.users.get(plugin) ?? 1) - 1;
    if (n > 0) {
      this.users.set(plugin, n);
      return;
    }
    this.users.delete(plugin);
    this.drop(plugin);
  }

  drop(plugin: string): void {
    const m = this.cache.get(plugin);
    this.cache.delete(plugin);
    if (!m) return;
    for (const e of m.values()) if (e.url) this.blobs?.revoke(e.url);
  }

  destroy(): void {
    for (const p of [...this.cache.keys()]) this.drop(p);
    this.users.clear();
    this.queue.length = 0;
  }

  /** Live blob URLs (tests). */
  liveUrls(): string[] {
    const out: string[] = [];
    for (const m of this.cache.values()) for (const e of m.values()) if (e.url) out.push(e.url);
    return out;
  }
}
