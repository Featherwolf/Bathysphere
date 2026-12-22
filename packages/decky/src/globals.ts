// SPDX-License-Identifier: MIT
/**
 * The browser globals Decky frontends expect (SPEC §5.6), set before the plugin's modules run: `window`
 * and `self` (`globalThis`, an EventTarget like a browser's, whose `innerWidth`, `innerHeight` and `resize` follow `layout`),
 * `SP_REACT`, `SP_REACTDOM`, `DFL`, the renderer's `document` (§6.8 rule 11), minimal `Event`,
 * `EventTarget` and `CustomEvent`, `localStorage` on `storage.*` (read before the plugin's modules run,
 * written through), `fetch` on `net.fetch` (which honours an `AbortSignal`), `AbortController`, `AbortSignal`, `DOMException`,
 * the renderer's `DOMParser`, `SteamClient` on `steam.call`, `open` on `Navigation` (a web page through
 * `NavigateToExternalWeb`, anything else, such as a `steam://` URL, through `Navigate`), `navigator`'s `language` and
 * `languages` (the init `locale`), `requestAnimationFrame` and `cancelAnimationFrame` on timers, `Date` in the device's
 * time zone, the observers, `appStore` (src/library.ts), `LocalizationManager` with Steam's language and its texts (src/texts.ts), `Intl` and the `toLocale…String` methods of dates and numbers (src/intl.ts), and `Audio`, `XMLHttpRequest`
 * and `getComputedStyle`, which throw ENOTSUP.
 */
import React from "react";
import * as DFL from "./index.js";
import { dateMethods, intl, numberString } from "./intl.js";
import { loadLibrary } from "./library.js";
import { texts } from "./texts.js";
import { bg, bridge, broker, document, DOMParser, EventTarget, IntersectionObserver, MutationObserver, ResizeObserver, unsupported } from "./renderer.js";

class Event {
  defaultPrevented = false;
  target: unknown = null;
  currentTarget: unknown = null;
  constructor(readonly type: string) {}
  preventDefault() {
    this.defaultPrevented = true;
  }
  stopPropagation() {}
  stopImmediatePropagation() {}
}

class CustomEvent extends Event {
  readonly detail: unknown;
  constructor(type: string, init: { detail?: unknown } = {}) {
    super(type);
    this.detail = init.detail ?? null;
  }
}

/** The runtime's, when it has one: the one abort reasons are made of and `instanceof` tests. */
const DOMException: new (message?: string, name?: string) => Error =
  (globalThis as any).DOMException ??
  class DOMException extends Error {
    constructor(message = "", override readonly name = "Error") {
      super(message);
    }
    get code() {
      return { AbortError: 20, TimeoutError: 23 }[this.name] ?? 0;
    }
  };

/** `AbortSignal` and `AbortController`, as in a browser; `fetch` gives up on its request once its `signal` aborts. */
class AbortSignal extends EventTarget {
  aborted = false;
  reason: unknown = undefined;
  onabort: ((e: Event) => unknown) | null = null;
  throwIfAborted() {
    if (this.aborted) throw this.reason;
  }
  static abort(reason?: unknown) {
    const c = new AbortController();
    c.abort(reason);
    return c.signal;
  }
  static timeout(ms: number) {
    const c = new AbortController();
    setTimeout(() => c.abort(new DOMException("signal timed out", "TimeoutError")), ms);
    return c.signal;
  }
  static any(signals: Iterable<AbortSignal>) {
    const all = [...signals];
    const done = all.find((s) => s.aborted);
    if (done) return AbortSignal.abort(done.reason);
    const c = new AbortController();
    const stop = (e: { target?: unknown }) => {
      for (const s of all) s.removeEventListener("abort", stop);
      c.abort((e.target as AbortSignal).reason);
    };
    for (const s of all) s.addEventListener("abort", stop);
    return c.signal;
  }
}

class AbortController {
  readonly signal = new AbortSignal();
  abort(reason: unknown = new DOMException("signal is aborted without reason", "AbortError")) {
    const s = this.signal;
    if (s.aborted) return;
    Object.assign(s, { aborted: true, reason });
    const e = new Event("abort");
    e.target = s;
    s.onabort?.call(s, e);
    s.dispatchEvent(e);
  }
}

