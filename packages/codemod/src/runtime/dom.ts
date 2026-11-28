// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// Stand-ins for the browser globals a Decky plugin used (`window`, `document`, `localStorage`, `navigator`,
// …). Bathysphere's sandbox has no DOM (SPEC §5.2): bathys-codemod rewrote each use to the names below so
// the plugin loads, and BATHYSPHERE-PORT.md lists every one to port. localStorage is kept in memory and,
// with permission storage (features/storage.ts), saved to host.storage.
import { features, ignore, unsupported, warnOnce } from "./compat";
import { SteamClient, steamGlobals } from "./steam";

// --- storage -------------------------------------------------------------------------------------

class MemoryStorage {
  #data = new Map<string, string>();
  #persist: boolean;
  #timer: ReturnType<typeof setTimeout> | undefined;
  constructor(persist: boolean) {
    this.#persist = persist;
  }
  get length(): number {
    return this.#data.size;
  }
  key(i: number): string | null {
    return [...this.#data.keys()][i] ?? null;
  }
  getItem(k: string): string | null {
    return this.#data.has(String(k)) ? this.#data.get(String(k))! : null;
  }
  setItem(k: string, v: unknown): void {
    this.#data.set(String(k), String(v));
    this.#save();
  }
  removeItem(k: string): void {
    this.#data.delete(String(k));
    this.#save();
  }
  clear(): void {
    this.#data.clear();
    this.#save();
  }
  /** @internal */
  load(entries: Record<string, string>): void {
    for (const [k, v] of Object.entries(entries)) if (!this.#data.has(k)) this.#data.set(k, String(v));
  }
  #save(): void {
    if (!this.#persist) return;
    if (!features.storage) {
      warnOnce("localStorage", "localStorage is kept in memory only; add permission storage (features/storage.ts) to keep it across restarts");
      return;
    }
    if (this.#timer !== undefined) clearTimeout(this.#timer);
    this.#timer = setTimeout(() => {
      this.#timer = undefined;
      void features.storage!.save(Object.fromEntries(this.#data)).catch(ignore);
    }, 250);
  }
}

export const dkLocalStorage = new MemoryStorage(true);
export const dkSessionStorage = new MemoryStorage(false);

features.activate!.push(async () => {
  if (features.storage) dkLocalStorage.load(await features.storage.load());
});

// --- timers and observers ------------------------------------------------------------------------

export function dkRequestAnimationFrame(cb: (t: number) => void): number {
  // A number in the sandbox; Node's Timeout (when the runtime is tested in Node) clears the same way.
  return setTimeout(() => cb(Date.now()), 16) as unknown as number;
}

export function dkCancelAnimationFrame(id: number): void {
  clearTimeout(id);
}

class NoopObserver {
  constructor(_cb?: unknown) {}
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
  takeRecords(): unknown[] {
    return [];
  }
}
export const dkMutationObserver = NoopObserver;
export const dkResizeObserver = NoopObserver;
export const dkIntersectionObserver = NoopObserver;

class Signal {
  aborted = false;
  reason: unknown = undefined;
  onabort: (() => void) | null = null;
  addEventListener(): void {}
  removeEventListener(): void {}
  throwIfAborted(): void {
    if (this.aborted) throw this.reason ?? new Error("aborted");
  }
}

/** `AbortController` (requests cannot be cancelled in Bathysphere; they time out instead). */
export class dkAbortController {
  readonly signal = new Signal();
  abort(reason?: unknown): void {
    this.signal.aborted = true;
    this.signal.reason = reason;
    this.signal.onabort?.();
  }
}

/** A tiny `Intl`: the runtime has none (SPEC §5.2). Use the `date` and `number` UI props for real formatting. */
export const dkIntl = {
  NumberFormat: class {
    #o: { maximumFractionDigits?: number; minimumFractionDigits?: number };
    constructor(_l?: unknown, o: { maximumFractionDigits?: number; minimumFractionDigits?: number } = {}) {
      this.#o = o;
    }
    format(n: number): string {
      const max = this.#o.maximumFractionDigits;
      return typeof max === "number" ? String(Number(n.toFixed(max))) : String(n);
    }
  },
  DateTimeFormat: class {
    format(d: Date | number): string {
      return new Date(d).toISOString().slice(0, 10);
    }
    resolvedOptions(): { timeZone: string; locale: string } {
      return { timeZone: "UTC", locale: "en" };
    }
  },
  RelativeTimeFormat: class {
    format(n: number, unit: string): string {
      return `${n} ${unit}${Math.abs(n) === 1 ? "" : "s"}`;
    }
  },
  PluralRules: class {
    select(n: number): string {
      return n === 1 ? "one" : "other";
    }
  },
  Collator: class {
    compare(a: string, b: string): number {
      return a < b ? -1 : a > b ? 1 : 0;
    }
  },
};

// --- document ------------------------------------------------------------------------------------

function element(tag: string): any {
  const el: any = {
    tagName: tag.toUpperCase(),
    style: {},
    dataset: {},
    classList: { add() {}, remove() {}, toggle() {}, contains: () => false },
    children: [],
    childNodes: [],
    attributes: {},
    textContent: "",
    innerHTML: "",
    value: "",
    offsetParent: null,
    setAttribute(k: string, v: string) {
      el.attributes[k] = v;
    },
    getAttribute: (k: string) => el.attributes[k] ?? null,
    removeAttribute(k: string) {
      delete el.attributes[k];
    },
    appendChild: (c: unknown) => c,
    removeChild: (c: unknown) => c,
    insertBefore: (c: unknown) => c,
    remove() {},
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent: () => true,
    focus() {},
    blur() {},
    click() {},
    select() {},
    querySelector: () => null,
    querySelectorAll: () => [],
    getElementsByClassName: () => [],
    getElementsByTagName: () => [],
    closest: () => null,
    contains: () => false,
    getBoundingClientRect: () => ({ x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 }),
    scrollIntoView() {},
  };
  return el;
}

export const dkDocument: any = new Proxy(
  {
    body: element("body"),
    head: element("head"),
    documentElement: element("html"),
    visibilityState: "visible",
    hidden: false,
    title: "",
    activeElement: null,
    defaultView: undefined as unknown,
    createElement: (tag: string) => {
      warnOnce(`createElement:${tag}`, `document.createElement("${tag}"): there is no DOM in Bathysphere; the element is never drawn`);
      return element(tag);
    },
    createTextNode: (t: string) => ({ textContent: t }),
    getElementById: () => null,
    querySelector: () => null,
    querySelectorAll: () => [],
    getElementsByClassName: () => [],
    getElementsByTagName: () => [],
    addEventListener() {},
    removeEventListener() {},
    execCommand: (cmd: string) => {
      warnOnce(`execCommand:${cmd}`, `document.execCommand("${cmd}") is not available; copy text with host.clipboard.write (permission clipboard.write)`);
      return false;
    },
    hasFocus: () => true,
  },
  {
    get(t, prop) {
      if (typeof prop === "symbol") return undefined;
      if (prop in t) return (t as Record<string, unknown>)[prop];
      warnOnce(`document.${prop}`, `document.${prop} is not available in Bathysphere (no DOM)`);
      return undefined;
    },
  },
);

// --- navigator, location, window -----------------------------------------------------------------

export const dkNavigator: any = {
  userAgent: "Bathysphere",
  language: "en",
  languages: ["en"],
  onLine: true,
  platform: "Linux",
  clipboard: {
    async writeText(text: string): Promise<void> {
      if (!features.clipboard) throw new Error("navigator.clipboard needs permission clipboard.write (features/clipboard.ts)");
      await features.clipboard(String(text));
    },
    async readText(): Promise<string> {
      throw new Error("plugins cannot read the clipboard");
    },
  },
  getGamepads: () => [],
  vibrate: () => false,
};

export const dkLocation: any = {
  href: "https://steamloopback.host/routes/",
  origin: "https://steamloopback.host",
  protocol: "https:",
  host: "steamloopback.host",
  hostname: "steamloopback.host",
  pathname: "/routes/",
  search: "",
  hash: "",
  reload: () => warnOnce("location.reload", "location.reload() does nothing in Bathysphere"),
  assign: () => undefined,
  replace: () => undefined,
};

const WINDOW_OWN: Record<string, unknown> = {
  document: dkDocument,
  navigator: dkNavigator,
  location: dkLocation,
  localStorage: dkLocalStorage,
  sessionStorage: dkSessionStorage,
  SteamClient,
  requestAnimationFrame: dkRequestAnimationFrame,
  cancelAnimationFrame: dkCancelAnimationFrame,
  MutationObserver: dkMutationObserver,
  ResizeObserver: dkResizeObserver,
  IntersectionObserver: dkIntersectionObserver,
  AbortController: dkAbortController,
  Intl: dkIntl,
  innerWidth: 1280,
  innerHeight: 800,
  devicePixelRatio: 1,
  addEventListener: () => undefined,
  removeEventListener: () => undefined,
  dispatchEvent: () => true,
  getComputedStyle: () => ({ getPropertyValue: () => "" }),
  matchMedia: (q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }),
  getSelection: () => null,
  scrollTo: () => undefined,
  focus: () => undefined,
  open: (url: unknown) => {
    if (features.openUrl && typeof url === "string") void features.openUrl(url).catch(ignore);
    else warnOnce("window.open", "window.open needs permission ui.openUrl (features/openurl.ts)");
    return null;
  },
  alert: (msg: unknown) => warnOnce(`alert:${String(msg)}`, `alert(): ${String(msg)} (use host.ui.details)`),
  confirm: () => false,
  prompt: () => null,
  performance: { now: () => Date.now() },
  crypto: unsupported("crypto", "use the host's ids or Math.random for non-secret ids"),
  ...steamGlobals,
};

/** `window` (and `globalThis.window`): the runtime's own globals plus the stand-ins above. */
export const dkWindow: any = new Proxy(WINDOW_OWN, {
  get(t, prop) {
    if (typeof prop === "symbol") return undefined;
    if (prop === "window" || prop === "self" || prop === "top" || prop === "parent" || prop === "globalThis") return dkWindow;
    if (prop in t) return t[prop];
    const g = (globalThis as Record<string, unknown>)[prop];
    if (g !== undefined) return g;
    warnOnce(`window.${prop}`, `window.${prop} is not available in Bathysphere`);
    return undefined;
  },
  set(t, prop, value) {
    if (typeof prop === "string") t[prop] = value;
    return true;
  },
  has(t, prop) {
    return typeof prop === "string" && (prop in t || prop in globalThis);
  },
});
(dkDocument as { defaultView?: unknown }).defaultView = dkWindow;

export const dkPerformance = WINDOW_OWN.performance as { now(): number };
export const dkSteamClient = SteamClient;
export const dkSteamGlobals = steamGlobals;

/** Events that DOM code used (`new CustomEvent(...)`): plain objects. */
export class dkEvent {
  readonly type: string;
  readonly detail: unknown;
  constructor(type: string, init?: { detail?: unknown }) {
    this.type = type;
    this.detail = init?.detail;
  }
  preventDefault(): void {}
  stopPropagation(): void {}
}
export const dkCustomEvent = dkEvent;

/** `EventTarget` for code that made its own event buses. */
export class dkEventTarget {
  #listeners = new Map<string, Set<(e: unknown) => void>>();
  addEventListener(type: string, fn: (e: unknown) => void): void {
    let s = this.#listeners.get(type);
    if (!s) this.#listeners.set(type, (s = new Set()));
    s.add(fn);
  }
  removeEventListener(type: string, fn: (e: unknown) => void): void {
    this.#listeners.get(type)?.delete(fn);
  }
  dispatchEvent(e: { type: string }): boolean {
    for (const fn of this.#listeners.get(e.type) ?? []) fn(e);
    return true;
  }
}
