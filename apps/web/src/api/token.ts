// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Token handling (SPEC §8.1, §8.5).
 *
 * - On 127.0.0.1:33771 the page is opened as `/?token=<hex>` (Home shows that link). The first
 *   statement of the bundle moves the token into sessionStorage and removes `?token=` from the URL
 *   with `history.replaceState`, before the app makes any request. hostd answered that first page
 *   load with the `bathys_s` session cookie, which the WebSocket upgrade carries; the stored token
 *   only re-establishes the cookie (`GET /` with `Authorization: Bearer`) when it is gone. The
 *   token never goes into localStorage, a WebSocket URL or any later request URL.
 * - On the LAN port (https only) a phone has no token until it pairs (`remote.pair.complete`).
 *   Its per-device token is kept in localStorage when the user chose "Remember this phone",
 *   otherwise in sessionStorage, and is used the same way (Bearer on `GET /`, then the cookie).
 */

export const LOCAL_TOKEN_KEY = "bathys.token";
export const DEVICE_KEY = "bathys.device";

/** What a token may look like: hostd's is 64 lowercase hex; accept any URL-safe token. */
const TOKEN_RE = /^[A-Za-z0-9._~-]{16,512}$/;

export function isToken(s: unknown): s is string {
  return typeof s === "string" && TOKEN_RE.test(s);
}

export interface DeviceCredential {
  deviceId: string;
  token: string;
  name: string;
}

/** The pieces of `window` token handling touches (fakes in unit tests). */
export interface TokenEnv {
  location: { href: string; protocol: string };
  history: { replaceState(data: unknown, unused: string, url?: string | URL | null): void };
  sessionStorage: Storage | null;
  localStorage: Storage | null;
}

function safeGet(s: Storage | null, key: string): string | null {
  try {
    return s ? s.getItem(key) : null;
  } catch {
    return null;
  }
}

function safeSet(s: Storage | null, key: string, value: string): boolean {
  try {
    if (!s) return false;
    s.setItem(key, value);
    return true;
  } catch {
    return false;
  }
}

function safeRemove(s: Storage | null, key: string): void {
  try {
    s?.removeItem(key);
  } catch {
    /* storage blocked */
  }
}

/**
 * Move `?token=` into sessionStorage and strip it from the URL. Returns the token taken from the
 * URL, if any. Runs before anything else in the bundle.
 */
export function captureToken(env: TokenEnv): string | null {
  let url: URL;
  try {
    url = new URL(env.location.href);
  } catch {
    return null;
  }
  if (!url.searchParams.has("token")) return null;
  const values = url.searchParams.getAll("token");
  url.searchParams.delete("token");
  // Strip first: the token leaves the address bar (and so history and bookmarks) whatever it is.
  try {
    env.history.replaceState(null, "", url.pathname + url.search + url.hash);
  } catch {
    /* sandboxed document */
  }
  const token = values.length === 1 ? values[0] : undefined;
  if (!isToken(token)) return null;
  safeSet(env.sessionStorage, LOCAL_TOKEN_KEY, token);
  return token;
}

/** Is this page served by the LAN port? It is https only, the loopback port http only (§8.1). */
export function onLanPort(env: Pick<TokenEnv, "location">): boolean {
  return env.location.protocol === "https:";
}

export class TokenStore {
  constructor(private readonly env: TokenEnv) {}

  /** The loopback token from the first page load. */
  local(): string | null {
    const t = safeGet(this.env.sessionStorage, LOCAL_TOKEN_KEY);
    return isToken(t) ? t : null;
  }

  clearLocal(): void {
    safeRemove(this.env.sessionStorage, LOCAL_TOKEN_KEY);
  }

  /** The paired device's credential (LAN port). */
  device(): DeviceCredential | null {
    for (const s of [this.env.sessionStorage, this.env.localStorage]) {
      const raw = safeGet(s, DEVICE_KEY);
      if (!raw) continue;
      try {
        const v = JSON.parse(raw) as Partial<DeviceCredential>;
        if (isToken(v.token) && typeof v.deviceId === "string" && typeof v.name === "string") {
          return { deviceId: v.deviceId, token: v.token, name: v.name };
        }
      } catch {
        /* ignore a damaged entry */
      }
    }
    return null;
  }

  /** Whether the device credential persists across browser sessions. */
  remembered(): boolean {
    return safeGet(this.env.localStorage, DEVICE_KEY) !== null;
  }

  setDevice(c: DeviceCredential, remember: boolean): void {
    this.clearDevice();
    const raw = JSON.stringify(c);
    if (!(remember && safeSet(this.env.localStorage, DEVICE_KEY, raw))) safeSet(this.env.sessionStorage, DEVICE_KEY, raw);
  }

  clearDevice(): void {
    safeRemove(this.env.sessionStorage, DEVICE_KEY);
    safeRemove(this.env.localStorage, DEVICE_KEY);
  }

  /** The bearer token for this origin: the device token on the LAN port, else the local one. */
  bearer(): string | null {
    return onLanPort(this.env) ? (this.device()?.token ?? null) : this.local();
  }
}