/** Decky's `fetchNoCors`, which knows no `signal`: an aborted one rejects with its reason, and the answer is left. */
function fetch(url: unknown, init: Record<string, any> = {}) {
  const { signal, ...rest } = init ?? {};
  if (!(signal instanceof AbortSignal)) return DFL.fetchNoCors(url, rest);
  if (signal.aborted) return Promise.reject(signal.reason);
  return new Promise((ok, no) => {
    const stop = () => no(signal.reason);
    signal.addEventListener("abort", stop);
    DFL.fetchNoCors(url, rest).then(ok, no).finally(() => signal.removeEventListener("abort", stop));
  });
}

const items = new Map<string, string>();
const localStorage = {
  getItem: (key: string) => items.get(`${key}`) ?? null,
  setItem(key: string, value: unknown) {
    items.set(`${key}`, `${value}`);
    bg(broker("storage.set", { key: `${key}`, value: `${value}` }));
  },
  removeItem(key: string) {
    items.delete(`${key}`);
    bg(broker("storage.delete", { key: `${key}` }));
  },
  clear() {
    for (const key of items.keys()) localStorage.removeItem(key);
  },
  key: (n: number) => [...items.keys()][n] ?? null,
  get length() {
    return items.size;
  },
};

const UTCDate = Date;
const MINUTE = 60_000;
const FIELDS = ["FullYear", "Month", "Date", "Day", "Hours", "Minutes", "Seconds", "Milliseconds"];

/**
 * `Date` whose local methods keep the device's time zone (§5.6), which the sandbox lacks: `offsets` gives the runtime's
 * latest `utcOffsets` (§5.2), the UTC offset in minutes from each time (ms since the epoch) on. `now`, the UTC methods
 * and `toISOString` are Date's.
 */
export function localDate(offsets: () => readonly (readonly [number, number])[]): DateConstructor {
  const off = (t: number) => {
    const o = offsets();
    let min = o[0]?.[1] ?? 0;
    for (const [from, m] of o) if (from <= t) min = m;
    return min * MINUTE;
  };
  /** The UTC time of a local one. */
  const utc = (local: number) => local - off(local - off(local));
  /** A Date whose UTC fields are the local ones. */
  const wall = (d: Date) => new UTCDate(d.getTime() + off(d.getTime()));
  /** A Date the engine's own local methods show in the device's time zone. */
  const shown = (d: Date) => {
    const w = wall(d).getTime();
    return new UTCDate(w + UTCDate.prototype.getTimezoneOffset.call(new UTCDate(w)) * MINUTE);
  };
  const zone = (t: number) => {
    const m = off(t) / MINUTE;
    const pad = (n: number) => `${Math.floor(n)}`.padStart(2, "0");
    return `GMT${m < 0 ? "-" : "+"}${pad(Math.abs(m) / 60)}${pad(Math.abs(m) % 60)}`;
  };
  class LocalDate extends UTCDate {
    constructor(...a: any[]) {
      if (a.length > 1) super(utc((UTCDate.UTC as any)(...a)));
      else if (typeof a[0] === "string") super(LocalDate.parse(a[0]));
      else super(...(a as []));
    }
    /** A date and time without a zone is local; a date alone (ISO) is UTC, as Date reads it. */
    static override parse(s: string) {
      const t = UTCDate.parse(s);
      const local = t - UTCDate.prototype.getTimezoneOffset.call(new UTCDate(t)) * MINUTE;
      return /Z$|GMT|UTC|[+-]\d\d:?\d\d$|^\d{4}(-\d\d){0,2}$/i.test(`${s}`.trim()) ? t : utc(local);
    }
    override getTimezoneOffset() {
      const t = this.getTime();
      return t === t ? (0 - off(t)) / MINUTE : NaN;
    }
    override toString() {
      return UTCDate.prototype.toString.call(shown(this)).replace(/GMT.*/, zone(this.getTime()));
    }
    override toTimeString() {
      return UTCDate.prototype.toTimeString.call(shown(this)).replace(/GMT.*/, zone(this.getTime()));
    }
  }
  const p = LocalDate.prototype as any;
  for (const f of FIELDS) {
    p[`get${f}`] = function (this: Date) {
      return (wall(this) as any)[`getUTC${f}`]();
    };
    if (f !== "Day")
      p[`set${f}`] = function (this: Date, ...a: number[]) {
        const w = wall(this) as any;
        w[`setUTC${f}`](...a);
        return this.setTime(utc(w.getTime()));
      };
  }
  p.toDateString = function (this: Date) {
    return UTCDate.prototype.toDateString.call(shown(this));
  };
  for (const [f, run] of Object.entries(dateMethods))
    p[f] = function (this: Date, ...a: []) {
      return Number.isNaN(this.getTime()) ? "Invalid Date" : run(this, ...a);
    };
  // Called without `new`, Date gives the time now as a string.
  return new Proxy(LocalDate, { apply: () => new LocalDate().toString() }) as unknown as DateConstructor;
}

