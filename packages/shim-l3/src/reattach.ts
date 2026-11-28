// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Keeps the game-page slot on screen when Steam rebuilds the page under it.
// Adapted from EnhancedGV src/hostReattach.ts (BSD-3-Clause, Copyright (c) 2026 Featherwolf; see NOTICE).
//
// Some plugins make Steam throw away and rebuild the whole game page on every refresh (Quick
// User Switcher 1.0.0 gives the page a new component type on every render). The host element
// sits inside that page, so a rebuild takes it along. A rebuild removes the old page's root from
// a container above it, so watching the child lists of the host's ancestors (not their subtrees,
// which change all the time) tells us the moment the host leaves the page. The same host, with
// its React root still mounted inside it, then goes straight back into the rebuilt page.
// MutationObserver callbacks run after React's commit and before the next paint, so the move
// never happens during Steam's render and no frame is drawn without the slot. Only our own node
// is ever moved; Steam's and other plugins' nodes are never touched.

/** Call `onDetach` once, as soon as `host` is no longer in the page. Returns a function that stops watching. */
export function watchHostDetach(host: Element, onDetach: () => void): () => void {
  const win = host.ownerDocument?.defaultView as (Window & typeof globalThis) | null;
  const Observer = win?.MutationObserver ?? (typeof MutationObserver !== "undefined" ? MutationObserver : undefined);
  if (!Observer || !host.isConnected) return () => {};
  let stopped = false;
  let watched: Node[] = [];
  const chain = (): Node[] => {
    const out: Node[] = [];
    for (let n: Node | null = host.parentNode; n; n = n.parentNode) out.push(n);
    return out;
  };
  const observer = new Observer(() => {
    if (stopped) return;
    if (!host.isConnected) {
      stopped = true;
      observer.disconnect();
      onDetach();
      return;
    }
    // Still in the page, but maybe under different ancestors now: follow it.
    const now = chain();
    if (now.length !== watched.length || now.some((n, i) => n !== watched[i])) observeChain();
  });
  const observeChain = (): void => {
    observer.disconnect();
    watched = chain();
    for (const n of watched) observer.observe(n, { childList: true });
  };
  observeChain();
  return () => {
    stopped = true;
    observer.disconnect();
  };
}

/** Where the host goes relative to the anchor (the pack's `place`). */
export type Place = "before" | "after" | "prepend" | "append";

/** Is `host` in its place relative to `anchor`? */
export function inPlace(host: Element, anchor: Element, place: Place): boolean {
  switch (place) {
    case "before":
      return host.parentElement === anchor.parentElement && host.nextElementSibling === anchor;
    case "after":
      return host.parentElement === anchor.parentElement && host.previousElementSibling === anchor;
    case "prepend":
      return host.parentElement === anchor && anchor.firstElementChild === host;
    case "append":
      return host.parentElement === anchor && anchor.lastElementChild === host;
  }
}

/**
 * Put `host` in its place relative to `anchor`, after removing any other host of ours (marked
 * with `attr`) left around it. Returns true when `host` is in place.
 */
export function placeHost(host: Element, anchor: Element, place: Place, attr: string): boolean {
  const parent = place === "before" || place === "after" ? anchor.parentElement : anchor;
  if (!parent || !anchor.isConnected) return false;
  for (const n of Array.from(parent.querySelectorAll(`:scope > [${attr}]`))) if (n !== host) n.remove();
  if (inPlace(host, anchor, place)) return true;
  try {
    if (place === "before") parent.insertBefore(host, anchor);
    else if (place === "after") parent.insertBefore(host, anchor.nextSibling);
    else if (place === "prepend") parent.insertBefore(host, parent.firstChild);
    else parent.appendChild(host);
  } catch {
    return false;
  }
  return inPlace(host, anchor, place);
}
