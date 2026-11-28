// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The nav bridge: makes a host-owned element a real member of Steam's gamepad focus tree.
// Adapted from EnhancedGV src/navBridge.ts (BSD-3-Clause, Copyright (c) 2026 Featherwolf; see NOTICE).
//
// How Valve's nav works (EnhancedGV's notes, checked against the deobfuscated source):
// - every Focusable registers a FocusNavNode whose PARENT comes from a React context, so content
//   rendered elsewhere registers wherever its React parent is, not where its DOM lands;
// - sibling ORDER is live DOM document order (compareDocumentPosition, re-sorted on every press),
//   so once our node's parent is the page's node, the host element's DOM position puts it in
//   place (header, Play, our slot, tabs);
// - direction events bubble through the real DOM and focus scrolling walks the nav ancestor
//   chain, both of which work when the parent node's element is a DOM ancestor of our host.
//
// Capture is fiber-first: from the element's React fiber, find the fiber carrying the live
// FocusNavNode (`memoizedProps.node`), then the provider fiber above it whose value IS that node;
// its type is the context object this page consumes (React 19: the provider type is the context;
// older: a Provider with `_context`).
//
// shim-l3 renders its own React root (it patches no render), so it re-provides not only the nav
// context but every context provided above the host's parent (`contextsAt`): Steam's components
// rendered in the slot see the same contexts as the page around it.
import { ancestors, fiberOf, providersAbove } from "./fiber";
import { get, has, isBag } from "./util";

export interface NavCapture {
  /** The React context object whose value is the parent FocusNavNode. */
  ctx: unknown;
  /** The live FocusNavNode of the capture element. */
  node: unknown;
}

/** EnhancedGV's shape test, plus the pack's `nav.focusNode` matcher when one is given. */
export function looksLikeNavNode(n: unknown, matcher?: (v: unknown) => boolean): boolean {
  if (!isBag(n) || typeof n !== "object") return false;
  if (!has(n, "m_rgChildren") || !has(n, "m_Parent") || typeof get(n, "AddChild") !== "function") return false;
  return matcher ? matcher(n) : true;
}

const contextOfProviderType = (t: unknown): unknown => {
  if (!isBag(t)) return null;
  const c = get(t, "_context");
  if (isBag(c) && isBag(get(c, "Provider"))) return c;
  if (isBag(get(t, "Provider"))) return t;
  return null;
};

export function captureNavFromElement(el: Element | null, matcher?: (v: unknown) => boolean): NavCapture | null {
  try {
    if (!el || !el.isConnected) return null;
    let node: unknown = null;
    for (const f of ancestors(fiberOf(el), 40)) {
      const mp = get(f, "memoizedProps");
      if (!isBag(mp)) continue;
      if (!node && looksLikeNavNode(get(mp, "node"), matcher)) node = get(mp, "node");
      // the provider fiber directly above the wrapper: value === the node
      if (node && get(mp, "value") === node) {
        const ctx = contextOfProviderType(get(f, "type"));
        if (ctx) return { ctx, node };
      }
    }
    return null;
  } catch {
    return null;
  }
}

/** Every context provided above `el` (innermost first), for re-providing in our own root. */
export function contextsAt(el: Element | null): { context: unknown; value: unknown }[] {
  if (!el) return [];
  try {
    return providersAbove(fiberOf(el), 400);
  } catch {
    return [];
  }
}

/**
 * The appid of a game page from a DOM element's fiber: the nearest ancestor whose props carry an
 * app `overview` (EnhancedGV appidFromElement). Read-only; Steam's render is never patched.
 */
export function appidFromElement(el: Element | null): number | null {
  try {
    if (!el) return null;
    for (const f of ancestors(fiberOf(el), 60)) {
      const mp = get(f, "memoizedProps");
      const ov = isBag(mp) ? get(mp, "overview") : null;
      if (isBag(ov)) {
        const n = Number(get(ov, "appid") ?? get(ov, "appId") ?? get(ov, "m_gameid"));
        if (Number.isInteger(n) && n > 0 && n <= 4294967295) return n;
      }
    }
    return null;
  } catch {
    return null;
  }
}

/** A capture goes stale when its node unmounted or its element left the DOM (page rebuild). */
export function isCaptureLive(cap: NavCapture | null): boolean {
  if (!cap) return false;
  const el = get(cap.node, "m_element") as Element | undefined;
  return !!el && isBag(el) && el.isConnected === true && get(cap.node, "m_bMounted") !== false;
}

/** The nav-node self-test (§7.3): the node is an ancestor of `slot` and, once mounted, has a child inside it. */
export function navNodeCheck(cap: NavCapture | null, slot: Element, mounted: boolean): string | null {
  if (!cap) return "no focus node captured";
  const el = get(cap.node, "m_element");
  if (!isBag(el) || typeof get(el, "contains") !== "function") return "the captured node has no element";
  let ok = false;
  try {
    ok = (el as unknown as Element).contains(slot) && (el as unknown) !== slot;
  } catch {
    ok = false;
  }
  if (!ok) return "the captured node is not an ancestor of the slot";
  if (!mounted) return null;
  const kids = get(cap.node, "m_rgChildren");
  if (!Array.isArray(kids)) return "the captured node has no child list";
  const inside = kids.some((k) => {
    const ke = get(k, "m_element");
    try {
      return isBag(ke) && slot.contains(ke as unknown as Node);
    } catch {
      return false;
    }
  });
  return inside ? null : "the captured node has no child inside the slot";
}