/** Reads `localStorage` from `storage.*` (when the manifest asks for `storage`). */
export async function loadLocalStorage() {
  if (!bridge().manifest.permissions?.includes("storage")) return;
  for (const key of (await broker("storage.keys", {})) as string[]) items.set(key, `${await broker("storage.get", { key })}`);
}

const g = globalThis as any;
const win = new EventTarget();
const b = bridge();
const locale = `${b.locale ?? "en"}`.toLowerCase();
Object.assign(g, {
  Date: localDate(() => (Array.isArray(b.utcOffsets) ? b.utcOffsets : [[0, Number(b.utcOffsetMin) || 0]])),
  window: g,
  self: g,
  SP_REACT: React,
  SP_REACTDOM: { createPortal: DFL.createPortal },
  DFL,
  document,
  innerWidth: 1280,
  innerHeight: 800,
  Event,
  CustomEvent,
  EventTarget,
  localStorage,
  fetch,
  AbortController,
  AbortSignal,
  DOMException,
  DOMParser,
  SteamClient: DFL.SteamClient,
  open: (url: unknown) => void DFL.Navigation[/^https?:/i.test(`${url}`) ? "NavigateToExternalWeb" : "Navigate"](url),
  navigator: { language: b.locale, languages: [b.locale] },
  // Steam's names for its languages: a region only where Steam has two of the language.
  LocalizationManager: {
    m_rgLocalesToUse: [/^(pt-br|es-419|zh-cn|zh-tw)$/.test(locale) ? locale : locale.split("-")[0]],
    m_mapTokens: texts,
    m_mapFallbackTokens: new Map(),
    LocalizeString: (token: unknown) => texts.get(`${token}`.replace(/^#/, "")),
  },
  IntersectionObserver,
  MutationObserver,
  ResizeObserver,
  // The sandbox draws no frames: a frame is a 16 ms timer.
  requestAnimationFrame: (run: (t: number) => unknown) => setTimeout(() => run(Date.now()), 16),
  cancelAnimationFrame: (id: ReturnType<typeof setTimeout>) => clearTimeout(id),
  Intl: intl,
  Audio: unsupported("Audio"),
  XMLHttpRequest: unsupported("XMLHttpRequest"),
  getComputedStyle: unsupported("getComputedStyle"),
  addEventListener: win.addEventListener.bind(win),
  removeEventListener: win.removeEventListener.bind(win),
  dispatchEvent: win.dispatchEvent.bind(win),
});
for (const { prototype } of [Number, BigInt])
  prototype.toLocaleString = function (this: unknown, ...a: []) {
    return numberString(this, ...a);
  };
// Before the plugin's modules run, which may read it at module scope (§5.2: calls go out before `ready`).
// A library on a disk that hangs holds up the start for 2 s at most: hostd counts a start of 10 s as a crash.
await Promise.all([loadLocalStorage(), Promise.race([loadLibrary(), new Promise((go) => setTimeout(go, 2000))])].map((p) => p.catch((e) => console.error(e))));
