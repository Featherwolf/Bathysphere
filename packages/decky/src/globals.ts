// SPDX-License-Identifier: MIT
/**
 * The browser globals Decky frontends expect (SPEC §5.6), set before the plugin's modules run: `window`
 * (`globalThis`, an EventTarget like a browser's), `SP_REACT`, `SP_REACTDOM`, `DFL`, minimal `Event`,
 * `EventTarget` and `CustomEvent`, `localStorage` on `storage.*` (read before the plugin's modules run,
 * written through), `fetch` on `net.fetch`, `SteamClient` on `steam.call`, and `Intl`, `Audio` and
 * `XMLHttpRequest`, which throw ENOTSUP.
 */
import React from "react";
import * as DFL from "./index.js";
import { bg, bridge, broker, unsupported } from "./renderer.js";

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

type Listener = ((e: Event) => unknown) | { handleEvent(e: Event): unknown };
class EventTarget {
  #listeners = new Map<string, Set<Listener>>();
  addEventListener(type: string, listener?: Listener | null) {
    if (listener) (this.#listeners.get(type) ?? this.#listeners.set(type, new Set()).get(type)!).add(listener);
  }
  removeEventListener(type: string, listener?: Listener | null) {
    if (listener) this.#listeners.get(type)?.delete(listener);
  }
  dispatchEvent(e: Event) {
    e.target ??= this;
    e.currentTarget = this;
    for (const l of [...(this.#listeners.get(e.type) ?? [])]) {
      if (typeof l === "function") l.call(this, e);
      else l.handleEvent(e);
    }
    return !e.defaultPrevented;
  }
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

/** Reads `localStorage` from `storage.*` (when the manifest asks for `storage`). */
export async function loadLocalStorage() {
  if (!bridge().manifest.permissions?.includes("storage")) return;
  for (const key of (await broker("storage.keys", {})) as string[]) items.set(key, `${await broker("storage.get", { key })}`);
}

const g = globalThis as any;
const win = new EventTarget();
Object.assign(g, {
  window: g,
  SP_REACT: React,
  SP_REACTDOM: { createPortal: DFL.createPortal },
  DFL,
  Event,
  CustomEvent,
  EventTarget,
  localStorage,
  fetch: DFL.fetchNoCors,
  SteamClient: DFL.SteamClient,
  Intl: new Proxy({}, { get: (_, name) => unsupported(`Intl.${String(name)}`) }),
  Audio: unsupported("Audio"),
  XMLHttpRequest: unsupported("XMLHttpRequest"),
  addEventListener: win.addEventListener.bind(win),
  removeEventListener: win.removeEventListener.bind(win),
  dispatchEvent: win.dispatchEvent.bind(win),
});
// Before the plugin's modules run, which may read it at module scope (§5.2: calls go out before `ready`).
await loadLocalStorage().catch((e) => console.error(e));
